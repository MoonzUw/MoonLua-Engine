//! Mirrors do MediaFire: da página do arquivo ao link direto, e o download dele.
//!
//! Lê a mesma página que o navegador e usa o link do botão de download dela. Se a página pedir uma verificação humana, recusar o
//! pedido ou não tiver o botão, para por aí: [`DlError::NeedsBrowser`] diz à tela para abrir o link no navegador, como antes.

use super::net::{self, Http};
use super::diag;
use super::{Cancel, DlError, Phase, Progress, Result};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Duration;

/// Tentativas por arquivo; o link direto vence, então cada uma lê a página de novo.
const TRIES: u32 = 3;
const WAIT: Duration = Duration::from_secs(2);

fn host_and_path(url: &str) -> Option<(String, &str)> {
    let rest = url.strip_prefix("https://")?;
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..cut];
    let plain = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
    plain.then(|| (host.to_ascii_lowercase(), &rest[cut..]))
}

/// Um arquivo do MediaFire (não uma pasta, que tem vários).
pub fn is_file_link(url: &str) -> bool {
    host_and_path(url).is_some_and(|(h, p)| {
        let page = ["mediafire.com", "www.mediafire.com"].contains(&h.as_str()) && ["/file/", "/file_premium/", "/download/", "/?"].iter().any(|s| p.starts_with(s));
        page || is_direct(url)
    })
}

/// `https://download<n>.mediafire.com/...`: o arquivo em si.
fn is_direct(url: &str) -> bool {
    host_and_path(url).is_some_and(|(h, p)| {
        let server = h.strip_suffix(".mediafire.com").and_then(|s| s.strip_prefix("download"));
        server.is_some_and(|n| n.chars().all(|c| c.is_ascii_digit() || c == '-')) && p.len() > 1
    })
}

/// Link direto na página `html`: o do botão de download, senão o primeiro que houver.
pub fn direct_url(html: &str) -> Option<String> {
    let good = |u: String| is_direct(&u).then_some(u);
    let button = html.find("id=\"downloadButton\"").or_else(|| html.find("id='downloadButton'")).and_then(|at| {
        let start = html[..at].rfind('<')?;
        let tag = &html[start..start + html[start..].find('>')?];
        // A página atual guarda o endereço em base64 noutro atributo, e o script dela o põe no `href`.
        attr(tag, "href").and_then(good).or_else(|| good(String::from_utf8(base64(&attr(tag, "data-scrambled-url")?)?).ok()?))
    });
    button.or_else(|| {
        html.match_indices("https://download").find_map(|(i, _)| {
            let rest = &html[i..];
            let end = rest.find(|c: char| c.is_whitespace() || "\"'<>\\".contains(c)).unwrap_or(rest.len());
            good(rest[..end].replace("&amp;", "&"))
        })
    })
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let (i, _) = tag.match_indices(name).find(|(i, _)| tag[..*i].ends_with(char::is_whitespace) && tag[i + name.len()..].trim_start().starts_with('='))?;
    let value = tag[i + name.len()..].trim_start().strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| "\"'".contains(*c))?;
    Some(value[1..].split(quote).next()?.trim().replace("&amp;", "&"))
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut n) = (0u32, 0);
    for c in text.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    Some(out)
}

/// Por que a página não tem o botão.
fn why_not(html: &str) -> &'static str {
    let low = html.to_lowercase();
    if ["captcha", "cf-challenge", "challenge-platform", "just a moment"].iter().any(|w| low.contains(w)) {
        "o site pediu uma verificacao humana"
    } else if ["file has been removed", "invalid or deleted", "file not found", "error.php"].iter().any(|w| low.contains(w)) {
        "o arquivo nao esta mais la"
    } else {
        "a pagina nao tem o botao de download"
    }
}

/// Link direto do arquivo em `url`.
pub fn resolve(http: &dyn Http, url: &str, cancel: &Cancel) -> Result<String> {
    if is_direct(url) {
        return Ok(url.into());
    }
    let mut page = Vec::new();
    http.browse(url, cancel, &mut |_| Ok(()), &mut |c, _| net::collect(&mut page, c)).map_err(refused)?;
    let html = String::from_utf8_lossy(&page);
    direct_url(&html).ok_or_else(|| {
        let why = why_not(&html);
        diag::rejected(url, why, &html);
        DlError::NeedsBrowser(why)
    })
}

/// Uma recusa do site não se contorna: quem resolve é o navegador.
fn refused(e: DlError) -> DlError {
    match e {
        DlError::Http(401 | 403 | 503) => DlError::NeedsBrowser("o site recusou o pedido"),
        DlError::Http(404 | 410) => DlError::NeedsBrowser("o arquivo nao esta mais la"),
        DlError::Http(_) | DlError::Api(_) | DlError::RateLimited(_) => DlError::NeedsBrowser("o site respondeu com erro"),
        e => e,
    }
}

