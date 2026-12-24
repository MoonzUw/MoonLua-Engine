//! Uma partida Rival inteira no servidor de referência: sala, prontos, contagem, placar ao vivo, fim e abandono.

#[allow(dead_code)]
#[path = "../examples/online_server.rs"]
mod server;

use moonlua_engine::online::protocol::{Envelope, Mode, Progress, Request, RivalState, RivalStatus, RoomSpec, Snapshot, Target, TargetKind, VERSION};
use moonlua_engine::song::Difficulty;
use serde_json::{json, Value};
use server::lobby::{Limits, Lobby, AHEAD, COUNTDOWN, MAX_COUNT, MAX_MS, MAX_SCORE};
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

const IP: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

struct Table {
    lobby: Lobby,
    /// O relógio do servidor só anda quando o teste manda.
    now: Instant,
    /// Tokens do dono e do convidado.
    who: [String; 2],
}

fn spec(mode: Mode) -> RoomSpec {
    let target = Target { kind: TargetKind::Song, id: "bopeebo".into(), title: "Bopeebo".into() };
    RoomSpec { target, difficulty: Difficulty::Hard, mode, public: true, hash: "h".into() }
}

impl Table {
    fn new(mode: Mode) -> Self {
        let (mut lobby, now) = (Lobby::new(Limits { session_rate: 0.0, ..Limits::default() }), Instant::now());
        let who = [0, 1].map(|_| {
            let e = Envelope { v: VERSION, token: None, request: Request::Hello { identity: None } };
            lobby.handle(e, IP, now).expect("hello")["token"].as_str().expect("token").to_string()
        });
        let mut t = Self { lobby, now, who };
        t.ask(0, Request::Create { room: spec(mode) }).expect("sala");
        t.join();
        t
    }

    fn join(&mut self) {
        let code = self.see(0).room.expect("sala").code;
        self.ask(1, Request::Join { code, hash: "h".into() }).expect("entrar");
    }

    fn ask(&mut self, i: usize, request: Request) -> Result<Value, String> {
        // Ida e volta pelo JSON, como na rede.
        let text = serde_json::to_string(&Envelope { v: VERSION, token: Some(self.who[i].clone()), request }).expect("json");
        self.lobby.handle(serde_json::from_str(&text).expect("pedido"), IP, self.now).map_err(|(code, _)| code.to_string())
    }

    fn see(&mut self, i: usize) -> Snapshot {
        serde_json::from_value::<Snapshot>(self.ask(i, Request::Sync).expect("sync")).expect("estado").cleaned()
    }

    fn report(&mut self, i: usize, game: u64, score: i64, done: bool) -> Result<RivalState, String> {
        let progress = Progress { score, accuracy: 95.0, done, ..Progress::default() };
        self.ask(i, Request::Report { game, progress }).map(|v| serde_json::from_value(v).expect("rival"))
    }

    /// Os dois prontos e a música já tocando; devolve o id da partida.
    fn start(&mut self) -> u64 {
        self.ask(0, Request::Ready { on: true }).expect("pronto");
        self.ask(1, Request::Ready { on: true }).expect("pronto");
        let id = self.see(0).game.expect("partida").id;
        self.now += COUNTDOWN + Duration::from_secs(5);
        id
    }
}

#[test]
fn both_ready_start_the_same_countdown() {
    let mut t = Table::new(Mode::Rival);
    t.ask(0, Request::Ready { on: true }).expect("pronto");
    let s = t.see(1);
    assert_eq!((s.room.map(|r| (r.ready, r.playing)), s.seat, s.game), (Some((vec![true, false], false)), Some(1), None));
    // Dá para voltar atrás enquanto o outro não está pronto.
    t.ask(0, Request::Ready { on: false }).expect("esperar");
    t.ask(1, Request::Ready { on: true }).expect("pronto");
    assert!(t.see(0).game.is_none());
    t.ask(0, Request::Ready { on: true }).expect("pronto");
    let (a, b) = (t.see(0).game.expect("partida"), t.see(1).game.expect("partida"));
    assert_eq!(a.id, b.id);
    let full = COUNTDOWN.as_millis() as i64;
    for g in [a, b] {
        assert_eq!(g.starts_in_ms, full);
    }
    assert_eq!(t.ask(0, Request::Ready { on: false }), Err("playing".into()));
}

#[test]
fn scores_cross_and_the_room_is_free_for_a_rematch() {
    let mut t = Table::new(Mode::Rival);
    let id = t.start();
    assert_eq!(t.report(0, id, 100, false).map(|r| r.progress.score), Ok(0));
    let seen = t.report(1, id, 80, false).expect("placar");
    assert_eq!((seen.progress.score, seen.status), (100, RivalStatus::Playing));
    assert_eq!(t.report(0, id, 300, true).map(|r| r.status), Ok(RivalStatus::Playing));
    // Um só terminou: ainda não dá para começar outra.
    assert_eq!(t.ask(0, Request::Ready { on: true }), Err("playing".into()));
    // O final não muda por um envio atrasado.
    t.report(0, id, 5, false).expect("placar");
    let seen = t.report(1, id, 250, true).expect("placar");
    assert_eq!((seen.progress.score, seen.status), (300, RivalStatus::Done));
    // O resultado continua visível na sala, e a revanche é outra partida.
    let s = t.see(0);
    assert_eq!(s.game.map(|g| (g.id, g.state.progress.score)), Some((id, 250)));
    assert_eq!(s.room.map(|r| (r.ready, r.playing)), Some((vec![false, false], false)));
    let next = t.start();
    assert_ne!(next, id);
    assert_eq!(t.report(0, id, 1, false), Err("game".into()));
}

