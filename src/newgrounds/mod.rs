//! Integração opcional com o Newgrounds.io (gateway v3): medalhas e placares. Vem ligada, com o projeto de `default.json`
//! embutido no executável; sem uma conta conectada, nada vai para a rede.
//!
//! O jogador pode mudar qualquer campo em `newgrounds.json`, na pasta de configuração
//! ([`crate::settings::config_dir`]). `"enabled": false` desliga ([`Config::resolve`]):
//!
//! ```json
//! { "enabled": true, "app_id": "12345:abcdef", "encryption_key": "", "debug": false,
//!   "boards": { "bopeebo-hard": 6789 }, "medals": { "bopeebo-hard:fc": 1234 } }
//! ```
//!
//! `boards` liga a chave do recorde (`<musica>-<dificuldade>`, como no `scores.json`) ao id do placar no site.
//! A conta entra e sai pelo Options ([`login`], [`logout`]) e continua conectada entre uma abertura e outra
//! ([`session`](self::session)), até o jogador sair ou o site encerrar a sessão.
//!
//! `medals` liga um gatilho ([`medals`](self::medals)) ao id da medalha.
//!
//! O laço de desenho nunca espera a rede: as funções daqui só põem o pedido num canal limitado (cheio = descarta com
//! aviso). Uma thread ([`worker`]) cuida da sessão, da fila e das novas tentativas. Sem [`init`] (testes, exemplos) ou
//! com a integração desligada não há thread nem pedido.
//!
//! A chave verdadeira do projeto não vem no jogo: `default.json` tem uma de zeros, e com ela as chamadas de [`SECURE`] são
//! assinadas pelo servidor oficial (`Gateway::sign`). Ele recebe só a medalha ou a pontuação, nunca a sessão do
//! jogador, e devolve o campo `secure`, que o jogo manda ao Newgrounds.
//!
//! `encryption_key` é a chave do painel (AES-128 em Base64): com ela, [`SECURE`] vai cifrado no campo `secure`. Vazia =
//! criptografia desativada no projeto do site (só com outro `app_id`). RC4 e saída em hexadecimal não são suportados.

mod aes;
mod browser;
pub(crate) mod icons;
mod medals;
mod session;
mod worker;

pub use medals::{Account, AccountView, MedalRow, MedalState, MedalView};

use crate::mod_download::net::{get_bytes, CurlHttp};
use crate::mod_download::{Cancel, DlError};
use crate::online::DEFAULT_SERVER;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Vale para todos os jogadores: placares e medalhas do projeto entram aqui (e os ids, também no `moonlua-server`).
/// **Nunca ponha a chave verdadeira**: quem tem o executável consegue lê-la. Zeros = quem assina é o servidor.
const DEFAULT_CONFIG: &str = include_str!("default.json");
pub const CONFIG_FILE: &str = "newgrounds.json";
/// As chamadas que o gateway quer cifradas.
const SECURE: [&str; 2] = ["Medal.unlock", "ScoreBoard.postScore"];
const SESSION_FILE: &str = "newgrounds-session.json";
const MEDALS_FILE: &str = "newgrounds-medals.json";
const GATEWAY_URL: &str = "https://www.newgrounds.io/gateway_v3.php";
/// Caminho do `moonlua-server` que assina.
const SIGN_PATH: &str = "/newgrounds";
/// Maior campo `secure` aceito do servidor (um de verdade tem uns 150 caracteres).
const MAX_SECURE: usize = 1024;
/// Pedidos à espera da thread, e também os guardados por ela.
const QUEUE: usize = 64;
/// Quanto o jogo espera, já sem janela, para mandar o que falta.
const FLUSH: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    pub app_id: String,
    /// Vazia = sem criptografia. Nunca vai para o log.
    pub encryption_key: String,
    /// Modo `debug` do gateway, com um log por chamada.
    pub debug: bool,
    pub boards: BTreeMap<String, u64>,
    pub medals: BTreeMap<String, u64>,
}

