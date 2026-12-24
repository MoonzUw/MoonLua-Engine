//! O servidor de lobby por fora das partidas: quem é dono de um nick, limites, limpeza, HTTP e encerramento.

#[allow(dead_code)]
#[path = "../examples/online_server.rs"]
mod server;

use moonlua_engine::online::protocol::{Envelope, Identity, Mode, PendingKind, Request, RoomSpec, Snapshot, Target, TargetKind, VERSION};
use moonlua_engine::song::Difficulty;
use serde_json::{json, Value};
use server::config::Config;
use server::http::{client_ip, serve, MAX_BODY};
use server::lobby::{Limits, Lobby};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn ip(n: u8) -> IpAddr {
    [10, 0, 0, n].into()
}

struct Rig {
    lobby: Lobby,
    now: Instant,
}

impl Rig {
    fn new(limits: Limits) -> Self {
        Self { lobby: Lobby::new(limits), now: Instant::now() }
    }

    fn free() -> Self {
        Self::new(Limits { session_rate: 0.0, ..Limits::default() })
    }

    fn ask(&mut self, from: u8, token: Option<&str>, request: Request) -> Result<Value, &'static str> {
        self.lobby.handle(Envelope { v: VERSION, token: token.map(Into::into), request }, ip(from), self.now).map_err(|e| e.0)
    }

    /// Token, nick e se a identidade foi aceita.
    fn hello(&mut self, token: Option<&str>, who: Option<(&str, i64)>) -> (String, String, bool) {
        let identity = who.map(|(nick, id)| Identity { nick: nick.into(), id });
        let w = self.ask(1, token, Request::Hello { identity }).expect("hello");
        let text = |k: &str| w[k].as_str().expect("texto").to_string();
        (text("token"), text("nick"), w["newgrounds"] == true)
    }

    fn see(&mut self, token: &str) -> Snapshot {
        serde_json::from_value(self.ask(1, Some(token), Request::Sync).expect("sync")).expect("estado")
    }

    fn room(&mut self, token: &str) -> String {
        self.ask(1, Some(token), Request::Create { room: spec("bopeebo", "h") }).expect("sala")["code"].as_str().expect("codigo").into()
    }
}

fn spec(id: &str, hash: &str) -> RoomSpec {
    let target = Target { kind: TargetKind::Song, id: id.into(), title: "Bopeebo".into() };
    RoomSpec { target, difficulty: Difficulty::Hard, mode: Mode::Rival, public: true, hash: hash.into() }
}

#[test]
fn a_nick_in_use_belongs_to_its_token() {
    let mut r = Rig::free();
    let (moonz, nick, ng) = r.hello(None, Some(("moonz", 42)));
    assert_eq!((moonz.len(), nick.as_str(), ng), (32, "moonz", true));
    let code = r.room(&moonz);
    // Mesmo id, ou o mesmo nick com outro id (e outra caixa): entra como convidado, sem tocar na sessão de verdade.
    for fake in [("moonz", 42), ("outro", 42), ("MOONZ", 99), ("moonz\u{7}", 7)] {
        let (token, nick, ng) = r.hello(None, Some(fake));
        assert!(token != moonz && nick.starts_with("Convidado-") && !ng, "{fake:?}");
        assert_eq!(r.ask(1, Some(&token), Request::Ready { on: true }), Err("room"));
        // Nada que o outro vê traz o token.
        assert!(!json!(r.see(&token)).to_string().contains(&moonz));
    }
    assert!(!r.hello(None, Some(("Convidado-1", 5))).2);
    // Sem token, ou com um inventado, não há ação nem estado.
    for bad in [None, Some("moonz"), Some("")] {
        for request in [Request::Sync, Request::Leave, Request::Ready { on: true }, Request::Lookup { code: code.clone() }] {
            assert_eq!(r.ask(1, bad, request), Err("auth"));
        }
    }
    // O dono volta de uma queda com o token dele: mesma sessão, mesma sala.
    assert_eq!(r.hello(Some(&moonz), Some(("moonz", 42))), (moonz.clone(), "moonz".into(), true));
    assert_eq!(r.see(&moonz).room.map(|r| r.code), Some(code));
    // Sem ele (reabriu o jogo), o nick volta quando a sessão velha vence.
    let (guest, _, ng) = r.hello(None, Some(("moonz", 42)));
    assert!(!ng);
    r.now += Duration::from_secs(60);
    r.see(&guest);
    r.now += Duration::from_secs(31);
    let (again, nick, ng) = r.hello(Some(&guest), Some(("moonz", 42)));
    assert!(ng && nick == "moonz" && again != guest);
    // Trocar de identidade encerra a sessão anterior.
    assert_eq!(r.ask(1, Some(&guest), Request::Sync), Err("auth"));
    assert_eq!(r.ask(1, Some(&moonz), Request::Sync), Err("auth"));
}

