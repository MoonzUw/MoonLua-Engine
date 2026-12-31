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
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// Muda a cada troca dos mods em uso.
    generation: u64,
    owners: Arc<[ModOwner]>,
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
    crate::json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[assets] {}: {e}", path.display())).ok()
}

impl ActiveMods {
    fn new(m: ModManager) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let owner = |m: &crate::mods::ModInfo| {
            let parent = m.path.ancestors().find(|a| a.file_name().is_some_and(|n| *n == *m.folder)).unwrap_or(&m.path);
            let gb_id = crate::mod_identity::gb_id_of(parent);
            ModOwner { dir: parent.to_path_buf(), folder: if m.global { crate::mods::MODS_DIR.into() } else { m.folder.clone() }, name: m.display_name().to_owned(), gb_id }
        };
        // Os de pasta mais funda primeiro: a `mods/` global contém todos os outros.
        let mut owners: Vec<ModOwner> = m.all().iter().map(owner).collect();
        owners.sort_by_key(|o| std::cmp::Reverse(o.dir.components().count()));
        // Um mod que voltou sem o overlay o recebe antes de as raízes serem contadas.
        let there: Vec<_> = m.all().iter().zip(m.all().iter().map(owner)).filter(|(i, _)| !i.global && !i.content).map(|(_, o)| (&o).into()).collect();
        crate::overlay_store::rehydrate(m.game_root(), &there);
        Self {
            generation: NEXT.fetch_add(1, Ordering::Relaxed),
            owners: owners.into(),
            roots: m.mod_roots().into(),
            manager: Arc::new(m),
            deps: Arc::new(Dependencies::discover()),
        }
    }
}

/// Um mod em `mods/` (ligado ou não), para dizer de quem é um arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModOwner {
    pub dir: PathBuf,
    pub folder: String,
    pub name: String,
    /// Id no GameBanana, se veio de lá.
    pub gb_id: Option<u64>,
}

/// Os mods encontrados. A posição vale até [`mods_generation`] mudar.
pub fn mod_owners() -> Arc<[ModOwner]> {
    active_mods().owners
}

pub fn mods_generation() -> u64 {
    active_mods().generation
}

/// De que mod é o arquivo ou a pasta `path` (posição em [`mod_owners`]). `None` = do jogo.
pub fn owner_of(path: &Path) -> Option<usize> {
    active_mods().owners.iter().position(|o| path.starts_with(&o.dir) || crate::mods::overlay_of(&o.dir).is_some_and(|v| path.starts_with(v)))
}

static MODS: RwLock<Option<ActiveMods>> = RwLock::new(None);

/// Arquivos que se procuram primeiro em `roots`, venha de onde vier o pedido: os de uma skin ([`crate::skins`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    pub roots: Arc<[PathBuf]>,
    /// Caminhos sem a extensão (`images/characters/x`): vale para `x.png`, `x.xml` e `x/...`.
    pub stems: Vec<String>,
}

impl Pin {
    fn holds(&self, rel: &str) -> bool {
        self.stems.iter().any(|s| {
            let head = rel.get(..s.len()).is_some_and(|h| h.eq_ignore_ascii_case(s));
            head && matches!(rel.as_bytes().get(s.len()), None | Some(b'.' | b'/'))
        })
    }
}

/// O que muda enquanto uma música toca: a ordem dos mods ([`ModManager::for_song`]) e os arquivos das skins.
struct SongView {
    token: u64,
    mods: Option<ActiveMods>,
    pins: Arc<[Pin]>,
}

static SONG: RwLock<Option<SongView>> = RwLock::new(None);

/// Enquanto viver, as buscas seguem a música dele. Ao sair dela, voltam ao que eram.
#[must_use]
pub struct SongScope(u64);

/// Começa a música do mod em `owner` (`None` = do jogo). Toma o lugar da anterior, se ela ainda não saiu.
pub fn enter_song(owner: Option<&Path>) -> SongScope {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    let all = installed();
    let mods = owner.and_then(|d| all.manager.for_song(d)).map(|m| ActiveMods { roots: m.mod_roots().into(), manager: Arc::new(m), ..all });
    *SONG.write().unwrap_or_else(PoisonError::into_inner) = Some(SongView { token, mods, pins: Arc::new([]) });
    SongScope(token)
}

