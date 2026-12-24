//! O lobby em memória: sessões, salas, partidas, amigos. Não sabe de rede nem lê o relógio: quem chama passa o `now`.
//!
//! **Quem é quem.** O `hello` devolve um token aleatório e só ele identifica a sessão: nick e id nunca bastam para agir numa
//! sala ou mandar um placar, e o token de um jogador não aparece para os outros. Enquanto a sessão vive, o nick e o id dela
//! são só dela. O que o servidor **não** sabe é se quem chegou primeiro é mesmo o dono da conta do Newgrounds.

use moonlua_engine::online::protocol::{
    clean, parse_code, Envelope, Friend, GameInfo, Identity, Pending, PendingKind, Presence, Progress, Request, RivalState, RivalStatus, Room,
    RoomSpec, Snapshot, Welcome, CODE_CHARS, CODE_LEN, MAX_NICK, VERSION,
};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Do segundo "pronto" até o começo: dá tempo de o outro jogo ver a contagem e carregar a música.
pub const COUNTDOWN: Duration = Duration::from_secs(6);

// Limites de um placar. Fora deles o pedido é recusado, não corrigido.
pub const MAX_SCORE: i64 = 999_999_999;
pub const MAX_COUNT: u32 = 100_000;
pub const MAX_MS: u32 = 60 * 60 * 1000;
/// Quanto a música de alguém pode estar à frente do relógio da partida.
pub const AHEAD: Duration = Duration::from_secs(10);

const MAX_ID: usize = 200;
const MAX_TITLE: usize = 64;
const MAX_HASH: usize = 128;
/// O jogo não mostra mais do que isto.
const ROOMS_SHOWN: usize = 100;
const MAX_FRIENDS: usize = 200;
const MAX_INBOX: usize = 50;
const INBOX_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
/// Por quanto tempo um nick que saiu ainda é achado por "adicionar amigo", e por quanto tempo uma amizade espera a volta.
const KNOWN_TTL: Duration = Duration::from_secs(24 * 3600);
const FRIEND_TTL: Duration = Duration::from_secs(90 * 24 * 3600);
const MAX_KNOWN: usize = 50_000;

/// Código e mensagem (sem acento: a fonte do jogo é ASCII).
pub type Failure = (&'static str, &'static str);

/// Pedidos demais. O HTTP responde 429.
pub const RATE: &str = "rate";
/// Sessões demais. O HTTP responde 503.
pub const FULL: &str = "full_server";

const INVALID: Failure = ("invalid", "Valores fora dos limites.");
const NO_ROOM: Failure = ("room", "Voce nao esta numa sala.");
const NOT_FOUND: Failure = ("room", "Sala nao encontrada.");

#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// Sessão que não manda nada por este tempo acaba.
    pub session_ttl: Duration,
    /// Sala sem ninguém entrar, sair, ficar pronto ou jogar por este tempo fecha.
    pub room_ttl: Duration,
    /// Pedidos por segundo de cada sessão. 0 = sem limite.
    pub session_rate: f64,
    pub max_sessions: usize,
    /// 0 = sem limite.
    pub sessions_per_ip: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            session_ttl: Duration::from_secs(90),
            room_ttl: Duration::from_secs(30 * 60),
            session_rate: 5.0,
            max_sessions: 5000,
            sessions_per_ip: 20,
        }
    }
}

/// Balde de fichas: `rate` por segundo, com folga de quatro segundos.
#[derive(Debug, Clone, Copy)]
pub struct Bucket {
    left: f64,
    at: Instant,
}

impl Bucket {
    const BURST: f64 = 4.0;

    pub fn new(rate: f64, now: Instant) -> Self {
        Self { left: rate * Self::BURST, at: now }
    }

    pub fn take(&mut self, rate: f64, now: Instant) -> bool {
        if rate <= 0.0 {
            return true;
        }
        self.left = (self.left + now.saturating_duration_since(self.at).as_secs_f64() * rate).min(rate * Self::BURST);
        self.at = self.at.max(now);
        let ok = self.left >= 1.0;
        if ok {
            self.left -= 1.0;
        }
        ok
    }

