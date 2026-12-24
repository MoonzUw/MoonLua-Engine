//! Ícones das medalhas em disco (`newgrounds-icons/`, na pasta de configuração): `<id>-<hash do link>.png`. Link novo no
//! site = arquivo novo, então a troca de um ícone aparece sem limpar nada. São imagens públicas: sair da conta não as apaga.
//!
//! Só PNG, o que a engine decodifica. Qualquer falha deixa a medalha sem ícone, e a tela desenha o dela.

use super::browser::safe_url;
use crate::mod_download::DlError;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub(crate) const DIR: &str = "newgrounds-icons";
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_SIDE: u32 = 2048;

/// Um download pendente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub id: u64,
    pub url: String,
    file: PathBuf,
}

#[derive(Default)]
pub(crate) struct IconCache {
    /// `None` = sem disco (testes): nada é baixado.
    dir: Option<PathBuf>,
    ready: BTreeMap<u64, PathBuf>,
    busy: BTreeSet<u64>,
}

impl IconCache {
    /// Lê o que já está em disco: os ícones aparecem mesmo sem rede.
    pub fn open(dir: Option<PathBuf>) -> Self {
        let files = dir.as_ref().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path());
        let ready = files.filter_map(|p| Some((id_of(&p)?, p))).collect();
        Self { dir, ready, busy: BTreeSet::new() }
    }

    pub fn get(&self, id: u64) -> Option<&Path> {
        self.ready.get(&id).map(PathBuf::as_path)
    }

    /// Reserva o download, se faltar. Termina em [`done`](Self::done).
    pub fn want(&mut self, id: u64, link: &str) -> Option<Wanted> {
        let url = icon_url(link)?;
        let file = self.dir.as_ref()?.join(format!("{id}-{:016x}.png", fnv1a(&url)));
        if self.ready.get(&id) == Some(&file) || !self.busy.insert(id) {
            return None;
        }
        Some(Wanted { id, url, file })
    }

    pub fn done(&mut self, w: &Wanted, ok: bool) {
        self.busy.remove(&w.id);
        if ok
            && let Some(old) = self.ready.insert(w.id, w.file.clone())
            && old != w.file
        {
            let _ = std::fs::remove_file(old);
        }
    }
}

fn id_of(p: &Path) -> Option<u64> {
    p.file_name()?.to_str()?.strip_suffix(".png")?.split_once('-')?.0.parse().ok()
}

/// O site às vezes manda o link sem protocolo. Só HTTPS, nos domínios do Newgrounds.
fn icon_url(link: &str) -> Option<String> {
    let link = link.trim();
    let rest = ["https://", "http://", "//"].iter().find_map(|p| link.strip_prefix(p))?;
    let url = format!("https://{rest}");
    safe_url(&url, &["ngfiles.com", "newgrounds.com", "newgrounds.io"]).then_some(url)
}

/// Estável entre versões, ao contrário do `DefaultHasher`.
fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// Baixa, confere e grava de uma vez (arquivo temporário + troca de nome).
pub(crate) fn download(w: &Wanted, fetch: impl FnOnce(&str) -> Result<Vec<u8>, DlError>) -> Result<(), String> {
    let bytes = fetch(&w.url).map_err(|e| super::NgError::from(e).to_string())?;
    check_png(&bytes)?;
    let part = w.file.with_extension("part");
    let dir = w.file.parent().ok_or("pasta inválida")?;
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&part, &bytes))
        .and_then(|()| std::fs::rename(&part, &w.file))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            e.to_string()
        })
}

fn check_png(b: &[u8]) -> Result<(), String> {
    if b.len() > MAX_BYTES {
        return Err("arquivo grande demais".into());
    }
    if !b.starts_with(b"\x89PNG\r\n\x1a\n") {
        let kind = match b {
            [0xFF, 0xD8, ..] => "JPEG",
            [b'G', b'I', b'F', ..] => "GIF",
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "WebP",
            _ => "desconhecido",
        };
        return Err(format!("formato {kind} (só PNG)"));
    }
    let side = |i: usize| b.get(i..i + 4).and_then(|s| s.try_into().ok()).map_or(0, u32::from_be_bytes);
    if [side(16), side(20)].iter().all(|s| (1..=MAX_SIDE).contains(s)) { Ok(()) } else { Err("tamanho de imagem inválido".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(side: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(side.to_be_bytes());
        b.extend(side.to_be_bytes());
        b
    }

    #[test]
    fn links_are_forced_to_https_on_newgrounds_domains() {
        for l in ["//img.ngfiles.com/a.png?f1", "http://img.ngfiles.com/a.png?f1", "https://img.ngfiles.com/a.png?f1"] {
            assert_eq!(icon_url(l).as_deref(), Some("https://img.ngfiles.com/a.png?f1"));
        }
        for l in ["", "a.png", "file:///etc/passwd", "https://ngfiles.com.evil.io/a.png", "//evilngfiles.com/a.png", "https://a@b.ngfiles.com/x"] {
            assert_eq!(icon_url(l), None, "{l}");
        }
    }

    #[test]
    fn only_small_pngs_are_kept() {
        assert_eq!(check_png(&png(50)), Ok(()));
        assert!(check_png(&png(0)).is_err() && check_png(&png(9000)).is_err() && check_png(b"\x89PNG\r\n\x1a\n").is_err());
        assert!(check_png(b"RIFF0000WEBPVP8 ").expect_err("erro").contains("WebP"));
        assert!(check_png(b"<html>").is_err());
        assert!(check_png(&vec![0; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn cache_survives_a_restart_follows_a_new_link_and_retries_failures() {
        let dir = std::env::temp_dir().join(format!("moonlua-ng-icons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut c = IconCache::open(Some(dir.clone()));
        let w = c.want(95900, "//img.ngfiles.com/a.png").expect("falta");
        assert_eq!(c.want(95900, "//img.ngfiles.com/a.png"), None, "já em andamento");
        assert!(download(&w, |_| Err(DlError::Http(404))).is_err() && download(&w, |_| Ok(b"<html>".to_vec())).is_err());
        c.done(&w, false);
        assert!(c.get(95900).is_none() && !dir.exists());
        let w = c.want(95900, "//img.ngfiles.com/a.png").expect("tenta de novo");
        assert_eq!(download(&w, |u| if u.starts_with("https://") { Ok(png(50)) } else { Err(DlError::BadResponse) }), Ok(()));
        c.done(&w, true);

        let mut c = IconCache::open(Some(dir.clone()));
        let old = c.get(95900).expect("do disco").to_path_buf();
        assert_eq!(c.want(95900, "https://img.ngfiles.com/a.png"), None);
        let w = c.want(95900, "//img.ngfiles.com/b.png").expect("link novo");
        assert_eq!(c.get(95900), Some(old.as_path()), "o antigo vale até o novo chegar");
        assert_eq!(download(&w, |_| Ok(png(50))), Ok(()));
        c.done(&w, true);
        assert!(!old.exists() && c.get(95900).is_some_and(Path::exists));
        assert_eq!(std::fs::read_dir(&dir).expect("pasta").count(), 1);
        assert_eq!(IconCache::default().want(1, "//img.ngfiles.com/a.png"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
