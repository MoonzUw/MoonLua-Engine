//! HTTP/1.1 mínimo, para ficar atrás de um proxy: uma resposta por conexão, tamanhos e tempo limitados, limite por IP.

use super::config::Config;
use super::lobby::{Bucket, Lobby, FULL, RATE};
use moonlua_engine::online::protocol::VERSION;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub const MAX_BODY: usize = 16 * 1024;
const MAX_HEAD: usize = 8 * 1024;
/// Para o pedido inteiro chegar, e para a resposta sair.
const DEADLINE: Duration = Duration::from_secs(5);
/// Conexões atendidas ao mesmo tempo; as outras são fechadas na hora.
const MAX_CONNECTIONS: usize = 256;
const MAX_IPS: usize = 100_000;
const SWEEP_EVERY: Duration = Duration::from_secs(5);
/// Quanto esperar os pedidos em andamento ao encerrar.
const DRAIN: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(100);

struct State {
    cfg: Config,
    lobby: Mutex<Lobby>,
    ips: Mutex<HashMap<IpAddr, Bucket>>,
    connections: AtomicUsize,
    stopping: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Atende até `stop` dizer que sim; então para de aceitar, termina os pedidos em andamento e volta.
pub fn serve(listener: TcpListener, cfg: Config, stop: &dyn Fn() -> bool) -> io::Result<()> {
    let addr = listener.local_addr()?;
    let state = Arc::new(State {
        lobby: Mutex::new(Lobby::new(cfg.limits.clone())),
        cfg,
        ips: Mutex::default(),
        connections: AtomicUsize::new(0),
        stopping: AtomicBool::new(false),
    });
    let theirs = state.clone();
    let acceptor = std::thread::Builder::new().name("accept".into()).spawn(move || accept(&listener, &theirs))?;
    let mut next = Instant::now() + SWEEP_EVERY;
    while !stop() {
        if acceptor.is_finished() {
            return Err(io::Error::other("a thread que aceita conexões parou"));
        }
        std::thread::sleep(POLL);
        let now = Instant::now();
        if now >= next {
            lock(&state.lobby).sweep(now);
            lock(&state.ips).retain(|_, b| !b.idle(now));
            next = now + SWEEP_EVERY;
        }
    }
    state.stopping.store(true, Ordering::SeqCst);
    // `accept` está parado esperando alguém: esta conexão o acorda.
    let ip = match addr.ip() {
        ip if !ip.is_unspecified() => ip,
        IpAddr::V4(_) => IpAddr::from([127, 0, 0, 1]),
        IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
    };
    if TcpStream::connect_timeout(&SocketAddr::new(ip, addr.port()), Duration::from_secs(1)).is_ok() {
        let _ = acceptor.join();
    }
    let end = Instant::now() + DRAIN;
    while state.connections.load(Ordering::SeqCst) > 0 && Instant::now() < end {
        std::thread::sleep(POLL / 10);
    }
    let (sessions, rooms) = lock(&state.lobby).size();
    println!("[lobby] encerrado ({sessions} sessoes e {rooms} salas abertas)");
    Ok(())
}

/// Devolve a vaga mesmo se a thread cair.
struct Slot(Arc<State>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept(listener: &TcpListener, state: &Arc<State>) {
    loop {
        let conn = listener.accept();
        if state.stopping.load(Ordering::SeqCst) {
            return;
        }
        let (stream, peer) = match conn {
            Ok(c) => c,
            Err(e) => {
                // Sem descritores livres, por exemplo: insistir na hora só gastaria CPU.
                eprintln!("[lobby] accept: {e}");
                std::thread::sleep(POLL);
                continue;
            }
        };
        state.connections.fetch_add(1, Ordering::SeqCst);
        let slot = Slot(state.clone());
        if state.connections.load(Ordering::SeqCst) > MAX_CONNECTIONS {
            continue;
        }
        let spawned = std::thread::Builder::new().name("pedido".into()).spawn(move || {
            // Quem desligou no meio não interessa ao log.
            let _ = connection(&slot.0, stream, peer.ip());
        });
        if let Err(e) = spawned {
            eprintln!("[lobby] sem thread para o pedido: {e}");
        }
    }
}

struct Reply {
    status: u16,
    retry: Option<u32>,
    body: Value,
}

impl Reply {
    fn error(status: u16, message: &str) -> Self {
        Self { status, retry: None, body: json!({ "ok": false, "error": { "code": "http", "message": message, "v": VERSION } }) }
    }

    fn limited() -> Self {
        Self { retry: Some(2), ..Self::error(429, "Muitos pedidos.") }
    }

    /// Recusas do lobby vão com 200 (o jogo lê o motivo no JSON), menos as que pedem para esperar.
    fn lobby(body: Value) -> Self {
        let (status, retry) = match body["error"]["code"].as_str() {
            Some(RATE) => (429, Some(2)),
            Some(FULL) => (503, Some(60)),
            _ => (200, None),
        };
        Self { status, retry, body }
    }

    fn write(&self, out: &mut TcpStream) -> io::Result<()> {
        let reason = match self.status {
            200 => "OK",
            404 => "Not Found",
            405 => "Method Not Allowed",
            408 => "Request Timeout",
            411 => "Length Required",
            413 => "Content Too Large",
            429 => "Too Many Requests",
            431 => "Request Header Fields Too Large",
            503 => "Service Unavailable",
            _ => "Bad Request",
        };
        let body = self.body.to_string();
        let retry = self.retry.map(|s| format!("Retry-After: {s}\r\n")).unwrap_or_default();
        let head = format!(
            "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{retry}Connection: close\r\n\r\n",
            self.status,
            body.len()
        );
        out.write_all((head + &body).as_bytes())
    }
}

/// Lê com um prazo para tudo, não por pedaço: mandar um byte por vez não segura a conexão.
struct Input {
    stream: TcpStream,
    until: Instant,
    buf: Vec<u8>,
}

impl Input {
    /// `false` = o outro lado terminou de mandar.
    fn more(&mut self) -> io::Result<bool> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut chunk = [0; 4096];
        match self.stream.read(&mut chunk) {
            Ok(n) => {
                self.buf.extend_from_slice(&chunk[..n]);
                Ok(n > 0)
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(true),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Err(ErrorKind::TimedOut.into()),
            Err(e) => Err(e),
        }
    }
}

fn connection(state: &State, stream: TcpStream, peer: IpAddr) -> io::Result<()> {
    stream.set_write_timeout(Some(DEADLINE))?;
    let mut input = Input { stream, until: Instant::now() + DEADLINE, buf: Vec::new() };
    let reply = match request(state, &mut input, peer) {
        Ok(r) => r,
        Err(e) if e.kind() == ErrorKind::TimedOut => Reply::error(408, "O pedido demorou demais."),
        Err(e) => return Err(e),
    };
    reply.write(&mut input.stream)?;
    if matches!(reply.status, 200) {
        return Ok(());
    }
    // Fechar com dados por ler faria o sistema descartar a resposta: lê (e joga fora) um pouco antes.
    input.stream.shutdown(Shutdown::Write)?;
    input.until = Instant::now() + Duration::from_secs(1);
    let mut room = 8 * MAX_BODY;
    while room > 0 && input.more()? {
        room = room.saturating_sub(input.buf.len());
        input.buf.clear();
    }
    Ok(())
}

fn request(state: &State, input: &mut Input, peer: IpAddr) -> io::Result<Reply> {
    let end = loop {
        if let Some(i) = input.buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if input.buf.len() > MAX_HEAD {
            return Ok(Reply::error(431, "Cabecalhos grandes demais."));
        }
        if !input.more()? {
            return Err(ErrorKind::UnexpectedEof.into());
        }
    };
    let head = String::from_utf8_lossy(&input.buf[..end]).into_owned();
    input.buf.drain(..end + 4);
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, path) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
    let headers: Vec<(&str, &str)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k, v.trim())).collect();
    let header = |name: &'static str| headers.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| *v);

    if method == "GET" {
        return Ok(if path.split('?').next() == Some("/health") {
            Reply { status: 200, retry: None, body: json!({ "status": "ok", "protocol": VERSION }) }
        } else {
            Reply::error(404, "Nada aqui.")
        });
    }
    let ip = network(client_ip(peer, header("x-forwarded-for"), &state.cfg.trusted));
    if !allow(state, ip) {
        return Ok(Reply::limited());
    }
    if method != "POST" {
        return Ok(Reply::error(405, "Use POST."));
    }
    if header("transfer-encoding").next().is_some() {
        return Ok(Reply::error(411, "Mande o Content-Length."));
    }
    let mut lengths = header("content-length").map(|v| v.bytes().all(|b| b.is_ascii_digit()).then(|| v.parse::<usize>().unwrap_or(usize::MAX)));
    let length = match (lengths.next(), lengths.next()) {
        (Some(Some(n)), None) if n <= MAX_BODY => n,
        (Some(Some(_)), None) => return Ok(Reply::error(413, "Pedido grande demais.")),
        (None, _) => return Ok(Reply::error(411, "Mande o Content-Length.")),
        _ => return Ok(Reply::error(400, "Content-Length invalido.")),
    };
    while input.buf.len() < length {
        if !input.more()? {
            return Err(ErrorKind::UnexpectedEof.into());
        }
    }
    let text = form_value(&input.buf[..length]).unwrap_or_default();
    Ok(Reply::lobby(lock(&state.lobby).answer(&text, ip, Instant::now())))
}