impl Config {
    /// A configuração embutida com a do jogador por cima. `None` = sem arquivo.
    ///
    /// Arquivo inválido vale como ausente. `app_id` ou `encryption_key` vazios contam como não definidos. `boards` e
    /// `medals` se somam aos embutidos, com o jogador na frente. Outro `app_id` = outro projeto: nada de chave, placares
    /// ou medalhas embutidas.
    pub fn resolve(user: Option<&str>) -> Self {
        let mut cfg: Value = serde_json::from_str(DEFAULT_CONFIG).unwrap_or_default();
        let builtin = Self::deserialize(&cfg).unwrap_or_default();
        let Some(text) = user else { return builtin };
        let user = match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
            Ok(Value::Object(o)) => o,
            Ok(_) => return Self::ignored("não é um objeto JSON", builtin),
            Err(e) => return Self::ignored(&e.to_string(), builtin),
        };
        let empty = |v: &Value| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty());
        let app = user.get("app_id").filter(|v| !empty(v)).and_then(Value::as_str).map(str::trim);
        if app.is_some_and(|a| a != builtin.app_id) {
            cfg = json!({ "enabled": builtin.enabled });
        }
        for (k, v) in user {
            match (cfg[k.as_str()].as_object_mut(), v) {
                (_, v) if empty(&v) => {}
                (Some(ours), Value::Object(theirs)) => ours.extend(theirs),
                (_, v) => cfg[k] = v,
            }
        }
        let mut cfg = match Self::deserialize(&cfg) {
            Ok(c) => c,
            Err(e) => return Self::ignored(&e.to_string(), builtin),
        };
        if cfg.bad_key() && cfg.app_id.trim() == builtin.app_id {
            eprintln!("[newgrounds] encryption_key de {CONFIG_FILE} não é AES-128 em Base64: usando a embutida");
            cfg.encryption_key = builtin.encryption_key;
        }
        cfg
    }

    fn ignored(why: &str, builtin: Self) -> Self {
        let path = crate::settings::config_dir().join(CONFIG_FILE);
        eprintln!("[newgrounds] {} inválido, usando a configuração embutida: {why}", path.display());
        builtin
    }

    pub fn load() -> Self {
        Self::resolve(std::fs::read_to_string(crate::settings::config_dir().join(CONFIG_FILE)).ok().as_deref())
    }

    pub fn active(&self) -> bool {
        self.enabled && !self.app_id.trim().is_empty()
    }

    /// A chave é a de zeros do código público: quem tem a verdadeira é o servidor.
    fn signed_by_server(&self) -> bool {
        aes::parse_key(&self.encryption_key) == Some([0; 16])
    }

    fn bad_key(&self) -> bool {
        !self.encryption_key.trim().is_empty() && aes::parse_key(&self.encryption_key).is_none()
    }

    fn board_for(&self, song: &str, difficulty: &str) -> Option<u64> {
        let key = format!("{}-{}", song.to_lowercase(), difficulty.to_lowercase());
        let board = self.boards.get(&key).copied();
        if board.is_none() && self.debug {
            eprintln!("[newgrounds] sem placar para \"{key}\" em boards: pontuação não enviada");
        }
        board
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NgError {
    /// Vale tentar de novo, depois de `wait` segundos se o servidor pediu.
    #[error("{msg}")]
    Transient { msg: String, wait: Option<u32> },
    /// `error` da resposta do gateway.
    #[error("{message} (codigo {code})")]
    Api { code: i64, message: String },
    #[error("{0}")]
    Fatal(String),
}

impl From<DlError> for NgError {
    fn from(e: DlError) -> Self {
        let retry = |msg: String, wait| Self::Transient { msg, wait };
        match e {
            DlError::RateLimited(s) => retry("muitos pedidos".into(), Some(s)),
            DlError::Http(s) if s >= 500 || s == 408 => retry(format!("HTTP {s}"), None),
            DlError::Http(s) => Self::Fatal(format!("HTTP {s}")),
            e => retry(e.to_string(), None),
        }
    }
}

/// Período de `ScoreBoard.getScores`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Day,
    Week,
    Month,
    Year,
    AllTime,
}

