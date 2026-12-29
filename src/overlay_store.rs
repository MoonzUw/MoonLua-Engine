//! Cópias de segurança do que a engine (ou o jogador) acrescentou a um mod em `mods/.overlay/<pasta>/`: `encounters.json`,
//! cenários em Lua, ajustes. Ficam em `overlays/<id>/<n>/`, ao lado de `mods/`, onde apagar um mod não chega.
//!
//! - Apagar um mod guarda o overlay dele antes ([`snapshot`]); se a cópia falhar, nada é apagado.
//! - Um mod que volta (noutra versão, noutra pasta) sem overlay recebe o dele de volta ([`rehydrate`]).
//! - `overlays/<id>/` pode ser copiada para outro computador; [`import`] também aceita uma pasta de overlay solta.
//!
//! De quem é cada cópia está no [`MANIFEST`] dela, comparado por [`crate::mod_identity`]. Os caminhos do manifesto são texto de fora:
//! só entram os relativos sem `..`, e links nunca são seguidos. Programas e bibliotecas não são copiados.

use crate::mod_identity::Identity;
use crate::mods::{MODS_DIR, OVERLAY};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Error, ErrorKind, Result};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DIR: &str = "overlays";
pub const MANIFEST: &str = "overlay.json";
const FILES: &str = "files";
/// Cópias guardadas de cada mod.
const KEEP: usize = 3;
const MAX_DEPTH: usize = 12;
const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// Nada que se possa executar vai junto.
const REFUSED: [&str; 14] = ["exe", "dll", "ndll", "so", "dylib", "bat", "cmd", "com", "msi", "ps1", "sh", "app", "jar", "scr"];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub gb_id: Option<u64>,
    pub folder: String,
    pub name: String,
    /// Unix, em segundos.
    pub saved_at: u64,
    pub files: Vec<Item>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    /// Relativo ao overlay, com `/`.
    pub path: String,
    pub size: u64,
    /// FNV-1a de 64 bits do conteúdo, em hexadecimal.
    pub sum: String,
}

impl Manifest {
    fn who(&self) -> Identity {
        Identity { gb_id: self.gb_id, folder: self.folder.clone(), name: self.name.clone() }
    }
}

/// Uma cópia guardada.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

fn refuse(what: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::InvalidInput, what.to_string())
}

fn sum(bytes: &[u8]) -> String {
    let h = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    format!("{h:016x}")
}

/// `rel` vindo de um manifesto: só nomes comuns, um dentro do outro.
fn safe_rel(rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel);
    let fine = !rel.contains(['\\', ':', '\0']) && p.components().count() <= MAX_DEPTH && p.components().all(|c| matches!(c, Component::Normal(_)));
    (fine && !rel.is_empty() && !refused(p)).then(|| p.to_path_buf())
}

fn refused(p: &Path) -> bool {
    p.extension().is_some_and(|e| REFUSED.iter().any(|r| e.eq_ignore_ascii_case(r)))
}

/// Os arquivos de `root`, relativos a ela, em ordem. Links ficam de fora.
fn walk(root: &Path) -> Result<Vec<PathBuf>> {
    let (mut out, mut dirs, mut bytes) = (Vec::new(), vec![PathBuf::new()], 0u64);
    while let Some(rel) = dirs.pop() {
        for e in fs::read_dir(root.join(&rel))? {
            let e = e?;
            let (kind, rel) = (e.file_type()?, rel.join(e.file_name()));
            if kind.is_dir() {
                if rel.components().count() >= MAX_DEPTH {
                    return Err(refuse(format!("{}: pastas demais", rel.display())));
                }
                dirs.push(rel);
            } else if kind.is_file() && !refused(&rel) {
                bytes += e.metadata()?.len();
                out.push(rel);
                if out.len() > MAX_FILES || bytes > MAX_BYTES {
                    return Err(refuse("overlay grande demais para copiar"));
                }
            } else {
                eprintln!("[overlay] WARN: {} fica fora da cópia (link ou programa)", root.join(&rel).display());
            }
        }
    }
    out.sort();
    Ok(out)
}

