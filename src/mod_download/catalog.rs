//! Lista do GameBanana por fatias ([`super::api::Category`]), com cache em disco e novas tentativas.
//!
//! - Cada resposta fica [`TTL`] no disco: voltar uma página ou reabrir a tela não vai à rede.
//! - Rede fora do ar, HTTP 5xx e tempo esgotado: tenta de novo ([`BACKOFF`]) e, se não der, usa o que estiver guardado há até
//!   [`STALE`], com aviso.
//! - HTTP 429 não insiste: quem chama espera o tempo pedido.

use super::api::{self, Page, Query};
use super::net::{get_bytes, Http};
use super::{Cancel, DlError, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const TTL: Duration = Duration::from_secs(10 * 60);
pub const STALE: Duration = Duration::from_secs(7 * 24 * 3600);
/// Espera antes de cada nova tentativa.
const BACKOFF: [Duration; 2] = [Duration::from_millis(600), Duration::from_millis(1800)];
const MAX_FILES: usize = 300;

/// Respostas guardadas, uma por URL. A idade é a data do arquivo.
#[derive(Debug, Clone)]
pub struct Cache {
    dir: PathBuf,
}

impl Cache {
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Na pasta de configuração. Os testes não escrevem lá.
    pub fn in_config() -> Option<Self> {
        (!cfg!(test)).then(|| Self::at(crate::settings::config_dir().join("cache").join("gamebanana")))
    }

    fn file(&self, url: &str) -> PathBuf {
        self.dir.join(format!("{:016x}.json", crate::compat::fnv64(url.as_bytes())))
    }

    /// Corpo guardado há no máximo `max`. A primeira linha é a URL: outra com o mesmo resumo não serve.
    fn get(&self, url: &str, max: Duration) -> Option<Vec<u8>> {
        let path = self.file(url);
        let age = std::fs::metadata(&path).ok()?.modified().ok()?.elapsed().unwrap_or_default();
        let bytes = (age <= max).then(|| std::fs::read(&path).ok())??;
        let end = bytes.iter().position(|b| *b == b'\n')?;
        (&bytes[..end] == url.as_bytes()).then(|| bytes[end + 1..].to_vec())
    }

    fn put(&self, url: &str, body: &[u8]) {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            let to = self.file(url);
            let tmp = to.with_extension("tmp");
            std::fs::write(&tmp, [url.as_bytes(), b"\n", body].concat())?;
            std::fs::rename(tmp, to)
        };
        if let Err(e) = write() {
            eprintln!("[mods] WARN: cache da lista não gravado em {}: {e}", self.dir.display());
        }
        self.prune();
    }

    /// Passou do limite: os mais velhos saem.
    fn prune(&self) {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return };
        let mut all: Vec<(SystemTime, PathBuf)> = rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        if all.len() > MAX_FILES {
            all.sort();
            for (_, p) in all.iter().take(all.len() - MAX_FILES) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

fn worth_retrying(e: &DlError) -> bool {
    matches!(e, DlError::Timeout | DlError::Network(_) | DlError::Http(500..=599))
}

/// GET da API com novas tentativas.
pub fn get_retrying(http: &dyn Http, url: &str, cancel: &Cancel) -> Result<Vec<u8>> {
    let mut waits = BACKOFF.iter();
    loop {
        let e = match get_bytes(http, url, cancel) {
            Ok(b) => return Ok(b),
            Err(e) => e,
        };
        let Some(wait) = waits.next().filter(|_| worth_retrying(&e)) else { return Err(e) };
        eprintln!("[mods] WARN: {e} Tentando de novo.");
        let wait = if cfg!(test) { Duration::from_millis(2) } else { *wait };
        let start = std::time::Instant::now();
        while start.elapsed() < wait {
            cancel.check()?;
            std::thread::sleep(Duration::from_millis(20).min(wait));
        }
    }
}

fn slice_page(http: &dyn Http, cache: Option<&Cache>, url: &str, fresh: bool, cancel: &Cancel) -> Result<Page> {
    let stored = |max| cache.and_then(|c| api::parse_page(&c.get(url, max)?).ok());
    if let Some(p) = Some(()).filter(|_| !fresh).and_then(|_| stored(TTL)) {
        return Ok(p);
    }
    let got = get_retrying(http, url, cancel).and_then(|b| Ok((api::parse_page(&b)?, b)));
    match got {
        Ok((page, body)) => {
            if let Some(c) = cache {
                c.put(url, &body);
            }
            Ok(page)
        }
        Err(DlError::Cancelled) => Err(DlError::Cancelled),
        Err(e) => match stored(STALE) {
            Some(p) => Ok(Page { partial: Some(e), ..p }),
            None => Err(e),
        },
    }
}

/// Uma página da lista. `fresh` = ignora o cache dentro do prazo. Uma fatia que falha não derruba as outras.
pub fn fetch(http: &dyn Http, cache: Option<&Cache>, q: &Query, fresh: bool, cancel: &Cancel) -> Result<Page> {
    let (mut parts, mut failed) = (Vec::new(), None);
    for url in api::list_urls(q) {
        cancel.check()?;
        match slice_page(http, cache, &url, fresh, cancel) {
            Ok(p) => parts.push(p),
            // Insistir com a outra fatia só aumentaria a espera.
            Err(e @ (DlError::Cancelled | DlError::RateLimited(_))) => return Err(e),
            Err(e) => {
                eprintln!("[mods] ERROR: {url}: {e}");
                failed = Some(e);
            }
        }
    }
    if parts.is_empty() {
        return Err(failed.unwrap_or(DlError::BadResponse));
    }
    let mut page = api::merge_pages(parts);
    page.partial = failed.or(page.partial);
    Ok(page)
}

/// Pasta de um teste ou de outra instalação.
pub fn cache_dir(c: &Cache) -> &Path {
    &c.dir
}

#[cfg(test)]
mod tests {
    use super::super::api::{Category, Sort};
    use super::super::net::Sink;
    use super::*;
    use std::sync::Mutex;

    /// Responde por fatia; `fail` = erros a dar, em ordem.
    #[derive(Default)]
    struct Site {
        fail: Mutex<Vec<DlError>>,
        urls: Mutex<Vec<String>>,
    }

    impl Http for Site {
        fn get(&self, url: &str, _: &Cancel, sink: Sink) -> Result<()> {
            self.urls.lock().expect("urls").push(url.into());
            let mut fail = self.fail.lock().expect("fail");
            if !fail.is_empty() {
                return Err(fail.remove(0));
            }
            let (id, total) = if url.contains("=3827&") { (1000, 32697) } else { (5000, 17023) };
            let page: u64 = url.split("_nPage=").nth(1).and_then(|r| r.split('&').next()?.parse().ok()).expect("página");
            let rec = |i: u64| format!(r#"{{"_idRow":{},"_sName":"M"}}"#, id + page * 100 + i);
            let body = format!(r#"{{"_aMetadata":{{"_nRecordCount":{total}}},"_aRecords":[{},{}]}}"#, rec(1), rec(2));
            sink(body.as_bytes(), None)
        }
    }

    struct Tmp(Cache);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let c = Cache::at(std::env::temp_dir().join(format!("moonlua-catalogo-{tag}-{}", std::process::id())));
            let _ = std::fs::remove_dir_all(cache_dir(&c));
            Self(c)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(cache_dir(&self.0));
        }
    }

    fn q(page: u32) -> Query {
        Query { page, category: Category::Playable, sort: Sort::Updated, text: String::new() }
    }

    #[test]
    fn walks_every_slice_far_past_a_thousand() {
        let (t, site, c) = (Tmp::new("fatias"), Site::default(), Cancel::default());
        let mut seen = std::collections::HashSet::new();
        // 15 por página: a 80ª já passa de 1.000 linhas em cada fatia.
        for page in [1, 67, 80, 2180] {
            let p = fetch(&site, Some(&t.0), &q(page), false, &c).expect("página");
            assert_eq!((p.pages, p.total, p.mods.len()), (2180, 49720, 4));
            assert!(p.mods.iter().all(|m| seen.insert(m.id)), "página {page} repetiu mods");
        }
        assert_eq!(site.urls.lock().expect("urls").len(), 8);
    }

    #[test]
    fn cache_answers_until_it_expires_or_is_refreshed() {
        let (t, site, c) = (Tmp::new("cache"), Site::default(), Cancel::default());
        let n = || site.urls.lock().expect("urls").len();
        let first = fetch(&site, Some(&t.0), &q(1), false, &c).expect("1a");
        assert_eq!(fetch(&site, Some(&t.0), &q(1), false, &c).expect("2a"), first);
        assert_eq!(n(), 2, "a segunda veio do disco");
        fetch(&site, Some(&t.0), &q(1), true, &c).expect("atualizar");
        assert_eq!(n(), 4);
        // Vencido: vai à rede de novo.
        let url = api::list_urls(&q(1)).remove(0);
        assert!(t.0.get(&url, TTL).is_some() && t.0.get(&url, Duration::ZERO).is_none());
        // Arquivo de outra URL com o mesmo nome não serve.
        std::fs::write(t.0.file(&url), b"https://outra\n{}").expect("troca");
        assert!(t.0.get(&url, TTL).is_none());
    }

    #[test]
    fn errors_are_retried_then_fall_back_to_the_stored_page() {
        let (t, site, c) = (Tmp::new("erros"), Site::default(), Cancel::default());
        let fail = |v: Vec<DlError>| *site.fail.lock().expect("fail") = v;
        fail(vec![DlError::Http(503), DlError::Timeout]);
        assert_eq!(fetch(&site, Some(&t.0), &q(1), false, &c).expect("na 3a tentativa").partial, None);
        fail(vec![DlError::Timeout; 6]);
        let old = fetch(&site, Some(&t.0), &q(1), true, &c).expect("do cache");
        assert_eq!((old.mods.len(), old.partial), (4, Some(DlError::Timeout)));
        // Sem cache: uma fatia fora do ar não esconde a outra.
        fail(vec![DlError::Http(500); 3]);
        let half = fetch(&site, None, &q(1), false, &c).expect("metade");
        assert_eq!((half.mods.len(), half.partial), (2, Some(DlError::Http(500))));
        // 429 não insiste.
        fail(vec![DlError::RateLimited(9)]);
        let before = site.urls.lock().expect("urls").len();
        assert_eq!(fetch(&site, None, &q(1), false, &c), Err(DlError::RateLimited(9)));
        assert_eq!(site.urls.lock().expect("urls").len(), before + 1);
        // 404 também não.
        fail(vec![DlError::Http(404); 2]);
        assert_eq!(fetch(&site, None, &q(1), false, &c), Err(DlError::Http(404)));
    }

    #[test]
    fn the_cache_has_a_ceiling() {
        let t = Tmp::new("teto");
        for i in 0..MAX_FILES + 5 {
            t.0.put(&format!("https://x/{i}"), b"{}");
        }
        assert_eq!(std::fs::read_dir(cache_dir(&t.0)).expect("ler").count(), MAX_FILES);
    }
}
