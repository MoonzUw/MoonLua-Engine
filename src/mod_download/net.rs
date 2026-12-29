//! HTTP atrás de um trait, com um cliente nativo ([`ureq`]) como implementação padrão. Nenhum programa externo.
//!
//! O TLS é o `rustls` com o `ring`, que compila só com um compilador C (o mesmo que o `mlua` já exige), inclusive para
//! `x86_64-pc-windows-gnu` e `-msvc`. Os certificados aceitos são os do sistema operacional.
//!
//! O pedido bloqueia numa thread própria, que manda o corpo em pedaços: assim há progresso, limite de tamanho e
//! cancelamento na hora. Quem chama espera na thread da [`super::Task`].

use super::{api, Cancel, DlError, Result};
use std::io::{self, Read};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::time::Duration;
use ureq::http::{HeaderMap, Response};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Body};

/// Maior resposta da API aceita.
const MAX_JSON: usize = 8 * 1024 * 1024;
/// Corpo de erro guardado para achar a mensagem da API.
const MAX_ERROR_BODY: usize = 64 * 1024;
/// Espera depois de um 429 sem `Retry-After`, e a maior aceita.
const DEFAULT_RETRY: u32 = 30;
const MAX_RETRY: u32 = 600;
const MAX_REDIRECTS: u32 = 5;
/// Limite do DNS e, à parte, o da conexão (com o TLS).
const CONNECT: Duration = Duration::from_secs(15);
/// Conexão parada por este tempo = erro, sem limitar downloads longos.
const IDLE: Duration = Duration::from_secs(30);
/// Limite de um POST inteiro.
const POST: Duration = Duration::from_secs(30);
/// Intervalo para olhar o cancelamento.
const POLL: Duration = Duration::from_millis(50);

/// Recebe cada pedaço do corpo e o tamanho total anunciado. Erro aqui interrompe a transferência.
pub type Sink<'a> = &'a mut dyn FnMut(&[u8], Option<u64>) -> Result<()>;

pub trait Http: Send + Sync {
    /// GET seguindo redirecionamentos. Só devolve `Ok` com status 2xx e corpo completo. Pode bloquear: chame de uma
    /// [`super::Task`]. Precisa voltar logo depois do cancelamento.
    fn get(&self, url: &str, cancel: &Cancel, sink: Sink) -> Result<()>;

    /// Como [`get`](Self::get), para uma página feita para navegadores. `head` recebe o `Content-Type` (vazio = não veio) antes do
    /// corpo, e um erro dele interrompe a transferência.
    fn browse(&self, url: &str, cancel: &Cancel, _head: &mut dyn FnMut(&str) -> Result<()>, sink: Sink) -> Result<()> {
        self.get(url, cancel, sink)
    }
}

/// Sites de download só mandam a página completa a quem se apresenta como navegador; a engine continua a dizer que é ela.
const BROWSER: &str =
    concat!("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36 MoonLua-Engine/", env!("CARGO_PKG_VERSION"));

/// Corpo inteiro em memória (respostas da API).
pub fn get_bytes(http: &dyn Http, url: &str, cancel: &Cancel) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    http.get(url, cancel, &mut |chunk, _| collect(&mut body, chunk))?;
    cancel.check()?;
    Ok(body)
}

pub(super) fn collect(body: &mut Vec<u8>, chunk: &[u8]) -> Result<()> {
    if body.len() + chunk.len() > MAX_JSON {
        return Err(DlError::TooBig);
    }
    body.extend_from_slice(chunk);
    Ok(())
}

/// Cliente HTTP do jogo: mods, modo Online e Newgrounds. Reaproveita as conexões abertas.
pub struct HttpClient {
    agent: Agent,
    /// Limite de um POST inteiro.
    post_limit: Duration,
}

/// Nome antigo, de quando o transporte era o programa `curl`.
pub type CurlHttp = HttpClient;

impl Default for HttpClient {
    /// Só `https://`, também nos redirecionamentos.
    fn default() -> Self {
        Self::build(false, IDLE)
    }
}

impl HttpClient {
    /// Aceita `http://` e ignora o proxy do sistema: para um servidor neste computador.
    pub(crate) fn local() -> Self {
        Self::build(true, IDLE)
    }

