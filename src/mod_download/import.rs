//! Mods que vêm como jogo completo (categoria "Executables" do GameBanana): tira só os assets e os charts e monta uma pasta de mod
//! que roda aqui.
//!
//! 1. Acha a raiz do jogo, mesmo aninhada: a pasta com `assets/` (e talvez `mods/`).
//! 2. Diz de que engine veio ([`Origin`]).
//! 3. Junta as camadas do jogo numa só, da de menor para a de maior prioridade: bibliotecas de semana, `preload/`, `assets/`,
//!    `shared/`, `mods/` e os pacotes ativos de `mods/`; no NightmareVision, `content/` e os pacotes dela.
//! 4. Só passa o que está na [`WHITELIST`]. Executável, biblioteca e runtime nunca saem do pacote, nem com a extensão trocada.
//! 5. Arruma nomes, charts e personagens ([`crate::compat`]) e grava o `meta.json`.
//!
//! Nada do pacote é executado.

use super::install::STAGING;
use super::{archive, Cancel, DlError, Phase, Progress, Result};
use crate::compat::{self, entries, lower, Origin};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Extensões que entram num mod importado.
pub const WHITELIST: [&str; 18] =
    ["json", "png", "xml", "txt", "ogg", "wav", "mp3", "mp4", "webm", "lua", "hx", "hxc", "hxs", "frag", "vert", "ttf", "otf", "hscript"];
/// Extensões que nenhum mod, importado ou não, leva para o disco.
const BINARIES: [&str; 22] = [
    "exe", "dll", "ndll", "so", "dylib", "pdb", "bat", "cmd", "com", "msi", "scr", "ps1", "vbs", "jar", "apk", "ipa", "dmg", "appimage", "hdll", "lib",
    "sh", "lnk",
];
/// Onde o conteúdo de um jogo fica dentro de `assets/` (ou de um mod).
const CONTENT: [&str; 19] = [
    "data", "songs", "images", "music", "sounds", "fonts", "videos", "shaders", "characters", "weeks", "stages", "scripts", "custom_events",
    "custom_notetypes", "achievements", "dialogue", "source", "states", "title",
];
/// `meta.json` de um mod importado.
pub const META: &str = "meta.json";
const MAX_DEPTH: usize = 7;

/// De onde o pacote veio.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    /// `gamebanana`, `mirror` ou `local`.
    pub kind: &'static str,
    /// Id no GameBanana, se houver.
    pub gb_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportReport {
    pub origin: Origin,
    /// Arquivos que entraram.
    pub files: usize,
    /// Fora da lista: executáveis, bibliotecas, runtimes.
    pub discarded: usize,
    /// Iguais aos que o jogo já tem.
    pub stock: usize,
    pub songs: compat::SongReport,
    /// Personagens que ganharam um JSON.
    pub characters: Vec<String>,
    pub shaders: usize,
}

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Pode entrar num mod importado?
pub fn is_asset(p: &Path) -> bool {
    WHITELIST.contains(&ext_of(p).as_str())
}

/// Nunca vai para o disco. Uma biblioteca do Linux pode vir como `libx.so.5`.
pub fn is_binary(p: &Path) -> bool {
    BINARIES.contains(&ext_of(p).as_str()) || lower(p).contains(".so.")
}

/// O começo do arquivo é o de um programa (Windows, Linux, macOS), seja qual for o nome dele?
fn looks_executable(p: &Path) -> bool {
    let mut head = [0u8; 4];
    let n = std::fs::File::open(p).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    let magic = [[0xCF, 0xFA, 0xED, 0xFE], [0xCE, 0xFA, 0xED, 0xFE], [0xCA, 0xFE, 0xBA, 0xBE], *b"\x7FELF"];
    n >= 2 && head.starts_with(b"MZ") || n == 4 && magic.contains(&head)
}

fn is_content(name: &str) -> bool {
    CONTENT.contains(&name) || ["preload", "shared"].contains(&name)
}