    /// Cheio de novo: esquecer este balde não muda nada.
    pub fn idle(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at).as_secs_f64() >= Self::BURST
    }
}

struct Player {
    nick: String,
    identity: Option<Identity>,
    ip: IpAddr,
    seen: Instant,
    bucket: Bucket,
    room: Option<String>,
}

/// Um jogador na partida. Continua aqui depois de sair, para o outro ver o fim.
struct Seat {
    token: String,
    nick: String,
    state: RivalState,
}

struct Game {
    id: u64,
    start: Instant,
    seats: Vec<Seat>,
}

impl Game {
    fn over(&self) -> bool {
        self.seats.iter().all(|s| s.state.status != RivalStatus::Playing)
    }

    fn rival_of(&self, token: &str) -> Option<&Seat> {
        // Quem saiu e voltou para a sala não está mais nesta partida.
        let here = self.seats.iter().any(|s| s.token == token && s.state.status != RivalStatus::Left);
        here.then(|| self.seats.iter().find(|s| s.token != token)).flatten()
    }
}

/// O que a sala tem além do que todos veem. `seats` = tokens na ordem de `Room::players`.
struct Table {
    room: Room,
    seats: Vec<String>,
    game: Option<Game>,
    active: Instant,
}

impl Table {
    /// Partida acabada: a sala volta a esperar os dois prontos.
    fn settle(&mut self) {
        if self.room.playing && self.game.as_ref().is_some_and(Game::over) {
            self.room.playing = false;
            self.room.ready.fill(false);
        }
    }
}

struct Item {
    from: i64,
    pending: Pending,
    at: Instant,
}

/// Uma identidade que passou por aqui.
struct Known {
    nick: String,
    seen: Instant,
}

#[derive(Default)]
pub struct Lobby {
    limits: Limits,
    players: HashMap<String, Player>,
    /// Sessão viva de cada id e de cada nick (minúsculo).
    by_id: HashMap<i64, String>,
    by_nick: HashMap<String, String>,
    tables: HashMap<String, Table>,
    games: u64,
    known: HashMap<i64, Known>,
    /// Sempre nos dois sentidos.
    friends: HashMap<i64, BTreeSet<i64>>,
    /// Por destinatário.
    inbox: HashMap<i64, Vec<Item>>,
    guests: u64,
    items: u64,
}

fn failure((code, message): Failure) -> Value {
    json!({ "ok": false, "error": { "code": code, "message": message, "v": VERSION } })
}

/// Bytes imprevisíveis, do sistema.
#[cfg(unix)]
fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    use std::io::Read;
    let mut out = [0; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut out)?;
    Ok(out)
}

/// Fora do Unix o servidor é só para desenvolvimento: basta não repetir.
#[cfg(not(unix))]
fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    use std::hash::{BuildHasher, Hasher, RandomState};
    Ok(std::array::from_fn(|_| RandomState::new().build_hasher().finish() as u8))
}

fn secret<const N: usize>() -> Result<[u8; N], Failure> {
    random().map_err(|e| {
        eprintln!("[lobby] sem números aleatórios do sistema: {e}");
        (FULL, "Servidor indisponivel.")
    })
}

/// Identidade que dá para mostrar, ou nada.
fn valid(mut i: Identity) -> Option<Identity> {
    clean(&mut i.nick, MAX_NICK);
    (i.id > 0 && !i.nick.is_empty()).then_some(i)
}

fn check_spec(mut s: RoomSpec) -> Result<RoomSpec, Failure> {
    let id = &s.target.id;
    if id.trim().is_empty() || id.len() > MAX_ID || s.hash.is_empty() || s.hash.len() > MAX_HASH {
        return Err(INVALID);
    }
    clean(&mut s.target.title, MAX_TITLE);
    Ok(s)
}