    fn build(local: bool, idle: Duration) -> Self {
        // O rustls 0.23.48 marcou o `ring` como obsoleto só por não ter criptografia pós-quântica. O `aws-lc-rs`, a
        // alternativa, é bem mais pesado para compilar.
        #[allow(deprecated)]
        let crypto = rustls::crypto::ring::default_provider();
        let tls = TlsConfig::builder()
            // Explícito: sem isto o ureq procura um provedor global, que não existe aqui.
            .unversioned_rustls_crypto_provider(Arc::new(crypto))
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let mut config = Agent::config_builder()
            .tls_config(tls)
            .https_only(!local)
            .http_status_as_error(false)
            .max_redirects(MAX_REDIRECTS)
            .user_agent(concat!("MoonLua-Engine/", env!("CARGO_PKG_VERSION")))
            .timeout_resolve(Some(CONNECT))
            .timeout_connect(Some(CONNECT))
            .timeout_per_read(Some(idle))
            .timeout_per_write(Some(idle));
        if local {
            config = config.proxy(None);
        }
        Self { agent: config.build().into(), post_limit: POST }
    }

    /// Desiste de um POST depois de `limit`.
    pub(crate) fn post_timeout(self, limit: Duration) -> Self {
        Self { post_limit: limit, ..self }
    }

    /// POST de um campo de formulário, sem seguir redirecionamentos.
    pub fn post_form(&self, url: &str, field: &str, value: &str, cancel: &Cancel) -> Result<Vec<u8>> {
        let request = self.agent.post(url).config().max_redirects(0).timeout_global(Some(self.post_limit)).build();
        let (field, value) = (field.to_owned(), value.to_owned());
        let mut body = Vec::new();
        run(move || request.send_form([(field, value)]), cancel, &mut |_| Ok(()), &mut |chunk, _| collect(&mut body, chunk))?;
        Ok(body)
    }
}

impl Http for HttpClient {
    fn get(&self, url: &str, cancel: &Cancel, sink: Sink) -> Result<()> {
        let request = self.agent.get(url);
        run(move || request.call(), cancel, &mut |_| Ok(()), sink)
    }

    fn browse(&self, url: &str, cancel: &Cancel, head: &mut dyn FnMut(&str) -> Result<()>, sink: Sink) -> Result<()> {
        let request = self.agent.get(url).header("User-Agent", BROWSER).header("Accept", "*/*");
        let url = url.to_owned();
        let call = move || {
            let reply = request.call();
            super::diag::response(&url, &reply);
            reply
        };
        run(call, cancel, head, sink)
    }
}

type Reply = std::result::Result<Response<Body>, ureq::Error>;

/// Da thread do pedido para quem espera.
enum Msg {
    /// Resposta 2xx, com o tamanho anunciado. Sempre antes do corpo.
    Start(Option<u64>, String),
    Chunk(Vec<u8>),
    /// Sempre a última.
    End(Result<()>),
}

/// Faz o pedido numa thread à parte: uma conexão parada não segura o cancelamento. Uma thread abandonada termina
/// sozinha no pedaço seguinte ou no limite de tempo.
fn run(request: impl FnOnce() -> Reply + Send + 'static, cancel: &Cancel, head: &mut dyn FnMut(&str) -> Result<()>, sink: Sink) -> Result<()> {
    cancel.check()?;
    let (tx, rx) = mpsc::sync_channel(8);
    std::thread::Builder::new().name("moonlua-http".into()).spawn(move || {
        let end = transfer(request, &tx);
        let _ = tx.send(Msg::End(end));
    })?;
    let mut length = None;
    loop {
        cancel.check()?;
        match rx.recv_timeout(POLL) {
            Ok(Msg::Start(n, kind)) => {
                head(&kind)?;
                length = n;
            }
            Ok(Msg::Chunk(chunk)) => sink(&chunk, length)?,
            Ok(Msg::End(r)) => return r,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(DlError::Worker),
        }
    }
}

fn transfer(request: impl FnOnce() -> Reply, tx: &SyncSender<Msg>) -> Result<()> {
    let (head, body) = request().map_err(net_error)?.into_parts();
    let status = head.status.as_u16();
    let mut body = body.into_reader();
    if !head.status.is_success() {
        if head.status.is_redirection() && head.headers.contains_key("location") {
            return Err(refused_redirect());
        }
        let mut text = Vec::new();
        // O status já é o erro: um corpo cortado só perde a mensagem.
        let _ = body.take(MAX_ERROR_BODY as u64).read_to_end(&mut text);
        return Err(status_error(status, number(&head.headers, "retry-after"), &text));
    }
    // Quem esperava foi embora (cancelou ou recusou o corpo): ninguém lê este resultado.
    let gone = |_| DlError::Cancelled;
    tx.send(Msg::Start(number(&head.headers, "content-length"), number(&head.headers, "content-type").unwrap_or_default())).map_err(gone)?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match body.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => tx.send(Msg::Chunk(buf[..n].to_vec())).map_err(gone)?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(net_error(e.into())),
        }
    }
}

fn number<T: std::str::FromStr>(headers: &HeaderMap, name: &str) -> Option<T> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

fn status_error(status: u16, retry_after: Option<u32>, body: &[u8]) -> DlError {
    match status {
        429 => DlError::RateLimited(retry_after.unwrap_or(DEFAULT_RETRY).clamp(1, MAX_RETRY)),
        s => api::error_message(body).map_or(DlError::Http(s), DlError::Api),
    }
}