#[test]
fn friends_and_invites_still_work() {
    let mut r = Rig::free();
    let (a, ..) = r.hello(None, Some(("ana", 1)));
    let (b, ..) = r.hello(None, Some(("bia", 2)));
    let (guest, ..) = r.hello(None, None);
    assert_eq!(r.ask(1, Some(&guest), Request::AddFriend { nick: "ana".into() }), Err("guest"));
    assert_eq!(r.ask(1, Some(&a), Request::AddFriend { nick: "ana".into() }), Err("nick"));
    r.ask(1, Some(&a), Request::AddFriend { nick: "BIA".into() }).expect("pedido");
    let id = r.see(&b).inbox[0].id;
    assert_eq!(r.ask(1, Some(&guest), Request::Answer { id, accept: true }), Err("guest"));
    assert_eq!(r.ask(1, Some(&a), Request::Answer { id, accept: true }), Err("item"));
    r.ask(1, Some(&b), Request::Answer { id, accept: true }).expect("aceitar");
    assert_eq!((r.see(&a).friends[0].nick.as_str(), r.see(&b).friends[0].nick.as_str()), ("bia", "ana"));
    let code = r.room(&a);
    r.ask(1, Some(&a), Request::Invite { friend: 2 }).expect("convite");
    assert_eq!(r.see(&b).inbox[0].kind, PendingKind::Invite { code });
    // A sala fechou: o convite some.
    r.ask(1, Some(&a), Request::Leave).expect("sair");
    assert!(r.see(&b).inbox.is_empty());
}

#[test]
fn expired_sessions_and_idle_rooms_are_swept() {
    let mut r = Rig::free();
    let (a, ..) = r.hello(None, Some(("ana", 1)));
    let (b, ..) = r.hello(None, None);
    let code = r.room(&a);
    r.ask(1, Some(&b), Request::Join { code: code.clone(), hash: "h".into() }).expect("entrar");
    // Só `b` continua dando sinal: `a` sai da sala, sem ninguém pedir nada em nome dela.
    r.now += Duration::from_secs(60);
    r.see(&b);
    r.now += Duration::from_secs(60);
    r.lobby.sweep(r.now);
    assert_eq!(r.lobby.size(), (1, 1));
    assert_eq!(r.see(&b).room.map(|r| r.players.len()), Some(1));
    // Sala parada fecha mesmo com gente dentro, e quem estava nela continua conectado.
    for _ in 0..31 {
        r.now += Duration::from_secs(60);
        r.see(&b);
        r.lobby.sweep(r.now);
    }
    assert_eq!((r.lobby.size(), r.see(&b).room), ((1, 0), None));
    assert_eq!(r.ask(1, Some(&b), Request::Ready { on: true }), Err("room"));
    r.now += Duration::from_secs(91);
    r.lobby.sweep(r.now);
    assert_eq!(r.lobby.size(), (0, 0));
}

#[test]
fn sessions_and_requests_are_limited() {
    let mut r = Rig::new(Limits { session_rate: 5.0, max_sessions: 4, sessions_per_ip: 2, ..Limits::default() });
    let (a, ..) = r.hello(None, None);
    let (b, ..) = r.hello(None, None);
    let hello = || Request::Hello { identity: None };
    assert_eq!(r.ask(1, None, hello()), Err("rate"));
    // Voltar à própria sessão não conta como outra.
    assert_eq!(r.hello(Some(&a), None).0, a);
    for from in [2, 2] {
        r.ask(from, None, hello()).expect("outro ip");
    }
    assert_eq!(r.ask(3, None, hello()), Err("full_server"));
    let burst = |r: &mut Rig| (0..100).take_while(|_| r.ask(1, Some(&a), Request::Sync).is_ok()).count();
    assert_eq!(burst(&mut r), 20);
    assert_eq!(r.ask(1, Some(&a), Request::Sync), Err("rate"));
    // O excesso de um não atinge o outro, e passa com o tempo.
    r.see(&b);
    r.now += Duration::from_secs(1);
    assert_eq!(burst(&mut r), 5);
}