/// `played` = tempo desde o começo da partida (`None` = ainda na contagem); `before` = o último placar aceito.
fn check_progress(p: &Progress, before: &Progress, played: Option<Duration>) -> Result<(), Failure> {
    let limit = (played.unwrap_or_default() + AHEAD).as_millis();
    let sane = (-MAX_SCORE..=MAX_SCORE).contains(&p.score)
        && (0.0..=100.0).contains(&p.accuracy)
        && p.combo <= MAX_COUNT
        && p.misses <= MAX_COUNT
        && p.ms <= MAX_MS
        && u128::from(p.ms) <= limit;
    // Erros não somem, e ninguém termina antes de começar.
    if sane && p.misses >= before.misses && (played.is_some() || !p.done) { Ok(()) } else { Err(INVALID) }
}

impl Lobby {
    pub fn new(limits: Limits) -> Self {
        Self { limits, ..Self::default() }
    }

    /// Do texto do pedido à resposta inteira. A versão é conferida antes do resto: noutro protocolo o pedido pode ter outro
    /// formato, e o jogador precisa saber que é isso, não um "pedido inválido".
    pub fn answer(&mut self, text: &[u8], ip: IpAddr, now: Instant) -> Value {
        let body: Value = serde_json::from_slice(text).unwrap_or_default();
        match body["v"].as_u64() {
            Some(v) if v == u64::from(VERSION) => {}
            Some(_) => return failure(("version", "Versao do protocolo diferente da deste servidor.")),
            None => return failure(("request", "Pedido invalido.")),
        }
        match serde_json::from_value(body).map_err(|_| ("request", "Pedido invalido.")).and_then(|e| self.handle(e, ip, now)) {
            Ok(data) => json!({ "ok": true, "data": data }),
            Err(e) => failure(e),
        }
    }

    pub fn handle(&mut self, e: Envelope, ip: IpAddr, now: Instant) -> Result<Value, Failure> {
        if let Request::Hello { identity } = e.request {
            return self.hello(e.token, identity, ip, now);
        }
        let token = e.token.filter(|t| self.alive(t, now)).ok_or(("auth", "Sessao desconhecida."))?;
        let rate = self.limits.session_rate;
        let p = self.players.get_mut(&token).ok_or(("auth", "Sessao desconhecida."))?;
        // Conta como sinal de vida mesmo recusado: excesso de pedidos não derruba a partida.
        p.seen = now;
        if !p.bucket.take(rate, now) {
            return Err((RATE, "Muitos pedidos."));
        }
        let (nick, me, room) = (p.nick.clone(), p.identity.as_ref().map(|i| i.id), p.room.clone());
        let account = me.ok_or(("guest", "Convidados nao tem amigos: use a identidade do Newgrounds."));
        match e.request {
            Request::Hello { .. } => {}
            Request::Sync => return Ok(json!(self.snapshot(&token, me, room.as_deref(), now))),
            Request::Create { room: spec } => return self.create(&token, nick, check_spec(spec)?, now),
            Request::Lookup { code } => return self.find(&code).map(|t| json!(t.room)),
            Request::Join { code, hash } => self.join(&token, nick, &code, &hash, now)?,
            Request::Leave => self.leave(&token, now),
            Request::Ready { on } => self.ready(&token, room, on, now)?,
            Request::Report { game, progress } => return self.report(&token, room, game, progress, now).map(|r| json!(r)),
            Request::Invite { friend } => {
                self.deliver(account?, friend, nick, PendingKind::Invite { code: room.ok_or(NO_ROOM)? }, now)?;
            }
            Request::Challenge { friend, spec, score } => {
                if !(-MAX_SCORE..=MAX_SCORE).contains(&score) {
                    return Err(INVALID);
                }
                self.deliver(account?, friend, nick, PendingKind::Challenge { spec: check_spec(spec)?, score }, now)?;
            }
            Request::AddFriend { nick: other } => self.add_friend(account?, nick, &other, now)?,
            Request::Answer { id, accept } => self.reply(account?, id, accept)?,
        }
        Ok(json!({}))
    }