fn refused_redirect() -> DlError {
    DlError::Network("redirecionamento recusado".into())
}

fn net_error(e: ureq::Error) -> DlError {
    use ureq::Error as E;
    let msg = match e {
        E::Timeout(_) => return DlError::Timeout,
        E::Io(e) => return io_error(&e),
        E::Rustls(e) => return DlError::Tls(tls_reason(&e)),
        E::Tls(_) | E::Pem(_) | E::TlsRequired => return DlError::Tls("falha na negociacao"),
        E::RequireHttpsOnly(_) | E::TooManyRedirects | E::RedirectFailed => return refused_redirect(),
        E::Protocol(_) | E::LargeResponseHeader(..) => return DlError::BadResponse,
        E::HostNotFound => "sem internet ou DNS fora do ar",
        E::ConnectProxyFailed(_) | E::InvalidProxyUrl => "o proxy nao aceitou a conexao",
        E::BadUri(_) | E::Http(_) => "endereco invalido",
        _ => "a conexao falhou",
    };
    DlError::Network(msg.into())
}

/// Erro de soquete. O `rustls` manda os dele por dentro de um [`io::Error`].
fn io_error(e: &io::Error) -> DlError {
    use io::ErrorKind as K;
    if let Some(tls) = e.get_ref().and_then(|x| x.downcast_ref::<rustls::Error>()) {
        return DlError::Tls(tls_reason(tls));
    }
    let msg = match e.kind() {
        K::TimedOut | K::WouldBlock => return DlError::Timeout,
        K::ConnectionRefused => "o servidor recusou a conexao",
        K::NetworkUnreachable | K::HostUnreachable | K::NetworkDown => "sem internet",
        K::UnexpectedEof | K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe => "a conexao caiu no meio",
        k => return DlError::Network(format!("a conexao falhou ({k})")),
    };
    DlError::Network(msg.into())
}

