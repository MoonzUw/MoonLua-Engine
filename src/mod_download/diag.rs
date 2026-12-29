//! Diagnóstico dos downloads por mirror (MediaFire): o que o site respondeu, para entender uma recusa sem repetir o pedido à mão.
//!
//! Desligado de fábrica. `MOONLUA_NET_DEBUG=1` (ou o exemplo `net_diag`) grava `logs/mediafire.log` na pasta de configuração e
//! repete no terminal. Só saem o status, os cabeçalhos de [`HEADERS`] e um resumo do texto da página. Cookies, a query, o caminho
//! assinado do link direto, endereços e qualquer coisa com cara de chave viram `***`.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use ureq::http::{HeaderMap, Response};
use ureq::Body;

pub const ENV: &str = "MOONLUA_NET_DEBUG";
const FILE: &str = "mediafire.log";
/// Passou disto, começa de novo.
const MAX_LOG: u64 = 512 * 1024;
const MAX_TEXT: usize = 400;
/// Os únicos cabeçalhos que saem.
const HEADERS: [&str; 7] = ["content-type", "content-length", "content-encoding", "server", "retry-after", "date", "cf-mitigated"];

/// 0 = ainda não perguntou, 1 = desligado, 2 = ligado.
static STATE: AtomicU8 = AtomicU8::new(0);

pub fn enable() {
    STATE.store(2, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    if STATE.load(Ordering::Relaxed) == 0 {
        let on = std::env::var(ENV).is_ok_and(|v| !v.is_empty() && v != "0");
        STATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
    }
    STATE.load(Ordering::Relaxed) == 2
}

pub fn log_path() -> PathBuf {
    crate::settings::config_dir().join("logs").join(FILE)
}

/// Servidor e nome do arquivo; o resto do caminho e a query podem ser uma chave.
fn safe_url(url: &str) -> String {
    let plain = url.split(['?', '#']).next().unwrap_or_default();
    let Some((scheme, rest)) = plain.split_once("://") else { return "***".into() };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.rsplit('@').next().unwrap_or_default();
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let mut out = format!("{scheme}://{host}");
    for (i, p) in parts.iter().enumerate() {
        // `/file/<id>/<nome>/file`: só as palavras fixas da rota e o que tem extensão.
        let named = p.rsplit_once('.').is_some_and(|(_, e)| (2..=4).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()));
        let shown = ["file", "download", "folder", "file_premium"].contains(p) || (named && i > 0);
        let _ = write!(out, "/{}", if shown { mask(p) } else { "***".into() });
    }
    out
}

/// `text` sem o que parece chave (longo, com letras e números), e-mail ou endereço IP.
fn mask(text: &str) -> String {
    let secret = |w: &str| {
        let core = w.trim_matches(|c: char| !c.is_alphanumeric());
        let run = core.split(|c: char| !(c.is_ascii_alphanumeric() || "-_+/=".contains(c))).map(str::len).max().unwrap_or(0);
        let mixed = core.bytes().any(|b| b.is_ascii_digit()) && core.bytes().any(|b| b.is_ascii_alphabetic());
        let ip = core.split('.').count() == 4 && core.split('.').all(|p| p.parse::<u8>().is_ok()) || core.matches(':').count() >= 3;
        core.contains('@') || ip || run >= 32 || (run >= 16 && mixed)
    };
    text.split_inclusive(char::is_whitespace)
        .map(|w| {
            let body = w.trim_end();
            // `token=abc`, `"key":"abc"`.
            let low = body.to_ascii_lowercase();
            let keyed = ["token", "key", "session", "cookie", "auth", "secret", "sig", "pass"].iter().any(|k| low.contains(k)) && body.contains(['=', ':']);
            if secret(body) || keyed { format!("***{}", &w[body.len()..]) } else { w.to_owned() }
        })
        .collect()
}