    // ------------------------------------------------------------ sessões

    fn alive(&self, token: &str, now: Instant) -> bool {
        self.players.get(token).is_some_and(|p| now.saturating_duration_since(p.seen) <= self.limits.session_ttl)
    }

    /// Com o token de uma sessão viva, continua nela (e na sala): é como o jogo volta de uma queda de rede sem perder o
    /// próprio nick. Sem ele, um nick ou id em uso não é entregue: o jogador entra como convidado.
    fn hello(&mut self, token: Option<String>, identity: Option<Identity>, ip: IpAddr, now: Instant) -> Result<Value, Failure> {
        let old = token.filter(|t| self.alive(t, now));
        let identity = identity.and_then(valid).filter(|i| self.claim(i, old.as_deref(), now));
        if let Some(t) = old {
            if let Some(p) = self.players.get_mut(&t).filter(|p| p.identity == identity) {
                p.seen = now;
                return Ok(json!(Welcome { v: VERSION, nick: p.nick.clone(), newgrounds: identity.is_some(), token: t }));
            }
            self.end(&t, now);
        }
        if self.players.len() >= self.limits.max_sessions {
            return Err((FULL, "Servidor cheio. Tente mais tarde."));
        }
        let cap = self.limits.sessions_per_ip;
        if cap > 0 && self.players.values().filter(|p| p.ip == ip).count() >= cap {
            return Err((RATE, "Muitas sessoes deste endereco."));
        }
        let token: String = secret::<16>()?.iter().map(|b| format!("{b:02x}")).collect();
        let nick = match &identity {
            Some(i) => {
                self.by_id.insert(i.id, token.clone());
                self.by_nick.insert(i.nick.to_lowercase(), token.clone());
                self.known.insert(i.id, Known { nick: i.nick.clone(), seen: now });
                i.nick.clone()
            }
            None => {
                self.guests += 1;
                format!("Convidado-{}", self.guests)
            }
        };
        let newgrounds = identity.is_some();
        let bucket = Bucket::new(self.limits.session_rate, now);
        self.players.insert(token.clone(), Player { nick: nick.clone(), identity, ip, seen: now, bucket, room: None });
        Ok(json!(Welcome { v: VERSION, token, nick, newgrounds }))
    }

    /// Esta identidade está livre para a sessão `mine`?
    fn claim(&mut self, i: &Identity, mine: Option<&str>, now: Instant) -> bool {
        // "Convidado-3" é o nome que o servidor dá.
        if i.nick.to_lowercase().starts_with("convidado-") || (self.known.len() >= MAX_KNOWN && !self.known.contains_key(&i.id)) {
            return false;
        }
        let holders = [self.by_id.get(&i.id), self.by_nick.get(&i.nick.to_lowercase())].map(Option::<&String>::cloned);
        for t in holders.into_iter().flatten().filter(|t| Some(t.as_str()) != mine) {
            if self.alive(&t, now) {
                return false;
            }
            self.end(&t, now);
        }
        true
    }

    fn end(&mut self, token: &str, now: Instant) {
        self.leave(token, now);
        let Some(i) = self.players.remove(token).and_then(|p| p.identity) else { return };
        self.by_id.retain(|_, t| t != token);
        self.by_nick.retain(|_, t| t != token);
        if let Some(k) = self.known.get_mut(&i.id) {
            k.seen = now;
        }
    }

