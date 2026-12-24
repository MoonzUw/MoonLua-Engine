//! Abre o login no navegador padrão, com o programa do próprio sistema (sem crate nova).

use std::io;
use std::process::{Child, Command, Stdio};

fn command(url: &str) -> Command {
    #[cfg(windows)]
    {
        // Sem `cmd /c start`: lá o `&` do link separaria comandos.
        let mut c = Command::new("rundll32.exe");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
        c.arg(url);
        // Grupo próprio: Ctrl+C no terminal do jogo não fecha o navegador.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    }
}

/// `failed` roda noutra thread se o programa sair com erro: ele pode levar o tempo que o navegador ficar aberto.
pub(super) fn open(url: &str, failed: Box<dyn FnOnce() + Send>) -> io::Result<()> {
    let child = command(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    watch(child, failed)
}

fn watch(mut child: Child, failed: Box<dyn FnOnce() + Send>) -> io::Result<()> {
    std::thread::Builder::new().name("moonlua-navegador".into()).spawn(move || {
        if !child.wait().is_ok_and(|s| s.success()) {
            failed();
        }
    })?;
    Ok(())
}

/// O link vem do servidor e vai para um programa do sistema.
pub(super) fn safe_link(url: &str) -> bool {
    safe_url(url, &["newgrounds.com", "newgrounds.io"])
}

/// Só HTTPS nesses domínios (e subdomínios), e só com caracteres comuns de URL.
pub(super) fn safe_url(url: &str, domains: &[&str]) -> bool {
    let host = url.strip_prefix("https://").and_then(|r| r.split(['/', '?', '#']).next()).unwrap_or_default();
    let ours = |d: &str| host == d || host.strip_suffix(d).is_some_and(|h| h.ends_with('.') && !h.contains(['@', ':']));
    url.chars().all(|c| c.is_ascii_alphanumeric() || "-._~/?#&=+%:,@".contains(c)) && domains.iter().any(|d| ours(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newgrounds_links_are_opened() {
        for u in ["https://www.newgrounds.com/passport?a=1&b=x.y%20z", "https://newgrounds.io/x"] {
            assert!(safe_link(u), "{u}");
        }
        for u in [
            "http://www.newgrounds.com/",
            "https://newgrounds.com.evil.io/",
            "https://evilnewgrounds.com/",
            "https://a@b.newgrounds.com/",
            "https://newgrounds.com/\u{1b}[2J",
            "https://newgrounds.com/$(id)",
            "https://newgrounds.com/`id`;\"",
            "--help",
            "",
        ] {
            assert!(!safe_link(u), "{u}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_program_is_reported() {
        for (program, bad) in [("true", false), ("false", true)] {
            let (tx, rx) = std::sync::mpsc::channel();
            let child = Command::new(program).spawn().expect("programa");
            watch(child, Box::new(move || {
                let _ = tx.send(());
            })).expect("thread");
            assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)).is_ok(), bad, "{program}");
        }
    }
}
