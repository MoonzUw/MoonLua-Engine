//! Abre um pacote baixado: `.zip` com o leitor da engine ([`super::unzip`]); `.7z` e `.rar` com o programa do sistema que os
//! souber ler (`bsdtar`/`tar` do libarchive, `7z` ou `unrar`), como o `ffmpeg` dos vídeos. Nenhuma crate nova.
//!
//! Os nomes são conferidos **antes** de extrair ([`super::install::safe_rel_path`]) e a pasta é varrida depois: um link simbólico
//! recusa o pacote inteiro. Nada de dentro do pacote é executado.

use super::install::safe_rel_path;
use super::{unzip, Cancel, DlError, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// O mesmo limite do leitor de `.zip`.
const MAX_TOTAL: u64 = 8 * 1024 * 1024 * 1024;
const MAX_LISTING: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    SevenZip,
    Rar,
}

impl Kind {
    /// Pelo conteúdo: a extensão mente.
    pub fn of(path: &Path) -> Result<Self> {
        let mut head = Vec::new();
        std::fs::File::open(path)?.take(8).read_to_end(&mut head)?;
        if head.starts_with(b"PK") {
            Ok(Self::Zip)
        } else if head.starts_with(b"Rar!") {
            Ok(Self::Rar)
        } else if head.starts_with(b"7z\xBC\xAF\x27\x1C") {
            Ok(Self::SevenZip)
        } else {
            Err(DlError::BadZip("nao e um .zip, .7z nem .rar"))
        }
    }

    fn of_name(name: &str) -> Option<Self> {
        match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "zip" => Some(Self::Zip),
            "7z" => Some(Self::SevenZip),
            "rar" => Some(Self::Rar),
            _ => None,
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::SevenZip => ".7z",
            Self::Rar => ".rar",
        }
    }
}

/// Tem extensão de pacote?
pub fn is_package(name: &str) -> bool {
    Kind::of_name(name).is_some()
}

/// Este computador consegue abrir `name`? `Err` = por que não.
pub fn can_open(name: &str) -> Result<()> {
    match Kind::of_name(name) {
        Some(Kind::Zip) => Ok(()),
        // Nos testes o resultado não pode depender do que a máquina tem instalado.
        Some(k) if !cfg!(test) && Tool::find(k).is_some() => Ok(()),
        Some(k) => Err(DlError::NeedsTool(k.ext())),
        None => Err(DlError::Unsupported("deste arquivo".into())),
    }
}

/// Programa do sistema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    /// libarchive: lê os dois formatos.
    Bsd(&'static str),
    Seven(&'static str),
    Unrar,
}

impl Tool {
    fn find(kind: Kind) -> Option<Self> {
        let sevens = [Self::Seven("7zz"), Self::Seven("7z"), Self::Seven("7za")];
        let mut all = vec![Self::Bsd("bsdtar")];
        // O `tar.exe` do Windows 10 em diante é o do libarchive; no Linux, `tar` é o do GNU, que não lê nenhum dos dois.
        if cfg!(windows) {
            all.push(Self::Bsd("tar"));
        }
        all.extend(sevens);
        if kind == Kind::Rar {
            all.push(Self::Unrar);
        }
        all.into_iter().find(|t| t.runs())
    }

    fn program(self) -> &'static str {
        match self {
            Self::Bsd(p) | Self::Seven(p) => p,
            Self::Unrar => "unrar",
        }
    }

    fn runs(self) -> bool {
        let arg = if matches!(self, Self::Bsd(_)) { "--version" } else { "--help" };
        Command::new(self.program()).arg(arg).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
    }

    /// Lista os nomes, um por linha.
    fn list(self, file: &Path) -> Command {
        let mut c = Command::new(self.program());
        match self {
            Self::Bsd(_) => c.arg("-tf").arg(file),
            Self::Seven(_) => c.args(["l", "-slt", "-ba", "-p-", "--"]).arg(file),
            Self::Unrar => c.args(["lb", "-p-", "--"]).arg(file),
        };
        c
    }

    fn unpack(self, file: &Path, dest: &Path) -> Command {
        let mut c = Command::new(self.program());
        match self {
            Self::Bsd(_) => c.arg("-xf").arg(file).arg("-C").arg(dest).args(["--no-same-owner", "--no-same-permissions"]),
            Self::Seven(_) => {
                let mut out = std::ffi::OsString::from("-o");
                out.push(dest);
                c.args(["x", "-y", "-p-"]).arg(out).arg("--").arg(file)
            }
            Self::Unrar => {
                // A barra do fim diz ao `unrar` que é uma pasta.
                let mut out = dest.as_os_str().to_owned();
                out.push(std::path::MAIN_SEPARATOR_STR);
                c.args(["x", "-y", "-p-", "-o+", "--"]).arg(file).arg(out)
            }
        };
        c
    }

    fn names(self, listing: &str) -> Vec<String> {
        match self {
            Self::Seven(_) => listing.lines().filter_map(|l| l.strip_prefix("Path = ")).map(str::to_owned).collect(),
            _ => listing.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty()).map(str::to_owned).collect(),
        }
    }
}