    /// Joga fora o que venceu. Chame de tempos em tempos: nada disto depende de alguém fazer um pedido.
    pub fn sweep(&mut self, now: Instant) {
        let gone: Vec<String> = self.players.keys().filter(|t| !self.alive(t, now)).cloned().collect();
        for t in gone {
            self.end(&t, now);
        }
        let ttl = self.limits.room_ttl;
        let idle: Vec<String> =
            self.tables.iter().filter(|(_, t)| now.saturating_duration_since(t.active) > ttl).map(|(c, _)| c.clone()).collect();
        for code in idle {
            for token in self.tables.remove(&code).map(|t| t.seats).unwrap_or_default() {
                if let Some(p) = self.players.get_mut(&token) {
                    p.room = None;
                }
            }
        }
        let tables = &self.tables;
        self.inbox.retain(|_, items| {
            items.retain(|i| now.saturating_duration_since(i.at) <= INBOX_TTL && open(&i.pending.kind, tables));
            !items.is_empty()
        });
        let (by_id, friends, inbox) = (&self.by_id, &self.friends, &self.inbox);
        let mut lost = Vec::new();
        self.known.retain(|id, k| {
            let ttl = if friends.contains_key(id) || inbox.contains_key(id) { FRIEND_TTL } else { KNOWN_TTL };
            let keep = by_id.contains_key(id) || now.saturating_duration_since(k.seen) <= ttl;
            if !keep {
                lost.push(*id);
            }
            keep
        });
        for id in lost {
            self.inbox.remove(&id);
            for other in self.friends.remove(&id).unwrap_or_default() {
                if let Some(s) = self.friends.get_mut(&other) {
                    s.remove(&id);
                    if s.is_empty() {
                        self.friends.remove(&other);
                    }
                }
            }
        }
    }

    /// Sessões e salas agora.
    pub fn size(&self) -> (usize, usize) {
        (self.players.len(), self.tables.len())
    }

    // ------------------------------------------------------------ salas

    fn find(&self, code: &str) -> Result<&Table, Failure> {
        parse_code(code).and_then(|c| self.tables.get(&c)).ok_or(NOT_FOUND)
    }

    fn enter(&mut self, token: &str, code: String) {
        if let Some(p) = self.players.get_mut(token) {
            p.room = Some(code);
        }
    }

    fn create(&mut self, token: &str, nick: String, spec: RoomSpec, now: Instant) -> Result<Value, Failure> {
        let code = loop {
            let code: String = secret::<CODE_LEN>()?.iter().filter_map(|b| CODE_CHARS.chars().nth(usize::from(*b) % CODE_CHARS.len())).collect();
            if !self.tables.contains_key(&code) {
                break code;
            }
        };
        self.leave(token, now);
        let room = Room { code: code.clone(), host: nick.clone(), spec, players: vec![nick], slots: 2, ready: vec![false], playing: false };
        let answer = json!(room);
        self.tables.insert(code.clone(), Table { room, seats: vec![token.into()], game: None, active: now });
        self.enter(token, code);
        Ok(answer)
    }

    fn join(&mut self, token: &str, nick: String, code: &str, hash: &str, now: Instant) -> Result<(), Failure> {
        let room = &self.find(code)?.room;
        if room.spec.hash != hash {
            return Err(("hash", "Os arquivos da musica sao diferentes."));
        }
        if room.free() == 0 {
            return Err(("full", "Esta sala ja esta cheia."));
        }
        if room.playing {
            return Err(("playing", "A partida desta sala ja comecou."));
        }
        let code = room.code.clone();
        self.leave(token, now);
        // `leave` pode ter fechado a própria sala, se era a mesma.
        let t = self.tables.get_mut(&code).ok_or(NOT_FOUND)?;
        t.room.players.push(nick);
        t.room.ready.push(false);
        t.seats.push(token.into());
        t.active = now;
        let me = self.players.get(token).and_then(|p| p.identity.as_ref()).map(|i| i.id);
        if let Some(items) = me.and_then(|id| self.inbox.get_mut(&id)) {
            items.retain(|i| i.pending.kind != PendingKind::Invite { code: code.clone() });
        }
        self.enter(token, code);
        Ok(())
    }