/// De quem é o pedido. O `X-Forwarded-For` só vale vindo de um proxy confiável, e lido da direita para a esquerda: o que
/// está antes do primeiro endereço não confiável foi escrito pelo próprio cliente.
pub fn client_ip<'a>(peer: IpAddr, forwarded: impl Iterator<Item = &'a str>, trusted: &[IpAddr]) -> IpAddr {
    let peer = peer.to_canonical();
    if !trusted.contains(&peer) {
        return peer;
    }
    let hops: Vec<&str> = forwarded.flat_map(|v| v.split(',')).map(str::trim).collect();
    let mut last = peer;
    for hop in hops.into_iter().rev() {
        let ip = hop.parse::<IpAddr>().or_else(|_| hop.parse::<SocketAddr>().map(|a| a.ip()));
        let Ok(ip) = ip else { return last };
        last = ip.to_canonical();
        if !trusted.contains(&last) {
            return last;
        }
    }
    last
}

/// Um cliente IPv6 costuma ter um /64 inteiro: conta como um só.
fn network(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => Ipv6Addr::from(u128::from(v6) & !u128::from(u64::MAX)).into(),
        v4 => v4,
    }
}

fn allow(state: &State, ip: IpAddr) -> bool {
    let (rate, now) = (state.cfg.ip_rate, Instant::now());
    if rate <= 0.0 {
        return true;
    }
    let mut ips = lock(&state.ips);
    if ips.len() >= MAX_IPS && !ips.contains_key(&ip) {
        return false;
    }
    ips.entry(ip).or_insert_with(|| Bucket::new(rate, now)).take(rate, now)
}

/// O campo `request` do formulário.
fn form_value(body: &[u8]) -> Option<Vec<u8>> {
    let raw = body.strip_prefix(b"request=")?;
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while let Some(b) = raw.get(i) {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                out.push(u8::from_str_radix(std::str::from_utf8(raw.get(i + 1..i + 3)?).ok()?, 16).ok()?);
                i += 2;
            }
            b => out.push(*b),
        }
        i += 1;
    }
    Some(out)
}