#[test]
fn oversized_room_data_is_refused() {
    let mut r = Rig::free();
    let (a, ..) = r.hello(None, None);
    for bad in [spec("", "h"), spec(&"x".repeat(201), "h"), spec("x", ""), spec("x", &"h".repeat(129))] {
        assert_eq!(r.ask(1, Some(&a), Request::Create { room: bad }), Err("invalid"));
    }
    assert_eq!(r.lobby.size(), (1, 0));
}

#[test]
fn the_environment_is_read_and_checked() {
    let read = |vars: &[(&str, &str)]| Config::read(|n| vars.iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string()));
    assert_eq!(read(&[]), Ok(Config::default()));
    assert_eq!(read(&[("ONLINE_BIND", ""), ("ONLINE_ROOM_TTL", " ")]), Ok(Config::default()));
    assert_eq!(Config::default().bind.to_string(), "127.0.0.1:8787");
    let c = read(&[
        ("ONLINE_BIND", "[::1]:9000"),
        ("ONLINE_SESSION_TTL", "120"),
        ("ONLINE_ROOM_TTL", "600"),
        ("ONLINE_TRUSTED_PROXIES", "127.0.0.1, ::1"),
        ("ONLINE_RATE_IP", "0"),
        ("ONLINE_RATE_SESSION", "2.5"),
        ("ONLINE_MAX_SESSIONS", "10"),
        ("ONLINE_SESSIONS_PER_IP", "3"),
    ])
    .expect("config");
    let l = &c.limits;
    assert_eq!((c.bind.to_string().as_str(), l.session_ttl.as_secs(), l.room_ttl.as_secs()), ("[::1]:9000", 120, 600));
    assert_eq!((c.trusted.len(), c.ip_rate, l.session_rate, l.max_sessions, l.sessions_per_ip), (2, 0.0, 2.5, 10, 3));
    for (k, v) in [
        ("ONLINE_BIND", "8787"),
        ("ONLINE_SESSION_TTL", "10"),
        ("ONLINE_ROOM_TTL", "-1"),
        ("ONLINE_TRUSTED_PROXIES", "127.0.0.1,caddy"),
        ("ONLINE_RATE_IP", "0.1"),
        ("ONLINE_RATE_SESSION", "NaN"),
        ("ONLINE_MAX_SESSIONS", "muitas"),
    ] {
        assert!(read(&[(k, v)]).is_err_and(|e| e.starts_with(k)), "{k}={v}");
    }
}

#[test]
fn forwarded_for_only_counts_from_a_trusted_proxy() {
    let at = |s: &str| s.parse::<IpAddr>().expect("ip");
    let (proxy, trusted) = (at("127.0.0.1"), [at("127.0.0.1"), at("10.0.0.9")]);
    let go = |peer, values: &[&str], trusted: &[IpAddr]| client_ip(peer, values.iter().copied(), trusted);
    assert_eq!(go(proxy, &["203.0.113.5"], &[]), proxy);
    assert_eq!(go(at("198.51.100.1"), &["203.0.113.5"], &trusted), at("198.51.100.1"));
    assert_eq!(go(proxy, &["203.0.113.5"], &trusted), at("203.0.113.5"));
    // O começo da lista é do cliente: não vale.
    assert_eq!(go(proxy, &["1.1.1.1, 203.0.113.5"], &trusted), at("203.0.113.5"));
    assert_eq!(go(proxy, &["1.1.1.1", "203.0.113.5, 10.0.0.9"], &trusted), at("203.0.113.5"));
    assert_eq!(go(at("::ffff:127.0.0.1"), &["[2001:db8::1]:443"], &trusted), at("2001:db8::1"));
    for junk in [&["1.1.1.1, lixo"][..], &[""], &[]] {
        assert_eq!(go(proxy, junk, &trusted), proxy);
    }
}

/// Servidor de verdade numa porta livre. Encerra (e confere que encerrou) no fim.
struct Live {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<std::io::Result<()>>>,
}

