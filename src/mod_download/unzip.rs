//! Leitor de `.zip` (com zip64), só com `std`. Confere todos os caminhos **antes** de escrever qualquer arquivo.

use super::install::safe_rel_path;
use super::{inflate, Cancel, DlError, Result};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Take, Write};
use std::path::{Path, PathBuf};

/// Limites contra "zip bomb".
const MAX_ENTRIES: u64 = 100_000;
const MAX_TOTAL: u64 = 8 * 1024 * 1024 * 1024;
const MAX_DIRECTORY: u64 = 64 * 1024 * 1024;

const END_LEN: u64 = 22;
const LOCATOR_LEN: u64 = 20;

struct Entry {
    path: PathBuf,
    dir: bool,
    method: u16,
    crc: u32,
    packed: u64,
    size: u64,
    offset: u64,
}

fn u16_at(b: &[u8], i: usize) -> Result<u16> {
    b.get(i..i + 2).and_then(|s| s.try_into().ok()).map(u16::from_le_bytes).ok_or(DlError::BadZip("cabecalho cortado"))
}

fn u32_at(b: &[u8], i: usize) -> Result<u32> {
    b.get(i..i + 4).and_then(|s| s.try_into().ok()).map(u32::from_le_bytes).ok_or(DlError::BadZip("cabecalho cortado"))
}

fn u64_at(b: &[u8], i: usize) -> Result<u64> {
    b.get(i..i + 8).and_then(|s| s.try_into().ok()).map(u64::from_le_bytes).ok_or(DlError::BadZip("cabecalho cortado"))
}

fn read_at(f: &mut File, at: u64, len: u64) -> Result<Vec<u8>> {
    f.seek(SeekFrom::Start(at))?;
    let mut v = Vec::new();
    f.take(len).read_to_end(&mut v)?;
    if v.len() as u64 == len { Ok(v) } else { Err(DlError::BadZip("arquivo cortado")) }
}

/// Lixo que os compactadores acrescentam.
fn is_junk(path: &Path) -> bool {
    path.starts_with("__MACOSX")
        || path.file_name().is_some_and(|n| [".DS_Store", "Thumbs.db", "desktop.ini"].iter().any(|j| n.eq_ignore_ascii_case(j)))
}

/// Lê o diretório central. Um caminho inseguro, link simbólico ou entrada cifrada recusa o pacote inteiro.
fn read_entries(f: &mut File) -> Result<Vec<Entry>> {
    let len = f.seek(SeekFrom::End(0))?;
    let tail_len = len.min(END_LEN + 0xFFFF);
    let tail = read_at(f, len - tail_len, tail_len)?;
    let end = tail
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .filter(|i| tail.len() - i >= END_LEN as usize)
        .ok_or(DlError::BadZip("nao e um .zip completo"))?;
    let (mut count, mut size, mut start) =
        (u64::from(u16_at(&tail, end + 10)?), u64::from(u32_at(&tail, end + 12)?), u64::from(u32_at(&tail, end + 16)?));
    if count == 0xFFFF || size == 0xFFFF_FFFF || start == 0xFFFF_FFFF {
        let end_at = len - tail_len + end as u64;
        if let Some(at) = end_at.checked_sub(LOCATOR_LEN) {
            let loc = read_at(f, at, LOCATOR_LEN)?;
            if loc.starts_with(b"PK\x06\x07") {
                let z = read_at(f, u64_at(&loc, 8)?, 56)?;
                if !z.starts_with(b"PK\x06\x06") {
                    return Err(DlError::BadZip("zip64 corrompido"));
                }
                (count, size, start) = (u64_at(&z, 32)?, u64_at(&z, 40)?, u64_at(&z, 48)?);
            }
        }
    }
    if count > MAX_ENTRIES || size > MAX_DIRECTORY {
        return Err(DlError::TooBig);
    }
    let dir = read_at(f, start, size)?;
    let mut entries = Vec::new();
    let mut at = 0usize;
    for _ in 0..count {
        let h = dir.get(at..).unwrap_or_default();
        if !h.starts_with(b"PK\x01\x02") {
            return Err(DlError::BadZip("diretorio corrompido"));
        }
        let (flags, method) = (u16_at(h, 8)?, u16_at(h, 10)?);
        let (name_len, extra_len, comment_len) =
            (usize::from(u16_at(h, 28)?), usize::from(u16_at(h, 30)?), usize::from(u16_at(h, 32)?));
        let name = h.get(46..46 + name_len).ok_or(DlError::BadZip("cabecalho cortado"))?;
        let extra = h.get(46 + name_len..46 + name_len + extra_len).ok_or(DlError::BadZip("cabecalho cortado"))?;
        let mut e = Entry {
            path: PathBuf::new(),
            dir: name.ends_with(b"/") || name.ends_with(b"\\"),
            method,
            crc: u32_at(h, 16)?,
            packed: u64::from(u32_at(h, 20)?),
            size: u64::from(u32_at(h, 24)?),
            offset: u64::from(u32_at(h, 42)?),
        };
        zip64_sizes(extra, &mut e)?;
        let name = String::from_utf8_lossy(name);
        // Tipo Unix no topo dos atributos externos.
        if (u32_at(h, 38)? >> 16) & 0o170000 == 0o120000 {
            return Err(DlError::UnsafePath("link simbolico".into()));
        }
        at += 46 + name_len + extra_len + comment_len;
        e.path = safe_rel_path(&name)?;
        if e.path.as_os_str().is_empty() || is_junk(&e.path) {
            continue;
        }
        if flags & 1 != 0 {
            return Err(DlError::BadZip("protegido por senha"));
        }
        if !e.dir && method != 0 && method != 8 {
            return Err(DlError::BadZip("metodo de compressao nao suportado"));
        }
        entries.push(e);
    }
    Ok(entries)
}

