//! Modo Online: salas, amigos e convites, sempre por um servidor de lobby configurado pelo jogador.
//!
//! - [`protocol`]: mensagens (JSON), com limites e limpeza de tudo que vem do servidor.
//! - [`verify`]: hash da música/chart local, conferido antes de entrar numa sala.
//! - [`rival`]: a partida Rival em andamento (placar ao vivo e quem venceu).
//! - `worker`: a thread que fala com o servidor, atrás do trait [`Transport`] (hoje HTTP; WebSocket = outra
//!   implementação do trait, que também entrega mensagens empurradas pelo servidor).
//!
//! Configuração no `settings.json`:
//!
//! ```json
//! "online": { "enabled": true, "server": "", "share_identity": false, "local_fallback": false }
//! ```
//!
//! `server` vazio (ou ausente) = o oficial ([`DEFAULT_SERVER`]); um endereço ali vale no lugar dele. `local_fallback` é
//! para desenvolvimento: sem o oficial, tenta [`LOCAL_SERVER`].
//!
//! Sem servidor, sem rede ou com `enabled: false` tudo continua funcionando e o estado vira [`Link::Offline`]: nenhum erro
//! chega ao laço do jogo. O laço nunca espera a rede: [`Online::send`] põe o pedido num canal limitado e
//! [`Online::tick`] só copia o que já chegou.
//!
//! **Identidade.** O jogador entra como convidado. Só com `share_identity` ligado (na própria tela) o nick e o id públicos
//! do Newgrounds vão para o servidor. A sessão, o `app_id` e a chave de criptografia nunca saem do módulo
//! [`crate::newgrounds`]: não há como lê-los daqui. Por isso o servidor recebe uma identidade **declarada**, não provada.

pub mod protocol;
pub mod rival;
pub mod verify;
mod worker;

pub use worker::{Error, Transport};

use crate::mod_download::net::CurlHttp;
use crate::mod_download::Cancel;
use crate::newgrounds::{self, Account, AccountView};
use protocol::{Draft, Identity, Progress, RivalStatus, Snapshot};
use rival::Match;
use serde::{Deserialize, Deserializer, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Servidor oficial (`https://...`), usado quando `online.server` está vazio ou ausente. Vazio = ainda não está no ar.
/// Nunca é gravado no `settings.json`: trocar aqui vale para todos que não escolheram outro.
pub const DEFAULT_SERVER: &str = "https://moonlua-server.duckdns.org";
/// Onde o `online_server` de referência escuta. Só entra com `online.local_fallback`.
pub const LOCAL_SERVER: &str = "http://127.0.0.1:8787";
/// Pedidos à espera da thread.
const QUEUE: usize = 16;
/// Segundos entre atualizações, com o lobby aberto e só no menu principal.
const LOBBY_EVERY: f32 = 3.0;
const MENU_EVERY: f32 = 30.0;
/// Numa sala: quem não apertou por último precisa ver a contagem a tempo.
const ROOM_EVERY: f32 = 1.0;
/// Uma partida que começou há mais tempo que isto não é mais aberta.
const TOO_LATE_MS: f64 = 15_000.0;
/// Limite de um pedido inteiro: um placar atrasado não vale a espera.
const TIMEOUT: Duration = Duration::from_secs(8);
const AVATARS_DIR: &str = "online-avatars";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnlineConfig {
    pub enabled: bool,
    /// Vazio = [`DEFAULT_SERVER`]. `https://...`; `http://` só para este computador (`localhost`).
    #[serde(deserialize_with = "text_or_null")]
    pub server: String,
    /// Mostrar o nick e o id do Newgrounds aos outros jogadores.
    pub share_identity: bool,
    /// Desenvolvimento: sem o servidor oficial, usa [`LOCAL_SERVER`]. Não vale para um `server` escolhido.
    pub local_fallback: bool,
}

/// `null` = não definido.
fn text_or_null<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

impl Default for OnlineConfig {
    fn default() -> Self {
        Self { enabled: true, server: String::new(), share_identity: false, local_fallback: false }
    }
}

impl OnlineConfig {
    /// Para o `settings.json`: um bloco `online` malformado desliga só o Online, sem perder as outras preferências.
    pub fn lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(serde_json::from_value(v).unwrap_or_else(|e| {
            eprintln!("[online] bloco `online` inválido no settings.json: {e}");
            Self { enabled: false, ..Self::default() }
        }))
    }

    /// Com quem falar. `official` = [`DEFAULT_SERVER`] (trocável nos testes).
    fn route(&self, official: &str) -> Result<Route, Offline> {
        if !self.enabled {
            return Err(Offline::Disabled);
        }
        let (custom, official) = (self.server.trim(), official.trim());
        if !custom.is_empty() {
            return Ok(Route { main: Endpoint::parse(custom)?, fallback: None, down: Offline::Network });
        }
        let local = if self.local_fallback { Some(Endpoint::parse(LOCAL_SERVER)?) } else { None };
        if !official.is_empty() {
            return Ok(Route { main: Endpoint::parse(official)?, fallback: local, down: Offline::Official });
        }
        let main = local.ok_or(Offline::NoServer)?;
        Ok(Route { main, fallback: None, down: Offline::Local })
    }
}

