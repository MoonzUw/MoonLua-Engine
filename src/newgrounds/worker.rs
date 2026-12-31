//! A thread do Newgrounds.io: sessão (Passport), fila e novas tentativas. O relógio entra por parâmetro
//! ([`Worker::step`]), então os testes não esperam.

use super::browser::safe_link;
use super::medals::{on_login, Account, Board};
use super::session::{clean_name, Saved, SessionFile};
use super::{icons, parse, parse_scores, parse_signed, request, sign_request, Call, Cmd, Config, Gateway, NgError, QUEUE, SECURE};
use crate::mod_download::{Cancel, DlError};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const MAX_ATTEMPTS: u32 = 8;
const MAX_BACKOFF: Duration = Duration::from_secs(300);
/// Intervalo recomendado pelo site entre consultas durante o login: mais rápido pode acionar a proteção deles.
const POLL: Duration = Duration::from_secs(5);
const LOGIN_LIMIT: Duration = Duration::from_secs(600);
/// Mantém viva a sessão sem "lembrar de mim".
const PING: Duration = Duration::from_secs(300);
/// Falhas seguidas ao pedir o login antes de desistir: o navegador não deve abrir muito depois do clique.
const LOGIN_ATTEMPTS: u32 = 3;
const IDLE: Duration = Duration::from_secs(60);

/// 2 s, 4 s, 8 s... até [`MAX_BACKOFF`].
fn backoff(attempts: u32) -> Duration {
    Duration::from_secs(1u64 << attempts.clamp(1, 16)).min(MAX_BACKOFF)
}

#[derive(Debug, PartialEq)]
enum Session {
    /// Confere um id conhecido (do disco, ou depois de um pedido recusado).
    Check(String),
    /// O jogador pediu para entrar.
    Start,
    /// Navegador aberto em `url`; espera o jogador entrar.
    Waiting { id: String, url: String, until: Instant },
    Ready(String),
    /// Sem login: o que precisa dele fica na fila até o jogador entrar pelo Options.
    Off,
}

/// Abre o link; o segundo argumento é chamado se não der certo depois.
pub(super) type Opener = Box<dyn Fn(&str, Box<dyn FnOnce() + Send>) -> std::io::Result<()> + Send>;

/// Baixa um ícone.
pub(super) type Fetch = Arc<dyn Fn(&str, &Cancel) -> Result<Vec<u8>, DlError> + Send + Sync>;

struct Job {
    call: Call,
    attempts: u32,
    at: Instant,
    /// A sessão já foi conferida por causa deste pedido.
    rechecked: bool,
}

pub(super) struct Worker {
    cfg: Config,
    gateway: Box<dyn Gateway>,
    file: Option<SessionFile>,
    cancel: Cancel,
    session: Session,
    session_at: Instant,
    session_fails: u32,
    queue: VecDeque<Job>,
    board: Arc<Mutex<Board>>,
    /// A lista de medalhas já veio (ou foi pedida) nesta sessão.
    listed: bool,
    opener: Opener,
    fetch: Fetch,
}

impl Worker {
    pub(super) fn new(
        cfg: Config,
        gateway: Box<dyn Gateway>,
        file: Option<PathBuf>,
        cancel: Cancel,
        board: Arc<Mutex<Board>>,
        opener: Opener,
        fetch: Fetch,
    ) -> Self {
        let file = file.map(|f| SessionFile::new(f, &cfg.app_id));
        let session = match file.as_ref().and_then(SessionFile::load) {
            Some(s) => {
                let status = if s.user.is_empty() { "Conectando ao Newgrounds...".to_owned() } else { format!("Conectando como @{}...", s.user) };
                board.lock().unwrap_or_else(PoisonError::into_inner).set_account(Account::Connecting, status);
                Session::Check(s.session_id)
            }
            None => Session::Off,
        };
        let session_at = Instant::now();
        Self { cfg, gateway, file, cancel, session, session_at, session_fails: 0, queue: VecDeque::new(), board, listed: false, opener, fetch }
    }