/// Uma página ou um texto no lugar do arquivo.
fn check_type(kind: &str) -> Result<()> {
    let kind = kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    if kind.starts_with("text/") || ["application/json", "application/xhtml+xml", "application/xml"].contains(&kind.as_str()) {
        return Err(DlError::NeedsBrowser("veio uma pagina no lugar do arquivo"));
    }
    Ok(())
}

/// Baixa o arquivo da página `url` para `to`, que só passa a existir inteiro.
pub fn download(http: &dyn Http, url: &str, to: &Path, limit: u64, cancel: &Cancel, progress: &mut dyn FnMut(Progress)) -> Result<()> {
    let part = to.with_extension("part");
    let mut tries = 0;
    let done = loop {
        tries += 1;
        let r = resolve(http, url, cancel).and_then(|direct| fetch(http, &direct, &part, limit, cancel, progress));
        match r {
            Err(e @ (DlError::Network(_) | DlError::Timeout | DlError::Incomplete { .. })) if tries < TRIES => {
                eprintln!("[mods] WARN: mediafire: {e} Tentando de novo ({tries} de {TRIES}).");
                let wait = if cfg!(test) { Duration::from_millis(2) } else { WAIT * tries };
                let start = std::time::Instant::now();
                while start.elapsed() < wait {
                    cancel.check()?;
                    std::thread::sleep(Duration::from_millis(20).min(wait));
                }
            }
            r => break r,
        }
    };
    let done = done.and_then(|()| Ok(fs::rename(&part, to)?));
    match &done {
        Ok(()) => diag::note(&format!("BAIXADO {} bytes em {tries} tentativa(s)", fs::metadata(to).map_or(0, |m| m.len()))),
        Err(e) => diag::note(&format!("FALHOU em {tries} tentativa(s): {e}")),
    }
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done
}