    fn ready(&mut self, token: &str, room: Option<String>, on: bool, now: Instant) -> Result<(), Failure> {
        let t = room.and_then(|c| self.tables.get_mut(&c)).ok_or(NO_ROOM)?;
        t.room.spec.playable().map_err(|why| ("mode", why))?;
        if t.room.playing {
            return Err(("playing", "O rival ainda esta tocando a ultima partida."));
        }
        let at = t.seats.iter().position(|s| s == token).ok_or(NO_ROOM)?;
        if let Some(r) = t.room.ready.get_mut(at) {
            *r = on;
        }
        t.active = now;
        if t.room.free() == 0 && t.room.ready.iter().all(|r| *r) {
            self.games += 1;
            let seats = t.seats.iter().zip(&t.room.players);
            t.game = Some(Game {
                id: self.games,
                start: now + COUNTDOWN,
                seats: seats.map(|(t, n)| Seat { token: t.clone(), nick: n.clone(), state: RivalState::default() }).collect(),
            });
            t.room.playing = true;
        }
        Ok(())
    }

    /// Guarda o placar de quem mandou e devolve o do outro.
    fn report(&mut self, token: &str, room: Option<String>, id: u64, p: Progress, now: Instant) -> Result<RivalState, Failure> {
        const GONE: Failure = ("game", "Esta partida ja acabou.");
        let t = room.and_then(|c| self.tables.get_mut(&c)).ok_or(GONE)?;
        let game = t.game.as_mut().filter(|g| g.id == id).ok_or(GONE)?;
        let played = now.checked_duration_since(game.start);
        let mine = game.seats.iter_mut().find(|s| s.token == token).ok_or(GONE)?;
        let before = mine.state.progress;
        // O placar final não muda mais, e um envio que se atrasou no caminho não desfaz o mais novo.
        if mine.state.status == RivalStatus::Playing && (p.done || p.ms >= before.ms) {
            check_progress(&p, &before, played)?;
            let status = if p.done { RivalStatus::Done } else { RivalStatus::Playing };
            mine.state = RivalState { status, progress: p }.cleaned();
        }
        let rival = game.rival_of(token).map(|s| s.state).ok_or(GONE)?;
        t.active = now;
        t.settle();
        Ok(rival)
    }

    /// Sai da sala; a sala vazia fecha.
    fn leave(&mut self, token: &str, now: Instant) {
        let Some(code) = self.players.get_mut(token).and_then(|p| p.room.take()) else { return };
        let Some(t) = self.tables.get_mut(&code) else { return };
        if let Some(i) = t.seats.iter().position(|s| s == token) {
            t.seats.remove(i);
            if i < t.room.players.len() {
                t.room.players.remove(i);
            }
            if i < t.room.ready.len() {
                t.room.ready.remove(i);
            }
        }
        // Sair no meio (ou na contagem) dá a vitória a quem ficou.
        let seat = t.game.as_mut().and_then(|g| g.seats.iter_mut().find(|s| s.token == token));
        if let Some(s) = seat.filter(|s| s.state.status == RivalStatus::Playing) {
            s.state.status = RivalStatus::Left;
        }
        t.active = now;
        match t.room.players.first() {
            Some(next) => {
                t.room.host.clone_from(next);
                t.settle();
            }
            None => drop(self.tables.remove(&code)),
        }
    }

    // ------------------------------------------------------------ amigos

    fn add_friend(&mut self, me: i64, nick: String, other: &str, now: Instant) -> Result<(), Failure> {
        let other = other.trim().to_lowercase();
        let live = self.by_nick.get(&other).and_then(|t| self.players.get(t)?.identity.as_ref()).map(|i| i.id);
        let to = live.or_else(|| self.known.iter().find(|(_, k)| k.nick.to_lowercase() == other).map(|(id, _)| *id));
        let to = to.filter(|id| *id != me).ok_or(("nick", "Ninguem com esse nick passou por aqui."))?;
        if self.are_friends(me, to) {
            return Err(("friend", "Voces ja sao amigos."));
        }
        self.put(me, to, nick, PendingKind::Friend, now)
    }

    fn are_friends(&self, a: i64, b: i64) -> bool {
        self.friends.get(&a).is_some_and(|s| s.contains(&b))
    }