impl Period {
    fn code(self) -> &'static str {
        match self {
            Self::Day => "D",
            Self::Week => "W",
            Self::Month => "M",
            Self::Year => "Y",
            Self::AllTime => "A",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Score {
    pub user: String,
    pub value: i64,
    /// Como o site mostra o valor.
    pub text: String,
}

type ScoresReply = Sender<Result<Vec<Score>, NgError>>;

#[derive(Debug)]
enum Call {
    Medal(u64),
    /// Lista com o estado de cada medalha na conta.
    MedalList,
    PostScore { board: u64, value: i32 },
    GetScores { board: u64, period: Period, limit: u32, reply: ScoresReply },
}

impl Call {
    fn component(&self) -> &'static str {
        match self {
            Self::Medal(_) => "Medal.unlock",
            Self::MedalList => "Medal.getList",
            Self::PostScore { .. } => "ScoreBoard.postScore",
            Self::GetScores { .. } => "ScoreBoard.getScores",
        }
    }

    fn parameters(&self) -> Value {
        match self {
            Self::Medal(id) => json!({ "id": id }),
            Self::MedalList => json!({}),
            Self::PostScore { board, value } => json!({ "id": board, "value": value }),
            Self::GetScores { board, period, limit, .. } => json!({ "id": board, "period": period.code(), "limit": limit }),
        }
    }

    fn needs_session(&self) -> bool {
        !matches!(self, Self::GetScores { .. })
    }
}

/// `signed` = o campo `secure` que veio do servidor.
fn request(cfg: &Config, session: Option<&str>, component: &str, parameters: Value, signed: Option<String>) -> String {
    let mut execute = json!({ "component": component, "parameters": parameters });
    if let Some(secure) = signed {
        execute = json!({ "secure": secure });
    } else if SECURE.contains(&component)
        && let Some(key) = aes::parse_key(&cfg.encryption_key)
    {
        execute = json!({ "secure": aes::secure(&key, &execute.to_string()) });
    }
    json!({
        "app_id": cfg.app_id.trim(),
        "debug": cfg.debug,
        "session_id": session,
        "execute": execute,
    })
    .to_string()
}

/// O pedido de assinatura: a chamada e os parâmetros dela, e nada sobre o jogador.
fn sign_request(component: &str, parameters: &Value) -> String {
    let mut v = parameters.clone();
    v["component"] = component.into();
    v.to_string()
}

/// O campo `secure` do servidor. Só uma recusa clara desiste; um servidor sem a chave, ou antigo, pode ser consertado.
fn parse_signed(body: &[u8]) -> Result<String, NgError> {
    let v: Value = serde_json::from_slice(body).unwrap_or_default();
    if v["error"]["code"] == "refused" {
        return Err(NgError::Fatal("o servidor do jogo nao assinou o pedido".into()));
    }
    let base64 = |s: &&str| !s.is_empty() && s.len() <= MAX_SECURE && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b));
    let secure = v["data"]["secure"].as_str().filter(|_| v["ok"] == true).filter(base64);
    secure.map(str::to_owned).ok_or_else(|| NgError::Transient { msg: "o servidor do jogo ainda nao assina medalhas".into(), wait: None })
}

/// O `data` do resultado, ou o erro (que pode vir na resposta, no resultado ou no `data`).
fn parse(body: &[u8]) -> Result<Value, NgError> {
    let bad = || NgError::Transient { msg: "resposta inesperada".into(), wait: None };
    let mut v: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    check(&v)?;
    let mut result = v.get_mut("result").map(Value::take).ok_or_else(bad)?;
    if let Some(first) = result.get_mut(0) {
        result = first.take();
    }
    check(&result)?;
    let data = result.get_mut("data").map(Value::take).ok_or_else(bad)?;
    check(&data)?;
    Ok(data)
}

fn check(v: &Value) -> Result<(), NgError> {
    let error = &v["error"];
    if error.is_null() && v["success"] != json!(false) {
        return Ok(());
    }
    let code = error["code"].as_i64().unwrap_or(0);
    let message: String = error["message"].as_str().unwrap_or("erro sem mensagem").chars().filter(|c| !c.is_control()).collect();
    Err(if code >= 500 { NgError::Transient { msg: message, wait: None } } else { NgError::Api { code, message } })
}

fn parse_scores(data: &Value) -> Vec<Score> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let list = data["scores"].as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .map(|s| Score { user: text(&s["user"]["name"]), value: s["value"].as_i64().unwrap_or(0), text: text(&s["formatted_value"]) })
        .collect()
}