struct Route {
    main: Endpoint,
    /// Tentado quando `main` não responde.
    fallback: Option<Endpoint>,
    /// O que dizer quando ninguém responde.
    down: Offline,
}

#[derive(Debug, PartialEq, Eq)]
struct Endpoint {
    url: String,
    /// `http://` neste computador.
    local: bool,
}

impl Endpoint {
    fn parse(url: &str) -> Result<Self, Offline> {
        let plain = url.chars().all(|c| c.is_ascii_alphanumeric() || "-._~/?=&%:[]".contains(c));
        let (local, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
            (Some(r), _) => (false, r),
            (_, Some(r)) => (true, r),
            _ => return Err(Offline::BadServer),
        };
        let authority = rest.split(['/', '?']).next().unwrap_or_default();
        let host = if authority.starts_with('[') { authority.split_inclusive(']').next() } else { authority.split(':').next() };
        let host = host.unwrap_or_default();
        if !plain || host.is_empty() || (local && !["localhost", "127.0.0.1", "[::1]"].contains(&host)) {
            return Err(Offline::BadServer);
        }
        Ok(Self { url: url.into(), local })
    }

    fn transport(self) -> Box<dyn Transport> {
        let http = if self.local { CurlHttp::local() } else { CurlHttp::default() }.post_timeout(TIMEOUT);
        Box::new(worker::HttpTransport { http, url: self.url })
    }
}

/// Por que não há conexão.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Offline {
    Disabled,
    /// Não há servidor oficial ([`DEFAULT_SERVER`] vazio) nem outro escolhido.
    #[default]
    NoServer,
    BadServer,
    /// O servidor oficial não respondeu.
    Official,
    /// Sem oficial, e o [`LOCAL_SERVER`] não respondeu.
    Local,
    /// O servidor de `online.server` não respondeu.
    Network,
    /// O protocolo do servidor comparado com o deste jogo. `Equal` = o servidor recusou sem dizer o dele.
    Version(Ordering),
}

impl Offline {
    /// Texto para a tela (sem acento: a fonte do jogo é ASCII).
    pub fn why(self) -> &'static str {
        match self {
            Self::Disabled => "Modo Online desativado (online.enabled no settings.json).",
            Self::NoServer => "O servidor oficial ainda nao esta no ar. Para usar outro: online.server no settings.json.",
            Self::BadServer => "Endereco invalido em online.server: use https://",
            Self::Official => "Servidor oficial indisponivel. Nova tentativa automatica em instantes.",
            Self::Local => "Servidor local (127.0.0.1:8787) nao respondeu. Nova tentativa automatica em instantes.",
            Self::Network => "O servidor de online.server nao respondeu. Nova tentativa automatica em instantes.",
            Self::Version(Ordering::Greater) => "Seu jogo tem uma versao antiga do modo Online. Atualize a MoonLua Engine.",
            Self::Version(Ordering::Less) => "Este servidor usa uma versao do modo Online mais antiga que a do seu jogo.",
            Self::Version(Ordering::Equal) => "O servidor usa outra versao do modo Online.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Offline(Offline),
    Connecting,
    Guest,
    /// O servidor aceitou a identidade do Newgrounds.
    Newgrounds,
}

impl Default for Link {
    fn default() -> Self {
        Self::Offline(Offline::default())
    }
}

impl Link {
    pub fn is_up(self) -> bool {
        matches!(self, Self::Guest | Self::Newgrounds)
    }