    fn reply(&mut self, me: i64, id: u64, accept: bool) -> Result<(), Failure> {
        const NONE: Failure = ("item", "Pedido nao encontrado.");
        let items = self.inbox.get_mut(&me).ok_or(NONE)?;
        let at = items.iter().position(|i| i.pending.id == id).ok_or(NONE)?;
        let item = items.remove(at);
        if accept && item.pending.kind == PendingKind::Friend {
            if [me, item.from].iter().any(|p| self.friends.get(p).is_some_and(|s| s.len() >= MAX_FRIENDS)) {
                return Err(("limit", "Lista de amigos cheia."));
            }
            self.friends.entry(me).or_default().insert(item.from);
            self.friends.entry(item.from).or_default().insert(me);
        }
        Ok(())
    }

    fn deliver(&mut self, me: i64, friend: u64, from: String, kind: PendingKind, now: Instant) -> Result<(), Failure> {
        let to = i64::try_from(friend).ok().filter(|f| self.are_friends(me, *f));
        self.put(me, to.ok_or(("friend", "Voces ainda nao sao amigos."))?, from, kind, now)
    }

    fn put(&mut self, me: i64, to: i64, from: String, kind: PendingKind, now: Instant) -> Result<(), Failure> {
        let items = self.inbox.entry(to).or_default();
        if items.iter().any(|i| i.from == me && i.pending.kind == kind) {
            return Ok(());
        }
        if items.len() >= MAX_INBOX {
            return Err(("limit", "A caixa de entrada desse jogador esta cheia."));
        }
        self.items += 1;
        items.push(Item { from: me, pending: Pending { id: self.items, from, kind }, at: now });
        Ok(())
    }

    // ------------------------------------------------------------ o que o jogador vê

    fn snapshot(&self, token: &str, me: Option<i64>, room: Option<&str>, now: Instant) -> Snapshot {
        let mut open_rooms: Vec<&Table> = self.tables.values().filter(|t| t.room.spec.public).collect();
        // Com lugar primeiro, depois as mais movimentadas.
        open_rooms.sort_by(|a, b| (a.room.free() == 0).cmp(&(b.room.free() == 0)).then(b.active.cmp(&a.active)));
        let mut rooms: Vec<Room> = open_rooms.into_iter().take(ROOMS_SHOWN).map(|t| t.room.clone()).collect();
        rooms.sort_by(|a, b| a.code.cmp(&b.code));
        let friend = |id: &i64| {
            let here = self.by_id.get(id).and_then(|t| self.players.get(t));
            let status = here.map_or(Presence::Offline, |p| if p.room.is_some() { Presence::Room } else { Presence::Online });
            let nick = self.known.get(id).map(|k| k.nick.clone()).unwrap_or_default();
            Friend { id: id.unsigned_abs(), nick, status, avatar: String::new() }
        };
        let table = room.and_then(|c| self.tables.get(c));
        let game = table.and_then(|t| t.game.as_ref()).and_then(|g| {
            let rival = g.rival_of(token)?;
            let left = g.start.saturating_duration_since(now).as_millis() as i64;
            let past = now.saturating_duration_since(g.start).as_millis() as i64;
            Some(GameInfo { id: g.id, starts_in_ms: left - past, rival: rival.nick.clone(), state: rival.state })
        });
        let inbox = me.and_then(|m| self.inbox.get(&m)).into_iter().flatten().map(|i| &i.pending);
        Snapshot {
            rooms,
            friends: me.and_then(|m| self.friends.get(&m)).into_iter().flatten().map(friend).collect(),
            inbox: inbox.filter(|p| open(&p.kind, &self.tables)).cloned().collect(),
            room: table.map(|t| t.room.clone()),
            seat: table.and_then(|t| t.seats.iter().position(|s| s == token)),
            game,
        }
    }
}

/// Convite de sala fechada não vale mais.
fn open(kind: &PendingKind, tables: &HashMap<String, Table>) -> bool {
    !matches!(kind, PendingKind::Invite { code } if !tables.contains_key(code))
}