/// Transporte: manda o JSON e devolve o corpo da resposta. Pode bloquear, mas volta logo depois do cancelamento.
trait Gateway: Send {
    fn send(&self, request: &str, cancel: &Cancel) -> Result<Vec<u8>, DlError>;

    /// Pede a assinatura ao servidor oficial do jogo ([`sign_request`]).
    fn sign(&self, request: &str, cancel: &Cancel) -> Result<Vec<u8>, DlError>;
}

impl Gateway for CurlHttp {
    fn send(&self, request: &str, cancel: &Cancel) -> Result<Vec<u8>, DlError> {
        self.post_form(GATEWAY_URL, "request", request, cancel)
    }

    fn sign(&self, request: &str, cancel: &Cancel) -> Result<Vec<u8>, DlError> {
        self.post_form(&format!("{DEFAULT_SERVER}{SIGN_PATH}"), "request", request, cancel)
    }
}

fn icon_fetch() -> worker::Fetch {
    let http = CurlHttp::default();
    Arc::new(move |url, cancel| get_bytes(&http, url, cancel))
}

enum Cmd {
    Call(Call),
    Login,
    Logout,
    /// Manda o que der e encerra; largar o `Sender` avisa que acabou.
    Shutdown(#[allow(dead_code)] Sender<()>),
}

/// Lado do jogo. Nenhum método espera a rede, menos [`shutdown`](Self::shutdown).
struct Client {
    tx: SyncSender<Cmd>,
    cancel: Cancel,
    cfg: Config,
    board: Arc<Mutex<medals::Board>>,
}

impl Client {
    fn start(cfg: Config, gateway: Box<dyn Gateway>, session_file: Option<PathBuf>, medals_file: Option<PathBuf>) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let cancel = Cancel::default();
        let board = Arc::new(Mutex::new(medals::Board::new(&cfg, medals_file)));
        let (theirs, conf, shared) = (cancel.clone(), cfg.clone(), board.clone());
        std::thread::Builder::new()
            .name("moonlua-newgrounds".into())
            .spawn(move || worker::Worker::new(conf, gateway, session_file, theirs, shared, Box::new(browser::open), icon_fetch()).run(&rx))?;
        Ok(Self { tx, cancel, cfg, board })
    }

    fn send(&self, call: Call) -> bool {
        let name = call.component();
        let ok = self.tx.try_send(Cmd::Call(call)).is_ok();
        if !ok {
            eprintln!("[newgrounds] fila cheia ou encerrada: {name} descartado");
        }
        ok
    }

    /// A thread não reenvia o que já está desbloqueado.
    fn finished(&self, id: &str, difficulty: &str, full_combo: bool) {
        let won = medals::earned(&self.cfg.medals, id, difficulty, full_combo);
        if self.cfg.debug {
            let fc = if full_combo { " (vale também com :fc)" } else { "" };
            eprintln!("[newgrounds] fim de \"{id}\" em \"{difficulty}\"{fc}: {} medalha(s)", won.len());
        }
        for m in won {
            self.send(Call::Medal(m));
        }
    }

    fn shutdown(&self, wait: Duration) {
        let (done, ended) = mpsc::channel();
        if self.tx.try_send(Cmd::Shutdown(done)).is_ok() {
            // Termina com a thread (canal fechado) ou no limite.
            let _ = ended.recv_timeout(wait);
        }
        self.cancel.cancel();
    }
}

static CLIENT: OnceLock<Client> = OnceLock::new();

/// O jogo chamou [`init`]. Sem isso (testes, exemplos) nem o login cria a thread.
static READY: OnceLock<()> = OnceLock::new();

/// Lê a configuração e, se não estiver desligada, cria a thread. Chamado uma vez, no começo do `main`. Sem conta não há
/// pedido à rede.
pub fn init() {
    let _ = READY.set(());
    let cfg = Config::load();
    if cfg.enabled {
        start(cfg);
    }
}

fn start(cfg: Config) {
    if !cfg.active() || cfg.bad_key() {
        eprintln!("[newgrounds] app_id ou encryption_key inválidos em {CONFIG_FILE}: integração desligada");
        return;
    }
    let dir = crate::settings::config_dir();
    match Client::start(cfg, Box::new(CurlHttp::default()), Some(dir.join(SESSION_FILE)), Some(dir.join(MEDALS_FILE))) {
        Ok(c) => drop(CLIENT.set(c)),
        Err(e) => eprintln!("[newgrounds] não foi possível criar a thread: {e}"),
    }
}

