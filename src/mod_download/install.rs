//! Instalação: `mods/.staging/<tarefa>/` → `mods/<slug>`, com `.moonlua-meta.json`.
//!
//! O mod só aparece em `mods/` depois de inteiro (um `rename` no fim). Erro ou cancelamento apagam a pasta temporária e
//! deixam a versão anterior como estava.
//!
//! Um pacote com um jogo completo passa por [`super::import`]; uma pasta de mod entra como veio, menos os programas. O que a engine
//! acrescentou à versão anterior ([`crate::mods::OVERLAY`]) é guardado antes da troca.

use super::api::{profile_url, ModEntry, RemoteFile};
use super::net::Http;
use super::{archive, import, Cancel, DlError, Phase, Progress, Result};
use crate::mods::{CODENAME_META, CONTENT_DIRS, MERGE_DIR, PACK_JSON, POLYMOD_META};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Pasta temporária dentro de `mods/` (o ponto a esconde da busca de mods).
pub const STAGING: &str = ".staging";
pub const META_FILE: &str = ".moonlua-meta.json";
const SOURCE: &str = "gamebanana";
const MAX_META: u64 = 64 * 1024;
const MAX_DOWNLOAD: u64 = 4 * 1024 * 1024 * 1024;
/// Sobras de um jogo que caiu no meio são apagadas depois disto.
const STALE: Duration = Duration::from_secs(24 * 3600);

/// Pastas que só um mod tem na raiz, além de [`CONTENT_DIRS`].
const EXTRA_DIRS: [&str; 11] =
    ["music", "sounds", "fonts", "videos", "weeks", "characters", "shaders", "achievements", "preload", "shared", MERGE_DIR];

/// De onde veio um mod instalado (`.moonlua-meta.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub source: String,
    /// Id do mod no GameBanana.
    pub id: u64,
    pub name: String,
    pub version: String,
    /// `_tsDateUpdated` do mod quando foi baixado.
    pub updated: u64,
    pub file_id: u64,
    pub file: String,
    pub file_version: String,
    pub url: String,
    /// Unix, em segundos.
    pub installed_at: u64,
}

impl Meta {
    fn new(m: &ModEntry, f: &RemoteFile) -> Self {
        Self {
            source: SOURCE.into(),
            id: m.id,
            name: m.name.clone(),
            version: m.version.clone(),
            updated: m.updated,
            file_id: f.id,
            file: f.name.clone(),
            file_version: f.version.clone(),
            url: profile_url(m.id),
            installed_at: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        }
    }

    pub fn read(mod_dir: &Path) -> Option<Self> {
        let p = mod_dir.join(META_FILE);
        if fs::metadata(&p).ok()?.len() > MAX_META {
            return None;
        }
        let m: Self = serde_json::from_slice(&fs::read(p).ok()?).ok()?;
        (m.source == SOURCE && m.id != 0).then_some(m)
    }

    /// O GameBanana tem algo mais novo?
    pub fn outdated(&self, m: &ModEntry) -> bool {
        m.updated > self.updated || m.version != self.version
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub meta: Meta,
    /// Nome da pasta em `mods/`.
    pub folder: String,
    /// Tomou o lugar de uma versão anterior.
    pub replaced: bool,
}

/// Mods de `mods_dir` que vieram do downloader, por id.
pub fn scan_installed(mods_dir: &Path) -> HashMap<u64, Meta> {
    let Ok(rd) = fs::read_dir(mods_dir) else { return HashMap::new() };
    rd.flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| Meta::read(&e.path()))
        .map(|m| (m.id, m))
        .collect()
}

/// Caminho relativo seguro para um nome vindo de um pacote. Recusa `..`, caminho absoluto, letra de unidade, `:`
/// (fluxos do NTFS), caracteres de controle e nomes reservados do Windows. `\` vale como `/`. Vazio = a própria raiz.
pub fn safe_rel_path(name: &str) -> Result<PathBuf> {
    let refuse = || {
        let shown: String = name.chars().filter(char::is_ascii_graphic).take(40).collect();
        Err(DlError::UnsafePath(shown))
    };
    if name.starts_with(['/', '\\']) || name.len() > 1024 || name.chars().any(|c| c.is_control() || c == ':') {
        return refuse();
    }
    let mut path = PathBuf::new();
    for part in name.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        // O Windows corta pontos e espaços do fim: ".. " viraria "..".
        if part.trim_end_matches(['.', ' ']).is_empty() || part.len() > 255 || is_reserved(part) {
            return refuse();
        }
        path.push(part);
    }
    Ok(path)
}