fn tls_reason(e: &rustls::Error) -> &'static str {
    use rustls::CertificateError as C;
    match e {
        rustls::Error::InvalidCertificate(c) => match c {
            C::Expired | C::ExpiredContext { .. } | C::NotValidYet | C::NotValidYetContext { .. } => {
                "certificado fora da validade; confira a data do computador"
            }
            C::NotValidForName | C::NotValidForNameContext { .. } => "o certificado e de outro endereco",
            C::UnknownIssuer => "certificado de origem desconhecida",
            _ => "certificado invalido",
        },
        _ => "falha na negociacao",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};
    use std::thread::JoinHandle;
    use std::time::Instant;

    /// Lê um pedido inteiro (cabeçalhos e `Content-Length`).
    fn read_request(s: &mut TcpStream) -> String {
        let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
        loop {
            let text = String::from_utf8_lossy(&got).into_owned();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let want = head.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case("content-length"));
                if body.len() >= want.and_then(|(_, v)| v.trim().parse().ok()).unwrap_or(0) {
                    return text;
                }
            }
            match s.read(&mut buf) {
                Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                _ => return text,
            }
        }
    }

    /// Servidor local: cada conexão recebe a próxima resposta. Com `hold`, elas ficam abertas até `Hold` sair de cena.
    /// A thread devolve os pedidos.
    fn serve(replies: &[&str], hold: bool) -> (String, Hold, JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").expect("porta");
        let base = format!("http://{}", l.local_addr().expect("endereço"));
        let replies: Vec<String> = replies.iter().map(|r| r.to_string()).collect();
        let (tx, rx) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (mut seen, mut kept) = (Vec::new(), Vec::new());
            for r in replies {
                let Ok((mut s, _)) = l.accept() else { break };
                seen.push(read_request(&mut s));
                let _ = s.write_all(r.as_bytes());
                if hold {
                    kept.push(s);
                }
            }
            if hold {
                let _ = rx.recv();
            }
            seen
        });
        (base, Hold(tx), server)
    }

    struct Hold(#[allow(dead_code)] mpsc::Sender<()>);

    const STALLED: &str = "HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nab";

    #[test]
    fn follows_redirects_and_reports_errors() {
        let (base, _hold, server) = serve(
            &[
                "HTTP/1.1 302 Found\r\nLocation: /b\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\noi!",
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n",
                "HTTP/1.1 429 Too Many\r\nRetry-After: 4\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n{\"_sErrorCode\":\"X\",\"_sErrorMessage\":\"nao existe\"}",
                "HTTP/1.1 200 OK\r\nContent-Length: 50\r\nConnection: close\r\n\r\ncurto",
                "lixo\r\n\r\n",
            ],
            false,
        );
        let (http, c) = (HttpClient::local(), Cancel::default());
        let get = || get_bytes(&http, &base, &c);
        assert_eq!(get(), Ok(b"oi!".to_vec()));
        assert_eq!(get(), Ok(b"abc".to_vec()), "chunked");
        assert_eq!(get(), Err(DlError::RateLimited(4)));
        assert_eq!(get(), Err(DlError::Api("nao existe".into())));
        assert_eq!(get(), Err(DlError::Network("a conexao caiu no meio".into())), "corpo cortado");
        assert_eq!(get(), Err(DlError::BadResponse));
        let seen = server.join().expect("servidor");
        assert!(seen[0].starts_with("GET / ") && seen[1].starts_with("GET /b "), "{seen:?}");
        // Ninguém mais escuta nessa porta.
        assert_eq!(get(), Err(DlError::Network("o servidor recusou a conexao".into())));
        // Fora do HTTPS o padrão nem conecta.
        assert_eq!(get_bytes(&HttpClient::default(), &base, &c), Err(refused_redirect()));
    }

    #[test]
    fn a_redirect_loop_ends() {
        let again = "HTTP/1.1 302 Found\r\nLocation: /\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (base, _hold, _server) = serve(&[again; 10], false);
        assert_eq!(get_bytes(&HttpClient::local(), &base, &Cancel::default()), Err(refused_redirect()));
    }

    #[test]
    fn status_becomes_a_clear_error() {
        assert_eq!(status_error(429, Some(12), b""), DlError::RateLimited(12));
        assert_eq!(status_error(429, None, b""), DlError::RateLimited(DEFAULT_RETRY));
        assert_eq!(status_error(429, Some(999_999), b""), DlError::RateLimited(MAX_RETRY));
        assert_eq!(status_error(503, None, b"<html>"), DlError::Http(503));
    }

    #[test]
    fn cancel_does_not_wait_for_a_stalled_server() {
        let (base, _hold, _server) = serve(&[STALLED], true);
        let c = Cancel::default();
        let start = Instant::now();
        let mut total = None;
        let r = HttpClient::local().get(&base, &c, &mut |_, t| {
            total = t;
            c.cancel();
            Ok(())
        });
        assert_eq!((r, total), (Err(DlError::Cancelled), Some(50)));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_stalled_connection_times_out() {
        let limit = Duration::from_millis(300);
        // O corpo para no meio, e depois nem o cabeçalho chega.
        let (base, _hold, _server) = serve(&[STALLED, "", ""], true);
        let http = HttpClient::build(true, limit);
        for _ in 0..2 {
            assert_eq!(get_bytes(&http, &base, &Cancel::default()), Err(DlError::Timeout));
        }
        let online = HttpClient::local().post_timeout(limit);
        assert_eq!(online.post_form(&base, "request", "{}", &Cancel::default()), Err(DlError::Timeout));
    }

    #[test]
    fn tls_failures_are_named() {
        // Um servidor que não fala TLS.
        let l = TcpListener::bind("127.0.0.1:0").expect("porta");
        let url = format!("https://{}/", l.local_addr().expect("endereço"));
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().expect("conexão");
            let _ = s.read(&mut [0u8; 4096]);
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
        });
        assert_eq!(get_bytes(&HttpClient::local(), &url, &Cancel::default()), Err(DlError::Tls("falha na negociacao")));
        server.join().expect("servidor");
        let e = |c| io_error(&io::Error::new(io::ErrorKind::InvalidData, rustls::Error::InvalidCertificate(c)));
        assert_eq!(e(rustls::CertificateError::UnknownIssuer), DlError::Tls("certificado de origem desconhecida"));
        assert!(matches!(e(rustls::CertificateError::Expired), DlError::Tls(m) if m.contains("data")));
    }

    /// O pedido do modo Online e do Newgrounds (o nome entra no `cargo test online`).
    #[test]
    fn online_post_sends_the_form_field() {
        let (base, _hold, server) = serve(
            &[
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                "HTTP/1.1 302 Found\r\nLocation: /b\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            ],
            false,
        );
        let http = HttpClient::local();
        let post = || http.post_form(&format!("{base}/gateway"), "request", r#"{"a":"b&c"}"#, &Cancel::default());
        assert_eq!(post(), Ok(b"{}".to_vec()));
        assert_eq!(post(), Err(refused_redirect()), "um POST não segue redirecionamento");
        let seen = server.join().expect("servidor");
        assert!(seen[0].starts_with("POST /gateway "), "{seen:?}");
        assert!(seen[0].to_ascii_lowercase().contains("content-type: application/x-www-form-urlencoded\r\n"), "{seen:?}");
        assert!(seen[0].ends_with("\r\n\r\nrequest=%7B%22a%22%3A%22b%26c%22%7D"), "{seen:?}");
    }
}