/// Fim do jogo, já fora do laço de desenho: espera até [`FLUSH`] pelos pedidos pendentes.
pub fn shutdown() {
    if let Some(c) = CLIENT.get() {
        c.shutdown(FLUSH);
    }
}

/// `true` = foi para a fila.
pub fn unlock_medal(id: u64) -> bool {
    CLIENT.get().is_some_and(|c| c.send(Call::Medal(id)))
}

/// `true` = foi para a fila. O gateway usa inteiros de 32 bits: valores fora da faixa ficam no limite.
pub fn post_score(board: u64, value: i64) -> bool {
    CLIENT.get().is_some_and(|c| c.send(post_call(board, value)))
}

fn post_call(board: u64, value: i64) -> Call {
    Call::PostScore { board, value: value.clamp(i32::MIN.into(), i32::MAX.into()) as i32 }
}

/// Fim de uma música: manda a pontuação, se ela tiver placar em [`Config::boards`], e as medalhas de [`Config::medals`].
pub fn song_finished(song: &str, difficulty: &str, score: i64, full_combo: bool) {
    let Some(c) = CLIENT.get() else { return };
    if let Some(board) = c.cfg.board_for(song, difficulty) {
        c.send(post_call(board, score));
    }
    c.finished(song, difficulty, full_combo);
}

/// Fim de uma semana do Story Mode.
pub fn week_finished(week: &str, difficulty: &str, full_combo: bool) {
    if let Some(c) = CLIENT.get() {
        c.finished(&format!("week:{week}"), difficulty, full_combo);
    }
}

pub fn enabled() -> bool {
    CLIENT.get().is_some()
}

pub fn debug() -> bool {
    CLIENT.get().is_some_and(|c| c.cfg.debug)
}

fn command(cmd: Cmd) -> bool {
    CLIENT.get().is_some_and(|c| c.tx.try_send(cmd).is_ok())
}

/// Abre um link `https://` no navegador do sistema. Quem chama já o conferiu.
pub(crate) fn open_link(url: &str) -> bool {
    url.starts_with("https://") && browser::open(url, Box::new(|| eprintln!("[mods] WARN: o navegador saiu com erro"))).is_ok()
}

/// Começa o login e abre o navegador (ou abre de novo, com um login já pendente). `true` = foi para a fila. Com a
/// integração desligada no arquivo, liga só até fechar o jogo: o arquivo não muda.
pub fn login() -> bool {
    if !enabled() && READY.get().is_some() {
        start(Config { enabled: true, ..Config::load() });
    }
    command(Cmd::Login)
}

/// Sai da conta e apaga a sessão e as medalhas locais, ou cancela o login pendente.
pub fn logout() -> bool {
    command(Cmd::Logout)
}

/// A conta para a tela, com a mesma regra de [`medals`](fn@medals).
pub fn account(seen: &mut u64) -> Option<AccountView> {
    CLIENT.get()?.board.try_lock().ok()?.account_view(seen)
}

/// Desbloqueia sem gatilho, para testar. Só com `debug` na configuração.
pub fn test_unlock(id: u64) -> bool {
    debug() && unlock_medal(id)
}

/// Pede a lista de medalhas de novo. `true` = foi para a fila.
pub fn refresh_medals() -> bool {
    CLIENT.get().is_some_and(|c| c.send(Call::MedalList))
}

/// A lista para a tela, só quando mudou desde `seen` (comece com 0). Nunca espera: com a thread mexendo nela, devolve
/// `None` e a mudança aparece no próximo frame.
pub fn medals(seen: &mut u64) -> Option<MedalView> {
    CLIENT.get()?.board.try_lock().ok()?.view(seen)
}

