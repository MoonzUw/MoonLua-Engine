//! O cliente HTTPS (`ureq` + `rustls`) e o leitor de `.zip` da engine, compilados a partir dos mesmos arquivos de
//! `src/mod_download/`. Aqui ficam só os tipos que eles esperam do módulo pai: a engine inteira traria o macroquad.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[path = "../../src/mod_download/inflate.rs"]
pub mod inflate;
#[path = "../../src/mod_download/net.rs"]
pub mod net;
#[path = "../../src/mod_download/unzip.rs"]
pub mod unzip;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DlError {
    Cancelled,
    Network(String),
    Timeout,
    Tls(&'static str),
    RateLimited(u32),
    Http(u16),
    Api(String),
    BadResponse,
    TooBig,
    UnsafePath(String),
    BadZip(&'static str),
    Io(String),
    Worker,
}

impl From<std::io::Error> for DlError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, DlError>;

/// O mesmo sinal do botão Cancelar do instalador.
#[derive(Debug, Clone, Default)]
pub struct Cancel(pub Arc<AtomicBool>);

impl Cancel {
    #[cfg(test)]
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn check(&self) -> Result<()> {
        if self.0.load(Ordering::Relaxed) { Err(DlError::Cancelled) } else { Ok(()) }
    }
}

mod api {
    /// Mensagem de erro em JSON do servidor, quando houver.
    pub fn error_message(body: &[u8]) -> Option<String> {
        let v: serde_json::Value = serde_json::from_slice(body).ok()?;
        ["message", "_sErrorMessage"].iter().find_map(|k| v.get(k)?.as_str()).map(str::to_owned)
    }
}

mod diag {
    /// O diagnóstico dos mirrors é dos downloads de mods; o launcher só baixa os assets.
    pub fn response(_: &str, _: &std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>) {}
}

mod install {
    use super::{DlError, Result};
    use std::path::PathBuf;

    /// Mesma regra de `src/mod_download/install.rs`: nada de `..`, caminho absoluto ou nome reservado do Windows.
    pub fn safe_rel_path(name: &str) -> Result<PathBuf> {
        let refuse = || Err(DlError::UnsafePath(name.chars().filter(char::is_ascii_graphic).take(40).collect()));
        if name.starts_with(['/', '\\']) || name.len() > 1024 || name.chars().any(|c| c.is_control() || c == ':') {
            return refuse();
        }
        let mut path = PathBuf::new();
        for part in name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".") {
            if part.trim_end_matches(['.', ' ']).is_empty() || part.len() > 255 || is_reserved(part) {
                return refuse();
            }
            path.push(part);
        }
        Ok(path)
    }

    fn is_reserved(part: &str) -> bool {
        let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        match stem.as_str() {
            "CON" | "PRN" | "AUX" | "NUL" => true,
            s => s.len() == 4 && (s.starts_with("COM") || s.starts_with("LPT")) && matches!(s.as_bytes()[3], b'1'..=b'9'),
        }
    }
}
