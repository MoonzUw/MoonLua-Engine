//! Resolução de caminhos de assets nos layouts do FNF base/v0.8 e da Psych:
//! `assets/<rel>`, `assets/preload/<rel>` e `assets/shared/<rel>`, com os mods
//! de [`crate::mods`] na frente (descobertos na primeira busca, em [`mods`], e trocados por [`set_mods`]):
//!
//! - `mods/<mod>/` (Psych / P-Slice / Polymod do V-Slice), respeitando o
//!   `modsList.txt` da Psych (`Nome|1` ativo, `Nome|0` desativado, primeiro
//!   da lista vence) ou `mods/pack.json`. Sem lista: ordem alfabética inversa,
//!   como o `vfs` do Select.
//! - `content/<mod>/` (NightmareVision), `mods/` solto (pasta global da Psych).
//! - Cada raiz de mod também expande `preload/` e `shared/` se existirem.
//! - Músicas: `songs/` de cada mod ativo antes de `assets/songs` ([`song_dirs`], [`find_song_dir`]).
//! - Por último, o `funkin.assets` completo em `dependencies/<nome>/` (o mesmo que o Select já lê), só para o que
//!   faltar nos anteriores. Do conteúdo jogável dele só entram as semanas de [`DEPENDENCY_WEEKS`].
//!
//! No Linux, se o caminho exato não existir, tenta de novo ignorando
//! maiúsculas/minúsculas em cada componente (mods feitos no Windows).

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use crate::mods::ModManager;

pub const ASSET_ROOTS: [&str; 3] = ["assets", "assets/preload", "assets/shared"];

/// Semanas do pacote em `dependencies/` que o jogo expõe (Story, Freeplay e músicas). As outras semanas do pacote
/// ficam invisíveis; personagens, cenários e imagens dele valem para qualquer música que os peça.
pub const DEPENDENCY_WEEKS: [&str; 9] = ["tutorial", "week1", "week2", "week3", "week4", "week5", "week6", "week7", "weekend1"];

/// Se `./assets` não existir, muda o diretório de trabalho para a pasta do
/// jogo achada a partir do executável (a própria pasta ou até 3 acima, para
/// `target/{debug,release}`). Chame no começo do `main`, antes de carregar
/// qualquer coisa. Nunca falha: só loga.
pub fn init_base_dir() {
    if Path::new("assets").is_dir() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("[assets] ./assets não encontrado e current_exe indisponível");
        return;
    };
    let found = exe.ancestors().skip(1).take(4).find(|d| d.join("assets").is_dir()).map(Path::to_path_buf);
    match found {
        Some(dir) => match std::env::set_current_dir(&dir) {
            Ok(()) => eprintln!("[assets] usando a pasta do jogo {}", dir.display()),
            Err(e) => eprintln!("[assets] não consegui entrar em {}: {e}", dir.display()),
        },
        None => eprintln!("[assets] ./assets não encontrado (nem perto de {})", exe.display()),
    }
}

/// Pastas de mods ativos em ordem de prioridade (maior primeiro), relativas a `base`.
pub fn mod_dirs_in(base: &Path) -> Vec<PathBuf> {
    ModManager::discover(base).active().map(|m| m.path.clone()).collect()
}

/// Mods em uso e as raízes deles, trocados juntos.
#[derive(Clone)]
struct ActiveMods {
    manager: Arc<ModManager>,
    roots: Arc<[PathBuf]>,
    deps: Arc<Dependencies>,
}

/// Pacotes de `dependencies/` e as músicas deles que o jogo expõe.
#[derive(Default)]
struct Dependencies {
    /// Raízes expandidas (`<pacote>/`, `preload/`, `shared/`), na ordem do VFS do Select.
    roots: Vec<PathBuf>,
    /// Músicas (minúsculas) das semanas de [`DEPENDENCY_WEEKS`].
    songs: Vec<String>,
}

impl Dependencies {
    fn discover() -> Self {
        let roots = crate::select_adapter::vfs::Roots::from_cwd().deps;
        let songs = DEPENDENCY_WEEKS
            .iter()
            .filter_map(|w| read_level(&find_in(&roots, &format!("data/levels/{w}.json"))?))
            .filter_map(|v| Some(v.get("songs")?.as_array()?.iter().filter_map(|s| s.as_str().map(str::to_lowercase)).collect::<Vec<_>>()))
            .flatten()
            .collect();
        Self { roots, songs }
    }

    fn has_song(&self, id: &str) -> bool {
        self.songs.iter().any(|s| s.eq_ignore_ascii_case(id))
    }