fn quiet(c: &mut Command) -> std::io::Result<Child> {
    c.stdin(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Espera o programa, olhando o cancelamento.
fn wait(mut child: Child, cancel: &Cancel, watch: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    loop {
        if let Err(e) = cancel.check().and_then(|()| watch()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        match child.try_wait()? {
            Some(s) if s.success() => return Ok(()),
            Some(_) => return Err(DlError::BadZip("o programa do sistema nao conseguiu abri-lo")),
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Tamanho do que há em `dir`. Um link simbólico é erro.
fn measure(dir: &Path) -> Result<u64> {
    let mut total = 0;
    for e in std::fs::read_dir(dir)?.flatten() {
        let t = e.file_type()?;
        if t.is_symlink() {
            return Err(DlError::UnsafePath("link simbolico".into()));
        }
        total += if t.is_dir() { measure(&e.path())? } else { e.metadata()?.len() };
    }
    Ok(total)
}

/// Extrai `file` em `dest` (pasta nova e vazia). `keep` escolhe o que sai do `.zip`; os outros formatos saem inteiros, e quem chama
/// limpa. Devolve quantos arquivos o `keep` deixou de fora.
pub fn extract(file: &Path, dest: &Path, keep: &dyn Fn(&Path) -> bool, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<usize> {
    let kind = Kind::of(file)?;
    if kind == Kind::Zip {
        return unzip::extract_some(file, dest, keep, cancel, progress);
    }
    let tool = Tool::find(kind).ok_or(DlError::NeedsTool(kind.ext()))?;
    let mut child = quiet(tool.list(file).stdout(Stdio::piped()))?;
    let mut listing = Vec::new();
    if let Some(out) = child.stdout.take() {
        out.take(MAX_LISTING).read_to_end(&mut listing)?;
    }
    wait(child, cancel, &mut || Ok(()))?;
    let names = tool.names(&String::from_utf8_lossy(&listing));
    if names.is_empty() {
        return Err(DlError::BadZip("pacote vazio ou protegido por senha"));
    }
    for n in &names {
        safe_rel_path(n)?;
    }
    let mut ticks = 0u32;
    let child = quiet(tool.unpack(file, dest).stdout(Stdio::null()))?;
    wait(child, cancel, &mut || {
        ticks += 1;
        if ticks % 10 == 0 {
            // Arquivos ainda a nascer podem falhar na medida; a varredura do fim é a que vale.
            match measure(dest) {
                Ok(n) if n > MAX_TOTAL => return Err(DlError::TooBig),
                Ok(n) => progress(n, 0),
                Err(_) => {}
            }
        }
        Ok(())
    })?;
    let total = measure(dest)?;
    if total > MAX_TOTAL {
        return Err(DlError::TooBig);
    }
    progress(total, total);
    Ok(0)
}

/// Pasta temporária de extração ao lado de `near`, para o que sair dela mudar de lugar com um `rename`.
pub fn sibling(near: &Path, tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let parent = near.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    parent.join(format!(".{tag}-{}-{n}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_come_from_the_content() {
        let p = std::env::temp_dir().join(format!("moonlua-formato-{}", std::process::id()));
        for (head, want) in [
            (&b"PK\x03\x04...."[..], Ok(Kind::Zip)),
            (b"Rar!\x1a\x07\x01\x00", Ok(Kind::Rar)),
            (b"7z\xBC\xAF\x27\x1C\0\x04", Ok(Kind::SevenZip)),
            (b"<html>", Err(DlError::BadZip("nao e um .zip, .7z nem .rar"))),
            (b"", Err(DlError::BadZip("nao e um .zip, .7z nem .rar"))),
        ] {
            std::fs::write(&p, head).expect("arquivo");
            assert_eq!(Kind::of(&p), want);
        }
        let _ = std::fs::remove_file(&p);
        assert_eq!(can_open("A.ZIP"), Ok(()));
        assert_eq!(can_open("a.rar"), Err(DlError::NeedsTool(".rar")));
        assert!(can_open("a.exe").is_err() && !is_package("zip"));
    }

    #[test]
    fn listings_are_read_and_links_are_refused() {
        let seven = "Path = Mod\\assets\\a.png\nSize = 3\n\nPath = ../fora\nSize = 1\n";
        assert_eq!(Tool::Seven("7z").names(seven), ["Mod\\assets\\a.png", "../fora"]);
        assert_eq!(Tool::Bsd("bsdtar").names("a/\r\na/b.png\n\n"), ["a/", "a/b.png"]);
        #[cfg(unix)]
        {
            let d = sibling(&std::env::temp_dir().join("x"), "medida");
            std::fs::create_dir_all(d.join("a")).expect("pasta");
            std::fs::write(d.join("a/b"), b"123").expect("arquivo");
            assert_eq!(measure(&d), Ok(3));
            std::os::unix::fs::symlink("/etc", d.join("a/l")).expect("link");
            assert!(matches!(measure(&d), Err(DlError::UnsafePath(_))));
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// Com um programa do sistema, se houver.
    #[test]
    fn seven_zip_goes_through_the_system_tool() {
        let Some(tool) = Tool::find(Kind::SevenZip) else { return };
        let d = sibling(&std::env::temp_dir().join("x"), "sete");
        std::fs::create_dir_all(d.join("in/assets")).expect("pasta");
        std::fs::create_dir_all(d.join("out")).expect("pasta");
        std::fs::write(d.join("in/assets/a.txt"), b"oi").expect("arquivo");
        let made = match tool {
            Tool::Bsd(p) => Command::new(p).args(["--format", "7zip", "-cf"]).arg(d.join("a.7z")).arg("-C").arg(d.join("in")).arg("assets").status(),
            _ => Command::new(tool.program()).current_dir(d.join("in")).args(["a", "../a.7z", "assets"]).stdout(Stdio::null()).status(),
        };
        if made.is_ok_and(|s| s.success()) {
            extract(&d.join("a.7z"), &d.join("out"), &|_| true, &Cancel::default(), &mut |_, _| {}).expect("extrair");
            assert_eq!(std::fs::read(d.join("out/assets/a.txt")).ok().as_deref(), Some(&b"oi"[..]));
        }
        let _ = std::fs::remove_dir_all(d);
    }
}