/// `CON`, `NUL`, `COM1`... com ou sem extensão.
fn is_reserved(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => true,
        s => s.len() == 4 && (s.starts_with("COM") || s.starts_with("LPT")) && matches!(s.as_bytes()[3], b'1'..=b'9'),
    }
}

/// Nome de pasta em `mods/`: minúsculas ASCII, dígitos e `-`.
pub fn slug(name: &str, id: u64) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if s.len() >= 48 {
            break;
        }
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if c != '\'' && !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    s.truncate(s.trim_end_matches('-').len());
    // Um mod chamado "Images" não pode virar o `images/` da pasta `mods/` global.
    if s.is_empty() || is_reserved(&s) || is_content_dir(&s) { format!("mod-{id}") } else { s }
}

fn is_content_dir(name: &str) -> bool {
    CONTENT_DIRS.iter().chain(&EXTRA_DIRS).any(|d| d.eq_ignore_ascii_case(name))
}

struct Listing {
    dirs: Vec<String>,
    files: Vec<String>,
}

fn list(dir: &Path) -> Result<Listing> {
    let mut l = Listing { dirs: Vec::new(), files: Vec::new() };
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type()?.is_dir() { l.dirs.push(name) } else { l.files.push(name) }
    }
    Ok(l)
}

fn has_ext(name: &str, exts: &[&str]) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| exts.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// A raiz do mod dentro do que foi extraído: desce enquanto houver uma pasta só (e, no máximo, leia-mes soltos, que
/// descem junto).
fn find_root(extracted: &Path) -> Result<PathBuf> {
    let mut root = extracted.to_path_buf();
    loop {
        let l = list(&root)?;
        if is_mod_root(&l) {
            return Ok(root);
        }
        if l.files.iter().any(|f| has_ext(f, &["exe", "apk", "ipa", "dmg", "appimage"])) {
            return Err(DlError::NotAMod("e um jogo completo"));
        }
        let only_docs = l.files.iter().all(|f| has_ext(f, &["txt", "md", "url", "rtf", "pdf", "html"]));
        let [inner] = l.dirs.as_slice() else {
            return Err(DlError::NotAMod(if l.dirs.is_empty() { "sem pastas de conteudo" } else { "varias pastas no pacote" }));
        };
        if !only_docs {
            return Err(DlError::NotAMod("sem pastas de conteudo"));
        }
        let inner = root.join(inner);
        for f in &l.files {
            let to = inner.join(f);
            if !to.exists() {
                fs::rename(root.join(f), to)?;
            }
        }
        root = inner;
    }
}

/// Pasta da tarefa em `mods/.staging/`, apagada em qualquer saída.
struct Staging(PathBuf);

impl Staging {
    fn new(mods_dir: &Path) -> Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let base = mods_dir.join(STAGING);
        fs::create_dir_all(&base)?;
        // `.staging` como link levaria a escrita (e a limpeza) para fora de `mods/`.
        if fs::symlink_metadata(&base)?.file_type().is_symlink() {
            return Err(DlError::UnsafePath("mods/.staging e um link".into()));
        }
        for e in fs::read_dir(&base)?.flatten() {
            let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a > STALE) {
                let _ = fs::remove_dir_all(e.path());
            }
        }
        let dir = base.join(format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        // Sobra de um processo antigo com o mesmo pid.
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}

/// Já é a raiz de um mod: tem uma pasta de conteúdo ou um arquivo de metadados.
fn is_mod_root(l: &Listing) -> bool {
    let marker = |n: &String| [PACK_JSON, POLYMOD_META, CODENAME_META].iter().any(|m| m.eq_ignore_ascii_case(n));
    l.dirs.iter().any(|d| is_content_dir(d)) || l.files.iter().any(marker)
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        // Só sai se estiver vazia.
        if let Some(base) = self.0.parent() {
            let _ = fs::remove_dir(base);
        }
    }
}

