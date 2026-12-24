//! Thread do modo Online: mantém a conexão com o servidor de lobby e atende os pedidos do jogador, um por vez.

use super::protocol::{Envelope, Identity, Progress, Request, RivalState, Room, RoomSpec, Snapshot, Target, Welcome, MAX_NICK, VERSION};
use super::rival::Live;
use super::verify::{self, VerifyError};
use super::{Link, Notice, Offline, Op, View};
use crate::mod_download::net::{get_bytes, CurlHttp};
use crate::mod_download::{Cancel, DlError};
use crate::newgrounds::icons::{self, IconCache};
use crate::song::Difficulty;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Intervalo para olhar mensagens empurradas pelo servidor ([`Transport::pushed`]).
const PUSH_POLL: Duration = Duration::from_millis(250);
/// Espera depois de uma falha: dobra até o limite.
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(60);
/// O servidor me deixou como convidado (outra sessão com o meu nick, talvez a minha de antes de reabrir o jogo): pede de
/// novo de tempos em tempos, fora de uma sala.
const CLAIM_EVERY: Duration = Duration::from_secs(30);

/// Leva um pedido ao servidor. Pode bloquear (roda na thread do Online), mas volta logo depois do cancelamento.
pub trait Transport: Send {
    fn send(&mut self, body: &str, cancel: &Cancel) -> Result<Vec<u8>, DlError>;

    /// Próximo [`Snapshot`] que o servidor mandou por conta própria, sem esperar. Só existe em conexões permanentes
    /// (WebSocket); no HTTP a atualização vem do `sync` periódico.
    fn pushed(&mut self) -> Option<Vec<u8>> {
        None
    }
}

pub(super) struct HttpTransport {
    pub http: CurlHttp,
    pub url: String,
}