    /// Use e largue: a tela pula o frame enquanto isto estiver preso.
    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn run(mut self, rx: &Receiver<Cmd>) {
        while !self.cancel.is_cancelled() {
            let wait = self.wake_at().map_or(IDLE, |t| t.saturating_duration_since(Instant::now()));
            match rx.recv_timeout(wait) {
                Ok(Cmd::Call(c)) => self.push(c, Instant::now()),
                Ok(Cmd::Login) => self.login(Instant::now()),
                Ok(Cmd::Logout) => self.logout(Instant::now()),
                Ok(Cmd::Shutdown(_done)) => return self.flush(),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // Também depois de uma mensagem: um jogo que pede sem parar não pode adiar os envios.
            self.step(Instant::now());
        }
    }

    /// Só o que pode sair já: não espera login nem nova tentativa.
    fn flush(&mut self) {
        while !self.queue.is_empty() && !self.cancel.is_cancelled() && self.wake_at().is_some_and(|t| t <= Instant::now()) {
            self.step(Instant::now());
        }
        if !self.queue.is_empty() {
            eprintln!("[newgrounds] {} pedido(s) não enviados ao sair", self.queue.len());
        }
    }

    fn push(&mut self, call: Call, now: Instant) {
        let queued = |j: &Job| match (&j.call, &call) {
            (Call::Medal(a), Call::Medal(b)) => a == b,
            (Call::MedalList, Call::MedalList) => true,
            _ => false,
        };
        if self.queue.iter().any(queued) {
            return;
        }
        let job = Job { call, attempts: 0, at: now, rechecked: false };
        if self.queue.len() >= QUEUE {
            self.fail(job, NgError::Fatal("fila cheia".into()));
        } else {
            if let Call::Medal(id) = job.call {
                self.board().set_sending(id, true);
            }
            self.queue.push_back(job);
        }
    }

    fn can_run(&self, job: &Job) -> bool {
        !job.call.needs_session() || matches!(self.session, Session::Ready(_))
    }

    fn wake_at(&self) -> Option<Instant> {
        let session = (self.session != Session::Off).then_some(self.session_at);
        self.queue.iter().filter(|j| self.can_run(j)).map(|j| j.at).chain(session).min()
    }

    /// No máximo um pedido ao Newgrounds (com a assinatura dele antes, quando precisa).
    fn step(&mut self, now: Instant) {
        if self.session != Session::Off && self.session_at <= now {
            return self.step_session(now);
        }
        if let Some(job) = self.queue.iter().position(|j| j.at <= now && self.can_run(j)).and_then(|i| self.queue.remove(i)) {
            self.run_job(job, now);
        }
    }

    /// `None` = esta chamada não precisa da assinatura do servidor.
    fn sign(&self, component: &str, parameters: &Value) -> Result<Option<String>, NgError> {
        if !SECURE.contains(&component) || !self.cfg.signed_by_server() {
            return Ok(None);
        }
        let reply = self.gateway.sign(&sign_request(component, parameters), &self.cancel)?;
        parse_signed(&reply).map(Some)
    }

    /// O resultado e a hora em que ele chegou.
    fn ask(&self, session: Option<&str>, component: &str, parameters: Value, now: Instant) -> (Result<Value, NgError>, Instant) {
        let start = Instant::now();
        let r = self.sign(component, &parameters).and_then(|signed| {
            let body = request(&self.cfg, session, component, parameters, signed);
            self.gateway.send(&body, &self.cancel).map_err(NgError::from).and_then(|b| parse(&b))
        });
        if self.cfg.debug {
            eprintln!("[newgrounds] {component}: {}", r.as_ref().err().map_or("ok".into(), NgError::to_string));
        }
        (r, now + start.elapsed())
    }

    fn run_job(&mut self, mut job: Job, now: Instant) {
        // Só aqui, com a conta conhecida e a lista do site já lida, dá para saber.
        let done = match job.call {
            Call::Medal(id) if self.board().has(id) => Some(id),
            _ => None,
        };
        if let Some(id) = done {
            if self.cfg.debug {
                eprintln!("[newgrounds] medalha {id} já desbloqueada: não reenviada");
            }
            return self.board().set_sending(id, false);
        }
        let id = match &self.session {
            Session::Ready(id) => Some(id.clone()),
            _ => None,
        };
        let (r, now) = self.ask(id.as_deref(), job.call.component(), job.call.parameters(), now);
        match (r, id) {
            (Ok(data), _) => match job.call {
                Call::GetScores { reply, .. } => drop(reply.send(Ok(parse_scores(&data)))),
                Call::Medal(id) => {
                    eprintln!("[newgrounds] medalha {id} desbloqueada: {:?}", data["medal"]["name"].as_str().unwrap_or("?"));
                    self.board().unlocked(id);
                    self.fetch_icons();
                }
                Call::MedalList => {
                    self.board().sync(&data);
                    self.fetch_icons();
                }
                Call::PostScore { .. } => {}
            },
            (Err(NgError::Transient { msg, wait }), _) => {
                job.attempts += 1;
                if job.attempts >= MAX_ATTEMPTS {
                    return self.fail(job, NgError::Fatal(format!("{msg}; desisti depois de {MAX_ATTEMPTS} tentativas")));
                }
                job.at = now + wait.map_or(backoff(job.attempts), |s| Duration::from_secs(s.into()));
                self.queue.push_back(job);
            }
            // Pode ser a sessão que caiu: confere uma vez antes de desistir do pedido.
            (Err(NgError::Api { .. }), Some(id)) if job.call.needs_session() && !job.rechecked => {
                job.rechecked = true;
                self.queue.push_front(job);
                self.go(Session::Check(id), now);
            }
            (Err(e), _) => self.fail(job, e),
        }
    }

    /// Numa thread à parte: um servidor de imagens lento não pode atrasar medalhas e pontuações.
    fn fetch_icons(&self) {
        let list = self.board().wanted_icons();
        if list.is_empty() {
            return;
        }
        let (board, cancel, fetch, wanted) = (self.board.clone(), self.cancel.clone(), self.fetch.clone(), list.clone());
        let done = move |w: &icons::Wanted, ok| board.lock().unwrap_or_else(PoisonError::into_inner).icon_done(w, ok);
        let spawned = std::thread::Builder::new().name("moonlua-ng-icones".into()).spawn(move || {
            for w in wanted {
                let r = icons::download(&w, |url| fetch(url, &cancel));
                if cancel.is_cancelled() {
                    return;
                }
                if let Err(e) = &r {
                    eprintln!("[newgrounds] ícone da medalha {} não baixado: {e}", w.id);
                }
                done(&w, r.is_ok());
            }
        });
        if let Err(e) = spawned {
            eprintln!("[newgrounds] ícones não baixados: {e}");
            list.iter().for_each(|w| self.board().icon_done(w, false));
        }
    }

    fn fail(&self, job: Job, e: NgError) {
        eprintln!("[newgrounds] {} falhou: {e}", job.call.component());
        match job.call {
            Call::GetScores { reply, .. } => drop(reply.send(Err(e))),
            Call::Medal(id) => {
                let mut b = self.board();
                b.set_sending(id, false);
                b.set_status(format!("A medalha {id} nao foi aceita: {e}"));
            }
            Call::MedalList => self.board().set_status(format!("Nao foi possivel ler as medalhas: {e}")),
            Call::PostScore { .. } => {}
        }
    }

    fn go(&mut self, session: Session, at: Instant) {
        (self.session, self.session_at, self.session_fails) = (session, at, 0);
    }

    fn step_session(&mut self, now: Instant) {
        match std::mem::replace(&mut self.session, Session::Off) {
            Session::Off => {}
            Session::Start => self.start_login(now),
            Session::Check(id) => self.check_login(id, None, now),
            Session::Waiting { id, url, until } => self.check_login(id, Some((url, until)), now),
            Session::Ready(id) => {
                // Se falhar, o próximo pedido confere a sessão.
                let (_, now) = self.ask(Some(&id), "Gateway.ping", json!({}), now);
                self.go(Session::Ready(id), now + PING);
            }
        }
    }

    /// Enter em "LOGIN IN NG". Com um login já pendente, só abre o navegador de novo.
    fn login(&mut self, now: Instant) {
        match &self.session {
            Session::Off => {
                self.board().set_account(Account::Connecting, "Conectando ao Newgrounds...");
                self.go(Session::Start, now);
            }
            Session::Waiting { url, .. } => self.open_browser(url),
            Session::Start | Session::Check(_) | Session::Ready(_) => {}
        }
    }

    /// Sai da conta, ou desiste do login pendente. Aqui vale na hora, mesmo sem rede; no site, se der.
    fn logout(&mut self, now: Instant) {
        let id = match std::mem::replace(&mut self.session, Session::Off) {
            // Uma sessão que não pôde ser conferida pode ter ficado no disco.
            Session::Off => return self.forget(),
            Session::Start => None,
            Session::Waiting { id, .. } => Some(id),
            Session::Check(id) | Session::Ready(id) => {
                self.forget();
                self.listed = false;
                // O que sobrou na fila é da conta que saiu.
                self.queue.retain(|j| !j.call.needs_session());
                self.board().clear();
                Some(id)
            }
        };
        self.board().set_account(Account::Off, "Voce saiu do Newgrounds.");
        if let Some(id) = id
            && let (Err(e), _) = self.ask(Some(&id), "App.endSession", json!({}), now)
        {
            eprintln!("[newgrounds] a sessão não foi encerrada no site: {e}");
        }
    }

    fn open_browser(&self, url: &str) {
        self.board().set_account(Account::Waiting, "Aguardando login no navegador...");
        // O link dá acesso à sessão: só vai para o terminal se não houver outro jeito.
        let (board, link) = (self.board.clone(), url.to_string());
        let failed = move || {
            eprintln!("[newgrounds] não foi possível abrir o navegador. Entre por aqui: {link}");
            let mut b = board.lock().unwrap_or_else(PoisonError::into_inner);
            if b.account == Account::Waiting {
                b.set_status("O navegador nao abriu: use o link mostrado no terminal.");
            }
        };
        if (self.opener)(url, Box::new(failed.clone())).is_err() {
            failed();
        }
    }

    fn start_login(&mut self, now: Instant) {
        let (r, now) = self.ask(None, "App.startSession", json!({}), now);
        let data = match r {
            Ok(d) => d,
            Err(NgError::Transient { msg, wait }) if self.session_fails + 1 < LOGIN_ATTEMPTS => {
                return self.session_retry(Session::Start, &msg, wait, now);
            }
            Err(e) => return self.log_off(&format!("Login falhou: {e}")),
        };
        let s = &data["session"];
        match (s["id"].as_str(), s["passport_url"].as_str()) {
            (Some(id), Some(url)) if safe_link(url) => {
                self.open_browser(url);
                self.go(Session::Waiting { id: id.into(), url: url.into(), until: now + LOGIN_LIMIT }, now + POLL);
            }
            _ => self.log_off("Login falhou: resposta inesperada do site."),
        }
    }

    /// `login` = link e prazo do login em andamento.
    fn check_login(&mut self, id: String, login: Option<(String, Instant)>, now: Instant) {
        let (r, now) = self.ask(Some(&id), "App.checkSession", json!({}), now);
        let (waiting, late) = (login.is_some(), login.as_ref().is_some_and(|(_, t)| now >= *t));
        let again = |id| match login {
            Some((url, until)) => Session::Waiting { id, url, until },
            None => Session::Check(id),
        };
        match r {
            Ok(d) if d["session"]["expired"] != json!(true) && d["session"]["user"].is_object() => {
                let s = &d["session"];
                eprintln!("[newgrounds] conectado como {:?}", s["user"]["name"].as_str().unwrap_or("?"));
                let name = clean_name(s["user"]["name"].as_str().unwrap_or("?"));
                // Também sem "lembrar de mim": aí o site a encerra logo, e a próxima abertura só volta deslogada.
                self.remember(&id, &name);
                {
                    let mut b = self.board();
                    b.set_user(s["user"]["id"].as_i64().unwrap_or(0));
                    let status = format!("Conectado como @{name}");
                    b.set_account(Account::Online(name), status);
                }
                self.go(Session::Ready(id), now + PING);
                // Na frente de tudo: diz quais medalhas da fila já estão desbloqueadas.
                if !self.listed {
                    self.listed = true;
                    self.queue.retain(|j| !matches!(j.call, Call::MedalList));
                    self.queue.push_front(Job { call: Call::MedalList, attempts: 0, at: now, rechecked: false });
                    // Uma vez por login. Já desbloqueada não é reenviada.
                    for m in on_login(&self.cfg.medals) {
                        self.push(Call::Medal(m), now);
                    }
                }
            }
            _ if late => self.log_off("O login nao foi feito a tempo."),
            Ok(d) if waiting && d["session"]["expired"] != json!(true) => {
                self.session = again(id);
                self.session_at = now + POLL;
            }
            Err(NgError::Transient { msg, wait }) => {
                self.session_retry(again(id), &msg, wait, now);
            }
            Err(NgError::Fatal(m)) => self.log_off(&m),
            // Sessão antiga vencida ou recusada. O navegador só abre quando o jogador pede.
            _ if !waiting => {
                self.forget();
                self.listed = false;
                self.log_off("A sessao terminou: entre de novo.");
            }
            _ => self.log_off("Login cancelado no site."),
        }
    }

    fn session_retry(&mut self, session: Session, msg: &str, wait: Option<u32>, now: Instant) {
        if self.session_fails == 0 {
            eprintln!("[newgrounds] sem conexão ({msg}); tentando de novo em segundo plano");
            self.board().set_status("Sem conexao com o Newgrounds: tentando de novo.");
        }
        self.session_fails = self.session_fails.saturating_add(1);
        self.session = session;
        self.session_at = now + wait.map_or(backoff(self.session_fails), |s| Duration::from_secs(s.into())).max(POLL);
    }

    /// A fila fica: sai quando o jogador entrar.
    fn log_off(&mut self, why: &str) {
        self.session = Session::Off;
        self.board().set_account(Account::Off, why);
        eprintln!("[newgrounds] sem login: {why}");
    }

    /// Guarda a sessão, se ainda não for a que está no disco.
    fn remember(&self, id: &str, user: &str) {
        let Some(file) = &self.file else { return };
        let now = Saved { session_id: id.into(), user: user.into() };
        if file.load().as_ref() != Some(&now) {
            file.save(&now);
        }
    }

    fn forget(&self) {
        if let Some(f) = &self.file {
            f.forget();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::session::tests::Dir;
    use super::*;
    use std::sync::mpsc;

    type Reply = Result<Vec<u8>, DlError>;

    /// Responde na ordem e anota os pedidos. Sem resposta sobrando = queda de rede.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<(VecDeque<Reply>, Vec<Value>)>>, Arc<Mutex<Vec<String>>>);

    impl Gateway for Fake {
        fn send(&self, body: &str, _: &Cancel) -> Reply {
            let mut s = self.0.lock().expect("lock");
            s.1.push(serde_json::from_str(body).expect("json"));
            s.0.pop_front().unwrap_or(Err(down()))
        }

        /// Anotado com `"sign"`, na mesma fila de respostas.
        fn sign(&self, body: &str, cancel: &Cancel) -> Reply {
            self.send(&json!({ "sign": serde_json::from_str::<Value>(body).expect("json") }).to_string(), cancel)
        }
    }

    impl Fake {
        fn reply(&self, r: Reply) -> &Self {
            self.0.lock().expect("lock").0.push_back(r);
            self
        }

        fn sent(&self) -> Vec<String> {
            let s = self.0.lock().expect("lock");
            s.1.iter().map(|v| v["execute"]["component"].as_str().unwrap_or_default().to_string()).collect()
        }
    }

    fn down() -> DlError {
        DlError::Network("fora do ar".into())
    }

    fn ok(data: Value) -> Reply {
        Ok(json!({"success":true,"result":{"data":data}}).to_string().into_bytes())
    }

    fn refused() -> Reply {
        Ok(br#"{"success":true,"result":{"data":{"success":false,"error":{"code":0,"message":"nao"}}}}"#.to_vec())
    }

    fn user() -> Reply {
        ok(json!({"session":{"id":"s","expired":false,"remember":true,"user":{"name":"moonz"}}}))
    }

    fn worker(session: Session) -> (Worker, Fake, Instant) {
        let fake = Fake::default();
        let cfg = Config { enabled: true, app_id: "1:a".into(), ..Default::default() };
        let mut w = Worker::new(cfg, Box::new(fake.clone()), None, Cancel::default(), board(), opener(&fake), no_icons());
        // Os testes de sessão não querem a lista de medalhas no meio.
        w.listed = true;
        let now = Instant::now();
        let at = if matches!(session, Session::Ready(_)) { now + Duration::from_secs(1_000_000) } else { now };
        w.go(session, at);
        (w, fake, now)
    }

    /// Navegador de mentira: anota os links abertos.
    fn opener(f: &Fake) -> Opener {
        let opened = f.1.clone();
        Box::new(move |url, _| {
            opened.lock().expect("lock").push(url.into());
            Ok(())
        })
    }

    fn no_icons() -> Fetch {
        Arc::new(|_, _| Err(down()))
    }

    const LINK: &str = "https://www.newgrounds.com/passport?x=1";

    fn started() -> Reply {
        ok(json!({"session":{"id":"s","passport_url":LINK}}))
    }

    fn board() -> Arc<Mutex<Board>> {
        Arc::new(Mutex::new(Board::new(&Config::default(), None)))
    }

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    /// A chave de zeros do código público.
    fn unsigned() -> (Worker, Fake, Instant) {
        let (mut w, f, now) = worker(Session::Ready("sessao".into()));
        w.cfg.encryption_key = Config::resolve(None).encryption_key;
        (w, f, now)
    }

    fn signed() -> Reply {
        Ok(br#"{"ok":true,"data":{"secure":"QUJD"}}"#.to_vec())
    }

    #[test]
    fn without_the_key_the_server_signs_and_never_sees_the_session() {
        let (mut w, f, now) = unsigned();
        w.push(Call::Medal(5), now);
        f.reply(signed()).reply(ok(json!({"medal":{"name":"x"}})));
        w.step(now);
        let sent = f.0.lock().expect("lock").1.clone();
        assert_eq!(sent[0], json!({"sign":{"component":"Medal.unlock","id":5}}));
        assert_eq!((&sent[1]["execute"], &sent[1]["session_id"]), (&json!({"secure":"QUJD"}), &json!("sessao")));
        assert!(sent.len() == 2 && w.queue.is_empty() && !sent[0].to_string().contains("sessao"));
        // O que não é cifrado vai direto.
        w.push(Call::MedalList, now);
        f.reply(ok(json!({"medals":[]})));
        w.step(now);
        assert_eq!(f.0.lock().expect("lock").1[2]["execute"]["component"], "Medal.getList");
    }

    #[test]
    fn a_server_that_cannot_sign_yet_is_retried_and_a_refusal_is_final() {
        let (mut w, f, now) = unsigned();
        w.push(Call::Medal(5), now);
        f.reply(Err(DlError::Http(503))).reply(signed()).reply(ok(json!({"medal":{}})));
        w.step(now);
        assert_eq!((w.queue.len(), f.sent().len()), (1, 1), "nada foi ao Newgrounds sem assinatura");
        w.step(now + secs(3));
        assert!(w.queue.is_empty() && f.sent().len() == 3);
        w.push(Call::Medal(6), now);
        f.reply(Ok(br#"{"ok":false,"error":{"code":"refused"}}"#.to_vec()));
        w.step(now);
        assert!(w.queue.is_empty() && f.sent().len() == 4);
    }

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        assert_eq!([1, 2, 3, 8, 99].map(backoff), [secs(2), secs(4), secs(8), secs(256), MAX_BACKOFF]);
    }

    #[test]
    fn login_flow_holds_the_queue_until_the_player_enters() {
        let (mut w, f, now) = worker(Session::Start);
        w.push(Call::Medal(5), now);
        f.reply(started())
            .reply(ok(json!({"session":{"id":"s","expired":false,"user":null}})))
            .reply(user())
            .reply(ok(json!({"medal":{}})));
        w.step(now);
        w.step(now + secs(1)); // cedo demais para consultar
        assert_eq!(f.sent(), ["App.startSession"]);
        w.step(now + secs(6));
        assert_eq!(w.queue.len(), 1);
        w.step(now + secs(12));
        assert_eq!(w.session, Session::Ready("s".into()));
        w.step(now + secs(12));
        assert_eq!(f.sent(), ["App.startSession", "App.checkSession", "App.checkSession", "Medal.unlock"]);
        assert!(w.queue.is_empty());
        assert_eq!(f.0.lock().expect("lock").1[3]["session_id"], "s");
    }

    #[test]
    fn an_abandoned_login_keeps_the_queue_for_the_next_one() {
        let (mut w, f, now) = worker(Session::Waiting { id: "s".into(), url: LINK.into(), until: Instant::now() });
        w.push(Call::Medal(5), now);
        f.reply(ok(json!({"session":{"user":null}})));
        w.step(now);
        assert_eq!((&w.session, w.queue.len(), &w.board().account), (&Session::Off, 1, &Account::Off));
        assert!(w.wake_at().is_none(), "parado até o jogador pedir");
        f.reply(started()).reply(user()).reply(ok(json!({})));
        w.login(now);
        for i in [0, 6, 7] {
            w.step(now + secs(i));
        }
        assert!(w.board().has(5) && w.queue.is_empty());
        assert_eq!(w.board().account, Account::Online("moonz".into()));
    }

    #[test]
    fn asking_again_reopens_the_same_login() {
        let (mut w, f, now) = worker(Session::Off);
        f.reply(started());
        w.login(now);
        w.login(now);
        w.step(now);
        assert_eq!(w.board().account, Account::Waiting);
        w.login(now);
        assert_eq!(f.sent(), ["App.startSession"]);
        assert_eq!(*f.1.lock().expect("lock"), [LINK, LINK]);
        // Desistir encerra a sessão pendente.
        f.reply(ok(json!({})));
        w.logout(now);
        assert_eq!((f.sent().len(), &w.session), (2, &Session::Off));
        w.logout(now);
        assert_eq!(f.sent().len(), 2);
    }

    #[test]
    fn login_without_network_gives_up_soon() {
        let (mut w, f, now) = worker(Session::Off);
        w.login(now);
        for i in 0..10 {
            w.step(now + secs(i * 20));
        }
        assert_eq!((f.sent().len() as u32, &w.board().account), (LOGIN_ATTEMPTS, &Account::Off));
    }

    #[test]
    fn a_browser_that_does_not_open_is_explained() {
        let (mut w, f, now) = worker(Session::Off);
        w.opener = Box::new(|_, _| Err(std::io::ErrorKind::NotFound.into()));
        f.reply(started());
        w.login(now);
        w.step(now);
        assert!(w.board().account_view(&mut 0).expect("mudou").status.contains("terminal"));
    }

    /// Como o jogo abre: lê o arquivo e, com ele, confere a sessão.
    fn opened(f: &Fake, dir: &Dir) -> Worker {
        let cfg = Config { enabled: true, app_id: "1:a".into(), ..Default::default() };
        let mut w = Worker::new(cfg, Box::new(f.clone()), Some(dir.file()), Cancel::default(), board(), opener(f), no_icons());
        w.listed = true;
        w
    }

    #[test]
    fn logout_clears_the_account_even_offline() {
        let dir = Dir::new("sair");
        let medals = dir.0.join("medalhas");
        std::fs::create_dir_all(&dir.0).expect("pasta");
        let (mut w, f, now) = worker(Session::Check("s".into()));
        w.file = Some(SessionFile::new(dir.file(), "1:a"));
        w.board = Arc::new(Mutex::new(Board::new(&Config::default(), Some(medals.clone()))));
        f.reply(user());
        w.step(now);
        w.board().unlocked(1);
        w.push(Call::Medal(2), now);
        assert!(dir.file().exists() && medals.exists());
        w.logout(now); // sem resposta sobrando = sem rede
        assert_eq!(f.sent().last().map(String::as_str), Some("App.endSession"));
        assert!(!dir.file().exists() && !medals.exists() && !w.board().has(1));
        assert!(w.queue.is_empty() && !w.listed && w.session == Session::Off);
        assert_eq!(w.board().account, Account::Off);
        // Abrir de novo não traz a conta de volta.
        assert_eq!(opened(&f, &dir).session, Session::Off);
    }

    #[test]
    fn network_failures_wait_and_then_give_up() {
        let (mut w, f, now) = worker(Session::Ready("s".into()));
        w.push(Call::PostScore { board: 1, value: 2 }, now);
        w.step(now);
        w.step(now + secs(1));
        assert_eq!(f.sent().len(), 1, "respeita a espera");
        let mut t = now;
        for _ in 1..MAX_ATTEMPTS {
            t += MAX_BACKOFF + secs(1);
            w.step(t);
        }
        assert_eq!((f.sent().len() as u32, w.queue.len()), (MAX_ATTEMPTS, 0));
    }

    #[test]
    fn retry_after_wins_over_the_backoff() {
        let (mut w, f, now) = worker(Session::Ready("s".into()));
        w.push(Call::Medal(1), now);
        f.reply(Err(DlError::RateLimited(60))).reply(ok(json!({})));
        w.step(now);
        w.step(now + secs(30));
        assert_eq!(f.sent().len(), 1);
        w.step(now + secs(62));
        assert_eq!((f.sent().len(), w.queue.len()), (2, 0));
    }

    #[test]
    fn a_refused_call_rechecks_the_session_once() {
        let (mut w, f, now) = worker(Session::Ready("s".into()));
        w.push(Call::Medal(1), now);
        f.reply(refused()).reply(user()).reply(refused());
        for i in 1..5 {
            w.step(now + secs(i));
        }
        assert_eq!(f.sent(), ["Medal.unlock", "App.checkSession", "Medal.unlock"]);
        assert!(w.queue.is_empty());
    }

    #[test]
    fn medals_already_unlocked_on_the_site_are_not_sent_again() {
        let (mut w, f, now) = worker(Session::Check("s".into()));
        w.listed = false;
        for id in [1, 2, 2, 1] {
            w.push(Call::Medal(id), now);
        }
        assert_eq!(w.queue.len(), 2, "sem repetir na fila");
        f.reply(user())
            .reply(ok(json!({"medals":[{"id":1,"unlocked":true},{"id":2,"unlocked":false}]})))
            .reply(ok(json!({"medal":{"name":"B"}})));
        for i in 0..5 {
            w.step(now + secs(i));
        }
        assert_eq!(f.sent(), ["App.checkSession", "Medal.getList", "Medal.unlock"]);
        assert_eq!(f.0.lock().expect("lock").1[2]["execute"]["parameters"]["id"], 2);
        assert!(w.board().has(1) && w.board().has(2) && w.queue.is_empty());
        w.push(Call::Medal(2), now);
        w.step(now + secs(6));
        assert_eq!(f.sent().len(), 3, "já desbloqueada");
    }

    #[test]
    fn login_unlocks_the_welcome_medal_once_and_caches_its_icon() {
        let dir = std::env::temp_dir().join(format!("moonlua-ng-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("pasta");
        let (mut w, f, now) = worker(Session::Check("s".into()));
        // Sem a chave, para o nome dos pedidos ficar legível.
        w.cfg = Config { encryption_key: String::new(), ..Config::resolve(None) };
        w.listed = false;
        w.board = Arc::new(Mutex::new(Board::new(&w.cfg, Some(dir.join("medalhas.json")))));
        w.fetch = Arc::new(|url, _| {
            assert_eq!(url, "https://img.ngfiles.com/w.png");
            Ok(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x32\0\0\0\x32".to_vec())
        });
        let list = |on: bool| ok(json!({"medals":[{"id":95900,"name":"Welcome","icon":"//img.ngfiles.com/w.png","unlocked":on}]}));
        // Medalha recusada uma vez: conferir a sessão de novo não pode disparar o gatilho outra vez.
        f.reply(user()).reply(list(false)).reply(refused()).reply(user()).reply(ok(json!({"medal":{"name":"Welcome"}})));
        for i in 0..8 {
            w.step(now + secs(i));
        }
        assert_eq!(f.sent(), ["App.checkSession", "Medal.getList", "Medal.unlock", "App.checkSession", "Medal.unlock"]);
        let start = Instant::now();
        let icon = loop {
            let rows = w.board().view(&mut 0).expect("mudou").rows;
            if let Some(p) = rows[0].icon.clone() {
                break p;
            }
            assert!(start.elapsed() < secs(10));
            std::thread::sleep(Duration::from_millis(2));
        };
        assert!(icon.is_file() && icon.starts_with(&dir));
        // Próxima abertura do jogo: já desbloqueada, nada é reenviado.
        w.listed = false;
        w.go(Session::Check("s".into()), now);
        f.reply(user()).reply(list(true));
        for i in 0..4 {
            w.step(now + secs(i));
        }
        assert_eq!(f.sent()[5..], ["App.checkSession", "Medal.getList"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_refused_medal_goes_back_to_locked_and_can_be_tried_again() {
        let (mut w, f, now) = worker(Session::Ready("s".into()));
        w.push(Call::Medal(1), now);
        f.reply(refused()).reply(user()).reply(refused()).reply(ok(json!({})));
        for i in 0..4 {
            w.step(now + secs(i));
        }
        assert!(!w.board().has(1));
        w.push(Call::Medal(1), now);
        w.step(now + secs(5));
        assert!(w.board().has(1));
    }

    #[test]
    fn get_scores_needs_no_login_and_answers_by_the_channel() {
        let (mut w, f, now) = worker(Session::Off);
        let (reply, rx) = mpsc::channel();
        w.push(Call::GetScores { board: 1, period: super::super::Period::AllTime, limit: 5, reply }, now);
        f.reply(ok(json!({"scores":[{"user":{"name":"moonz"},"value":9,"formatted_value":"9"}]})));
        w.step(now);
        assert_eq!(rx.try_recv().expect("resposta").expect("ok")[0].value, 9);
    }

    /// Entrar, fechar o jogo e abrir de novo, com e sem o "lembrar de mim" do site.
    #[test]
    fn the_login_survives_closing_the_game() {
        for remember in [true, false] {
            let dir = Dir::new(&format!("volta-{remember}"));
            let entered = || ok(json!({"session":{"id":"s","expired":false,"remember":remember,"user":{"name":"moonz"}}}));
            let f = Fake::default();
            let mut w = opened(&f, &dir);
            assert_eq!(w.session, Session::Off);
            let now = Instant::now();
            f.reply(started()).reply(entered());
            w.login(now);
            w.step(now);
            assert!(!dir.file().exists(), "nada é guardado antes de o jogador entrar");
            w.step(now + secs(6));
            drop(w);
            let mut w = opened(&f, &dir);
            assert_eq!(w.session, Session::Check("s".into()));
            assert_eq!(w.board().account, Account::Connecting);
            assert!(w.board().account_view(&mut 0).expect("mudou").status.contains("@moonz"));
            f.reply(entered());
            w.step(Instant::now());
            assert_eq!(w.board().account, Account::Online("moonz".into()));
            assert_eq!(f.1.lock().expect("lock").len(), 1, "o navegador só abriu no primeiro login");
        }
    }

    #[test]
    fn an_expired_or_refused_session_is_forgotten_quietly() {
        for (i, reply) in [refused(), ok(json!({"session":{"id":"s","expired":true,"user":null}})), ok(json!({}))].into_iter().enumerate() {
            let dir = Dir::new(&format!("vencida-{i}"));
            let f = Fake::default();
            assert!(SessionFile::new(dir.file(), "1:a").save(&Saved { session_id: "s".into(), user: "moonz".into() }));
            let mut w = opened(&f, &dir);
            f.reply(reply);
            w.step(Instant::now());
            assert!(w.session == Session::Off && w.board().account == Account::Off && !dir.file().exists(), "caso {i}");
            assert!(w.wake_at().is_none() && f.1.lock().expect("lock").is_empty(), "não abre o navegador sozinho");
        }
    }

    /// Sem internet na abertura, a sessão ainda pode valer: fica guardada e é conferida quando a rede voltar.
    #[test]
    fn being_offline_does_not_log_the_player_out() {
        let dir = Dir::new("sem-rede");
        let f = Fake::default();
        assert!(SessionFile::new(dir.file(), "1:a").save(&Saved { session_id: "s".into(), user: "moonz".into() }));
        let mut w = opened(&f, &dir);
        let now = Instant::now();
        w.step(now);
        assert!(w.session == Session::Check("s".into()) && dir.file().exists());
        f.reply(user());
        w.step(now + secs(600));
        assert_eq!(w.session, Session::Ready("s".into()));
    }

    #[test]
    fn a_broken_session_file_opens_logged_out() {
        let dir = Dir::new("lixo");
        std::fs::create_dir_all(dir.file().parent().expect("pai")).expect("pasta");
        std::fs::write(dir.file(), "{\"version\":1,").expect("escreve");
        let f = Fake::default();
        let w = opened(&f, &dir);
        assert!(w.session == Session::Off && w.board().account == Account::Off && f.sent().is_empty());
    }

    #[test]
    fn a_full_queue_refuses_new_jobs() {
        let (mut w, _, now) = worker(Session::Start);
        for id in 0..QUEUE as u64 + 5 {
            w.push(Call::Medal(id), now);
        }
        assert_eq!(w.queue.len(), QUEUE);
    }

    #[test]
    fn flush_sends_what_is_ready_and_does_not_wait_for_retries() {
        let (mut w, f, now) = worker(Session::Ready("s".into()));
        w.push(Call::Medal(1), now);
        w.push(Call::Medal(2), now);
        f.reply(ok(json!({})));
        let start = Instant::now();
        w.flush();
        assert_eq!((f.sent().len(), w.queue.len()), (2, 1));
        assert!(start.elapsed() < secs(1));
    }
}