/// Onde instalar: a pasta que já é deste mod, senão uma livre. Nunca por cima de uma pasta do usuário.
fn target_dir(mods_dir: &Path, m: &ModEntry) -> Result<PathBuf> {
    if let Ok(rd) = fs::read_dir(mods_dir) {
        let mut own: Vec<PathBuf> = rd
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .filter(|p| Meta::read(p).is_some_and(|x| x.id == m.id))
            .collect();
        own.sort();
        if let Some(p) = own.into_iter().next() {
            return Ok(p);
        }
    }
    let base = slug(&m.name, m.id);
    let ids = if m.id == 0 { (2..100).map(|n| format!("{base}-{n}")).collect() } else { vec![format!("{base}-{}", m.id)] };
    std::iter::once(base)
        .chain(ids)
        .map(|n| mods_dir.join(n))
        // Uma pasta apagada à mão pode ter deixado os arquivos da engine: eles são dela, não de outro mod.
        .find(|p| fs::symlink_metadata(p).is_err())
        .ok_or_else(|| DlError::Io("ja existe uma pasta com o nome deste mod em mods/".into()))
}

/// Baixa `f`, extrai e instala. Bloqueia: rode numa [`super::Task`].
pub fn download_and_install(
    http: &dyn Http,
    mods_dir: &Path,
    m: &ModEntry,
    f: &RemoteFile,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Progress),
) -> Result<Installed> {
    if let Some(why) = &f.blocked {
        return Err(why.clone());
    }
    if f.size > MAX_DOWNLOAD {
        return Err(DlError::TooBig);
    }
    let staging = Staging::new(mods_dir)?;
    let zip = staging.0.join("pacote.zip");
    download(http, f, &zip, cancel, progress)?;
    let source = import::Source { name: m.name.clone(), kind: SOURCE, gb_id: Some(m.id) };
    let root = unpack(&zip, &staging, &source, cancel, progress)?;
    fs::remove_file(&zip)?;
    put_in_place(mods_dir, &staging, &root, m, Meta::new(m, f), cancel)
}

/// Instala um pacote ou a pasta de um jogo que já está neste computador. `entry` = o mod do GameBanana de que ele é um mirror.
pub fn install_local(mods_dir: &Path, source: &Path, entry: Option<&ModEntry>, cancel: &Cancel, progress: &mut dyn FnMut(Progress)) -> Result<Installed> {
    let stem = if source.is_dir() { source.file_name() } else { source.file_stem() };
    let file = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let own = ModEntry { name: super::api::clean(&stem.map(|n| n.to_string_lossy().replace(['_', '+'], " ")).unwrap_or_default()), ..Default::default() };
    let m = entry.unwrap_or(&own);
    let from = import::Source { name: m.name.clone(), kind: if entry.is_some() { "mirror" } else { "local" }, gb_id: entry.map(|e| e.id) };
    let staging = Staging::new(mods_dir)?;
    install_from(mods_dir, source, file, m, &from, entry.is_none(), staging, cancel, progress)
}

/// Baixa o arquivo de um mirror do MediaFire para `mods/.staging/` e instala.
pub fn install_mirror(http: &dyn Http, mods_dir: &Path, url: &str, entry: Option<&ModEntry>, cancel: &Cancel, progress: &mut dyn FnMut(Progress)) -> Result<Installed> {
    let staging = Staging::new(mods_dir)?;
    // O nome do arquivo está no próprio link: `/file/<chave>/<nome>/file`.
    let path = url.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/').trim_end_matches("/file");
    let file = super::api::clean(&percent_decode(path.rsplit('/').next().unwrap_or_default()));
    let own = ModEntry { name: file.rsplit_once('.').map_or(file.as_str(), |f| f.0).replace(['_', '+'], " "), ..Default::default() };
    let m = entry.unwrap_or(&own);
    let from = import::Source { name: m.name.clone(), kind: "mirror", gb_id: entry.map(|e| e.id) };
    let package = staging.0.join("pacote.zip");
    super::mediafire::download(http, url, &package, MAX_DOWNLOAD, cancel, progress)?;
    install_from(mods_dir, &package, file, m, &from, entry.is_none(), staging, cancel, progress)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// O resto da instalação de um pacote ou pasta que já está no disco. `alone` = não se sabe de que mod do GameBanana é.
#[allow(clippy::too_many_arguments)]
fn install_from(
    mods_dir: &Path,
    source: &Path,
    file: String,
    m: &ModEntry,
    from: &import::Source,
    alone: bool,
    staging: Staging,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Progress),
) -> Result<Installed> {
    let root = if source.is_dir() {
        let root = staging.0.join("mod");
        import::import_with(source, &root, from, cancel, progress)?;
        root
    } else {
        unpack(source, &staging, from, cancel, progress)?
    };
    let remote = RemoteFile { id: 0, name: file, size: 0, version: String::new(), description: String::new(), unscanned: true, blocked: None };
    let mut meta = Meta::new(m, &remote);
    if alone {
        (meta.source, meta.url) = ("local".into(), String::new());
    }
    put_in_place(mods_dir, &staging, &root, m, meta, cancel)
}