/// Pastas de pacotes de um jogo: a da Psych e a do NightmareVision.
const PACK_DIRS: [&str; 2] = [crate::mods::MODS_DIR, crate::mods::CONTENT_DIR];

/// `p` é um pacote dentro de uma de [`PACK_DIRS`]?
pub(crate) fn is_pack(p: &Path) -> bool {
    p.is_dir() && !is_content(&lower(p)) && entries(p).iter().any(|c| c.is_dir() && is_content(&lower(c)))
}

/// `dir` é a pasta de um jogo? Precisa de `assets/` com conteúdo, ou de um executável ao lado de uma de [`PACK_DIRS`]. `program`: a extração já
/// deixou um executável de fora.
fn is_game(dir: &Path, program: bool) -> bool {
    let list = entries(dir);
    let assets = list.iter().any(|p| lower(p) == "assets" && entries(p).iter().any(|c| c.is_dir() && is_content(&lower(c))));
    let program = || program || list.iter().any(|p| p.is_file() && (ext_of(p) == "exe" || looks_executable(p)));
    assets || (list.iter().any(|p| PACK_DIRS.contains(&&*lower(p)) && p.is_dir()) && program())
}

/// A pasta do jogo dentro de `dir`, a mais rasa. Pasta de mod comum (sem `assets/` nem executável) = `None`.
pub fn find_game(dir: &Path, program: bool) -> Option<PathBuf> {
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..MAX_DEPTH {
        if let Some(d) = level.iter().find(|d| is_game(d, program)) {
            return Some(d.clone());
        }
        level = level.iter().flat_map(|d| entries(d)).filter(|p| p.is_dir() && !is_link(p)).take(500).collect();
        if level.is_empty() {
            return None;
        }
    }
    None
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

fn sub(dir: &Path, name: &str) -> Option<PathBuf> {
    entries(dir).into_iter().find(|p| p.is_dir() && lower(p) == name)
}

/// Pacotes de `mods/` (ou `content/`) em uso, do de menor para o de maior prioridade. `modsList.txt` diz a ordem (o primeiro vence) e quem está
/// desligado.
fn packs(game: &Path, mods: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = entries(mods).into_iter().filter(|p| is_pack(p)).collect();
    let list = [game.join(crate::mods::MODS_LIST), mods.join(crate::mods::MODS_LIST)].iter().find_map(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let order: Vec<(String, bool)> = list.lines().filter_map(|l| l.trim().rsplit_once('|')).map(|(n, on)| (n.to_lowercase(), on.trim() != "0")).collect();
    let place = |p: &PathBuf| order.iter().position(|(n, _)| *n == lower(p));
    found.retain(|p| place(p).is_none_or(|i| order[i].1));
    found.sort_by_key(|p| std::cmp::Reverse(place(p).unwrap_or(usize::MAX)));
    found
}

/// Uma camada: a pasta e, se ela for de um jogo inteiro, só estas subpastas dela.
struct Layer {
    root: PathBuf,
    content_only: bool,
}

/// As camadas do jogo, da de menor para a de maior prioridade.
fn layers(game: &Path) -> Vec<Layer> {
    let mut out = Vec::new();
    let mut push = |root: PathBuf, content_only| out.push(Layer { root, content_only });
    if let Some(assets) = sub(game, "assets") {
        // Bibliotecas de semana (`week2/`, `tutorial/`...): pastas com `images/` ou `sounds/` dentro.
        for lib in entries(&assets).into_iter().filter(|p| p.is_dir() && !is_content(&lower(p))) {
            if ["images", "sounds", "music", "data"].iter().any(|d| sub(&lib, d).is_some()) {
                push(lib, true);
            }
        }
        for lib in ["preload"] {
            if let Some(p) = sub(&assets, lib) {
                push(p, true);
            }
        }
        let shared = sub(&assets, "shared");
        push(assets, true);
        if let Some(p) = shared {
            push(p, true);
        }
    }
    for mods in PACK_DIRS.iter().filter_map(|d| sub(game, d)) {
        push(mods.clone(), true);
        for p in packs(game, &mods) {
            push(p, false);
        }
    }
    out
}

/// Camadas de um jogo inteiro posto em `mods/` sem importar, além da raiz e de `assets/`, `preload/` e `shared/`: `(por cima, por
/// baixo)`, da de maior para a de menor prioridade.
pub fn extra_layers(root: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut above = Vec::new();
    for mods in PACK_DIRS.iter().rev().filter_map(|d| sub(root, d)) {
        above.extend(packs(root, &mods).into_iter().rev());
        above.push(mods);
    }
    let known = |p: &PathBuf| is_content(&lower(p));
    let library = |p: &PathBuf| ["images", "sounds", "music", "data", "songs"].iter().any(|d| sub(p, d).is_some());
    let below = sub(root, "assets").map(|a| entries(&a).into_iter().filter(|p| p.is_dir() && !known(p) && library(p)).collect()).unwrap_or_default();
    (above, below)
}

/// Arquivos de `dir`, com o caminho relativo a ela. Links não são seguidos.
fn walk(dir: &Path, rel: &Path, out: &mut Vec<(PathBuf, PathBuf)>) {
    for p in entries(dir).into_iter().filter(|p| !is_link(p)) {
        let Some(name) = p.file_name() else { continue };
        if name.to_string_lossy().starts_with("__MACOSX") || name == ".DS_Store" {
            continue;
        }
        let rel = rel.join(name);
        if p.is_dir() {
            walk(&p, &rel, out);
        } else {
            out.push((p, rel));
        }
    }
}

/// O jogo já tem este arquivo, igual?
fn is_stock(base: &[PathBuf], rel: &Path, file: &Path) -> bool {
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
    let mine = size(file);
    base.iter().map(|r| r.join(rel)).filter(|p| size(p).is_some() && size(p) == mine).any(|p| std::fs::read(p).ok() == std::fs::read(file).ok())
}

/// [`import_with`] sem mod do GameBanana, sem cancelamento e sem progresso.
pub fn import_executable_mod(source_path: &Path, target_dir: &Path) -> Result<ImportReport> {
    let name = source_path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let source = Source { name, kind: "local", gb_id: None };
    import_with(source_path, target_dir, &source, &Cancel::default(), &mut |_| {})
}

/// Importa `source_path` (pacote ou pasta) para `target_dir`, que não pode existir ou tem de estar vazia. Um erro não deixa nada
/// para trás.
pub fn import_with(source_path: &Path, target_dir: &Path, source: &Source, cancel: &Cancel, progress: &mut dyn FnMut(Progress)) -> Result<ImportReport> {
    if target_dir.exists() && !entries(target_dir).is_empty() {
        return Err(DlError::Io("a pasta de destino nao esta vazia".into()));
    }
    // O destino já é uma pasta temporária quando quem chama é o instalador; aqui a de extração fica ao lado dela.
    let temp = archive::sibling(target_dir, STAGING.trim_start_matches('.'));
    let result = (|| {
        let (dir, mut discarded, owned) = if source_path.is_dir() {
            (source_path.to_path_buf(), 0, false)
        } else {
            std::fs::create_dir_all(&temp)?;
            let keep = |p: &Path| !is_binary(p);
            let left = archive::extract(source_path, &temp, &keep, cancel, &mut |done, total| progress(Progress { phase: Phase::Extract, done, total }))?;
            (temp.clone(), left, true)
        };
        let game = find_game(&dir, discarded > 0).ok_or(DlError::NotAMod("nao achei a pasta assets/ do jogo"))?;
        let mut r = collect(&game, target_dir, owned, cancel, progress)?;
        discarded += r.discarded;
        r.discarded = discarded;
        finish(target_dir, source, &mut r)?;
        Ok(r)
    })();
    let _ = std::fs::remove_dir_all(&temp);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(target_dir);
    }
    result
}

/// Copia (ou move, se a origem é temporária) as camadas do jogo para `target`.
pub(super) fn collect(game: &Path, target: &Path, owned: bool, cancel: &Cancel, progress: &mut dyn FnMut(Progress)) -> Result<ImportReport> {
    let origin = Origin::detect(game);
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for layer in layers(game) {
        if layer.content_only {
            for d in entries(&layer.root).into_iter().filter(|p| p.is_dir() && !is_link(p) && CONTENT.contains(&lower(p).as_str())) {
                walk(&d, Path::new(&lower(&d)), &mut files);
            }
        } else {
            walk(&layer.root, Path::new(""), &mut files);
        }
    }
    let base: Vec<PathBuf> = crate::assets::base_roots();
    let (mut kept, mut discarded, mut stock) = (std::collections::HashSet::new(), 0, 0);
    let total = files.len() as u64;
    for (i, (from, rel)) in files.into_iter().enumerate() {
        cancel.check()?;
        progress(Progress { phase: Phase::Import, done: i as u64 + 1, total });
        if !is_asset(&rel) || looks_executable(&from) {
            discarded += 1;
            continue;
        }
        if is_stock(&base, &rel, &from) {
            stock += 1;
            continue;
        }
        // Uma camada de cima com o mesmo nome e outras maiúsculas é o mesmo arquivo.
        let to = crate::assets::find_case_insensitive(target, &rel.to_string_lossy().replace('\\', "/")).unwrap_or_else(|| target.join(&rel));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if owned { std::fs::rename(&from, &to) } else { std::fs::copy(&from, &to).map(|_| ()) }?;
        kept.insert(to);
    }
    if kept.is_empty() {
        return Err(DlError::NotAMod("nenhum asset para importar"));
    }
    let shaders = entries(&target.join("shaders")).iter().filter(|p| ["frag", "vert"].contains(&ext_of(p).as_str())).count();
    Ok(ImportReport { origin, files: kept.len(), discarded, stock, songs: Default::default(), characters: Vec::new(), shaders })
}

/// Arruma nomes e charts, cria os personagens que faltam, grava o `meta.json` e conta no log o que aconteceu.
pub(super) fn finish(target: &Path, source: &Source, r: &mut ImportReport) -> Result<()> {
    // As listas de pastas em cache são de antes da cópia.
    crate::assets::clear_listing_cache();
    r.songs = compat::normalize_songs(target, r.origin)?;
    crate::assets::clear_listing_cache();
    if !matches!(r.origin, Origin::VSlice | Origin::Codename) {
        r.characters = compat::fill_characters(target);
    }
    write_meta(target, source, r.origin)?;
    crate::assets::clear_listing_cache();
    for w in &r.songs.warnings {
        eprintln!("[import] WARN: {w}");
    }
    if r.shaders > 0 {
        eprintln!("[import] WARN: {} shader(s) guardados, mas a engine nao os executa", r.shaders);
    }
    if !r.characters.is_empty() {
        eprintln!("[import] WARN: personagens deduzidos da folha (confira os offsets): {}", r.characters.join(", "));
    }
    if r.songs.songs == 0 {
        eprintln!("[import] WARN: {}: nenhuma música veio no pacote (procurado em songs/ de assets/, mods/ e content/)", source.name);
    }
    eprintln!(
        "[import] {}: {} arquivos, {} músicas, {} charts ({} consertados), {} descartados, {} iguais aos do jogo; origem {}",
        source.name,
        r.files,
        r.songs.songs,
        r.songs.charts,
        r.songs.repaired,
        r.discarded,
        r.stock,
        r.origin.id()
    );
    Ok(())
}

/// Junta os campos da importação a um `meta.json` que o mod já tenha (o da Codename).
fn write_meta(target: &Path, source: &Source, origin: Origin) -> Result<()> {
    let path = target.join(META);
    let old = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(Value::is_object);
    let mut v = old.unwrap_or_else(|| json!({}));
    v["name"] = json!(source.name);
    v["source"] = json!(source.kind);
    v["gb_id"] = json!(source.gb_id);
    v["detected_engine"] = json!(origin.id());
    v["imported_from_executable"] = json!(true);
    std::fs::write(&path, format!("{v:#}\n"))?;
    // O nome da lista de mods sai do `pack.json`, se o pacote trouxer um: um executável costuma trazer o de exemplo da Psych.
    Ok(())
}

/// Tira de uma pasta de mod comum os programas que vieram junto. Devolve quantos saíram.
pub fn remove_binaries(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    walk(dir, Path::new(""), &mut files);
    let mut out = Vec::new();
    for (p, rel) in files.into_iter().filter(|(p, _)| is_binary(p) || looks_executable(p)) {
        std::fs::remove_file(p)?;
        out.push(rel);
    }
    Ok(out)
}

/// Links de um pacote que só traz `.txt`/`.url` apontando para outro site. Vazio = há mais coisa nele.
pub fn only_links(dir: &Path) -> Vec<super::api::Mirror> {
    let mut files = Vec::new();
    walk(dir, Path::new(""), &mut files);
    // Uma imagem de capa ao lado dos links não faz do pacote um mod.
    if files.iter().any(|(_, r)| !["txt", "url", "html", "md", "rtf", "png", "jpg", "jpeg", "webloc", "gif", "ico"].contains(&ext_of(r).as_str())) {
        return Vec::new();
    }
    let mut out: Vec<super::api::Mirror> = Vec::new();
    for (p, rel) in &files {
        if ["png", "jpg", "jpeg", "gif", "ico"].contains(&ext_of(rel).as_str()) || std::fs::metadata(p).map_or(true, |m| m.len() > 1024 * 1024) {
            continue;
        }
        let bytes = std::fs::read(p).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let name = rel.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        for (i, _) in text.match_indices("http") {
            let end = text[i..].find(|c: char| c.is_whitespace() || "\"<>{}|\\^`".contains(c)).map_or(text.len(), |n| i + n);
            let url = text[i..end].trim_end_matches([')', '.', ',', ';', '\'']);
            if let Some(m) = super::api::Mirror::new(url, &name).filter(|m| !out.iter().any(|o| o.url == m.url)) {
                out.push(m);
            }
        }
    }
    out.truncate(30);
    out
}

#[cfg(test)]
mod tests {
    use super::super::unzip::tests::make_zip;
    use super::*;
    use crate::compat::tests::Tmp;

    const CHART: &str = r#"{"song":{"song":"Its a Me","bpm":150,"player1":"bf","player2":"mario","notes":[{"mustHitSection":true,"sectionNotes":[[0,1,0]]}]}}"#;

    fn game() -> Vec<(&'static str, &'static [u8], u32)> {
        vec![
            ("Mod v2/Game/PsychEngine.exe", b"MZ\x90\0", 0),
            ("Mod v2/Game/lime.ndll", b"MZ", 0),
            ("Mod v2/Game/plugins/vlc/libvlc.dll", b"MZ", 0),
            ("Mod v2/Game/assets/preload/characters/mario.json", b"{}", 0),
            ("Mod v2/Game/assets/preload/weeks/w1.json", br#"{"songs":[]}"#, 0),
            ("Mod v2/Game/assets/preload/data/its-a-me/its-a-me.json", CHART.as_bytes(), 0),
            ("Mod v2/Game/assets/preload/images/logo.png", b"preload", 0),
            ("Mod v2/Game/assets/shared/images/logo.png", b"shared", 0),
            ("Mod v2/Game/assets/shared/images/disfarce.png", b"MZ\x90\0virus", 0),
            ("Mod v2/Game/assets/shared/images/leia.psd", b"x", 0),
            ("Mod v2/Game/assets/week2/images/fundo.png", b"w2", 0),
            ("Mod v2/Game/assets/songs/Its A Me/inst.ogg", b"i", 0),
            ("Mod v2/Game/assets/songs/Its A Me/voices.ogg", b"v", 0),
            ("Mod v2/Game/mods/readme.txt", b"coloque aqui", 0),
            ("Mod v2/Game/mods/Extra/images/logo.png", b"extra", 0),
            ("Mod v2/Game/mods/Extra/shaders/x.frag", b"void main(){}", 0),
            ("Mod v2/Game/mods/Velho/images/logo.png", b"velho", 0),
            ("Mod v2/Game/modsList.txt", b"Extra|1\nVelho|0", 0),
        ]
    }

    fn check(target: &Path, r: &ImportReport) {
        let read = |p: &str| std::fs::read_to_string(target.join(p)).ok();
        assert_eq!(r.origin, Origin::PsychOld);
        // A camada de cima vence: pacote ativo > shared > preload.
        assert_eq!(read("images/logo.png").as_deref(), Some("extra"));
        assert_eq!(read("images/fundo.png").as_deref(), Some("w2"));
        assert_eq!(read("songs/its-a-me/Inst.ogg").as_deref(), Some("i"));
        assert!(target.join("data/its-a-me/its-a-me.json").is_file() && target.join("characters/mario.json").is_file());
        let mut all = Vec::new();
        walk(target, Path::new(""), &mut all);
        assert!(all.iter().all(|(p, rel)| is_asset(rel) && !looks_executable(p)), "{all:?}");
        assert!(!target.join("images/disfarce.png").exists(), "executável com nome de imagem");
        let meta: Value = serde_json::from_str(&read(META).expect("meta.json")).expect("json");
        assert_eq!((meta["detected_engine"].as_str(), meta["imported_from_executable"].as_bool()), (Some("psych-0.4-0.6"), Some(true)));
        assert_eq!((r.songs.songs, r.songs.charts, r.shaders), (1, 1, 1));
    }

    #[test]
    fn a_nested_game_becomes_a_clean_mod() {
        let t = Tmp::new("importa", &[]);
        let zip = t.0.join("jogo.zip");
        std::fs::write(&zip, make_zip(&game())).expect("zip");
        let target = t.0.join("mods/its-a-me");
        let r = import_executable_mod(&zip, &target).expect("importar");
        check(&target, &r);
        assert_eq!(r.discarded, 5, "3 programas no zip, o disfarçado e o .psd");
        let meta: Value = serde_json::from_slice(&std::fs::read(target.join(META)).expect("meta")).expect("json");
        assert_eq!((meta["name"].as_str(), meta["source"].as_str(), &meta["gb_id"]), (Some("jogo"), Some("local"), &Value::Null));
        // Só o mod ficou ao lado dele.
        assert_eq!(entries(&t.0.join("mods")), [target.clone()]);
        // Nunca por cima do que já existe.
        assert!(matches!(import_executable_mod(&zip, &target), Err(DlError::Io(_))));
        assert!(target.join(META).is_file());
    }

    #[test]
    fn a_folder_is_copied_and_the_original_stays() {
        let t = Tmp::new("pasta", &[]);
        for (name, body, _) in game() {
            let p = t.0.join("origem").join(name);
            std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
            std::fs::write(p, body).expect("arquivo");
        }
        let target = t.0.join("mods/m");
        let source = Source { name: "Mario".into(), kind: "gamebanana", gb_id: Some(359554) };
        let r = import_with(&t.0.join("origem"), &target, &source, &Cancel::default(), &mut |_| {}).expect("importar");
        check(&target, &r);
        assert!(t.0.join("origem/Mod v2/Game/PsychEngine.exe").is_file() && t.0.join("origem/Mod v2/Game/assets/preload/images/logo.png").is_file());
        assert!(std::fs::read_to_string(target.join(META)).expect("meta").contains("359554"));
    }

    #[test]
    fn the_root_is_found_at_any_depth_and_only_in_games() {
        let t = Tmp::new("raiz", &[
            ("a/b/c/d/assets/data/x.txt", ""),
            ("mac/Jogo.app/Contents/Resources/assets/images/a.png", ""),
            ("so-mods/Jogo.exe", "MZ"),
            ("so-mods/mods/x/images/a.png", ""),
            ("pasta/mods/x/images/a.png", ""),
            ("vazio/assets/leia.txt", ""),
        ]);
        let find = |p: &str| find_game(&t.0.join(p), false).map(|f| f.strip_prefix(&t.0).expect("dentro").to_string_lossy().replace('\\', "/"));
        assert_eq!(find("a").as_deref(), Some("a/b/c/d"));
        assert_eq!(find("mac").as_deref(), Some("mac/Jogo.app/Contents/Resources"));
        assert_eq!(find("so-mods").as_deref(), Some("so-mods"));
        // Uma pasta de mod comum não é um jogo, nem `assets/` sem conteúdo.
        assert_eq!((find("pasta"), find("vazio"), find("nada")), (None, None, None));
    }

    #[test]
    fn whitelist_and_failures() {
        for (p, asset, binary) in [
            ("a/B.PNG", true, false),
            ("a/x.hxc", true, false),
            ("a/x.frag", true, false),
            ("Funkin.exe", false, true),
            ("lime.ndll", false, true),
            ("libvlc.so.5", false, true),
            ("x.dylib", false, true),
            ("x.pdb", false, true),
            ("x.astc", false, false),
            ("semext", false, false),
        ] {
            assert_eq!((is_asset(Path::new(p)), is_binary(Path::new(p))), (asset, binary), "{p}");
        }
        let t = Tmp::new("falha", &[]);
        let zip = t.0.join("a.zip");
        for files in [vec![("foto.png", &b"x"[..], 0)], vec![("J/a.exe", b"MZ", 0), ("J/assets/data/a.dll", b"MZ", 0)]] {
            std::fs::write(&zip, make_zip(&files)).expect("zip");
            assert!(matches!(import_executable_mod(&zip, &t.0.join("mods/m")), Err(DlError::NotAMod(_))));
            assert!(entries(&t.0.join("mods")).is_empty(), "sobrou lixo");
        }
        let c = Cancel::default();
        c.cancel();
        std::fs::write(&zip, make_zip(&game())).expect("zip");
        assert_eq!(import_with(&zip, &t.0.join("mods/m"), &Source::default(), &c, &mut |_| {}), Err(DlError::Cancelled));
        assert!(entries(&t.0.join("mods")).is_empty());
    }

    #[test]
    fn link_packages_give_their_links() {
        let t = Tmp::new("links", &[
            ("l/DOWNLOAD MIRROR LINKS/Google Drive.txt", "Baixe: https://drive.google.com/file/d/198/view?usp=sharing.\nou (http://www.mediafire.com/file/s8/x.zip/file)"),
            ("l/DOWNLOAD MIRROR LINKS/Gamejolt.url", "[InternetShortcut]\r\nURL=https://gamejolt.com/games/x/1\r\n"),
            ("l/capa.png", "https://nao.conta/"),
            ("m/leia.txt", "https://a.com/"),
            ("m/images/a.xml", ""),
        ]);
        let hosts: Vec<String> = only_links(&t.0.join("l")).iter().map(|m| m.host().to_string()).collect();
        assert_eq!(hosts, ["gamejolt.com", "drive.google.com", "mediafire.com"]);
        assert!(only_links(&t.0.join("m")).is_empty(), "é um mod com leia-me");
    }

    #[test]
    fn programs_are_removed_from_plain_mod_folders() {
        let t = Tmp::new("limpa", &[("images/a.png", "x"), ("ferramenta/run.bat", "x"), ("images/b.png", "MZfalso"), ("data/a.astc", "x")]);
        assert_eq!(remove_binaries(&t.0).ok().map(|v| v.len()), Some(2));
        assert!(t.has("images/a.png") && t.has("data/a.astc") && !t.has("ferramenta/run.bat"));
    }
}