fn as_text(rel: &Path) -> Option<String> {
    rel.components().map(|c| c.as_os_str().to_str()).collect::<Option<Vec<_>>>().map(|v| v.join("/"))
}

/// Uma pasta de verdade (não um link) existe em `p`?
fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// Cópias de um mod, da mais nova para a mais velha.
fn copies(dir: &Path) -> Vec<(u64, Snapshot)> {
    let mut v: Vec<(u64, Snapshot)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.file_name().to_str()?.parse().ok()?, e.path())))
        .filter_map(|(n, dir)| {
            let text = fs::read_to_string(dir.join(MANIFEST)).ok()?;
            let manifest = serde_json::from_str(&text).map_err(|e| eprintln!("[overlay] WARN: {} ignorado: {e}", dir.join(MANIFEST).display())).ok()?;
            Some((n, Snapshot { dir, manifest }))
        })
        .collect();
    v.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    v
}

/// A cópia mais nova de cada mod guardado no jogo em `game`.
pub fn list(game: &Path) -> Vec<Snapshot> {
    let mut mods: Vec<PathBuf> = fs::read_dir(game.join(DIR)).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
    mods.sort();
    mods.iter().filter_map(|d| copies(d).into_iter().next()).map(|(_, s)| s).collect()
}

/// A cópia mais nova do mod `who`.
pub fn find(game: &Path, who: &Identity) -> Option<Snapshot> {
    let all: Vec<(usize, Identity)> = list(game).iter().map(|s| s.manifest.who()).enumerate().collect();
    let i = who.find(&all)?;
    list(game).into_iter().nth(i)
}