/// Extrai `package` e devolve a pasta do mod: a que veio nele, ou a montada a partir do jogo completo.
fn unpack(package: &Path, staging: &Staging, source: &import::Source, cancel: &Cancel, progress: &mut dyn FnMut(Progress)) -> Result<PathBuf> {
    let files = staging.0.join("arquivos");
    fs::create_dir(&files)?;
    let out_of_disk = std::cell::RefCell::new(Vec::new());
    let keep = |p: &Path| {
        let ok = !import::is_binary(p);
        if !ok {
            out_of_disk.borrow_mut().push(p.to_path_buf());
        }
        ok
    };
    let left = archive::extract(package, &files, &keep, cancel, &mut |done, total| progress(Progress { phase: Phase::Extract, done, total }))?;
    let links = import::only_links(&files);
    if !links.is_empty() {
        return Err(DlError::OnlyLinks(links));
    }
    // Uma pasta de mod que tenha um `assets/` dentro continua a ser uma pasta de mod.
    let game = import::find_game(&files, left > 0).filter(|g| {
        g.ancestors().take_while(|a| a.starts_with(&files)).all(|a| list(a).is_ok_and(|l| !is_mod_root(&l)))
    });
    if let Some(game) = game {
        let root = staging.0.join("mod");
        let mut r = import::collect(&game, &root, true, cancel, progress)?;
        r.discarded += left;
        import::finish(&root, source, &mut r)?;
        return Ok(root);
    }
    let root = find_root(&files)?;
    let mut dropped = out_of_disk.into_inner();
    dropped.extend(import::remove_binaries(&root)?);
    dropped.sort();
    dropped.dedup();
    if !dropped.is_empty() {
        eprintln!("[mods] WARN: {}: {} programa(s) do pacote ficaram de fora; o mod continua ativo", source.name, dropped.len());
        report_dropped(&root, &source.name, &dropped).iter().for_each(|l| eprintln!("{l}"));
    }
    Ok(root)
}

/// Uma linha por programa que ficou de fora: o que é, por que não roda, e quem no mod o chama.
fn report_dropped(root: &Path, name: &str, dropped: &[PathBuf]) -> Vec<String> {
    const MAX: usize = 12;
    let mut out: Vec<String> = dropped
        .iter()
        .take(MAX)
        .map(|p| {
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let what = match ext.as_str() {
                "ndll" | "dll" | "so" | "dylib" => "biblioteca nativa",
                _ => "executável",
            };
            // `ndllexample.ndll` e `ndllexample-debug.dll` são chamadas pelo nome sem extensão.
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let users = crate::script_entry::callers(root, &stem);
            let effect = match users.as_slice() {
                [] => "nenhum script do mod a chama".to_owned(),
                l => format!("chamada em {}; só essa função fica de fora", l.join(", ")),
            };
            format!("[mods] WARN: {name}: programa=\"{}\" tipo=\"{what}\" motivo=\"código de máquina de terceiros não é executado\" efeito=\"{effect}\"", p.display())
        })
        .collect();
    if dropped.len() > MAX {
        out.push(format!("[mods] WARN: {name}: e mais {}", dropped.len() - MAX));
    }
    out
}

/// Grava a origem em `root` e põe a pasta em `mods/`.
fn put_in_place(mods_dir: &Path, staging: &Staging, root: &Path, m: &ModEntry, meta: Meta, cancel: &Cancel) -> Result<Installed> {
    let json = serde_json::to_vec_pretty(&meta).map_err(|e| DlError::Io(e.to_string()))?;
    fs::write(root.join(META_FILE), json)?;

    let target = target_dir(mods_dir, m)?;
    cancel.check()?;
    match crate::mods::save_overlay(&target, root) {
        Ok(0) => {}
        Ok(n) => eprintln!("[mods] {n} arquivo(s) da engine guardados em mods/{}/", crate::mods::OVERLAY),
        Err(e) => eprintln!("[mods] WARN: não guardei os arquivos da engine de {}: {e}", target.display()),
    }
    let replaced = swap_in(root, &target, &staging.0.join("anterior"))?;
    let folder = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(Installed { meta, folder, replaced })
}