impl SongScope {
    /// Os arquivos das skins desta música.
    pub fn pin(&self, pins: Vec<Pin>) {
        if let Some(s) = SONG.write().unwrap_or_else(PoisonError::into_inner).as_mut().filter(|s| s.token == self.0) {
            s.pins = pins.into();
        }
    }
}

impl Drop for SongScope {
    fn drop(&mut self) {
        let mut song = SONG.write().unwrap_or_else(PoisonError::into_inner);
        if song.as_ref().is_some_and(|s| s.token == self.0) {
            *song = None;
        }
    }
}

fn pinned(rel: &str) -> Option<PathBuf> {
    let pins = SONG.read().unwrap_or_else(PoisonError::into_inner).as_ref().map(|s| s.pins.clone())?;
    pins.iter().filter(|p| p.holds(rel)).find_map(|p| find_in(&p.roots, rel))
}

/// Os mods como a música que toca os vê; sem música, como estão no menu.
fn active_mods() -> ActiveMods {
    let song = SONG.read().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|s| s.mods.clone());
    song.unwrap_or_else(installed)
}

/// Os mods na ordem do menu, com ou sem música.
fn installed() -> ActiveMods {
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

/// Como [`mods`], na ordem do menu mesmo durante uma música.
pub fn installed_mods() -> Arc<ModManager> {
    installed().manager
}

/// Troca os mods em uso (menu de mods). Vale para toda busca seguinte: imagens, músicas, `_merge/` e scripts. O que já
/// está carregado (texturas, áudio) só muda quando a tela dele recarregar.
pub fn set_mods(m: ModManager) {
    clear_listing_cache();
    *SONG.write().unwrap_or_else(PoisonError::into_inner) = None;
    *MODS.write().unwrap_or_else(PoisonError::into_inner) = Some(ActiveMods::new(m));
}

/// Onde está agora o asset que antes era `path` (`.../images/x.png`), se outro mod o trocou.
pub fn moved(path: &Path) -> Option<PathBuf> {
    let parts: Vec<_> = path.components().collect();
    let at = parts.iter().position(|c| c.as_os_str() == "images")?;
    let rel = parts[at..].iter().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
    find_asset(&rel).filter(|p| p != path)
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

/// Nomes das subpastas de `dir`, em ordem alfabética.
pub(crate) fn sub_dirs(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = dir_listing(dir).unwrap_or_default().iter().map(|n| n.to_string_lossy().into_owned()).collect();
    v.retain(|n| !n.starts_with('.') && !n.contains('.') && dir.join(n).is_dir());
    v.sort();
    v
}

/// [`sub_dirs`] com o caminho; aqui o nome pode ter ponto (`Mod v2.0`).
pub(crate) fn visible_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = dir_listing(dir).unwrap_or_default().iter().filter(|n| !n.to_string_lossy().starts_with('.')).map(|n| dir.join(n)).collect();
    v.retain(|p| p.is_dir());
    v.sort();
    v
}

/// `dir` tem algum `.json`?
pub(crate) fn holds_json(dir: &Path) -> bool {
    dir_listing(dir).is_some_and(|l| l.iter().any(|n| n.to_string_lossy().to_lowercase().ends_with(".json")))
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

/// O arquivo comum de `rel`, na ordem do menu: sem a música nem as skins.
pub fn find_common(rel: &str) -> Option<PathBuf> {
    find_with(&installed(), rel)
}

/// Como [`find_asset`], sem as skins.
pub fn find_unpinned(rel: &str) -> Option<PathBuf> {
    find_with(&active_mods(), rel)
}

fn find_with(active: &ActiveMods, rel: &str) -> Option<PathBuf> {
    find_in(&active.roots, rel).or_else(|| find_in(&base_roots(), rel)).or_else(|| active.deps.find(rel))
}

/// Raízes dos pacotes de `dependencies/`, para quem lista pastas inteiras deles.
pub fn dependency_roots() -> Vec<PathBuf> {
    active_mods().deps.roots.clone()
}

/// Mods → `assets/` → pacote de `dependencies/` (só o que [`DEPENDENCY_WEEKS`] libera). O arquivo de um mod vence o do
/// jogo mesmo com maiúsculas diferentes no nome (mods feitos no Windows).
pub fn find_asset(rel: &str) -> Option<PathBuf> {
    pinned(rel).or_else(|| find_unpinned(rel))
}

/// Os caminhos em que [`find_asset`] procurou `rel`, para dizer no log de um arquivo que falta.
pub fn searched(rel: &str) -> String {
    /// Com muitos mods, os primeiros já dizem onde o arquivo devia estar.
    const SHOWN: usize = 6;
    let roots = default_roots();
    let mut out: Vec<String> = roots.iter().take(SHOWN).map(|r| r.join(rel).display().to_string()).collect();
    if roots.len() > SHOWN {
        out.push(format!("e mais {} pastas", roots.len() - SHOWN));
    }
    out.join("; ")
}

/// [`default_roots`] e, se a música `id` for de uma semana exposta do pacote, as raízes dele no fim.
pub fn song_roots(id: &str) -> Vec<PathBuf> {
    // Na ordem do menu: pode ser a próxima música, com outra ainda aberta.
    let all = installed();
    let mut out: Vec<PathBuf> = all.roots.iter().cloned().chain(base_roots()).collect();
    let deps = all.deps;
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
    (find_image(name), find_asset(&format!("images/{name}.xml")))
}

/// Texto de um arquivo de mod: UTF-8, com ou sem BOM, UTF-16 (o Bloco de Notas antigo e o Adobe Animate) ou, em último caso, com os
/// caracteres ilegíveis trocados.
pub fn read_text(path: impl AsRef<Path>) -> std::io::Result<String> {
    Ok(text_from(&std::fs::read(path)?))
}

fn text_from(b: &[u8]) -> String {
    let wide = |b: &[u8], of: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b.chunks_exact(2).map(|c| of([c[0], c[1]])).collect::<Vec<_>>());
    match b {
        [0xFF, 0xFE, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => wide(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}

/// As extensões de imagem, na ordem em que valem.
pub const IMAGE_TYPES: [&str; 4] = ["png", "webp", "jpg", "jpeg"];

/// As extensões de música, na ordem em que valem. Só o Ogg é lido sem o `ffmpeg` ([`crate::audio::decode_tolerant`]).
pub const SOUND_TYPES: [&str; 5] = ["ogg", "wav", "mp3", "flac", "m4a"];

/// `dir/file` exato ou ignorando maiúsculas; se `file` é um `.ogg` que não existe, o mesmo nome nas outras [`SOUND_TYPES`].
pub fn find_song_sound(dir: &Path, file: &str) -> Option<PathBuf> {
    let get = |file: &str| Some(dir.join(file)).filter(|p| p.is_file()).or_else(|| find_case_insensitive(dir, file).filter(|p| p.is_file()));
    get(file).or_else(|| {
        let stem = file.strip_suffix(".ogg")?;
        SOUND_TYPES[1..].iter().find_map(|e| get(&format!("{stem}.{e}")))
    })
}

pub fn find_image(name: &str) -> Option<PathBuf> {
    // Alguns mods trazem a arte noutro formato: quem lê a imagem converte ([`crate::preload::decode`]).
    IMAGE_TYPES.iter().find_map(|e| find_asset(&format!("images/{name}.{e}")))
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
    let v: serde_json::Value = crate::json::from_str(std::fs::read_to_string(path).ok()?.trim_start_matches('\u{feff}')).ok()?;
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
    let mut out = if is_default_songs_dir(base) { installed_mods().song_dirs() } else { Vec::new() };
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
    fn texts_in_any_encoding() {
        assert_eq!(text_from("\u{feff}ação".as_bytes()), "ação");
        let wide: Vec<u8> = [0xFF, 0xFE].into_iter().chain("ação".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(text_from(&wide), "ação");
        assert_eq!(text_from(b"a\xE7b"), "a\u{fffd}b");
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