/// Guarda `overlay` como o de `who`. `None` = não havia nada para guardar. Igual à última cópia, não faz outra.
pub fn snapshot(game: &Path, overlay: &Path, who: &Identity) -> Result<Option<Snapshot>> {
    if !is_real_dir(overlay) {
        return Ok(None);
    }
    let files = walk(overlay)?;
    if files.is_empty() {
        return Ok(None);
    }
    let known = find(game, who);
    let home = match &known {
        Some(s) => s.dir.parent().map(Path::to_path_buf).ok_or_else(|| refuse("cópia sem pasta"))?,
        None => {
            let id = who.gb_id.map(|n| format!("gb-{n}")).or_else(|| who.slug()).unwrap_or_else(|| who.folder.to_lowercase());
            if safe_rel(&id).is_none_or(|p| p.components().count() != 1) || id.starts_with('.') {
                return Err(refuse(format!("`{id}` não serve de nome de pasta")));
            }
            // Já é de outro mod.
            let base = game.join(DIR);
            (1..100).map(|n| if n == 1 { base.join(&id) } else { base.join(format!("{id}-{n}")) }).find(|p| !p.exists()).ok_or_else(|| refuse("sem nome livre"))?
        }
    };
    let next = copies(&home).first().map_or(1, |(n, _)| n + 1);
    let tmp = home.join(format!(".tmp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let mut items = Vec::new();
    let write = |items: &mut Vec<Item>| -> Result<()> {
        for rel in &files {
            let path = as_text(rel).ok_or_else(|| refuse(format!("{}: nome fora do UTF-8", rel.display())))?;
            safe_rel(&path).ok_or_else(|| refuse(format!("{path}: nome que não dá para restaurar")))?;
            let bytes = fs::read(overlay.join(rel))?;
            let to = tmp.join(FILES).join(rel);
            fs::create_dir_all(to.parent().unwrap_or(&tmp))?;
            fs::write(&to, &bytes)?;
            items.push(Item { path, size: bytes.len() as u64, sum: sum(&bytes) });
        }
        Ok(())
    };
    let done = write(&mut items);
    if let Err(e) = done {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    if let Some(s) = known.filter(|s| s.manifest.files == items) {
        let _ = fs::remove_dir_all(&tmp);
        return Ok(Some(s));
    }
    let saved_at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let manifest = Manifest { gb_id: who.gb_id, folder: who.folder.clone(), name: who.name.clone(), saved_at, files: items };
    let dir = home.join(next.to_string());
    fs::write(tmp.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)?;
    fs::rename(&tmp, &dir)?;
    for (_, old) in copies(&home).into_iter().skip(KEEP) {
        let _ = fs::remove_dir_all(old.dir);
    }
    Ok(Some(Snapshot { dir, manifest }))
}

/// Põe os arquivos de `s` em `overlay`. O que já existe lá não muda. Devolve quantos copiou; um arquivo que não confere com o
/// manifesto fica de fora, com aviso.
pub fn restore(s: &Snapshot, overlay: &Path) -> Result<usize> {
    let files = s.dir.join(FILES);
    // Um link no lugar do overlay levaria a escrita para outra pasta.
    if fs::symlink_metadata(overlay).is_ok_and(|m| !m.is_dir()) || !is_real_dir(&files) {
        return Err(refuse(format!("{}: não é uma pasta", overlay.display())));
    }
    let real = files.canonicalize()?;
    let mut n = 0;
    for item in s.manifest.files.iter().take(MAX_FILES) {
        let Some(rel) = safe_rel(&item.path) else {
            eprintln!("[overlay] WARN caminho=\"{}\" ação=recusado", item.path.escape_debug());
            continue;
        };
        let (from, to) = (files.join(&rel), overlay.join(&rel));
        if fs::symlink_metadata(&to).is_ok() {
            continue;
        }
        let inside = from.canonicalize().is_ok_and(|p| p.starts_with(&real)) && fs::symlink_metadata(&from).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES);
        let Some(bytes) = inside.then(|| fs::read(&from).ok()).flatten().filter(|b| sum(b) == item.sum) else {
            eprintln!("[overlay] WARN arquivo=\"{}\" motivo=\"ausente ou diferente da cópia\" ação=pulado", from.display());
            continue;
        };
        let parent = to.parent().unwrap_or(overlay);
        fs::create_dir_all(parent)?;
        // Uma subpasta do overlay também pode ser um link.
        if !parent.canonicalize()?.starts_with(overlay.canonicalize()?) {
            eprintln!("[overlay] WARN: {} sai da pasta do overlay; recusado", to.display());
            continue;
        }
        fs::write(&to, bytes)?;
        n += 1;
    }
    Ok(n)
}

/// Devolve o overlay aos mods de `mods` (pastas em `mods/`) que estão sem ele: o de uma pasta que mudou de nome, ou a cópia
/// guardada. Quantos mods receberam alguma coisa.
pub fn rehydrate(game: &Path, mods: &[Identity]) -> usize {
    let base = game.join(MODS_DIR).join(OVERLAY);
    let missing: Vec<&Identity> = mods.iter().filter(|m| safe_rel(&m.folder).is_some_and(|p| p.components().count() == 1) && fs::symlink_metadata(base.join(&m.folder)).is_err()).collect();
    if missing.is_empty() || (!base.is_dir() && !game.join(DIR).is_dir()) {
        return 0;
    }
    // Overlays cuja pasta de mod não existe mais.
    let orphans: Vec<(String, Identity)> = fs::read_dir(&base)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| fs::symlink_metadata(game.join(MODS_DIR).join(n)).is_err())
        .map(|n| (n.clone(), Identity { gb_id: None, name: n.clone(), folder: n }))
        .collect();
    let everyone: Vec<(usize, Identity)> = mods.iter().cloned().enumerate().collect();
    let mut count = 0;
    for m in missing {
        let mine = |who: &Identity| who.find(&everyone).is_some_and(|i| mods[i] == *m);
        if let Some(old) = m.find(&orphans).filter(|o| orphans.iter().any(|(n, i)| n == o && mine(i))) {
            match fs::rename(base.join(&old), base.join(&m.folder)) {
                Ok(()) => {
                    eprintln!("[overlay] `{}` mudou de pasta: o overlay de `{old}` agora é dele", m.folder);
                    count += 1;
                    continue;
                }
                Err(e) => eprintln!("[overlay] WARN: não movi o overlay de `{old}` para `{}`: {e}", m.folder),
            }
        }
        // Duas versões instaladas ao mesmo tempo: pelo nome não dá para saber de qual é a cópia.
        let Some(s) = find(game, m).filter(|s| mine(&s.manifest.who())) else { continue };
        match restore(&s, &base.join(&m.folder)) {
            Ok(0) => {}
            Ok(n) => {
                eprintln!("[overlay] `{}`: {n} arquivo(s) de volta, de {}", m.folder, s.dir.display());
                count += 1;
            }
            Err(e) => eprintln!("[overlay] WARN: não devolvi o overlay de `{}`: {e}", m.folder),
        }
    }
    if count > 0 {
        crate::assets::clear_listing_cache();
    }
    count
}

/// Leva a cópia mais nova de `who` para `to` (uma pasta nova), no formato que [`import`] lê.
pub fn export(game: &Path, who: &Identity, to: &Path) -> Result<usize> {
    let s = find(game, who).ok_or_else(|| Error::new(ErrorKind::NotFound, "nenhuma cópia deste mod"))?;
    if fs::symlink_metadata(to).is_ok() {
        return Err(Error::new(ErrorKind::AlreadyExists, format!("{} já existe", to.display())));
    }
    let n = restore(&s, &to.join(FILES))?;
    fs::write(to.join(MANIFEST), serde_json::to_vec_pretty(&s.manifest)?)?;
    Ok(n)
}

/// Guarda como cópia a pasta `from`: uma exportada (com [`MANIFEST`]), ou um overlay solto do mod `who`.
pub fn import(game: &Path, from: &Path, who: Option<&Identity>) -> Result<Option<Snapshot>> {
    let manifest = fs::read_to_string(from.join(MANIFEST)).ok().and_then(|t| serde_json::from_str::<Manifest>(&t).ok());
    match (manifest, who) {
        (Some(m), who) => snapshot(game, &from.join(FILES), who.unwrap_or(&m.who())),
        (None, Some(w)) => snapshot(game, from, w),
        (None, None) => Err(refuse(format!("{} não tem {MANIFEST}: diga de que mod é", from.display()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::Tmp;

    fn who(gb_id: Option<u64>, folder: &str) -> Identity {
        Identity { gb_id, folder: folder.into(), name: folder.into() }
    }

    const ENC: &str = "data/songs/a/encounters.json";

    fn overlay(t: &Tmp, folder: &str) -> PathBuf {
        t.0.join("mods/.overlay").join(folder)
    }

    #[test]
    fn a_snapshot_comes_back_to_the_next_version() {
        let t = Tmp::new("store", &[("mods/.overlay/Cross v1.0/data/songs/a/encounters.json", "{\"a\":1}"), ("mods/.overlay/Cross v1.0/x.dll", "MZ")]);
        let s = snapshot(&t.0, &overlay(&t, "Cross v1.0"), &who(None, "Cross v1.0")).expect("copia").expect("tem");
        assert_eq!((s.manifest.files.len(), s.dir.clone()), (1, t.0.join("overlays/cross/1")), "sem o programa");
        // Sem mudança, a mesma cópia.
        assert_eq!(snapshot(&t.0, &overlay(&t, "Cross v1.0"), &who(None, "Cross v1.0")).expect("copia"), Some(s));
        fs::remove_dir_all(t.0.join("mods/.overlay")).expect("apaga");
        assert_eq!(rehydrate(&t.0, &[who(Some(7), "cross-v1-1"), who(None, "outro")]), 1);
        assert_eq!(fs::read_to_string(overlay(&t, "cross-v1-1").join(ENC)).expect("voltou"), "{\"a\":1}");
        assert!(!overlay(&t, "outro").exists());
        // Já tem overlay: nada muda.
        fs::write(overlay(&t, "cross-v1-1").join(ENC), "meu").expect("grava");
        assert_eq!(rehydrate(&t.0, &[who(Some(7), "cross-v1-1")]), 0);
        // Mudou: outra cópia, no mesmo lugar, e só as últimas ficam.
        for n in 0..5 {
            fs::write(overlay(&t, "cross-v1-1").join(ENC), n.to_string()).expect("grava");
            snapshot(&t.0, &overlay(&t, "cross-v1-1"), &who(Some(7), "cross-v1-1")).expect("copia");
        }
        assert_eq!(copies(&t.0.join("overlays/cross")).iter().map(|c| c.0).collect::<Vec<_>>(), [6, 5, 4]);
        assert_eq!(list(&t.0).len(), 1);
    }

    #[test]
    fn a_renamed_folder_keeps_its_overlay_and_doubt_changes_nothing() {
        let t = Tmp::new("rename", &[("mods/.overlay/Cross v1/a.json", "1"), ("mods/Cross v2/pack.json", "{}")]);
        assert_eq!(rehydrate(&t.0, &[who(None, "Cross v2")]), 1);
        assert!(overlay(&t, "Cross v2").join("a.json").is_file() && !overlay(&t, "Cross v1").exists());
        let t = Tmp::new("doubt", &[("mods/.overlay/Cross v1/a.json", "1")]);
        assert_eq!(rehydrate(&t.0, &[who(None, "Cross v2"), who(None, "Cross v3")]), 0);
        assert!(overlay(&t, "Cross v1").is_dir());
    }

    #[test]
    fn a_hostile_copy_writes_nothing_outside() {
        let t = Tmp::new("hostile", &[("fora.txt", "segredo"), ("overlays/m/1/files/bom.json", "1"), ("overlays/m/1/files/ruim.json", "trocado")]);
        let item = |path: &str, body: &str| Item { path: path.into(), size: body.len() as u64, sum: sum(body.as_bytes()) };
        let files = vec![item("../../../../fora.txt", "segredo"), item("/etc/x", ""), item("a/../b", ""), item("x.dll", ""), item("C:\\x", ""), item("ruim.json", "2"), item("bom.json", "1")];
        let m = Manifest { folder: "m-legal".into(), name: "m-legal".into(), files, ..Default::default() };
        fs::write(t.0.join("overlays/m/1").join(MANIFEST), serde_json::to_vec(&m).expect("json")).expect("grava");
        assert_eq!(rehydrate(&t.0, &[who(None, "m-legal"), who(None, ".."), who(None, "a/b")]), 1);
        let names: Vec<_> = walk(&overlay(&t, "m-legal")).expect("lista");
        assert_eq!(names, [PathBuf::from("bom.json")]);
        for bad in ["", "..", "a/..", "/x", "a\\b", "c:x", "./x", "a/b.EXE"] {
            assert!(safe_rel(bad).is_none(), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let t = Tmp::new("links", &[("fora/segredo.json", "x"), ("mods/.overlay/m/a.json", "1")]);
        std::os::unix::fs::symlink(t.0.join("fora"), overlay(&t, "m").join("dentro")).expect("link");
        let s = snapshot(&t.0, &overlay(&t, "m"), &who(Some(3), "m")).expect("copia").expect("tem");
        assert_eq!(s.manifest.files.len(), 1);
        std::os::unix::fs::symlink(t.0.join("fora"), overlay(&t, "n")).expect("link");
        assert!(restore(&s, &overlay(&t, "n")).is_err() && snapshot(&t.0, &overlay(&t, "n"), &who(None, "n")).expect("ok").is_none());
    }

    #[test]
    fn exports_and_imports() {
        let t = Tmp::new("export", &[("mods/.overlay/m-um/a/b.json", "1"), ("solto/c.json", "2")]);
        snapshot(&t.0, &overlay(&t, "m-um"), &who(Some(3), "m-um")).expect("copia");
        assert_eq!(export(&t.0, &who(Some(3), "x"), &t.0.join("leva")).expect("exporta"), 1);
        assert!(export(&t.0, &who(Some(3), "x"), &t.0.join("leva")).is_err(), "não escreve por cima");
        let other = Tmp::new("export2", &[]);
        let got = import(&other.0, &t.0.join("leva"), None).expect("importa").expect("tem");
        assert_eq!((got.manifest.gb_id, got.manifest.files[0].path.as_str()), (Some(3), "a/b.json"));
        assert!(import(&other.0, &t.0.join("solto"), None).is_err());
        assert!(import(&other.0, &t.0.join("solto"), Some(&who(None, "dois"))).expect("importa").is_some());
        assert_eq!(list(&other.0).len(), 2);
    }
}