/// Põe `new` em `target`. A versão anterior espera em `old` e volta se a troca falhar.
fn swap_in(new: &Path, target: &Path, old: &Path) -> Result<bool> {
    let replaced = target.exists();
    if replaced {
        fs::rename(target, old)?;
    }
    if let Err(e) = fs::rename(new, target) {
        if replaced {
            fs::rename(old, target)?;
        }
        return Err(e.into());
    }
    Ok(replaced)
}

/// Baixa para `<to>.part`; `to` só passa a existir com o arquivo inteiro e do tamanho certo.
fn download(http: &dyn Http, f: &RemoteFile, to: &Path, cancel: &Cancel, progress: &mut dyn FnMut(Progress)) -> Result<()> {
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let done = download_part(http, f, &part, cancel, progress).and_then(|()| Ok(fs::rename(&part, to)?));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done
}

/// O arquivo sai fechado daqui: o Windows não renomeia um aberto.
fn download_part(http: &dyn Http, f: &RemoteFile, to: &Path, cancel: &Cancel, progress: &mut dyn FnMut(Progress)) -> Result<()> {
    let mut out = BufWriter::new(fs::File::create(to)?);
    let mut got = 0u64;
    let limit = if f.size > 0 { f.size } else { MAX_DOWNLOAD };
    progress(Progress { phase: Phase::Download, done: 0, total: f.size });
    http.get(&f.url(), cancel, &mut |chunk, announced| {
        cancel.check()?;
        got += chunk.len() as u64;
        if got > limit {
            return Err(DlError::TooBig);
        }
        out.write_all(chunk)?;
        let total = if f.size > 0 { f.size } else { announced.unwrap_or(0) };
        progress(Progress { phase: Phase::Download, done: got, total });
        Ok(())
    })?;
    out.flush()?;
    if f.size > 0 && got != f.size {
        return Err(DlError::Incomplete { got, want: f.size });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::net::Sink;
    use super::super::unzip::tests::make_zip;
    use super::*;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("moonlua-install-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(p.join("mods")).expect("pasta");
            Self(p)
        }
        fn mods(&self) -> PathBuf {
            self.0.join("mods")
        }
        fn write(&self, rel: &str, body: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
            fs::write(p, body).expect("arquivo");
        }
        fn read(&self, rel: &str) -> Option<String> {
            fs::read_to_string(self.0.join(rel)).ok()
        }
        fn names(&self) -> Vec<String> {
            let mut v: Vec<String> =
                fs::read_dir(self.mods()).expect("ler").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            v.sort();
            v
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Entrega o corpo em pedaços; cancela depois de `cancel_after` pedaços.
    struct Fixed(Result<Vec<u8>>, usize);
    impl Http for Fixed {
        fn get(&self, url: &str, cancel: &Cancel, sink: Sink) -> Result<()> {
            assert_eq!(url, "https://gamebanana.com/dl/9");
            let body = self.0.clone()?;
            for (i, c) in body.chunks(64).enumerate() {
                if i == self.1 {
                    cancel.cancel();
                }
                sink(c, None)?;
            }
            Ok(())
        }
    }

    fn entry(name: &str, version: &str) -> ModEntry {
        ModEntry { id: 42, name: name.into(), version: version.into(), updated: 100, ..Default::default() }
    }

    fn file(size: usize) -> RemoteFile {
        RemoteFile { id: 9, name: "a.zip".into(), size: size as u64, version: "1".into(), description: String::new(), unscanned: false, blocked: None }
    }

    fn run(t: &Tmp, m: &ModEntry, zip: Vec<u8>) -> Result<Installed> {
        let f = file(zip.len());
        download_and_install(&Fixed(Ok(zip), usize::MAX), &t.mods(), m, &f, &Cancel::default(), &mut |_| {})
    }

    /// O log diz qual programa ficou de fora, por quê, e quem o chama. O mod entra assim mesmo.
    #[test]
    fn a_native_library_is_left_out_by_name_and_the_mod_stays() {
        let t = Tmp::new("ndll");
        let script = br#"static var f = NdllUtil.getFunction("janela", "fica_transparente", 4);"#;
        let zip = make_zip(&[("Mod N/ndlls/janela-windows.ndll", b"MZ", 0), ("Mod N/ndlls/janela.ndll", b"MZ", 0), ("Mod N/data/global.hx", script, 0), ("Mod N/images/a.png", b"png", 0)]);
        let i = run(&t, &entry("Mod N", "1"), zip).expect("instalar");
        let root = t.0.join("mods").join(&i.folder);
        assert!(root.join("data/global.hx").is_file() && !root.join("ndlls/janela.ndll").exists());
        let l = report_dropped(&root, "Mod N", &["ndlls/janela.ndll".into(), "outra.dll".into(), "Mod.exe".into()]);
        assert_eq!(l.len(), 3);
        assert!(l[0].starts_with("[mods] WARN: Mod N: programa=\"ndlls/janela.ndll\"") && l[0].contains("biblioteca nativa") && l[0].contains("data/global.hx"), "{}", l[0]);
        assert!(l[1].contains("nenhum script") && l[2].contains("executável"), "{l:?}");
        assert_eq!(report_dropped(&root, "x", &vec![PathBuf::from("a.exe"); 40]).len(), 13);
    }

    #[test]
    fn path_guard() {
        for (name, want) in [("a/b.png", "a/b.png"), ("a\\b", "a/b"), ("./a//b/", "a/b"), ("...a/v1.0.", "...a/v1.0."), ("Vs. Alguém", "Vs. Alguém"), ("", ""), ("console.txt", "console.txt"), ("..foo", "..foo")] {
            assert_eq!(safe_rel_path(name).ok(), Some(PathBuf::from(want)), "{name}");
        }
        for name in [
            "..", "../a", "a/../b", "a\\..\\b", "a/..", "/a", "\\a", "//srv/x", "\\\\srv\\x", "C:\\a", "c:a", "a:fluxo", ".. /a", ".../a", "a/. ./b",
            "a\0b", "a\nb", "NUL", "nul.txt", "a/COM1", "lpt9.log",
        ] {
            assert!(matches!(safe_rel_path(name), Err(DlError::UnsafePath(_))), "{name:?}");
        }
        assert!(safe_rel_path(&"a".repeat(256)).is_err());
        // O que passa nunca sai da pasta.
        for name in ["a/b.png", "./a", "x\\y"] {
            assert!(safe_rel_path(name).expect("seguro").components().all(|c| matches!(c, std::path::Component::Normal(_))));
        }
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("VS. VAMP!", 1), "vs-vamp");
        assert_eq!(slug("Smoke 'Em Out Struggle", 1), "smoke-em-out-struggle");
        for odd in ["", "!!!", "\u{30DF}\u{30AF}", "Images", "con", "../.."] {
            assert_eq!(slug(odd, 7), "mod-7", "{odd}");
        }
        assert!(slug(&"ab ".repeat(100), 1).len() <= 48);
    }

    #[test]
    fn flattens_the_wrapper_and_writes_metadata() {
        let t = Tmp::new("ok");
        let zip = make_zip(&[("leia.txt", b"creditos", 0), ("mods/Mod X/pack.json", b"{}", 0), ("mods/Mod X/images/a.png", b"png", 0)]);
        let i = run(&t, &entry("Mod X", "1.0"), zip).expect("instalar");
        assert_eq!((i.folder.as_str(), i.replaced), ("mod-x", false));
        assert_eq!(t.read("mods/mod-x/images/a.png").as_deref(), Some("png"));
        assert_eq!(t.read("mods/mod-x/leia.txt").as_deref(), Some("creditos"));
        assert_eq!(t.names(), ["mod-x"], "sem .staging");
        let raw: serde_json::Value = serde_json::from_str(&t.read("mods/mod-x/.moonlua-meta.json").expect("meta")).expect("json");
        assert_eq!((raw["id"].as_u64(), raw["version"].as_str(), raw["file_id"].as_u64()), (Some(42), Some("1.0"), Some(9)));
        assert_eq!(scan_installed(&t.mods()).get(&42), Some(&i.meta));
        assert!(!i.meta.outdated(&entry("Mod X", "1.0")));
        assert!(i.meta.outdated(&entry("Mod X", "1.1")));
    }

    #[test]
    fn a_content_folder_alone_is_the_mod_itself() {
        let t = Tmp::new("conteudo");
        run(&t, &entry("Skin", ""), make_zip(&[("images/a.png", b"x", 0)])).expect("instalar");
        assert_eq!(t.read("mods/skin/images/a.png").as_deref(), Some("x"));
    }

    #[test]
    fn update_replaces_only_its_own_folder() {
        let t = Tmp::new("troca");
        t.write("mods/mod-x/data/do-usuario.txt", "meu");
        let i = run(&t, &entry("Mod X", "1"), make_zip(&[("data/velho", b"1", 0)])).expect("1a");
        assert_eq!((i.folder.as_str(), i.replaced), ("mod-x-42", false));
        // Mudou de nome no site: continua na mesma pasta, sem sobras da versão velha.
        let i = run(&t, &entry("Mod X 2", "2"), make_zip(&[("data/novo", b"2", 0)])).expect("2a");
        assert_eq!((i.folder.as_str(), i.replaced), ("mod-x-42", true));
        assert!(t.read("mods/mod-x-42/data/velho").is_none());
        assert_eq!(t.read("mods/mod-x-42/data/novo").as_deref(), Some("2"));
        assert_eq!(t.read("mods/mod-x/data/do-usuario.txt").as_deref(), Some("meu"));
        // Uma atualização que falha não mexe no que já estava.
        assert!(run(&t, &entry("Mod X", "3"), make_zip(&[("data/a", b"3", 0), ("../x", b"", 0)])).is_err());
        assert_eq!(t.read("mods/mod-x-42/data/novo").as_deref(), Some("2"));
        assert_eq!(t.names(), ["mod-x", "mod-x-42"]);
    }

    #[test]
    fn the_package_only_gets_its_name_when_complete() {
        let t = Tmp::new("part");
        let to = t.0.join("pacote.zip");
        let part = t.0.join("pacote.zip.part");
        let go = |http: Fixed, size: usize| {
            let r = download(&http, &file(size), &to, &Cancel::default(), &mut |p| {
                assert!(p.done == 0 || (part.exists() && !to.exists()), "durante o download só existe o .part");
            });
            assert!(!part.exists(), "sobrou o .part");
            assert_eq!(to.exists(), r.is_ok());
            r
        };
        let body = vec![7u8; 200];
        assert_eq!(go(Fixed(Err(DlError::Http(500)), 99), 200), Err(DlError::Http(500)));
        assert_eq!(go(Fixed(Ok(body.clone()), 2), 200), Err(DlError::Cancelled));
        assert_eq!(go(Fixed(Ok(body.clone()), 99), 201), Err(DlError::Incomplete { got: 200, want: 201 }));
        assert_eq!(go(Fixed(Ok(body.clone()), 99), 200), Ok(()));
        assert_eq!(fs::read(&to).ok(), Some(body));
    }

    #[test]
    fn failures_leave_nothing_behind() {
        let t = Tmp::new("falhas");
        let good = make_zip(&[("data/a", &[b'x'; 500], 0)]);
        let go = |http: &Fixed, f: &RemoteFile| {
            let r = download_and_install(http, &t.mods(), &entry("M", ""), f, &Cancel::default(), &mut |_| {});
            assert!(t.names().is_empty(), "sobrou {:?}", t.names());
            r.expect_err("devia falhar")
        };
        assert_eq!(go(&Fixed(Ok(good.clone()), 3), &file(good.len())), DlError::Cancelled);
        assert_eq!(go(&Fixed(Err(DlError::RateLimited(5)), 99), &file(1)), DlError::RateLimited(5));
        assert!(matches!(go(&Fixed(Ok(good.clone()), 99), &file(good.len() + 1)), DlError::Incomplete { .. }));
        assert_eq!(go(&Fixed(Ok(good.clone()), 99), &file(10)), DlError::TooBig);
        // Com ou sem o programa do sistema, um `.rar` estragado é um erro.
        go(&Fixed(Ok(b"Rar!\x1a\x07\x01\x00".to_vec()), 99), &file(8));
        assert!(matches!(go(&Fixed(Ok(b"<html>".to_vec()), 99), &file(0)), DlError::BadZip(_)));
        let blocked = RemoteFile { blocked: Some(DlError::Infected), ..file(good.len()) };
        assert_eq!(go(&Fixed(Ok(good), 99), &blocked), DlError::Infected);
        for (zip, why) in [
            (make_zip(&[("Jogo/Funkin.exe", b"MZ", 0), ("Jogo/plugins/a", b"", 0)]), "sem pastas de conteudo"),
            (make_zip(&[("A/images/a", b"", 0), ("B/images/a", b"", 0)]), "varias pastas no pacote"),
            (make_zip(&[("foto.png", b"", 0)]), "sem pastas de conteudo"),
        ] {
            let n = zip.len();
            assert_eq!(go(&Fixed(Ok(zip), usize::MAX), &file(n)), DlError::NotAMod(why));
        }
    }

    #[test]
    fn a_complete_game_is_imported_and_keeps_its_place() {
        let t = Tmp::new("jogo");
        let zip = |song: &str| {
            let (inst, chart) = (format!("J/assets/songs/{song}/Inst.ogg"), format!("J/assets/data/{song}/{song}.json"));
            make_zip(&[("J/Funkin.exe", b"MZ", 0), (&inst, b"i", 0), (&chart, br#"{"song":{"song":"X","bpm":100,"notes":[]}}"#, 0)])
        };
        let m = entry("Mario's Madness", "2");
        let i = run(&t, &m, zip("a")).expect("importar");
        assert_eq!((i.folder.as_str(), i.replaced), ("marios-madness", false));
        assert!(t.read("mods/marios-madness/songs/a/Inst.ogg").is_some() && t.read("mods/marios-madness/data/a/a.json").is_some());
        let meta: serde_json::Value = serde_json::from_str(&t.read("mods/marios-madness/meta.json").expect("meta")).expect("json");
        assert_eq!((meta["gb_id"].as_u64(), meta["source"].as_str(), meta["imported_from_executable"].as_bool()), (Some(42), Some("gamebanana"), Some(true)));
        assert_eq!(scan_installed(&t.mods()).len(), 1);
        // Atualizar troca a pasta, e o que a engine acrescentou fica à parte.
        t.write("mods/marios-madness/data/songs/a/encounters.json", "{}");
        t.write("mods/marios-madness/images/do-usuario.png", "x");
        assert!(run(&t, &m, zip("b")).expect("atualizar").replaced);
        assert!(t.read("mods/marios-madness/songs/a/Inst.ogg").is_none() && t.read("mods/marios-madness/songs/b/Inst.ogg").is_some());
        assert_eq!(t.read("mods/.overlay/marios-madness/data/songs/a/encounters.json").as_deref(), Some("{}"));
        assert_eq!(t.names(), [".overlay", "marios-madness"]);
    }

    #[test]
    fn local_packages_and_link_packages() {
        let t = Tmp::new("local");
        let pack = |name: &str, files: &[(&str, &[u8], u32)]| {
            let p = t.0.join(name);
            fs::write(&p, make_zip(files)).expect("zip");
            p
        };
        let go = |p: &Path, e: Option<&ModEntry>| install_local(&t.mods(), p, e, &Cancel::default(), &mut |_| {});
        let game = pack("Marios+Madness_v2.zip", &[("assets/images/a.png", b"x", 0), ("x.exe", b"MZ", 0)]);
        // Sem dizer de que mod é: nome do arquivo, e não aparece como instalado do site.
        let i = go(&game, None).expect("local");
        assert_eq!((i.folder.as_str(), i.meta.source.as_str(), scan_installed(&t.mods()).len()), ("marios-madness-v2", "local", 0));
        assert_eq!(go(&game, None).expect("outra vez").folder, "marios-madness-v2-2");
        // Vindo da página dele: é aquele mod.
        let i = go(&game, Some(&entry("Mario's Madness", "2"))).expect("mirror");
        assert_eq!((i.folder.as_str(), scan_installed(&t.mods()).get(&42).map(|m| m.id)), ("marios-madness", Some(42)));
        assert!(t.read("mods/marios-madness/meta.json").expect("meta").contains("\"mirror\""));
        assert!(game.is_file(), "o pacote do usuário fica onde estava");
        // Só links: o erro os leva para a tela.
        let links = pack("links.zip", &[("LINKS/drive.txt", b"https://drive.google.com/file/d/1/view", 0)]);
        assert!(matches!(go(&links, None), Err(DlError::OnlyLinks(l)) if l.len() == 1 && l[0].host() == "drive.google.com"));
        // Pasta de mod com `assets/` dentro continua como veio.
        let plain = pack("comum.zip", &[("M/pack.json", b"{}", 0), ("M/assets/images/a.png", b"x", 0), ("M/tool.exe", b"MZ", 0)]);
        go(&plain, None).expect("comum");
        assert!(t.read("mods/comum/assets/images/a.png").is_some() && t.read("mods/comum/tool.exe").is_none() && t.read("mods/comum/meta.json").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_staging_folder_is_refused() {
        let t = Tmp::new("link");
        fs::create_dir_all(t.0.join("fora")).expect("pasta");
        std::os::unix::fs::symlink(t.0.join("fora"), t.mods().join(STAGING)).expect("link");
        let r = run(&t, &entry("M", ""), make_zip(&[("data/a", b"", 0)]));
        assert!(matches!(r, Err(DlError::UnsafePath(_))));
        assert_eq!(fs::read_dir(t.0.join("fora")).expect("ler").count(), 0);
    }
}