    /// Cor do indicador (`0xRRGGBBAA`).
    pub fn color(self) -> u32 {
        match self {
            Self::Newgrounds => 0x7CF0_8CFF,
            Self::Guest => 0x9FD8_FFFF,
            Self::Connecting | Self::Offline(_) => 0xB4B8_C6FF,
        }
    }
}

/// Resposta a um pedido do jogador.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notice {
    /// Muda a cada aviso novo.
    pub id: u64,
    pub text: String,
    pub bad: bool,
}

/// Cópia do estado para a tela.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub link: Link,
    /// Conectado ao [`LOCAL_SERVER`] por causa de `local_fallback`.
    pub local: bool,
    /// Nome com que o servidor me conhece.
    pub me: String,
    pub snap: Snapshot,
    pub notice: Notice,
    /// Um pedido do jogador está em andamento.
    pub busy: bool,
    /// Imagens já em disco, por id do amigo.
    pub avatars: BTreeMap<u64, PathBuf>,
    /// Id da partida marcada e quando ela começa, no relógio desta máquina.
    pub start: Option<(u64, Instant)>,
}

/// O que o jogador pede ao servidor.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Create(Draft),
    /// Pelo código, vindo da lista, de um convite ou digitado.
    Join(String),
    Leave,
    Invite(u64),
    Challenge { friend: u64, draft: Draft, score: i64 },
    AddFriend(String),
    /// Resposta a um item da caixa de entrada.
    Answer { id: u64, accept: bool },
    Ready(bool),
}

struct Client {
    tx: SyncSender<worker::Cmd>,
    cancel: Cancel,
    shared: Arc<Mutex<worker::Shared>>,
}

impl Client {
    fn start(parts: worker::Parts) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let cancel = Cancel::default();
        let shared = parts.shared.clone();
        let theirs = cancel.clone();
        std::thread::Builder::new().name("moonlua-online".into()).spawn(move || worker::Worker::new(parts, theirs).run(&rx))?;
        Ok(Self { tx, cancel, shared })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Lado do jogo. Mora no [`crate::menu::MenuContext`], para o menu principal e o lobby verem o mesmo estado.
#[derive(Default)]
pub struct Online {
    /// `None` = [`configure`](Self::configure) ainda não foi chamado (testes).
    cfg: Option<OnlineConfig>,
    client: Option<Client>,
    view: View,
    seen: u64,
    revision: u64,
    account: AccountView,
    account_seen: u64,
    /// Última identidade mandada. `None` = nada ainda.
    sent: Option<Option<Identity>>,
    timer: f32,
    lobby: bool,
    badge: String,
    game: Option<Match>,
    /// A última partida terminada: id e meu placar final.
    last: Option<(u64, Progress)>,
    /// Partida já aberta (ou recusada) nesta máquina: não abre de novo.
    opened: u64,
}

impl Online {
    /// Chame a cada frame: só faz algo quando a configuração muda.
    pub fn configure(&mut self, cfg: &OnlineConfig) {
        if self.cfg.as_ref() == Some(cfg) {
            return;
        }
        let same_server = self.cfg.as_ref().is_some_and(|old| {
            (old.enabled, &old.server, old.local_fallback) == (cfg.enabled, &cfg.server, cfg.local_fallback)
        });
        self.cfg = Some(cfg.clone());
        if same_server {
            // Só a identidade mudou: o próximo `tick` avisa o servidor.
            return;
        }
        self.client = None;
        self.game = None;
        self.view = View::default();
        match cfg.route(DEFAULT_SERVER) {
            Err(why) => self.view.link = Link::Offline(why),
            Ok(Route { main, fallback, down }) => {
                let dir = crate::settings::config_dir().join(AVATARS_DIR);
                let parts = worker::Parts::new(main.transport(), Some(dir));
                self.connect(worker::Parts { fallback: fallback.map(Endpoint::transport), down, ..parts });
            }
        }
        self.changed();
    }

    fn connect(&mut self, parts: worker::Parts) {
        (self.seen, self.sent, self.timer) = (0, None, 0.0);
        match Client::start(parts) {
            Ok(c) => {
                self.client = Some(c);
                self.view.link = Link::Connecting;
            }
            Err(e) => {
                eprintln!("[online] não foi possível criar a thread: {e}");
                self.view.link = Link::Offline(Offline::Network);
            }
        }
    }