    /// `rel` pode vir do pacote? Músicas e semanas só as expostas; o resto, sempre.
    fn allows(&self, rel: &str) -> bool {
        if let Some(r) = rel.strip_prefix("data/songs/").or_else(|| rel.strip_prefix("songs/")) {
            return self.has_song(r.split('/').next().unwrap_or(""));
        }
        match rel.strip_prefix("data/levels/") {
            Some(l) => DEPENDENCY_WEEKS.iter().any(|w| l.strip_suffix(".json") == Some(*w)),
            None => rel != "data/levels" && rel != "data/songs" && rel != "songs",
        }
    }

    fn find(&self, rel: &str) -> Option<PathBuf> {
        if self.roots.is_empty() || !self.allows(rel) { None } else { find_in(&self.roots, rel) }
    }
}

fn read_level(path: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[assets] {}: {e}", path.display())).ok()
}

impl ActiveMods {
    fn new(m: ModManager) -> Self {
        Self { roots: m.mod_roots().into(), manager: Arc::new(m), deps: Arc::new(Dependencies::discover()) }
    }
}

static MODS: RwLock<Option<ActiveMods>> = RwLock::new(None);

fn active_mods() -> ActiveMods {
    if let Some(m) = MODS.read().unwrap_or_else(PoisonError::into_inner).as_ref() {
        return m.clone();
    }
    let mut slot = MODS.write().unwrap_or_else(PoisonError::into_inner);
    // Outra thread pode ter descoberto enquanto esta esperava.
    slot.get_or_insert_with(|| {
        let m = ModManager::discover_cwd();
        if let Some(line) = m.summary() {
            eprintln!("{line}");
        }
        ActiveMods::new(m)
    })
    .clone()
}

/// Mods do jogo (pasta de trabalho atual), descobertos na primeira chamada. Chame depois de
/// [`init_base_dir`]. Sem `mods/`: só o base, sem log. Avisos de mod quebrado já saíram no terminal.
pub fn mods() -> Arc<ModManager> {
    active_mods().manager
}

/// Troca os mods em uso (menu de mods). Vale para toda busca seguinte: imagens, músicas, `_merge/` e scripts. O que já
/// está carregado (texturas, áudio) só muda quando a tela dele recarregar.
pub fn set_mods(m: ModManager) {
    clear_listing_cache();
    *MODS.write().unwrap_or_else(PoisonError::into_inner) = Some(ActiveMods::new(m));
}

fn mod_roots() -> Arc<[PathBuf]> {
    active_mods().roots
}

type Listings = Mutex<HashMap<PathBuf, Option<Vec<OsString>>>>;

fn listing_cache() -> &'static Listings {
    static CACHE: OnceLock<Listings> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Esquece as listagens de pasta (arquivos podem ter sido copiados com o jogo aberto).
pub fn clear_listing_cache() {
    listing_cache().lock().unwrap_or_else(PoisonError::into_inner).clear();
}

/// Cache de listagens de pasta para a busca sem diferenciar maiúsculas.
fn dir_listing(dir: &Path) -> Option<Vec<OsString>> {
    let cache = listing_cache();
    if let Ok(map) = cache.lock() {
        if let Some(v) = map.get(dir) {
            return v.clone();
        }
    }
    let listing = std::fs::read_dir(dir).ok().map(|rd| rd.flatten().map(|e| e.file_name()).collect::<Vec<_>>());
    if let Ok(mut map) = cache.lock() {
        map.insert(dir.to_path_buf(), listing.clone());
    }
    listing
}

/// `root/rel` ignorando maiúsculas em cada componente de `rel`.
pub fn find_case_insensitive(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut cur = root.to_path_buf();
    for part in rel.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            return None;
        }
        let exact = cur.join(part);
        if exact.exists() {
            cur = exact;
            continue;
        }
        let want = part.to_lowercase();
        let hit = dir_listing(&cur)?.into_iter().find(|n| n.to_string_lossy().to_lowercase() == want)?;
        cur.push(hit);
    }
    cur.exists().then_some(cur)
}

/// Primeiro `<raiz>/<rel>` que existe; depois, o mesmo sem diferenciar maiúsculas.
pub fn find_in(roots: &[PathBuf], rel: &str) -> Option<PathBuf> {
    roots
        .iter()
        .map(|r| r.join(rel))
        .find(|p| p.exists())
        .or_else(|| roots.iter().find_map(|r| find_case_insensitive(r, rel)))
}

/// Raízes da engine (`assets`, `preload`, `shared`), sem mods.
pub fn base_roots() -> Vec<PathBuf> {
    ASSET_ROOTS.iter().map(PathBuf::from).collect()
}