/// Pede um placar. A resposta chega pelo canal: consulte com `try_recv`, nunca `recv`, no laço de desenho.
pub fn get_scores(board: u64, period: Period, limit: u32) -> Option<Receiver<Result<Vec<Score>, NgError>>> {
    let (reply, rx) = mpsc::channel();
    let call = Call::GetScores { board, period, limit: limit.clamp(1, 100), reply };
    CLIENT.get()?.send(call).then_some(rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn builtin_config_is_ready_to_use() {
        let c = Config::resolve(None);
        assert!(c.active() && !c.debug && !c.encryption_key.is_empty() && !c.bad_key());
        // "Welcome": sai ao entrar na conta.
        assert_eq!(medals::on_login(&c.medals).into_iter().collect::<Vec<_>>(), [95900]);
        for text in ["", "lixo", "[1]", "{}", r#"{"app_id":"","encryption_key":" "}"#, r#"{"enabled":"sim"}"#, r#"{"encryption_key":"curta"}"#] {
            assert_eq!(Config::resolve(Some(text)), c, "{text}");
        }
    }

    #[test]
    fn the_player_file_goes_on_top() {
        let base = Config::resolve(None);
        let off = Config::resolve(Some(r#"{"enabled":false}"#));
        assert!(!off.active() && off.app_id == base.app_id && off.medals == base.medals);
        let c = Config::resolve(Some(r#"{"debug":true,"boards":{"bopeebo-hard":7},"medals":{"*":9},"novo":1}"#));
        assert!(c.active() && c.debug && c.encryption_key == base.encryption_key);
        assert_eq!((c.board_for("Bopeebo", "Hard"), c.board_for("x", "easy"), c.medals["*"]), (Some(7), None, 9));
    }

    #[test]
    fn another_project_never_gets_the_builtin_credentials() {
        let c = Config::resolve(Some(r#"{"app_id":"1:a"}"#));
        assert!(c.active() && c.app_id == "1:a" && c.encryption_key.is_empty() && c.boards.is_empty() && c.medals.is_empty());
        assert!(Config::resolve(Some(r#"{"app_id":"1:a","encryption_key":"curta"}"#)).bad_key());
    }

    #[test]
    fn without_init_nothing_is_sent() {
        assert!(!unlock_medal(1) && !post_score(1, 1) && get_scores(1, Period::Day, 10).is_none());
        song_finished("bopeebo", "hard", 1, true);
        week_finished("week1", "hard", true);
        assert!(!enabled() && !login() && !logout() && account(&mut 0).is_none());
        assert!(!test_unlock(1) && !refresh_medals() && medals(&mut 0).is_none());
        shutdown();
    }

    #[test]
    fn request_has_the_v3_shape_and_scores_fit_32_bits() {
        let cfg = Config { app_id: " 1:a ".into(), debug: true, ..Default::default() };
        let call = post_call(7, i64::MAX);
        let v: Value = serde_json::from_str(&request(&cfg, Some("s"), call.component(), call.parameters(), None)).expect("json");
        assert_eq!(
            v,
            json!({"app_id":"1:a","debug":true,"session_id":"s",
                   "execute":{"component":"ScoreBoard.postScore","parameters":{"id":7,"value":i32::MAX}}})
        );
    }

    #[test]
    fn with_a_key_only_the_writes_are_encrypted() {
        let cfg = Config { app_id: "1:a".into(), encryption_key: "K34VFiiu0qar9xWICc9PPA==".into(), ..Default::default() };
        let execute = |component: &str| {
            let v: Value = serde_json::from_str(&request(&cfg, Some("s"), component, json!({"id": 1}), None)).expect("json");
            v["execute"].clone()
        };
        for c in SECURE {
            let e = execute(c);
            assert!(e["secure"].is_string() && e.as_object().is_some_and(|o| o.len() == 1), "{e}");
        }
        assert_eq!(execute("App.checkSession")["component"], "App.checkSession");
        assert!(!cfg.bad_key() && !Config::default().bad_key());
        assert!(Config { encryption_key: "curta".into(), ..Default::default() }.bad_key());
    }

    #[test]
    fn the_public_code_has_no_real_key() {
        // Zeros: um executável compilado daqui não tem nada para vazar, e pede a assinatura ao servidor.
        assert!(Config::resolve(None).signed_by_server(), "a chave verdadeira fica só no moonlua-server");
        assert!(!Config::default().signed_by_server(), "sem chave = projeto sem criptografia");
        let own = Config { encryption_key: "K34VFiiu0qar9xWICc9PPA==".into(), ..Default::default() };
        assert!(!own.signed_by_server());
    }

    #[test]
    fn the_sign_request_says_nothing_about_the_player() {
        let v = |c: &Call| serde_json::from_str::<Value>(&sign_request(c.component(), &c.parameters())).expect("json");
        assert_eq!(v(&Call::Medal(5)), json!({"component":"Medal.unlock","id":5}));
        assert_eq!(v(&post_call(7, 9)), json!({"component":"ScoreBoard.postScore","id":7,"value":9}));
    }

    #[test]
    fn the_signature_is_checked_before_use() {
        assert_eq!(parse_signed(br#"{"ok":true,"data":{"secure":"AB+/=="}}"#), Ok("AB+/==".into()));
        assert!(matches!(parse_signed(br#"{"ok":false,"error":{"code":"refused"}}"#), Err(NgError::Fatal(_))));
        let long = json!({"ok": true, "data": {"secure": "A".repeat(MAX_SECURE + 1)}}).to_string();
        let old = r#"{"ok":false,"error":{"code":"version","v":1}}"#;
        for bad in ["", "<html>", old, &long, r#"{"ok":true,"data":{"secure":"a\"b"}}"#, r#"{"ok":true,"data":{"secure":""}}"#] {
            assert!(matches!(parse_signed(bad.as_bytes()), Err(NgError::Transient { .. })), "{bad}");
        }
    }

    #[test]
    fn errors_are_found_at_every_level() {
        let api = |body: &str| matches!(parse(body.as_bytes()), Err(NgError::Api { code: 9, .. }));
        assert!(api(r#"{"success":false,"error":{"code":9,"message":"x"}}"#));
        assert!(api(r#"{"success":true,"result":{"error":{"code":9,"message":"x"}}}"#));
        assert!(api(r#"{"success":true,"result":{"data":{"success":false,"error":{"code":9,"message":"x"}}}}"#));
        for body in ["<html>", "{}", r#"{"success":false,"error":{"code":504,"message":"x"}}"#] {
            assert!(matches!(parse(body.as_bytes()), Err(NgError::Transient { .. })), "{body}");
        }
        assert_eq!(parse(br#"{"success":true,"result":[{"data":{"success":true,"a":1}}]}"#).expect("ok")["a"], 1);
    }

    #[test]
    fn http_errors_are_split_into_retry_and_stop() {
        let retry = |e: DlError| matches!(NgError::from(e), NgError::Transient { .. });
        assert!(retry(DlError::Http(503)) && retry(DlError::Network("x".into())));
        assert!(retry(DlError::Timeout) && !retry(DlError::Http(403)));
        assert!(matches!(NgError::from(DlError::RateLimited(9)), NgError::Transient { wait: Some(9), .. }));
    }

    #[test]
    fn scores_tolerate_missing_fields() {
        let data = json!({"scores":[{"user":{"name":"moonz"},"value":5,"formatted_value":"5"},{}]});
        let s = parse_scores(&data);
        assert_eq!((s.len(), s[0].user.as_str(), s[0].value, s[1].value), (2, "moonz", 5, 0));
        assert!(parse_scores(&Value::Null).is_empty());
    }

    /// Servidor parado: só volta com o cancelamento.
    struct Stalled;
    impl Gateway for Stalled {
        fn send(&self, _: &str, cancel: &Cancel) -> Result<Vec<u8>, DlError> {
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(DlError::Cancelled)
        }

        fn sign(&self, request: &str, cancel: &Cancel) -> Result<Vec<u8>, DlError> {
            self.send(request, cancel)
        }
    }

    #[test]
    fn a_stalled_server_never_blocks_the_caller() {
        let cfg = Config { enabled: true, app_id: "1:a".into(), ..Default::default() };
        let c = Client::start(cfg, Box::new(Stalled), None, None).expect("thread");
        // O login é o que prende a thread na rede.
        assert!(c.tx.try_send(Cmd::Login).is_ok());
        while c.board.lock().expect("lock").account != Account::Connecting {
            std::thread::sleep(Duration::from_millis(1));
        }
        let start = Instant::now();
        let sent = (0..1000).filter(|_| c.tx.try_send(Cmd::Call(Call::Medal(1))).is_ok()).count();
        assert!(sent <= QUEUE + 1, "{sent}");
        c.shutdown(Duration::from_millis(50));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