/// O texto que uma pessoa leria na página, sem scripts, atributos nem marcas.
fn visible(html: &str) -> String {
    let low = html.to_ascii_lowercase();
    let (mut out, mut i) = (String::new(), 0);
    while let Some(at) = low[i..].find('<').map(|n| i + n) {
        out.push_str(&html[i..at]);
        out.push(' ');
        let skip = ["script", "style", "noscript", "svg"].iter().find(|t| low[at + 1..].starts_with(*t));
        let from = skip.and_then(|t| low[at..].find(&format!("</{t}")).map(|n| at + n)).unwrap_or(at);
        let Some(end) = low[from..].find('>') else { i = html.len(); break };
        i = from + end + 1;
    }
    out.push_str(&html[i..]);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A resposta a `url`.
pub(super) fn response(url: &str, reply: &std::result::Result<Response<Body>, ureq::Error>) {
    if !enabled() {
        return;
    }
    match reply {
        Ok(r) => write(&format!("GET {} -> {} {}", safe_url(url), r.status().as_u16(), headers(r.headers()))),
        Err(e) => write(&format!("GET {} -> erro de rede: {}", safe_url(url), mask(&e.to_string()))),
    }
}

fn headers(h: &HeaderMap) -> String {
    let mut out = String::new();
    for name in HEADERS {
        if let Some(v) = h.get(name).and_then(|v| v.to_str().ok()) {
            let _ = write!(out, "{name}=\"{}\" ", mask(v));
        }
    }
    out.trim_end().to_owned()
}

/// A página de `url` que não serviu, e por quê.
pub(super) fn rejected(url: &str, why: &str, html: &str) {
    if enabled() {
        write(&format!("RECUSADO {} motivo=\"{why}\" {}", safe_url(url), summary(html)));
    }
}

/// O que há na página, sem o que há dentro das marcas.
fn summary(html: &str) -> String {
    let low = html.to_ascii_lowercase();
    let has = |w: &str| if low.contains(w) { "sim" } else { "nao" };
    let text: String = mask(&visible(html)).chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect();
    format!("bytes={} botao={} embaralhado={} captcha={} texto=\"{}\"", html.len(), has("downloadbutton"), has("data-scrambled-url"), has("captcha"), text.replace('"', "'"))
}

pub(super) fn note(line: &str) {
    if enabled() {
        write(line);
    }
}

fn write(line: &str) {
    eprintln!("[net] {line}");
    let path = log_path();
    let fresh = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG);
    let _ = path.parent().map(std::fs::create_dir_all);
    let file = std::fs::OpenOptions::new().create(true).write(true).append(!fresh).truncate(fresh).open(&path);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if let Err(e) = file.and_then(|mut f| writeln!(f, "{now} {line}")) {
        eprintln!("[net] WARN: não gravei {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_secret_reaches_the_log() {
        assert_eq!(safe_url("https://download1510.mediafire.com/abc9kq2LmZ/s8xyz/Mod+v2.zip?token=segredo#x"), "https://download1510.mediafire.com/***/***/Mod+v2.zip");
        assert_eq!(safe_url("https://ana:senha@www.mediafire.com/file/s8xyz/Mod.zip/file"), "https://www.mediafire.com/file/***/Mod.zip/file");
        assert_eq!(safe_url("lixo"), "***");
        let html = r#"<html><head><title>Just a moment...</title><script>var ukey="AbC123AbC123AbC123";</script></head><body data-token="xyz">
            Checking 203.0.113.7 for ana@exemplo.com <a id="downloadButton" data-scrambled-url="aHR0cHM6Ly9kb3dubG9hZDE1MTA=">Go</a> ray 8f3a9c1d2e4b5a6f7788 session=abc</body></html>"#;
        let s = summary(html);
        for secret in ["AbC123", "xyz", "203.0.113.7", "ana@", "aHR0", "8f3a9c1d", "session=abc"] {
            assert!(!s.contains(secret), "{secret}: {s}");
        }
        assert!(s.contains("Just a moment...") && s.contains("botao=sim") && s.contains("embaralhado=sim") && s.contains("captcha=nao"), "{s}");
        let mut h = HeaderMap::new();
        h.insert("set-cookie", "ukey=segredo".parse().expect("valor"));
        h.insert("content-type", "text/html".parse().expect("valor"));
        assert_eq!(headers(&h), "content-type=\"text/html\"");
        // Página cortada no meio de uma marca, ou enorme.
        assert_eq!(visible("a <b"), "a");
        assert!(summary(&"palavra ".repeat(9000)).len() < 600);
    }
}