impl Transport for HttpTransport {
    fn send(&mut self, body: &str, cancel: &Cancel) -> Result<Vec<u8>, DlError> {
        self.http.post_form(&self.url, "request", body, cancel)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Sem resposta aproveitável: vale tentar mais tarde.
    #[error("Sem conexao com o servidor.")]
    Network,
    /// O servidor não conhece mais o `token`.
    #[error("O servidor encerrou a sessao do lobby.")]
    Auth,
    #[error("Muitos pedidos ao servidor. Aguarde {0} s.")]
    Limited(u32),
    #[error("{0}")]
    Refused(String),
    /// Jogo e servidor falam protocolos diferentes (o dele comparado com o nosso).
    #[error("{}", Offline::Version(*.0).why())]
    Version(Ordering),
    #[error(transparent)]
    Verify(#[from] VerifyError),
}

pub(super) enum Cmd {
    /// (Re)conecta com esta identidade; `None` = convidado.
    Hello(Option<Identity>),
    /// Atualização periódica: respeita a espera depois de uma falha.
    Sync,
    /// Há um placar meu em [`Shared::report`].
    Report,
    Op(Op),
}

/// Hash local de uma música ou semana.
pub(crate) type Resolver = Box<dyn Fn(&Target, Difficulty) -> Result<String, VerifyError> + Send>;
type Fetch = Arc<dyn Fn(&str, &Cancel) -> Result<Vec<u8>, DlError> + Send + Sync>;

/// Entre a thread (escreve) e a tela (copia quando `revision` muda).
pub(super) struct Shared {
    view: View,
    revision: u64,
    avatars: IconCache,
    /// Meu placar mais novo, à espera da thread.
    pub report: Option<(u64, Progress)>,
    pub live: Live,
}

impl Shared {
    pub fn view_since(&self, seen: &mut u64) -> Option<View> {
        if *seen == self.revision {
            return None;
        }
        *seen = self.revision;
        let mut v = self.view.clone();
        v.avatars = v.snap.friends.iter().filter_map(|f| Some((f.id, self.avatars.get(f.id)?.to_path_buf()))).collect();
        Some(v)
    }
}

/// O que a thread precisa de fora (trocável nos testes).
pub(super) struct Parts {
    pub transport: Box<dyn Transport>,
    /// Tentado quando `transport` não responde ao `hello`.
    pub fallback: Option<Box<dyn Transport>>,
    /// Motivo mostrado quando ninguém responde.
    pub down: Offline,
    pub resolve: Resolver,
    pub fetch: Fetch,
    pub shared: Arc<Mutex<Shared>>,
}

impl Parts {
    /// `avatars` = pasta do cache de imagens; `None` = sem imagens.
    pub fn new(transport: Box<dyn Transport>, avatars: Option<PathBuf>) -> Self {
        let http = CurlHttp::default();
        let view = View { link: Link::Connecting, ..View::default() };
        Self {
            transport,
            fallback: None,
            down: Offline::Network,
            resolve: Box::new(verify::local_hash),
            fetch: Arc::new(move |url, cancel| get_bytes(&http, url, cancel)),
            shared: Arc::new(Mutex::new(Shared { view, revision: 1, avatars: IconCache::open(avatars), report: None, live: Live::default() })),
        }
    }
}

pub(super) struct Worker {
    parts: Parts,
    cancel: Cancel,
    identity: Option<Identity>,
    token: Option<String>,
    /// Última sessão, e se era do [`Parts::fallback`]. Vai no próximo `hello` ao mesmo servidor, e só a ele: prova que o
    /// nick é meu e devolve a sala depois de uma queda de rede.
    resume: Option<(bool, String)>,
    /// Quando pedir a identidade de novo.
    claim_at: Option<Instant>,
    /// A sessão é do [`Parts::fallback`].
    on_fallback: bool,
    fails: u32,
    /// Antes disto, só um pedido do jogador faz tentar de novo.
    retry_at: Option<Instant>,
    /// Menor ida e volta vista para a partida marcada: a melhor estimativa do começo.
    best_trip: Option<(u64, Duration)>,
}

impl Worker {
    pub fn new(parts: Parts, cancel: Cancel) -> Self {
        Self { parts, cancel, identity: None, token: None, resume: None, claim_at: None, on_fallback: false, fails: 0, retry_at: None, best_trip: None }
    }

    pub fn run(mut self, rx: &Receiver<Cmd>) {
        loop {
            match rx.recv_timeout(PUSH_POLL) {
                Ok(cmd) => self.step(cmd, Instant::now()),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            while let Some(body) = self.transport().pushed() {
                if let Ok(s) = parse::<Snapshot>(&body) {
                    self.show(s);
                }
            }
        }
    }

    fn transport(&mut self) -> &mut dyn Transport {
        match &mut self.parts.fallback {
            Some(f) if self.on_fallback => f.as_mut(),
            _ => self.parts.transport.as_mut(),
        }
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.parts.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn edit(&self, f: impl FnOnce(&mut View)) {
        let mut s = self.shared();
        f(&mut s.view);
        s.revision += 1;
    }

    fn step(&mut self, cmd: Cmd, now: Instant) {
        match cmd {
            Cmd::Hello(identity) => {
                self.identity = identity;
                self.token = None;
                self.refresh(now);
            }
            Cmd::Sync => {
                if self.claim_at.is_some_and(|t| t <= now) && self.shared().view.snap.room.is_none() {
                    self.token = None;
                }
                if self.retry_at.is_none_or(|t| t <= now) {
                    self.refresh(now);
                }
            }
            Cmd::Report => self.report(),
            Cmd::Op(op) => {
                let r = self.op(op);
                let lost = match r {
                    Err(Error::Network) => Some(self.parts.down),
                    Err(Error::Version(o)) => Some(Offline::Version(o)),
                    _ => None,
                };
                self.edit(|v| {
                    let (text, bad) = match r {
                        Ok(text) => (text, false),
                        Err(e) => (lost.map_or_else(|| e.to_string(), |why| why.why().into()), true),
                    };
                    v.busy = false;
                    v.notice = Notice { id: v.notice.id + 1, text, bad };
                });
                match lost {
                    Some(why) => self.lost(now, why),
                    None => self.refresh(now),
                }
            }
        }
    }

    /// Traz o estado inteiro. Sem rede não avisa o jogador: só o indicador muda.
    fn refresh(&mut self, now: Instant) {
        let sent = Instant::now();
        match self.call::<Snapshot>(Request::Sync) {
            Ok(s) => {
                (self.fails, self.retry_at) = (0, None);
                self.schedule(&s, sent, Instant::now());
                self.show(s);
            }
            // Ainda conectado: só espera.
            Err(Error::Limited(s)) if self.token.is_some() => self.retry_at = Some(now + Duration::from_secs(s.into())),
            Err(e) => {
                if self.fails == 0 {
                    eprintln!("[online] {e}");
                }
                self.lost(now, if let Error::Version(o) = e { Offline::Version(o) } else { self.parts.down });
            }
        }
    }

    /// Traduz o "falta tanto" do servidor para o relógio daqui, descontando metade da ida e volta.
    fn schedule(&mut self, s: &Snapshot, sent: Instant, got: Instant) {
        let Some(g) = &s.game else { return };
        let trip = got.saturating_duration_since(sent);
        if self.best_trip.is_some_and(|(id, best)| id == g.id && best <= trip) {
            return;
        }
        self.best_trip = Some((g.id, trip));
        let server_now = got.checked_sub(trip / 2).unwrap_or(got);
        let gap = Duration::from_millis(g.starts_in_ms.unsigned_abs().min(3_600_000));
        let at = if g.starts_in_ms >= 0 { server_now + gap } else { server_now.checked_sub(gap).unwrap_or(server_now) };
        let start = Some((g.id, at));
        self.edit(|v| v.start = start);
    }

    /// Manda meu placar e guarda o do rival. Uma falha de rede só deixa o placar velho; a próxima tenta de novo. Não
    /// reconecta: uma sessão nova já estaria fora da partida.
    fn report(&mut self) {
        let Some((game, progress)) = self.shared().report.take() else { return };
        let r = self.ask::<RivalState>(Request::Report { game, progress });
        let mut s = self.shared();
        if s.live.game != game {
            s.live = Live { game, ..Live::default() };
        }
        match r {
            Ok(state) => s.live = Live { state: state.cleaned(), replies: s.live.replies + 1, done: progress.done, ..s.live },
            Err(Error::Auth | Error::Refused(_) | Error::Version(_)) => s.live.gone = true,
            Err(_) => {}
        }
    }

    fn lost(&mut self, now: Instant, why: Offline) {
        self.token = None;
        // Outra versão não se resolve em segundos.
        let first = if matches!(why, Offline::Version(_)) { RETRY_MAX } else { RETRY_FIRST };
        let wait = first.saturating_mul(1 << self.fails.min(8)).min(RETRY_MAX);
        self.fails = self.fails.saturating_add(1);
        self.retry_at = Some(now + wait);
        self.edit(|v| (v.link, v.local, v.snap) = (Link::Offline(why), false, Snapshot::default()));
    }

    fn show(&self, s: Snapshot) {
        let snap = s.cleaned();
        let changed = self.shared().view.snap != snap;
        if changed {
            self.edit(|v| v.snap = snap);
        }
        self.fetch_avatars();
    }

    /// Um pedido, conectando antes se preciso. Sessão perdida (servidor reiniciado, por exemplo) reconecta uma vez.
    fn call<T: DeserializeOwned>(&mut self, request: Request) -> Result<T, Error> {
        if self.token.is_none() {
            self.hello()?;
        }
        match self.ask(request.clone()) {
            Err(Error::Auth) => {
                self.hello()?;
                self.ask(request)
            }
            r => r,
        }
    }

    /// Começa pelo servidor principal; só uma falha de rede (não uma recusa) leva ao reserva.
    fn hello(&mut self) -> Result<(), Error> {
        self.on_fallback = false;
        let first = self.greet();
        if first != Err(Error::Network) || self.parts.fallback.is_none() {
            return first;
        }
        self.on_fallback = true;
        self.greet()
    }

    fn greet(&mut self) -> Result<(), Error> {
        self.token = self.resume.as_ref().filter(|(fallback, _)| *fallback == self.on_fallback).map(|(_, t)| t.clone());
        let answer = self.ask(Request::Hello { identity: self.identity.clone() });
        self.token = None;
        let v: Value = answer?;
        // A versão vem antes do resto: noutro protocolo a resposta pode ter outro formato.
        let theirs = v.get("v").map_or(Some(1), Value::as_u64).ok_or(Error::Network)?;
        if theirs != u64::from(VERSION) {
            return Err(Error::Version(theirs.cmp(&VERSION.into())));
        }
        let mut w: Welcome = serde_json::from_value(v).map_err(|_| Error::Network)?;
        super::protocol::clean(&mut w.nick, MAX_NICK);
        // Quem entrou sem identidade é convidado, diga o servidor o que disser.
        let link = if w.newgrounds && self.identity.is_some() { Link::Newgrounds } else { Link::Guest };
        self.claim_at = (self.identity.is_some() && link == Link::Guest).then(|| Instant::now() + CLAIM_EVERY);
        self.resume = Some((self.on_fallback, w.token.clone()));
        self.token = Some(w.token);
        let local = self.on_fallback || self.parts.down == Offline::Local;
        self.edit(|v| (v.link, v.local, v.me) = (link, local, w.nick));
        Ok(())
    }

    fn ask<T: DeserializeOwned>(&mut self, request: Request) -> Result<T, Error> {
        let body = serde_json::to_string(&Envelope { v: VERSION, token: self.token.clone(), request }).map_err(|_| Error::Network)?;
        let cancel = self.cancel.clone();
        parse(&self.transport().send(&body, &cancel).map_err(network)?)
    }

    /// Texto para o jogador, no sucesso ou no erro.
    fn op(&mut self, op: Op) -> Result<String, Error> {
        match op {
            Op::Create(d) => {
                let hash = (self.parts.resolve)(&d.target, d.difficulty)?;
                let room: Room = self.call(Request::Create { room: spec(d, hash) })?;
                let room = room.cleaned().ok_or(Error::Network)?;
                Ok(format!("Sala {} criada.", room.code))
            }
            Op::Join(code) => {
                let room: Room = self.call(Request::Lookup { code })?;
                let room = room.cleaned().ok_or(Error::Network)?;
                if room.free() == 0 {
                    return Err(Error::Refused("Esta sala ja esta cheia.".into()));
                }
                let hash = (self.parts.resolve)(&room.spec.target, room.spec.difficulty)?;
                if hash != room.spec.hash {
                    return Err(Error::Refused(format!("Sua copia de {} e diferente da usada na sala.", room.spec.target.title)));
                }
                self.call::<Value>(Request::Join { code: room.code, hash })?;
                Ok(format!("Voce entrou na sala de {}.", room.host))
            }
            Op::Leave => self.call::<Value>(Request::Leave).map(|_| "Voce saiu da sala.".into()),
            Op::Invite(friend) => self.call::<Value>(Request::Invite { friend }).map(|_| "Convite enviado.".into()),
            Op::Challenge { friend, draft, score } => {
                let hash = (self.parts.resolve)(&draft.target, draft.difficulty)?;
                self.call::<Value>(Request::Challenge { friend, spec: spec(draft, hash), score })?;
                Ok("Desafio enviado.".into())
            }
            Op::AddFriend(nick) => self.call::<Value>(Request::AddFriend { nick }).map(|_| "Pedido de amizade enviado.".into()),
            Op::Ready(on) => {
                self.call::<Value>(Request::Ready { on })?;
                Ok(if on { "Voce esta pronto." } else { "Voce nao esta mais pronto." }.into())
            }
            Op::Answer { id, accept } => {
                self.call::<Value>(Request::Answer { id, accept })?;
                Ok(if accept { "Aceito." } else { "Recusado." }.into())
            }
        }
    }

    /// Numa thread à parte: uma imagem lenta não atrasa o lobby.
    fn fetch_avatars(&self) {
        let list: Vec<icons::Wanted> = {
            let s = &mut *self.shared();
            s.view.snap.friends.iter().filter_map(|f| s.avatars.want(f.id, &f.avatar)).collect()
        };
        if list.is_empty() {
            return;
        }
        let (shared, cancel, fetch) = (self.parts.shared.clone(), self.cancel.clone(), self.parts.fetch.clone());
        let wanted = list.clone();
        let done = |shared: &Mutex<Shared>, w: &icons::Wanted, ok: bool| {
            let mut s = shared.lock().unwrap_or_else(PoisonError::into_inner);
            s.avatars.done(w, ok);
            s.revision += u64::from(ok);
        };
        let spawned = std::thread::Builder::new().name("moonlua-avatares".into()).spawn(move || {
            for w in wanted {
                let r = icons::download(&w, |url| fetch(url, &cancel));
                if cancel.is_cancelled() {
                    return;
                }
                done(&shared, &w, r.is_ok());
            }
        });
        if spawned.is_err() {
            list.iter().for_each(|w| done(&self.parts.shared, w, false));
        }
    }
}

fn spec(d: super::protocol::Draft, hash: String) -> RoomSpec {
    RoomSpec { target: d.target, difficulty: d.difficulty, mode: d.mode, public: d.public, hash }
}

fn network(e: DlError) -> Error {
    match e {
        DlError::RateLimited(s) => Error::Limited(s),
        _ => Error::Network,
    }
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    let mut v: Value = serde_json::from_slice(body).map_err(|_| Error::Network)?;
    if v["ok"] == Value::Bool(true) {
        return serde_json::from_value(v["data"].take()).map_err(|_| Error::Network);
    }
    if v["error"]["code"] == "auth" {
        return Err(Error::Auth);
    }
    if v["error"]["code"] == "version" {
        let theirs = v["error"]["v"].as_u64().unwrap_or(VERSION.into());
        return Err(Error::Version(theirs.cmp(&VERSION.into())));
    }
    let mut message = v["error"]["message"].as_str().ok_or(Error::Network)?.to_string();
    super::protocol::clean(&mut message, 120);
    Err(Error::Refused(message))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::protocol::tests::room;
    use super::super::protocol::{Draft, Friend, Presence};
    use super::super::Online;
    use super::*;
    use serde_json::json;
    use std::collections::VecDeque;

    type Reply = Result<Vec<u8>, DlError>;

    #[derive(Default)]
    struct Script {
        replies: VecDeque<Reply>,
        sent: Vec<Value>,
        pushes: VecDeque<Vec<u8>>,
    }

    /// Responde o que foi combinado, na ordem; sem nada combinado, "sem rede".
    #[derive(Clone, Default)]
    pub(crate) struct Fake(Arc<Mutex<Script>>);

    impl Fake {
        fn script(&self) -> MutexGuard<'_, Script> {
            self.0.lock().expect("roteiro")
        }

        pub(crate) fn ok(&self, data: Value) -> &Self {
            self.script().replies.push_back(Ok(json!({ "ok": true, "data": data }).to_string().into_bytes()));
            self
        }

        fn err(&self, code: &str) -> &Self {
            let v = json!({"ok": false, "error": {"code": code, "message": "Nao pode."}});
            self.script().replies.push_back(Ok(v.to_string().into_bytes()));
            self
        }

        fn ops(&self) -> Vec<String> {
            self.script().sent.iter().map(|v| v["op"].as_str().unwrap_or("?").to_string()).collect()
        }

        fn push(&self, data: Value) {
            self.script().pushes.push_back(json!({ "ok": true, "data": data }).to_string().into_bytes());
        }
    }

    impl Transport for Fake {
        fn send(&mut self, body: &str, _: &Cancel) -> Reply {
            let mut s = self.script();
            s.sent.push(serde_json::from_str(body).expect("json"));
            s.replies.pop_front().unwrap_or_else(|| Err(DlError::Network("sem rede".into())))
        }

        fn pushed(&mut self) -> Option<Vec<u8>> {
            self.script().pushes.pop_front()
        }
    }

    pub(crate) fn resolver() -> Resolver {
        Box::new(|t, _| if t.id == "bopeebo" { Ok("abc".into()) } else { Err(VerifyError::Missing) })
    }

    fn worker() -> (Worker, Fake) {
        let f = Fake::default();
        let parts = Parts { resolve: resolver(), ..Parts::new(Box::new(f.clone()), None) };
        (Worker::new(parts, Cancel::default()), f)
    }

    pub(crate) fn welcome(ng: bool) -> Value {
        json!({ "token": "tok", "nick": if ng { "moonz" } else { "Convidado-1" }, "newgrounds": ng })
    }

    fn view(w: &Worker) -> View {
        w.shared().view_since(&mut 0).expect("estado")
    }

    fn me() -> Option<Identity> {
        Some(Identity { nick: "moonz".into(), id: 42 })
    }

    #[test]
    fn connects_as_guest_or_newgrounds() {
        for (identity, says_ng, link) in
            [(None, false, Link::Guest), (me(), true, Link::Newgrounds), (me(), false, Link::Guest), (None, true, Link::Guest)]
        {
            let (mut w, f) = worker();
            f.ok(welcome(says_ng)).ok(json!({}));
            w.step(Cmd::Hello(identity.clone()), Instant::now());
            assert_eq!(view(&w).link, link);
            assert_eq!(f.ops(), ["hello", "sync"]);
            assert_eq!(f.script().sent[0]["identity"], json!(identity));
            assert_eq!(f.script().sent[1]["token"], "tok");
        }
    }

    #[test]
    fn offline_is_silent_and_backs_off_until_the_player_asks() {
        let (mut w, f) = worker();
        let t = Instant::now();
        w.step(Cmd::Hello(None), t);
        assert_eq!((view(&w).link, view(&w).notice), (Link::Offline(Offline::Network), Notice::default()));
        // Antes da hora não há pedido; depois, a espera dobra.
        w.step(Cmd::Sync, t + Duration::from_secs(4));
        assert_eq!(f.ops().len(), 1);
        w.step(Cmd::Sync, t + Duration::from_secs(6));
        w.step(Cmd::Sync, t + Duration::from_secs(13));
        assert_eq!(f.ops().len(), 2);
        f.ok(welcome(false)).ok(json!({})).ok(json!({}));
        w.step(Cmd::Op(Op::Leave), t + Duration::from_secs(14));
        assert!(view(&w).link.is_up() && w.retry_at.is_none());
        // Com o jogador esperando uma resposta, a falha aparece.
        w.step(Cmd::Op(Op::Leave), t);
        let v = view(&w);
        assert!(v.notice.bad && !v.busy && v.link == Link::Offline(Offline::Network));
    }

    #[test]
    fn the_handshake_compares_protocol_versions() {
        let refusal = |error: Value| json!({ "ok": false, "error": error });
        let says = |v: Value| json!({ "ok": true, "data": { "v": v, "token": "tok", "nick": "x" } });
        for (reply, want) in [
            (says(json!(VERSION)), None),
            // Servidor de antes da checagem.
            (json!({ "ok": true, "data": { "token": "tok", "nick": "x" } }), None),
            (says(json!(VERSION + 1)), Some(Ordering::Greater)),
            (says(json!(0)), Some(Ordering::Less)),
            // Outro formato de resposta: a versão ainda é reconhecida.
            (json!({ "ok": true, "data": { "v": 9, "session": {} } }), Some(Ordering::Greater)),
            (refusal(json!({ "code": "version", "v": VERSION + 1, "message": "x" })), Some(Ordering::Greater)),
            (refusal(json!({ "code": "version", "v": 0 })), Some(Ordering::Less)),
            (refusal(json!({ "code": "version" })), Some(Ordering::Equal)),
        ] {
            let (mut w, f) = worker();
            f.script().replies.push_back(Ok(reply.to_string().into_bytes()));
            f.ok(json!({}));
            let t = Instant::now();
            w.step(Cmd::Hello(None), t);
            let link = want.map_or(Link::Guest, |o| Link::Offline(Offline::Version(o)));
            assert_eq!(view(&w).link, link, "{reply}");
            assert_eq!(f.script().sent[0]["v"], VERSION);
            if let Some(o) = want {
                // Nada além do `hello` é mandado, e a nova tentativa demora.
                assert_eq!((f.ops(), w.token.as_deref(), w.retry_at), (vec!["hello".to_string()], None, Some(t + RETRY_MAX)));
                f.script().replies.clear();
                f.script().replies.push_back(Ok(reply.to_string().into_bytes()));
                w.step(Cmd::Op(Op::Leave), t);
                assert_eq!((view(&w).notice.text.as_str(), view(&w).link), (Offline::Version(o).why(), link));
            }
        }
    }

    #[test]
    fn the_fallback_only_covers_a_server_that_does_not_answer() {
        let rig = || {
            let (f, local) = (Fake::default(), Fake::default());
            let parts = Parts { fallback: Some(Box::new(local.clone())), down: Offline::Official, ..Parts::new(Box::new(f.clone()), None) };
            (Worker::new(parts, Cancel::default()), f, local)
        };
        let t = Instant::now();
        // Principal fora do ar: a sessão inteira vai para o local.
        let (mut w, f, local) = rig();
        local.ok(welcome(false)).ok(json!({})).ok(json!({}));
        w.step(Cmd::Hello(None), t);
        w.step(Cmd::Sync, t);
        assert_eq!((view(&w).link, view(&w).local), (Link::Guest, true));
        assert_eq!((f.ops().len(), local.ops()), (1, ["hello", "sync", "sync"].map(String::from).to_vec()));
        // O local caiu e o principal voltou: a próxima conexão é com ele.
        w.step(Cmd::Sync, t);
        assert_eq!((view(&w).link, view(&w).local), (Link::Offline(Offline::Official), false));
        f.ok(welcome(false)).ok(json!({}));
        w.step(Cmd::Sync, t + RETRY_MAX);
        assert_eq!((view(&w).link, view(&w).local, local.ops().len()), (Link::Guest, false, 4));
        // Uma recusa por versão não é queda.
        let (mut w, f, local) = rig();
        f.ok(json!({ "v": VERSION + 1 }));
        w.step(Cmd::Hello(None), t);
        assert_eq!((view(&w).link, local.ops().len()), (Link::Offline(Offline::Version(Ordering::Greater)), 0));
        // Ninguém responde.
        let (mut w, _, _) = rig();
        w.step(Cmd::Op(Op::Leave), t);
        assert_eq!((view(&w).link, view(&w).notice.text.as_str()), (Link::Offline(Offline::Official), Offline::Official.why()));
    }

    #[test]
    fn a_dropped_session_is_resumed_only_at_its_own_server() {
        let (f, local) = (Fake::default(), Fake::default());
        let parts = Parts { fallback: Some(Box::new(local.clone())), ..Parts::new(Box::new(f.clone()), None) };
        let mut w = Worker::new(parts, Cancel::default());
        let t = Instant::now();
        f.ok(welcome(true)).ok(json!({}));
        w.step(Cmd::Hello(me()), t);
        // Caiu; na volta o principal não responde e o local não pode ver o token dele.
        w.step(Cmd::Sync, t);
        local.ok(json!({ "token": "outro", "nick": "moonz", "newgrounds": true })).ok(json!({}));
        w.step(Cmd::Sync, t + RETRY_MAX);
        assert_eq!((view(&w).local, &local.script().sent[0]["token"]), (true, &Value::Null));
        assert_eq!(f.script().sent.iter().map(|v| v["token"].clone()).collect::<Vec<_>>(), [json!(null), json!("tok"), json!("tok"), json!("tok")]);
    }

    #[test]
    fn a_taken_nick_is_asked_again_and_a_busy_server_is_not_a_drop() {
        let (mut w, f) = worker();
        f.ok(welcome(false)).ok(json!({})).ok(json!({}));
        w.step(Cmd::Hello(me()), Instant::now());
        assert_eq!(view(&w).link, Link::Guest);
        w.step(Cmd::Sync, Instant::now());
        f.ok(welcome(true)).ok(json!({}));
        let later = Instant::now() + CLAIM_EVERY;
        w.step(Cmd::Sync, later);
        assert_eq!((view(&w).link, w.claim_at), (Link::Newgrounds, None));
        assert_eq!(f.ops(), ["hello", "sync", "sync", "hello", "sync"]);
        // 429: continua conectado e espera o tempo pedido.
        f.script().replies.push_back(Err(DlError::RateLimited(7)));
        w.step(Cmd::Sync, later);
        assert_eq!((view(&w).link, w.retry_at), (Link::Newgrounds, Some(later + Duration::from_secs(7))));
    }

    #[test]
    fn join_checks_the_files_before_entering() {
        let mut other = room("ABC234", &["a"]);
        other.spec.hash = "outro".into();
        let mut missing = room("ABC234", &["a"]);
        missing.spec.target.id = "nao-tenho".into();
        let cases = [
            (room("ABC234", &["a"]), true, "entrou"),
            (other, false, "diferente"),
            (missing, false, "nao tem esta musica"),
            (room("ABC234", &["a", "b"]), false, "cheia"),
        ];
        for (r, enters, says) in cases {
            let (mut w, f) = worker();
            w.token = Some("tok".into());
            f.ok(json!(r)).ok(json!({})).ok(json!({}));
            w.step(Cmd::Op(Op::Join("ABC234".into())), Instant::now());
            let n = view(&w).notice;
            assert!(n.text.contains(says) && n.bad != enters, "{n:?}");
            assert_eq!(f.ops().contains(&"join".to_string()), enters, "{says}");
        }
    }

    #[test]
    fn create_sends_the_hash_and_a_lost_session_reconnects_once() {
        let (mut w, f) = worker();
        w.token = Some("velho".into());
        let mine = room("ABC234", &["moonz"]);
        f.err("auth").ok(welcome(false)).ok(json!(mine)).ok(json!({ "room": mine }));
        let s = mine.spec.clone();
        let draft = Draft { target: s.target, difficulty: s.difficulty, mode: s.mode, public: s.public };
        w.step(Cmd::Op(Op::Create(draft.clone())), Instant::now());
        assert_eq!(f.ops(), ["create", "hello", "create", "sync"]);
        assert_eq!(f.script().sent[2]["room"]["hash"], "abc");
        let v = view(&w);
        assert_eq!((v.snap.room, v.notice.text.as_str()), (Some(mine), "Sala ABC234 criada."));
        // Recusa do servidor: mostra o motivo e continua conectado.
        f.err("limit").ok(json!({}));
        w.step(Cmd::Op(Op::Create(draft)), Instant::now());
        let v = view(&w);
        assert!(v.link.is_up() && v.notice.bad && v.notice.text == "Nao pode.");
    }

    fn game(id: u64, starts_in_ms: i64) -> Value {
        json!({ "room": room("ABC234", &["a", "b"]), "seat": 0,
                "game": { "id": id, "starts_in_ms": starts_in_ms, "rival": "ana", "state": { "status": "playing" } } })
    }

    #[test]
    fn the_start_uses_the_best_round_trip() {
        let (mut w, _) = worker();
        let t = Instant::now();
        let ms = Duration::from_millis;
        let snap = |id, left| serde_json::from_value::<Snapshot>(game(id, left)).expect("estado");
        let start = |w: &Worker| view(w).start.expect("começo");
        // 400 ms de ida e volta: o servidor respondeu por volta de t+200.
        w.schedule(&snap(1, 5000), t, t + ms(400));
        assert_eq!(start(&w), (1, t + ms(5200)));
        // Uma resposta mais lenta não piora a estimativa; uma mais rápida melhora.
        w.schedule(&snap(1, 3000), t + ms(2000), t + ms(3500));
        assert_eq!(start(&w), (1, t + ms(5200)));
        w.schedule(&snap(1, 2000), t + ms(3080), t + ms(3120));
        assert_eq!(start(&w), (1, t + ms(5100)));
        // Outra partida recomeça a conta.
        w.schedule(&snap(2, 1000), t + ms(9000), t + ms(10_000));
        assert_eq!(start(&w), (2, t + ms(10_500)));
    }

    #[test]
    fn reports_carry_only_the_newest_score_and_survive_the_network() {
        let (mut w, f) = worker();
        w.token = Some("tok".into());
        let put = |w: &Worker, score| w.shared().report = Some((7, Progress { score, ..Progress::default() }));
        put(&w, 10);
        put(&w, 20);
        f.ok(json!({ "status": "playing", "progress": { "score": 15, "combo": 4, "accuracy": 90.0, "misses": 1, "ms": 900 } }));
        w.step(Cmd::Report, Instant::now());
        // O segundo aviso não acha nada para mandar.
        w.step(Cmd::Report, Instant::now());
        assert_eq!(f.ops(), ["report"]);
        assert_eq!(f.script().sent[0]["progress"]["score"], 20);
        let live = w.shared().live;
        assert_eq!((live.game, live.state.progress.score, live.replies, live.gone), (7, 15, 1, false));
        // Sem rede: nem a sessão nem o último placar se perdem, e o jogador não é avisado.
        put(&w, 30);
        w.step(Cmd::Report, Instant::now());
        let after = w.shared().live;
        assert_eq!((after, w.token.as_deref(), view(&w).notice), (live, Some("tok"), Notice::default()));
        // O servidor reiniciou: não reconecta no meio da música.
        put(&w, 40);
        f.err("auth");
        w.step(Cmd::Report, Instant::now());
        assert!(w.shared().live.gone && f.ops().len() == 3);
    }

    #[test]
    fn a_match_opens_once_and_giving_up_leaves_the_room() {
        let f = Fake::default();
        f.ok(welcome(false)).ok(game(5, 4000));
        let mut o = Online::with_transport(Box::new(f.clone()), resolver());
        o.set_lobby(true);
        let end = Instant::now() + Duration::from_secs(5);
        while o.starts_in().is_none() && Instant::now() < end {
            o.tick(0.0);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(o.starts_in().is_some_and(|s| s > 3.0 && s <= 4.0));
        assert!(o.open_match() && o.in_match() && o.starts_in().is_none());
        f.ok(json!({ "status": "left" }));
        while o.game().is_some_and(|g| g.text.detail != "saiu da partida") && Instant::now() < end {
            o.play_tick(0.1, Progress { score: 9, ..Progress::default() }, 60_000.0);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(o.game().map(|g| (g.nick.as_str(), g.length_ms)), Some(("ana", 60_000)));
        // Sem o placar final, fechar é desistir.
        assert!(!o.close_match() && !o.in_match());
        while !f.ops().contains(&"leave".into()) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(f.ops().contains(&"leave".into()) && o.starts_in().is_none() && o.last_result().is_none());
    }

    #[test]
    fn nothing_from_the_newgrounds_session_is_ever_sent() {
        let (mut w, f) = worker();
        for _ in 0..20 {
            f.ok(welcome(true));
        }
        w.step(Cmd::Hello(me()), Instant::now());
        for op in [Op::Leave, Op::Ready(true), Op::Invite(1), Op::AddFriend("x".into()), Op::Answer { id: 1, accept: true }] {
            w.step(Cmd::Op(op), Instant::now());
        }
        let ng = crate::newgrounds::Config::resolve(None);
        for v in &f.script().sent {
            let text = v.to_string();
            assert!(!text.contains("session") && !text.contains(&ng.app_id) && !text.contains(&ng.encryption_key), "{}", v["op"]);
            assert!(v["op"] == "hello" || v.get("identity").is_none());
        }
    }

    #[test]
    fn avatars_only_come_from_newgrounds_and_go_to_the_cache() {
        let dir = std::env::temp_dir().join(format!("moonlua-avatares-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 0, 8, 0, 0, 0, 8]);
        let f = Fake::default();
        let fetch: Fetch = Arc::new(move |url, _| {
            log.lock().expect("log").push(url.to_string());
            Ok(png.clone())
        });
        let w = Worker::new(Parts { fetch, ..Parts::new(Box::new(f), Some(dir.clone())) }, Cancel::default());
        let friend = |id, avatar: &str| Friend { id, nick: "x".into(), status: Presence::Online, avatar: avatar.into() };
        w.show(Snapshot {
            friends: vec![friend(1, "https://aicon.ngfiles.com/1.png"), friend(2, "https://evil.io/2.png"), friend(3, "")],
            ..Snapshot::default()
        });
        let end = Instant::now() + Duration::from_secs(5);
        while view(&w).avatars.is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(view(&w).avatars.keys().copied().collect::<Vec<_>>(), [1]);
        assert_eq!(*asked.lock().expect("log"), ["https://aicon.ngfiles.com/1.png"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_game_side_never_waits_and_receives_pushes() {
        let f = Fake::default();
        f.ok(welcome(false)).ok(json!({}));
        let mut o = Online::with_transport(Box::new(f.clone()), resolver());
        let until = |o: &mut Online, done: &dyn Fn(&View) -> bool| {
            let end = Instant::now() + Duration::from_secs(5);
            while !done(o.view()) && Instant::now() < end {
                o.tick(0.0);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(done(o.view()), "{:?}", o.view());
        };
        until(&mut o, &|v| v.link == Link::Guest);
        assert_eq!(o.badge(), "convidado");
        // Mensagem empurrada (WebSocket) aparece sem nenhum pedido.
        let before = f.ops().len();
        f.push(json!({ "rooms": [room("ABC234", &["a"])] }));
        until(&mut o, &|v| v.snap.rooms.len() == 1);
        assert_eq!(f.ops().len(), before);
    }
}