#[test]
fn leaving_gives_the_match_to_who_stays() {
    let mut t = Table::new(Mode::Rival);
    let id = t.start();
    t.report(1, id, 900, false).expect("placar");
    t.ask(1, Request::Leave).expect("sair");
    assert_eq!(t.report(0, id, 10, false).map(|r| r.status), Ok(RivalStatus::Left));
    assert_eq!(t.report(1, id, 999, true), Err("game".into()));
    // Quem ficou ainda toca: ninguém entra no meio. Depois do fim a sala aceita outro rival.
    let code = t.see(0).room.expect("sala").code;
    let join = Request::Join { code, hash: "h".into() };
    assert_eq!(t.ask(1, join.clone()), Err("playing".into()));
    assert_eq!(t.report(0, id, 20, true).map(|r| r.status), Ok(RivalStatus::Left));
    t.ask(1, join).expect("entrar");
    let s = t.see(1);
    assert_eq!((s.seat, s.game, s.room.map(|r| r.players.len())), (Some(1), None, Some(2)));
}

#[test]
fn versus_and_guests_alone_never_start() {
    let mut t = Table::new(Mode::Versus);
    assert_eq!(t.ask(0, Request::Ready { on: true }), Err("mode".into()));
    let mut t = Table::new(Mode::Rival);
    t.ask(1, Request::Leave).expect("sair");
    t.ask(0, Request::Ready { on: true }).expect("pronto");
    assert!(t.see(0).game.is_none());
    // Quem chega não herda o "pronto" de ninguém.
    t.join();
    assert_eq!(t.see(1).room.map(|r| r.ready), Some(vec![true, false]));
    assert_eq!(t.report(0, 1, 1, false), Err("game".into()));
}

#[test]
fn another_protocol_version_is_refused_before_anything_else() {
    let mut lobby = Lobby::default();
    let mut ask = |v: Value| lobby.answer(v.to_string().as_bytes(), IP, Instant::now());
    let hello = ask(json!({ "v": VERSION, "token": null, "op": "hello", "identity": null }));
    assert_eq!((&hello["ok"], &hello["data"]["v"]), (&json!(true), &json!(VERSION)));
    // Mais nova (com um formato que este servidor não conhece) e mais velha.
    for other in [json!({ "v": VERSION + 1, "hello": {} }), json!({ "v": 0, "op": "sync", "token": hello["data"]["token"] })] {
        let r = ask(other);
        assert_eq!((&r["ok"], &r["error"]["code"], &r["error"]["v"]), (&json!(false), &json!("version"), &json!(VERSION)));
    }
    for bad in [json!({ "op": "hello" }), json!({ "v": VERSION, "op": "danca" }), json!(7)] {
        assert_eq!(ask(bad)["error"]["code"], "request");
    }
}

#[test]
fn a_score_outside_the_limits_is_refused() {
    let mut t = Table::new(Mode::Rival);
    let id = t.start();
    let ok = Progress { score: 500, combo: 3, accuracy: 90.0, misses: 2, ms: 4000, done: false };
    let ask = |t: &mut Table, progress| t.ask(0, Request::Report { game: id, progress }).map(drop);
    assert_eq!(ask(&mut t, ok), Ok(()));
    let ahead = (Duration::from_secs(5) + AHEAD).as_millis() as u32;
    for bad in [
        Progress { score: MAX_SCORE + 1, ..ok },
        Progress { score: i64::MIN, ..ok },
        Progress { accuracy: 100.01, ..ok },
        Progress { accuracy: -0.5, ..ok },
        Progress { combo: MAX_COUNT + 1, ..ok },
        Progress { misses: MAX_COUNT + 1, ..ok },
        // Erros não somem, e a música não corre mais que o relógio.
        Progress { misses: 1, ..ok },
        Progress { ms: ahead + 1, ..ok },
        Progress { ms: MAX_MS + 1, done: true, ..ok },
    ] {
        assert_eq!(ask(&mut t, bad), Err("invalid".into()), "{bad:?}");
    }
    assert_eq!(ask(&mut t, Progress { ms: ahead, ..ok }), Ok(()));
    // Um envio atrasado é ignorado, sem erro.
    assert_eq!(ask(&mut t, Progress { score: 1, ms: 10, misses: 0, ..ok }), Ok(()));
    let seen = t.report(1, id, 1, false).expect("placar").progress;
    assert_eq!((seen.score, seen.misses, seen.ms), (500, 2, ahead));
    // Ninguém termina antes de começar.
    let mut t = Table::new(Mode::Rival);
    t.ask(0, Request::Ready { on: true }).expect("pronto");
    t.ask(1, Request::Ready { on: true }).expect("pronto");
    let id = t.see(0).game.expect("partida").id;
    assert_eq!(t.report(0, id, 9, true), Err("invalid".into()));
    assert!(t.report(0, id, 0, false).is_ok());
}