fn fetch(http: &dyn Http, direct: &str, to: &Path, limit: u64, cancel: &Cancel, progress: &mut dyn FnMut(Progress)) -> Result<()> {
    let mut out = BufWriter::new(fs::File::create(to)?);
    let (mut got, mut want) = (0u64, 0u64);
    http.browse(direct, cancel, &mut check_type, &mut |chunk, announced| {
        cancel.check()?;
        // O tipo pode mentir ou faltar.
        if got == 0 && chunk.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<') {
            diag::rejected(direct, "veio uma pagina no lugar do arquivo", &String::from_utf8_lossy(chunk));
            return Err(DlError::NeedsBrowser("veio uma pagina no lugar do arquivo"));
        }
        want = announced.unwrap_or(0);
        got += chunk.len() as u64;
        if got > limit || want > limit {
            return Err(DlError::TooBig);
        }
        out.write_all(chunk)?;
        progress(Progress { phase: Phase::Download, done: got, total: want });
        Ok(())
    })
    .map_err(refused)?;
    out.flush()?;
    if got == 0 || (want > 0 && got != want) {
        return Err(DlError::Incomplete { got, want });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECT: &str = "https://download1510.mediafire.com/abc/s8xyz/Marios+Madness+v2.0.1.zip";

    #[test]
    fn the_button_gives_the_direct_link() {
        let page = |a: &str| format!(r#"<html><a href="/upgrade/">x</a><a class="input popsok" aria-label="Download file" {a}>Download</a></html>"#);
        assert_eq!(direct_url(&page(&format!(r#"href="{DIRECT}?a=1&amp;b=2" id="downloadButton""#))), Some(format!("{DIRECT}?a=1&b=2")));
        // A página de hoje: `href` vazio e o endereço em base64.
        let scrambled = "aHR0cHM6Ly9kb3dubG9hZDE1MTAubWVkaWFmaXJlLmNvbS9hYmMvczh4eXovTWFyaW9zK01hZG5lc3MrdjIuMC4xLnppcA==";
        assert_eq!(direct_url(&page(&format!(r#"href="javascript:void(0)" data-scrambled-url="{scrambled}" id="downloadButton""#))).as_deref(), Some(DIRECT));
        assert_eq!(direct_url(&format!("<script>window.location.href = '{DIRECT}';</script>")).as_deref(), Some(DIRECT));
        // Nada que saia do MediaFire.
        for bad in ["https://download1.mediafire.com.mau.net/a.zip", "http://download1.mediafire.com/a", "https://mau.net/download1.mediafire.com/a", "javascript:void(0)", "https://download1.mediafire.com"] {
            assert_eq!(direct_url(&page(&format!(r#"href="{bad}" id="downloadButton""#))), None, "{bad}");
        }
        assert_eq!(direct_url("<html>nada</html>"), None);
    }

    #[test]
    fn only_file_links_are_ours() {
        for good in ["https://www.mediafire.com/file/s8/x.zip/file", "https://mediafire.com/file/s8", "https://www.mediafire.com/?s8xyz", DIRECT] {
            assert!(is_file_link(good), "{good}");
        }
        for bad in ["https://www.mediafire.com/folder/abc", "https://drive.google.com/file/d/1", "https://mediafire.com.mau.net/file/x", "https://www.mediafire.com/"] {
            assert!(!is_file_link(bad), "{bad}");
        }
    }

    #[test]
    fn the_reason_is_told() {
        assert!(why_not("<div class='g-reCaptcha'>").contains("verificacao"));
        assert!(why_not("Invalid or Deleted File.").contains("nao esta mais"));
        assert_eq!(refused(DlError::Http(403)), DlError::NeedsBrowser("o site recusou o pedido"));
        assert_eq!(refused(DlError::Timeout), DlError::Timeout);
        assert!(check_type("Text/HTML; charset=utf-8").is_err() && check_type("application/zip").is_ok() && check_type("").is_ok());
    }

    /// Página, servidor de arquivos e quantos pedidos falham antes de dar certo.
    struct Site {
        page: String,
        kind: &'static str,
        body: Vec<u8>,
        drops: std::sync::atomic::AtomicU32,
    }

    impl Http for Site {
        fn get(&self, _: &str, _: &Cancel, _: net::Sink) -> Result<()> {
            unreachable!("o mirror usa `browse`")
        }
        fn browse(&self, url: &str, _: &Cancel, head: &mut dyn FnMut(&str) -> Result<()>, sink: net::Sink) -> Result<()> {
            use std::sync::atomic::Ordering::Relaxed;
            if !is_direct(url) {
                head("text/html; charset=UTF-8")?;
                return sink(self.page.as_bytes(), None);
            }
            head(self.kind)?;
            let len = Some(self.body.len() as u64);
            if self.drops.load(Relaxed) > 0 {
                self.drops.fetch_sub(1, Relaxed);
                sink(&self.body[..self.body.len() / 2], len)?;
                return Err(DlError::Network("a conexao caiu no meio".into()));
            }
            self.body.chunks(50).try_for_each(|c| sink(c, len))
        }
    }

    #[test]
    fn a_mirror_is_downloaded_checked_and_installed() {
        use super::super::install::install_mirror;
        use super::super::unzip::tests::make_zip;
        let base = std::env::temp_dir().join(format!("moonlua-mediafire-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let mods = base.join("mods");
        fs::create_dir_all(&mods).expect("pasta");
        let zip = make_zip(&[("Mod v2/images/a.png", b"x", 0), ("Mod v2/virus.png", b"MZ\x90\0", 0), ("Mod v2/data/a.json", b"{}", 0)]);
        let site = |kind, body: Vec<u8>, drops: u32| Site { page: format!(r#"<a id="downloadButton" href="{DIRECT}">"#), kind, body, drops: drops.into() };
        let link = "https://www.mediafire.com/file/s8xyz/Marios%20Madness_v2.zip/file";
        let go = |s: &Site| {
            let mut last = None;
            let r = install_mirror(s, &mods, link, None, &Cancel::default(), &mut |p| if p.phase == Phase::Download { last = Some(p) });
            (r, last)
        };
        // Duas quedas no meio, e na terceira vai.
        let (r, last) = go(&site("application/zip", zip.clone(), 2));
        assert_eq!(r.expect("instalado").folder, "marios-madness-v2");
        assert_eq!(last.map(|p| (p.done, p.total)), Some((zip.len() as u64, zip.len() as u64)));
        assert!(mods.join("marios-madness-v2/images/a.png").is_file() && !mods.join("marios-madness-v2/virus.png").exists());
        // Quedas demais, página no lugar do arquivo (dita ou disfarçada) e página sem botão: nada fica para trás.
        assert!(matches!(go(&site("application/zip", zip.clone(), 9)).0, Err(DlError::Network(_))));
        assert!(matches!(go(&site("text/html", zip.clone(), 0)).0, Err(DlError::NeedsBrowser(_))));
        assert!(matches!(go(&site("application/zip", b" <!DOCTYPE html>".to_vec(), 0)).0, Err(DlError::NeedsBrowser(_))));
        let blocked = Site { page: "<title>Just a moment...</title>".into(), ..site("application/zip", zip, 0) };
        assert_eq!(go(&blocked).0, Err(DlError::NeedsBrowser("o site pediu uma verificacao humana")));
        assert!(!mods.join(".staging").exists() && fs::read_dir(&mods).expect("ler").count() == 1);
        fs::remove_dir_all(&base).expect("limpa");
    }
}