    /// Uma vez por frame nas telas que mostram o estado (menu principal e lobby). Fora delas não há tráfego.
    pub fn tick(&mut self, dt: f32) {
        if let Some(a) = newgrounds::account(&mut self.account_seen) {
            self.account = a;
            // A linha "entre no Newgrounds" do lobby depende disto.
            self.changed();
        }
        let Some(c) = &self.client else { return };
        // Com a identidade ligada, espera o login lembrado terminar em vez de entrar como convidado e trocar em seguida.
        let settling = self.shares_identity() && self.account.account == Account::Connecting && self.sent.is_none();
        if !settling {
            let me = self.identity();
            self.timer -= dt;
            if self.sent.as_ref() != Some(&me) {
                if c.tx.try_send(worker::Cmd::Hello(me.clone())).is_ok() {
                    self.sent = Some(me);
                    self.timer = self.every();
                }
            } else if self.timer <= 0.0 {
                // Fila cheia: a próxima atualização cobre esta.
                let _ = c.tx.try_send(worker::Cmd::Sync);
                self.timer = self.every();
            }
        }
        let fresh = c.shared.try_lock().ok().and_then(|s| s.view_since(&mut self.seen));
        if let Some(v) = fresh {
            self.view = v;
            self.changed();
            self.timer = self.timer.min(self.every());
            if !self.lobby && self.view.snap.room.is_some() {
                // A sala ficou pronta depois que o jogador já tinha saído da tela.
                self.send(Op::Leave);
            }
        }
    }

    fn every(&self) -> f32 {
        match (self.lobby, &self.view.snap.room) {
            (true, Some(_)) => ROOM_EVERY,
            (true, None) => LOBBY_EVERY,
            _ => MENU_EVERY,
        }
    }

    /// O lobby abriu ou fechou.
    pub fn set_lobby(&mut self, open: bool) {
        self.lobby = open;
        self.timer = self.timer.min(if open { 0.0 } else { MENU_EVERY });
    }

    /// `false` = sem servidor ou outro pedido em andamento. A resposta chega em [`View::notice`].
    pub fn send(&mut self, op: Op) -> bool {
        let Some(c) = &self.client else { return false };
        if self.view.busy || c.tx.try_send(worker::Cmd::Op(op)).is_err() {
            return false;
        }
        self.view.busy = true;
        self.changed();
        true
    }

    // ------------------------------------------------------------ partida Rival

    /// Segundos até a partida marcada na sala. `None` = nada marcado, já aberta aqui, ou o rival saiu.
    pub fn starts_in(&self) -> Option<f32> {
        let g = self.view.snap.game.as_ref().filter(|g| g.id != self.opened && g.state.status == RivalStatus::Playing)?;
        let (_, at) = self.view.start.filter(|(id, _)| *id == g.id)?;
        let ms = rival::until_ms(at, Instant::now());
        (ms > -TOO_LATE_MS).then_some((ms / 1000.0) as f32)
    }

    /// Abre a partida marcada: daqui até [`close_match`](Self::close_match) o jogo está nela.
    pub fn open_match(&mut self) -> bool {
        let Some(g) = &self.view.snap.game else { return false };
        let Some((_, at)) = self.view.start.filter(|(id, _)| *id == g.id) else { return false };
        self.opened = g.id;
        self.game = Some(Match::new(g.id, g.rival.clone(), at, Instant::now()));
        true
    }

    pub fn game(&self) -> Option<&Match> {
        self.game.as_ref()
    }

    pub fn in_match(&self) -> bool {
        self.game.is_some()
    }

    /// Uma vez por frame durante a música e no placar final, com o meu estado. Nunca espera a rede.
    pub fn play_tick(&mut self, dt: f32, me: Progress, length_ms: f64) {
        let Some(g) = &mut self.game else { return };
        g.length_ms = length_ms.max(0.0) as u32;
        let send = g.step(dt, me);
        let Some(c) = &self.client else { return };
        let Ok(mut s) = c.shared.try_lock() else { return };
        if send {
            // Só o mais novo interessa: um envio atrasado é trocado, não enfileirado.
            s.report = Some((g.id, g.me));
        }
        let live = s.live;
        drop(s);
        if send {
            // Fila cheia: a thread pega o valor guardado no próximo aviso.
            let _ = c.tx.try_send(worker::Cmd::Report);
        }
        g.hear(live, Instant::now());
    }