/// Mods (maior prioridade primeiro) seguidos das raízes da engine.
pub fn default_roots() -> Vec<PathBuf> {
    mod_roots().iter().cloned().chain(base_roots()).collect()
}

/// Mods → `assets/` → pacote de `dependencies/` (só o que [`DEPENDENCY_WEEKS`] libera). O arquivo de um mod vence o do
/// jogo mesmo com maiúsculas diferentes no nome (mods feitos no Windows).
pub fn find_asset(rel: &str) -> Option<PathBuf> {
    let active = active_mods();
    find_in(&active.roots, rel).or_else(|| find_in(&base_roots(), rel)).or_else(|| active.deps.find(rel))
}

/// [`default_roots`] e, se a música `id` for de uma semana exposta do pacote, as raízes dele no fim.
pub fn song_roots(id: &str) -> Vec<PathBuf> {
    let mut out = default_roots();
    let deps = active_mods().deps;
    if deps.has_song(id) {
        out.extend(deps.roots.iter().cloned());
    }
    out
}

/// Pastas `songs/<id>` das semanas expostas do pacote de `dependencies/`, na ordem das semanas.
pub fn dependency_song_dirs() -> Vec<PathBuf> {
    let deps = active_mods().deps;
    deps.songs.iter().filter_map(|s| deps.find(&format!("songs/{s}")).filter(|p| p.is_dir())).collect()
}

/// Semanas em uso, `(id, JSON)`: `data/levels/*.json` dos mods (maior prioridade primeiro), de `assets/` e as
/// expostas do pacote. O primeiro JSON de cada id vence e recebe os remendos `_merge/` dos mods ativos.
pub fn levels() -> Vec<(String, serde_json::Value)> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut push = |p: PathBuf| {
        let id = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if !id.is_empty() && !files.iter().any(|(o, _)| *o == id) {
            files.push((id, p));
        }
    };
    for dir in find_all("data/levels") {
        let mut found: Vec<PathBuf> =
            std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        found.retain(|p| p.extension().is_some_and(|e| e == "json"));
        found.sort();
        found.into_iter().for_each(&mut push);
    }
    let active = active_mods();
    DEPENDENCY_WEEKS.iter().filter_map(|w| active.deps.find(&format!("data/levels/{w}.json"))).for_each(&mut push);
    files
        .into_iter()
        .filter_map(|(id, p)| {
            let merges = active.manager.merge_files(&format!("data/levels/{id}.json"));
            let v = crate::merge::merge_json(read_level(&p)?, &merges, |v| Ok::<_, String>(v.clone())).ok()?;
            Some((id, v))
        })
        .collect()
}

/// `images/<name>.png` e `images/<name>.xml` (cada um pode faltar).
pub fn find_sparrow(name: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    (find_asset(&format!("images/{name}.png")), find_asset(&format!("images/{name}.xml")))
}

pub fn find_image(name: &str) -> Option<PathBuf> {
    find_asset(&format!("images/{name}.png"))
}

/// `sounds/<name>.ogg`.
pub fn find_sound(name: &str) -> Option<PathBuf> {
    find_asset(&format!("sounds/{name}.ogg"))
}

/// `music/<name>.ogg` ou, no FNF v0.8, `music/<name>/<name>.ogg`.
pub fn find_music(name: &str) -> Option<PathBuf> {
    find_asset(&format!("music/{name}.ogg")).or_else(|| find_asset(&format!("music/{name}/{name}.ogg")))
}

/// BPM de uma música do v0.8 pelo `<name>-metadata.json` ao lado do `.ogg`.
pub fn music_bpm(name: &str) -> Option<f64> {
    let path = find_asset(&format!("music/{name}/{name}-metadata.json"))?;
    let v: serde_json::Value = serde_json::from_str(std::fs::read_to_string(path).ok()?.trim_start_matches('\u{feff}')).ok()?;
    v.get("timeChanges")?.get(0)?.get("bpm")?.as_f64().filter(|b| *b > 0.0)
}

/// Pasta de músicas (`assets/songs`).
pub fn songs_dir() -> PathBuf {
    Path::new("assets").join("songs")
}

/// `true` se `dir` é a pasta padrão [`songs_dir`] (só ela recebe as músicas dos mods; pastas de teste não).
pub fn is_default_songs_dir(dir: &Path) -> bool {
    dir == songs_dir() || dir == Path::new("./assets/songs")
}