impl Live {
    fn new(cfg: Config) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("porta");
        let addr = listener.local_addr().expect("endereco");
        let stop = Arc::new(AtomicBool::new(false));
        let theirs = stop.clone();
        let thread = std::thread::spawn(move || serve(listener, cfg, &|| theirs.load(Ordering::SeqCst)));
        Self { addr, stop, thread: Some(thread) }
    }

    fn open(&self) -> TcpStream {
        TcpStream::connect(self.addr).expect("conexao")
    }

    /// Status, cabeçalhos e JSON.
    fn raw(&self, text: &str) -> (u16, String, Value) {
        let mut s = self.open();
        s.write_all(text.as_bytes()).expect("pedido");
        read_reply(s)
    }

    fn post(&self, extra: &str, body: &str) -> (u16, String, Value) {
        self.raw(&format!("POST /lobby HTTP/1.1\r\nHost: x\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()))
    }

    fn finish(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let t = self.thread.take().expect("thread");
        t.join().expect("sem panico").expect("fim limpo");
        assert!(TcpStream::connect(self.addr).is_err());
    }
}

fn read_reply(mut s: TcpStream) -> (u16, String, Value) {
    let mut text = String::new();
    s.set_read_timeout(Some(Duration::from_secs(10))).expect("prazo");
    s.read_to_string(&mut text).expect("resposta");
    let (head, body) = text.split_once("\r\n\r\n").expect("cabecalhos");
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).expect("status");
    (status, head.to_string(), serde_json::from_str(body).expect("json"))
}

fn hello() -> String {
    format!("request={}", json!({ "v": VERSION, "token": null, "op": "hello", "identity": null }))
}

#[test]
fn http_health_sizes_and_shutdown() {
    let live = Live::new(Config { ip_rate: 0.0, ..Config::default() });
    let (status, _, v) = live.raw("GET /health HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!((status, v), (200, json!({ "status": "ok", "protocol": VERSION })));
    let (status, _, v) = live.post("", &hello());
    assert_eq!((status, &v["ok"]), (200, &json!(true)));
    let big = "x".repeat(MAX_BODY + 1);
    assert_eq!(live.post("", &big).0, 413);
    assert_eq!(live.raw("POST / HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n").0, 413);
    assert_eq!(live.raw(&format!("POST / HTTP/1.1\r\nX: {}", "x".repeat(9000))).0, 431);
    assert_eq!(live.raw("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n").0, 411);
    assert_eq!(live.raw("POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nxx").0, 400);
    assert_eq!(live.raw("POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n").0, 400);
    assert_eq!((live.raw("GET / HTTP/1.1\r\n\r\n").0, live.raw("PUT / HTTP/1.1\r\n\r\n").0), (404, 405));
    assert_eq!(live.post("", "request=%zz").2["error"]["code"], "request");
    // Quem para no meio do pedido não atrasa os outros, e um pedido começado antes do fim é respondido.
    let body = hello();
    let mut slow = live.open();
    write!(slow, "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n{}", body.len(), &body[..10]).expect("comeco");
    let t = Instant::now();
    assert_eq!(live.post("", &hello()).0, 200);
    assert!(t.elapsed() < Duration::from_secs(2));
    let rest = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        slow.write_all(&body.as_bytes()[10..]).expect("resto");
        read_reply(slow).0
    });
    live.finish();
    assert_eq!(rest.join().expect("thread"), 200);
}

#[test]
fn http_limits_each_ip_behind_the_proxy() {
    let trusted = vec![IpAddr::from([127, 0, 0, 1])];
    let live = Live::new(Config { ip_rate: 1.0, trusted, ..Config::default() });
    let from = |ip: &str| live.post(&format!("X-Forwarded-For: 9.9.9.9, {ip}\r\n"), &hello());
    let codes: Vec<u16> = (0..8).map(|_| from("203.0.113.5").0).collect();
    assert!(codes[..4].iter().all(|c| *c == 200) && codes.contains(&429), "{codes:?}");
    let (status, head, _) = from("203.0.113.5");
    assert!(status == 429 && head.contains("Retry-After: 2"));
    // Outro jogador, pelo mesmo proxy, não é atingido; nem o monitoramento.
    assert_eq!(from("203.0.113.6").0, 200);
    assert_eq!(live.raw("GET /health HTTP/1.1\r\n\r\n").0, 200);
    live.finish();
}