    /// No placar final: continua ouvindo até o rival terminar.
    pub fn wait_tick(&mut self, dt: f32) {
        if let Some((me, length)) = self.game.as_ref().map(|g| (g.me, g.length_ms)) {
            self.play_tick(dt, me, length.into());
        }
    }

    /// De volta à sala. `false` = desisti no meio, e com isso saí dela.
    pub fn close_match(&mut self) -> bool {
        let Some(g) = self.game.take() else { return true };
        self.timer = 0.0;
        if g.me.done {
            self.last = Some((g.id, g.me));
            return true;
        }
        self.view.busy = false;
        self.send(Op::Leave);
        false
    }

    /// Resultado da última partida, para a sala: título e placar.
    pub fn last_result(&self) -> Option<(&'static str, String)> {
        let (id, me) = self.last?;
        let g = self.view.snap.game.as_ref().filter(|g| g.id == id)?;
        let v = rival::verdict(&me, &g.state, false);
        let mut text = String::new();
        rival::write_result(&mut text, v, &me, &g.state.progress, &g.rival);
        Some((rival::title(v), text))
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    /// Muda quando [`view`](Self::view), a conta ou o indicador mudam.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Texto curto do indicador: `@nick`, `convidado`, `offline` ou `desativado`; `(local)` = no [`LOCAL_SERVER`].
    pub fn badge(&self) -> &str {
        if self.badge.is_empty() { "offline" } else { &self.badge }
    }

    pub fn shares_identity(&self) -> bool {
        self.cfg.as_ref().is_some_and(|c| c.share_identity)
    }

    /// Nick da conta do Newgrounds conectada nesta engine.
    pub fn account_nick(&self) -> Option<&str> {
        match &self.account.account {
            Account::Online(name) => Some(name),
            _ => None,
        }
    }

    /// Só o que é público, e só com a permissão do jogador.
    fn identity(&self) -> Option<Identity> {
        let nick = self.account_nick().filter(|_| self.shares_identity() && self.account.user_id > 0)?;
        Some(Identity { nick: nick.into(), id: self.account.user_id })
    }

    fn changed(&mut self) {
        self.revision += 1;
        self.badge.clear();
        match self.view.link {
            Link::Newgrounds => {
                self.badge.push('@');
                self.badge.push_str(&self.view.me);
            }
            // Com o "(local)" junto, para a tradução ser uma busca só.
            Link::Guest if self.view.local => return self.badge.push_str("convidado (local)"),
            Link::Connecting if self.view.local => return self.badge.push_str("conectando (local)"),
            Link::Guest => self.badge.push_str("convidado"),
            Link::Connecting => self.badge.push_str("conectando"),
            Link::Offline(Offline::Disabled) => self.badge.push_str("desativado"),
            Link::Offline(_) => self.badge.push_str("offline"),
        }
        if self.view.local {
            self.badge.push_str(" (local)");
        }
    }

    /// Estado posto à mão, sem thread.
    #[cfg(test)]
    pub(crate) fn fake(view: View) -> Self {
        let mut s = Self { view, ..Self::default() };
        s.changed();
        s
    }

    /// Thread de verdade sobre um transporte falso.
    #[cfg(test)]
    pub(crate) fn with_transport(t: Box<dyn Transport>, resolve: worker::Resolver) -> Self {
        let mut s = Self { cfg: Some(OnlineConfig::default()), ..Self::default() };
        s.connect(worker::Parts { resolve, ..worker::Parts::new(t, None) });
        s
    }

    #[cfg(test)]
    pub(crate) fn set_account(&mut self, nick: &str, user_id: i64, share: bool) {
        self.account = AccountView { account: Account::Online(nick.into()), user_id, ..Default::default() };
        self.cfg = Some(OnlineConfig { share_identity: share, ..Default::default() });
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(enabled: bool, server: &str) -> OnlineConfig {
        OnlineConfig { enabled, server: server.into(), ..OnlineConfig::default() }
    }

    #[test]
    fn without_a_usable_server_there_is_no_thread_and_no_error() {
        for (c, why) in [
            (cfg(false, "https://a.b/x"), Offline::Disabled),
            (cfg(true, "ws://a.b"), Offline::BadServer),
            (cfg(true, "http://a.b/x"), Offline::BadServer),
            (cfg(true, "http://localhost.evil.io/"), Offline::BadServer),
            (cfg(true, "http://localhost:1@evil.io/"), Offline::BadServer),
            (cfg(true, "https://"), Offline::BadServer),
            (cfg(true, "https://a b/"), Offline::BadServer),
        ] {
            let mut o = Online::default();
            o.configure(&c);
            assert_eq!(o.view().link, Link::Offline(why), "{c:?}");
            assert!(o.client.is_none());
            assert_eq!(o.badge(), if why == Offline::Disabled { "desativado" } else { "offline" });
            o.tick(100.0);
            assert!(!o.send(Op::Leave) && !o.view().busy);
        }
        for ok in ["https://a.b:8443/lobby", "http://127.0.0.1:9000", "http://localhost", "http://[::1]:80/x"] {
            assert!(cfg(true, ok).route("").is_ok(), "{ok}");
        }
    }

    #[test]
    fn the_official_server_is_the_default_and_the_local_one_is_opt_in() {
        const OFFICIAL: &str = "https://oficial.exemplo/lobby";
        // (server, local_fallback, oficial) -> (principal, reserva, motivo se cair)
        let go = |server: &str, local_fallback: bool, official: &str| {
            let c = OnlineConfig { server: server.into(), local_fallback, ..OnlineConfig::default() };
            c.route(official).map(|r| (r.main.url, r.fallback.map(|f| f.url), r.down))
        };
        let (off, local) = (OFFICIAL.to_string(), LOCAL_SERVER.to_string());
        for empty in ["", "  "] {
            assert_eq!(go(empty, false, OFFICIAL), Ok((off.clone(), None, Offline::Official)));
            assert_eq!(go(empty, true, OFFICIAL), Ok((off.clone(), Some(local.clone()), Offline::Official)));
            assert_eq!(go(empty, false, ""), Err(Offline::NoServer));
            assert_eq!(go(empty, true, ""), Ok((local.clone(), None, Offline::Local)));
        }
        // O escolhido manda, e nunca troca para o local.
        assert_eq!(go("https://a.b/x", true, OFFICIAL), Ok(("https://a.b/x".into(), None, Offline::Network)));
        // A constante de verdade: vazia ou um endereço que a engine aceita.
        assert!(DEFAULT_SERVER.is_empty() || Endpoint::parse(DEFAULT_SERVER).is_ok_and(|e| !e.local));
        let off = OnlineConfig { enabled: false, local_fallback: true, ..OnlineConfig::default() };
        assert_eq!(off.route(OFFICIAL).err(), Some(Offline::Disabled));
    }

    #[test]
    fn the_default_server_is_never_written_to_the_settings() {
        use crate::settings::Settings;
        for text in [r#"{}"#, r#"{"online":{}}"#, r#"{"online":{"server":null}}"#, r#"{"online":{"server":""}}"#] {
            let s = Settings::from_json(text);
            assert_eq!(s.online, OnlineConfig::default(), "{text}");
            assert_eq!(serde_json::to_value(&s).expect("json")["online"]["server"], "");
        }
    }

    #[test]
    fn identity_is_opt_in_and_only_the_public_part() {
        let mut o = Online::default();
        assert_eq!(o.identity(), None);
        o.set_account("moonz", 42, false);
        assert_eq!(o.identity(), None);
        o.set_account("moonz", 42, true);
        let id = o.identity().expect("identidade");
        let v = serde_json::to_value(&id).expect("json");
        assert_eq!(v, serde_json::json!({ "nick": "moonz", "id": 42 }));
        // Conta sem id conhecido não vira identidade pela metade.
        o.set_account("moonz", 0, true);
        assert_eq!(o.identity(), None);
    }

    #[test]
    fn a_broken_online_block_keeps_the_other_settings() {
        use crate::settings::Settings;
        let s = Settings::from_json(r#"{"volume":40,"online":true}"#);
        assert!(s.volume == 40 && !s.online.enabled);
        let s = Settings::from_json(r#"{"volume":40,"online":{"enabled":false,"novo":1}}"#);
        assert!(s.volume == 40 && !s.online.enabled && !s.online.share_identity);
        assert_eq!(Settings::from_json(r#"{"volume":40}"#).online, OnlineConfig::default());
    }
}