/// Pastas de músicas: `songs/` dos mods ativos (maior prioridade primeiro) e depois `base`.
/// Os mods só entram quando `base` é a pasta padrão ([`is_default_songs_dir`]).
pub fn song_dirs(base: &Path) -> Vec<PathBuf> {
    let mut out = if is_default_songs_dir(base) { mods().song_dirs() } else { Vec::new() };
    out.push(base.to_path_buf());
    out
}

/// Pasta da música `name`: a do mod de maior prioridade que a tiver (ignorando maiúsculas), depois a de `base`, a do
/// pacote de `dependencies/` (semanas expostas, só com a pasta padrão) e, por fim, `base/<name>` (mesmo que não
/// exista; quem chama confere).
pub fn find_song_dir(base: &Path, name: &str) -> PathBuf {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return base.join(name);
    }
    song_dirs(base)
        .iter()
        .find_map(|d| find_case_insensitive(d, name).filter(|p| p.is_dir()))
        .or_else(|| {
            let deps = is_default_songs_dir(base).then(|| active_mods().deps)?;
            deps.find(&format!("songs/{name}")).filter(|p| p.is_dir())
        })
        .unwrap_or_else(|| base.join(name))
}

/// Todas as ocorrências de `rel` nas raízes (mods primeiro, depois a engine), sem repetir.
/// Para pastas que se somam entre mods e base (`data/levels`, `data/players`...).
pub fn find_all(rel: &str) -> Vec<PathBuf> {
    find_all_in(&default_roots(), rel)
}

/// Como [`find_all`], com raízes explícitas.
pub fn find_all_in(roots: &[PathBuf], rel: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for r in roots {
        if let Some(p) = find_case_insensitive(r, rel) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("moonlua-assets-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        base
    }

    #[test]
    fn finds_in_later_root() {
        let base = temp("later");
        let shared = base.join("shared");
        std::fs::create_dir_all(shared.join("sounds")).unwrap();
        std::fs::write(shared.join("sounds/scrollMenu.ogg"), b"x").unwrap();
        let roots = [base.join("nada"), shared.clone()];
        assert_eq!(find_in(&roots, "sounds/scrollMenu.ogg"), Some(shared.join("sounds/scrollMenu.ogg")));
        assert_eq!(find_in(&roots, "sounds/confirmMenu.ogg"), None);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn finds_ignoring_case() {
        let base = temp("case");
        std::fs::create_dir_all(base.join("Images/Characters")).unwrap();
        std::fs::write(base.join("Images/Characters/BOYFRIEND.png"), b"x").unwrap();
        let roots = [base.clone()];
        assert_eq!(
            find_in(&roots, "images/characters/boyfriend.png"),
            Some(base.join("Images/Characters/BOYFRIEND.png"))
        );
        assert_eq!(find_case_insensitive(&base, "../etc/passwd"), None);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn find_all_and_song_dirs() {
        let base = temp("findall");
        for r in ["m/data/levels", "a/data/levels", "a/songs/x"] {
            std::fs::create_dir_all(base.join(r)).unwrap();
        }
        let roots = [base.join("m"), base.join("nada"), base.join("a")];
        assert_eq!(find_all_in(&roots, "data/levels"), [base.join("m/data/levels"), base.join("a/data/levels")]);
        // Pasta de músicas que não é a padrão: nada de mods.
        let songs = base.join("a/songs");
        assert_eq!(song_dirs(&songs), std::slice::from_ref(&songs));
        assert_eq!(find_song_dir(&songs, "X"), songs.join("x"));
        assert_eq!(find_song_dir(&songs, "../x"), songs.join("../x"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn mod_order_follows_mods_list() {
        let base = temp("mods");
        for m in ["aaa", "bbb", "off"] {
            std::fs::create_dir_all(base.join("mods").join(m)).unwrap();
        }
        std::fs::create_dir_all(base.join("content/nmv")).unwrap();
        std::fs::write(base.join("modsList.txt"), "aaa|1\noff|0\n").unwrap();
        let dirs = mod_dirs_in(&base);
        let names: Vec<_> = dirs.iter().map(|d| d.strip_prefix(&base).unwrap().to_path_buf()).collect();
        // `mods/` solta só vira raiz global quando tem conteúdo (`images/`, `songs/`...).
        assert_eq!(names, [PathBuf::from("mods/aaa"), "mods/bbb".into(), "content/nmv".into()]);
        std::fs::create_dir_all(base.join("mods/images")).unwrap();
        let names: Vec<_> = mod_dirs_in(&base).iter().map(|d| d.strip_prefix(&base).unwrap().to_path_buf()).collect();
        assert_eq!(names.last(), Some(&PathBuf::from("mods")));
        let _ = std::fs::remove_dir_all(base);
    }
}