/// Campo extra 0x0001: só traz os valores que não couberam em 32 bits, nesta ordem.
fn zip64_sizes(mut extra: &[u8], e: &mut Entry) -> Result<()> {
    while extra.len() >= 4 {
        let (id, len) = (u16_at(extra, 0)?, usize::from(u16_at(extra, 2)?));
        let Some(body) = extra.get(4..4 + len) else { return Ok(()) };
        if id == 1 {
            let mut at = 0;
            for v in [&mut e.size, &mut e.packed, &mut e.offset] {
                if *v == 0xFFFF_FFFF {
                    *v = u64_at(body, at)?;
                    at += 8;
                }
            }
            return Ok(());
        }
        extra = &extra[4 + len..];
    }
    Ok(())
}

/// Extrai `zip` em `dest` (pasta nova e vazia). `progress(feito, total)` em bytes descomprimidos.
pub fn extract(zip: &Path, dest: &Path, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    extract_some(zip, dest, &|_| true, cancel, progress).map(|_| ())
}

/// Como [`extract`], só com os arquivos que `keep` aceita: os outros nem chegam ao disco. Devolve quantos ficaram de fora.
pub fn extract_some(zip: &Path, dest: &Path, keep: &dyn Fn(&Path) -> bool, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<usize> {
    let mut f = File::open(zip)?;
    let mut entries = read_entries(&mut f)?;
    let before = entries.len();
    entries.retain(|e| e.dir || keep(&e.path));
    let left_out = before - entries.len();
    let total = entries.iter().fold(0u64, |t, e| t.saturating_add(e.size));
    if total > MAX_TOTAL {
        return Err(DlError::TooBig);
    }
    let mut done = 0u64;
    progress(0, total);
    for e in &entries {
        cancel.check()?;
        let path = dest.join(&e.path);
        if e.dir {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let local = read_at(&mut f, e.offset, 30)?;
        if !local.starts_with(b"PK\x03\x04") {
            return Err(DlError::BadZip("entrada corrompida"));
        }
        f.seek(SeekFrom::Current(i64::from(u16_at(&local, 26)?) + i64::from(u16_at(&local, 28)?)))?;
        let mut data: Take<&mut File> = (&mut f).take(e.packed);
        let mut out = BufWriter::new(File::create(&path)?);
        let (mut crc, mut written) = (Crc::new(), 0u64);
        let mut sink = |chunk: &[u8]| -> Result<()> {
            cancel.check()?;
            written += chunk.len() as u64;
            // O tamanho declarado já passou no limite total: ninguém escreve além dele.
            if written > e.size {
                return Err(DlError::BadZip("arquivo maior que o declarado"));
            }
            crc.update(chunk);
            out.write_all(chunk)?;
            done += chunk.len() as u64;
            progress(done, total);
            Ok(())
        };
        if e.method == 8 {
            inflate::inflate(&mut data, &mut sink)?;
        } else {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = data.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                sink(&buf[..n])?;
            }
        }
        out.flush()?;
        if written != e.size || crc.finish() != e.crc {
            return Err(DlError::BadZip("arquivo corrompido (CRC)"));
        }
    }
    Ok(left_out)
}

struct Crc(u32);

impl Crc {
    const TABLE: [u32; 256] = {
        let mut t = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };

    fn new() -> Self {
        Self(!0)
    }

    fn update(&mut self, data: &[u8]) {
        for &b in data {
            self.0 = Self::TABLE[usize::from(self.0 as u8 ^ b)] ^ (self.0 >> 8);
        }
    }

    fn finish(self) -> u32 {
        !self.0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// `.zip` sem compressão: `(nome, conteúdo, atributos externos)`.
    pub(crate) fn make_zip(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let (mut out, mut dir) = (Vec::new(), Vec::new());
        for (name, data, attr) in files {
            let mut c = Crc::new();
            c.update(data);
            let mut common = Vec::new();
            common.extend_from_slice(&[0; 8]); // flags, método 0, hora, data
            common.extend_from_slice(&c.finish().to_le_bytes());
            common.extend_from_slice(&(data.len() as u32).to_le_bytes());
            common.extend_from_slice(&(data.len() as u32).to_le_bytes());
            common.extend_from_slice(&(name.len() as u16).to_le_bytes());
            common.extend_from_slice(&[0, 0]);
            dir.extend_from_slice(b"PK\x01\x02\x14\x03\x14\x00");
            dir.extend_from_slice(&common);
            dir.extend_from_slice(&[0; 6]); // comentário, disco, atributos internos
            dir.extend_from_slice(&attr.to_le_bytes());
            dir.extend_from_slice(&(out.len() as u32).to_le_bytes());
            dir.extend_from_slice(name.as_bytes());
            out.extend_from_slice(b"PK\x03\x04\x14\x00");
            out.extend_from_slice(&common);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
        }
        let start = out.len() as u32;
        let n = (files.len() as u16).to_le_bytes();
        out.extend_from_slice(&dir);
        out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        out.extend_from_slice(&n);
        out.extend_from_slice(&n);
        out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("moonlua-unzip-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(p.join("out")).expect("pasta");
            Self(p)
        }
        fn extract(&self, zip: &[u8]) -> Result<()> {
            let z = self.0.join("a.zip");
            std::fs::write(&z, zip).expect("zip");
            extract(&z, &self.0.join("out"), &Cancel::default(), &mut |d, t| assert!(d <= t))
        }
        fn files(&self) -> usize {
            std::fs::read_dir(self.0.join("out")).expect("ler").count()
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn crc_check_value() {
        let mut c = Crc::new();
        c.update(b"123456789");
        assert_eq!(c.finish(), 0xCBF4_3926);
    }

    #[test]
    fn extracts_files_folders_and_skips_junk() {
        let t = Tmp::new("ok");
        let zip = make_zip(&[("Mod/", b"", 0), ("Mod\\data\\a.txt", b"oi", 0), ("Mod/vazio", b"", 0), ("__MACOSX/x", b"x", 0), ("Mod/.DS_Store", b"x", 0)]);
        t.extract(&zip).expect("extrair");
        assert_eq!(std::fs::read(t.0.join("out/Mod/data/a.txt")).ok().as_deref(), Some(&b"oi"[..]));
        assert!(t.0.join("out/Mod/vazio").is_file());
        assert!(!t.0.join("out/Mod/.DS_Store").exists());
        assert_eq!(t.files(), 1);
    }

    #[test]
    fn one_unsafe_entry_refuses_the_package_before_writing_anything() {
        for (name, attr) in [("../fora.txt", 0), ("/etc/x", 0), ("a/../../b", 0), ("C:\\x", 0), ("link", 0o120777 << 16)] {
            let t = Tmp::new("ruim");
            let r = t.extract(&make_zip(&[("bom.txt", b"1", 0), (name, b"2", attr)]));
            assert!(matches!(r, Err(DlError::UnsafePath(_))), "{name}: {r:?}");
            assert_eq!(t.files(), 0, "{name}");
            assert!(!t.0.join("fora.txt").exists());
        }
    }

    #[test]
    fn damaged_archives_are_errors() {
        let good = make_zip(&[("a.txt", b"conteudo", 0)]);
        let t = Tmp::new("dano");
        for cut in 0..good.len() {
            assert!(t.extract(&good[..cut]).is_err(), "cortado em {cut}");
        }
        // Qualquer byte trocado: nunca panic.
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0xFF;
            let _ = t.extract(&bad);
        }
        let mut bad = good.clone();
        let at = bad.windows(8).position(|w| w == b"conteudo").expect("dados");
        bad[at] = b'X';
        assert_eq!(t.extract(&bad), Err(DlError::BadZip("arquivo corrompido (CRC)")));
    }

    #[test]
    fn cancel_stops_extraction() {
        let t = Tmp::new("cancela");
        let z = t.0.join("a.zip");
        std::fs::write(&z, make_zip(&[("a", b"1", 0)])).expect("zip");
        let c = Cancel::default();
        c.cancel();
        assert_eq!(extract(&z, &t.0.join("out"), &c, &mut |_, _| {}), Err(DlError::Cancelled));
    }
}
