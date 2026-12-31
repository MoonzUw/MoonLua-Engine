//! Pasta `mods/`: descoberta, ordem de prioridade, resolução de caminhos e
//! scripts de mods no layout da Psych Engine / P-Slice.
//!
//! O jogo usa uma instância única ([`crate::assets::mods`]), criada na primeira
//! busca de asset: [`crate::assets`] procura nas raízes dela, as músicas de
//! `songs/` dos mods entram no Freeplay/Story/Select e os scripts saem de
//! [`ModManager::global_scripts`], [`ModManager::custom_event`] e
//! [`ModManager::custom_notetype`] (via [`crate::lua_runtime`]). Layout:
//!
//! ```text
//! modsList.txt              (opcional) `Nome|1` ativo, `Nome|0` desativado
//! mods/
//!   pack.json               (opcional) ordem/ativação, se não houver modsList.txt
//!   <nome-do-mod>/
//!     pack.json             metadados da Psych (name, description, color, restart, runsGlobally)
//!     _polymod_meta.json    metadados do V-Slice (Polymod), usados se não houver pack.json
//!     meta.json             metadados da Codename Engine, usados se não houver nenhum dos dois acima
//!     data/ songs/ images/ stages/
//!     _merge/               (V-Slice) remendos para arquivos da base ou de outros mods ([`crate::merge`])
//!     scripts/              scripts globais (.lua = hook, .hx/.hxc = no-op)
//!     custom_events/        <evento>.lua / .hx / .txt
//!     custom_notetypes/     <tipo>.lua / .hx
//!     data/global.hx        (Codename) script global
//!     data/scripts/         (Codename) scripts globais de gameplay
//!     data/stages/          (Codename) <stage>.xml + <stage>.lua/.hx
//!     data/events/          (Codename) <evento>.hx/.lua (+ .json/.png)
//!     data/notes/           (Codename) <tipo>.hx/.lua
//!     data/states/          (Codename) <Estado>.hx/.lua (scripts de tela)
//!     songs/<musica>/meta.json      (Codename) metadados da música
//!     songs/<musica>/scripts/       (Codename) scripts só daquela música
//! ```
//!
//! ## Ordem de prioridade (maior primeiro)
//!
//! 0. As escolhas do menu de mods (`mods.json` na pasta de configuração, [`crate::settings::ModPrefs`]), só para os
//!    mods citados nelas ([`ModManager::apply_prefs`]); o resto segue as regras abaixo, depois deles.
//! 1. `modsList.txt` na raiz do jogo (ou, se não existir, `mods/modsList.txt`):
//!    a ordem do arquivo; o **primeiro** da lista vence; `|0` desativa.
//! 2. Sem `modsList.txt`: `mods/pack.json` com `"mods"` (nomes ou
//!    `{ "name": ..., "enabled": ... }`) e/ou `"disabled"` (lista de nomes).
//! 3. Pastas de mod que nenhuma lista cita entram ativas depois das listadas,
//!    em ordem alfabética inversa (igual a `assets.rs` e ao `vfs` do Select).
//! 4. `content/<mod>/` (NightmareVision), em ordem alfabética inversa.
//! 5. Por último, a própria `mods/` como mod global da Psych (`mods/images/...`),
//!    só se tiver alguma pasta de conteúdo. Pastas com esses nomes (`images`,
//!    `songs`, `music`, `preload`...) direto em `mods/` nunca viram um mod.
//!
//! Depois de todos os mods vêm as raízes de `assets/` ([`crate::assets::ASSET_ROOTS`]).
//!
//! ## Tolerância a falhas
//!
//! Nada aqui entra em pânico. JSON inválido, lista ilegível ou pasta sem
//! permissão viram um aviso (`eprintln!` + [`ModManager::warnings`]) e o item
//! é ignorado. Sem `mods/` (ou com ela vazia), o resultado é só o base, sem
//! erro e sem aviso.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use crate::assets;
use crate::mod_engine::Tags;
use crate::script_entry::{self, ScriptEntry};
use crate::settings::{ModPref, ModPrefs};

/// Pasta dos mods, relativa à raiz do jogo.
pub const MODS_DIR: &str = "mods";
/// Lista de mods da Psych, relativa à raiz do jogo (ou dentro de `mods/`).
pub const MODS_LIST: &str = "modsList.txt";
/// Metadados de um mod (`mods/<mod>/pack.json`) e ordem global (`mods/pack.json`).
pub const PACK_JSON: &str = "pack.json";
/// Metadados de um mod do V-Slice (Polymod).
pub const POLYMOD_META: &str = "_polymod_meta.json";
/// Metadados de um mod ou de uma música (`songs/<musica>/meta.json`) da Codename Engine.
pub const CODENAME_META: &str = "meta.json";
/// Pasta de remendos de um mod do V-Slice (Polymod), com os mesmos caminhos dos arquivos remendados.
pub const MERGE_DIR: &str = "_merge";
/// Arquivos que a engine acrescenta a um mod, fora da pasta dele: `mods/.overlay/<pasta>/<mesmo caminho>`. Vencem os do mod, e
/// reinstalar ou atualizar o mod não os apaga.
pub const OVERLAY: &str = ".overlay";
/// Pasta de mods do NightmareVision, relativa à raiz do jogo.
pub const CONTENT_DIR: &str = "content";

/// Pastas de conteúdo reconhecidas dentro de um mod.
pub const CONTENT_DIRS: [&str; 7] = ["data", "songs", "images", "stages", "scripts", "custom_events", "custom_notetypes"];

/// Pastas que, direto em `mods/`, são conteúdo do mod global da Psych e não um mod.
const GLOBAL_CONTENT_DIRS: [&str; 17] = [
    "data", "songs", "images", "stages", "scripts", "custom_events", "custom_notetypes", "music", "sounds", "fonts",
    "videos", "weeks", "characters", "shaders", "achievements", "preload", "shared",
];

/// Quantas pastas [`content_root`] desce.
const MAX_NESTING: usize = 3;

/// Bibliotecas expandidas dentro de cada mod (igual a `assets.rs`).
const MOD_LIBRARIES: [&str; 5] = ["preload", "shared", "assets", "assets/preload", "assets/shared"];

/// Pasta de [`OVERLAY`] do mod em `mod_dir`.
pub fn overlay_of(mod_dir: &Path) -> Option<PathBuf> {
    // Uma pasta de dentro do mod (`mods/<mod>/<raiz aninhada>`) usa o overlay do mod.
    let named = |d: &&Path| d.parent().and_then(Path::file_name).is_some_and(|n| n == MODS_DIR || n == CONTENT_DIR);
    let owner = mod_dir.ancestors().find(named).unwrap_or(mod_dir);
    Some(owner.parent()?.join(OVERLAY).join(owner.file_name()?))
}

/// Onde o conteúdo do mod em `mod_dir` começa. Quem extrai um pacote à mão fica muitas vezes com `mods/<mod>/<mod>/data/`, ou com
/// o jogo inteiro numa subpasta: desce até a pasta mais rasa que tenha conteúdo. Sem nenhuma, a própria `mod_dir`.
pub fn content_root(mod_dir: &Path) -> PathBuf {
    let content = |d: &Path| assets::sub_dirs(d).iter().any(|n| GLOBAL_CONTENT_DIRS.iter().chain(&["_merge", "assets"]).any(|c| c.eq_ignore_ascii_case(n)));
    let marked = |d: &Path| [PACK_JSON, POLYMOD_META].iter().any(|f| d.join(f).is_file()) && content(d);
    let mut level = vec![mod_dir.to_path_buf()];
    for _ in 0..=MAX_NESTING {
        let found: Vec<&PathBuf> = level.iter().filter(|d| content(d)).collect();
        if let Some(first) = found.iter().find(|d| marked(d)).or_else(|| found.first()) {
            if found.len() > 1 {
                crate::song::warn_once(format!("[mods] WARN: {} tem {} pastas de mod; usando {}", mod_dir.display(), found.len(), first.display()));
            }
            return first.to_path_buf();
        }
        level = level.iter().flat_map(|d| assets::visible_dirs(d)).take(200).collect();
    }
    mod_dir.to_path_buf()
}

/// Nome que o mod em `dir` dá a si mesmo (`pack.json`, `_polymod_meta.json` ou `meta.json`).
pub fn name_of(dir: &Path) -> Option<String> {
    let folder = dir.file_name()?.to_str()?.to_owned();
    let info = ModManager::base_only(".").load_mod(dir.parent()?, folder, true);
    info.pack?.name.filter(|n| !n.trim().is_empty())
}

/// Apaga o mod `folder` de `<base>/` (a pasta `mods/`) e o overlay dele. Nada fora de `base` é tocado: o nome tem de ser o de uma
/// subpasta direta, conferido também no caminho real; se ela for um link, só o link sai. As pastas somem na hora (um `rename` para
/// `mods/.staging/`) e o disco é liberado numa thread. Antes, o overlay vai para `overlays/` ([`crate::overlay_store`]); se a cópia
/// falhar, nada é apagado.
pub fn remove_mod(base: &Path, folder: &str) -> std::io::Result<std::thread::JoinHandle<()>> {
    use std::io::{Error, ErrorKind};
    let refuse = |why: &str| Error::new(ErrorKind::InvalidInput, format!("`{folder}`: {why}"));
    let plain = matches!(Path::new(folder).components().collect::<Vec<_>>()[..], [Component::Normal(n)] if n == folder);
    if !plain || folder.starts_with('.') || folder.contains(['/', '\\']) || GLOBAL_CONTENT_DIRS.iter().any(|d| d.eq_ignore_ascii_case(folder)) {
        return Err(refuse("não é a pasta de um mod"));
    }
    let real = base.canonicalize()?;
    // A pasta real de `<dir>/<folder>` está mesmo em `real`? `None` = não existe; `Some(true)` = é um link.
    let inside = |dir: &Path| -> std::io::Result<Option<bool>> {
        let Ok(meta) = std::fs::symlink_metadata(dir.join(folder)) else { return Ok(None) };
        if meta.file_type().is_symlink() {
            return Ok(Some(true));
        }
        let (parent, own) = (dir.canonicalize()?, dir.join(folder).canonicalize()?);
        if !parent.starts_with(&real) || own.parent() != Some(&parent) || !meta.is_dir() {
            return Err(refuse("fica fora da pasta de mods"));
        }
        Ok(Some(false))
    };
    let overlay = base.join(OVERLAY);
    let mut targets = Vec::new();
    for dir in [base, overlay.as_path()] {
        match inside(dir)? {
            Some(link) => targets.push((dir.join(folder), link)),
            None if dir == base => return Err(Error::new(ErrorKind::NotFound, format!("`{folder}` não existe"))),
            None => {}
        }
    }
    let game = base.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if let Some(s) = crate::overlay_store::snapshot(game, &overlay.join(folder), &crate::mod_identity::Identity::of_dir(&base.join(folder)))? {
        eprintln!("[overlay] `{folder}`: {} arquivo(s) guardados em {}", s.manifest.files.len(), s.dir.display());
    }
    let staging = base.join(crate::mod_download::install::STAGING);
    std::fs::create_dir_all(&staging)?;
    if staging.canonicalize()?.parent() != Some(&real) {
        return Err(refuse("a pasta temporária fica fora da pasta de mods"));
    }
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let mut trash = Vec::new();
    for (path, link) in targets {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let to = staging.join(format!("apagar-{}-{n}", std::process::id()));
        std::fs::rename(&path, &to)?;
        trash.push((to, link));
    }
    assets::clear_listing_cache();
    std::thread::Builder::new().name("moonlua-apagar".into()).spawn(move || {
        for (path, link) in trash {
            let gone = if link { std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir(&path)) } else { std::fs::remove_dir_all(&path) };
            if let Err(e) = gone {
                eprintln!("[mods] WARN: sobrou {} ({e}); some na próxima instalação", path.display());
            }
        }
        // Só saem se estiverem vazias.
        let _ = std::fs::remove_dir(&staging);
        let _ = std::fs::remove_dir(&overlay);
    })
}

/// Onde procurar os arquivos do mod em `root`, ligado ou não no jogo: o overlay, a raiz dele e as pastas de biblioteca.
pub fn roots_of(root: &Path) -> Vec<PathBuf> {
    let root = &content_root(root);
    let bases = overlay_of(root).into_iter().chain([root.to_path_buf()]);
    bases.flat_map(|b| MOD_LIBRARIES.map(|l| b.join(l)).into_iter().fold(vec![b], |mut all, l| { all.push(l); all })).filter(|p| p.is_dir()).collect()
}

/// Arquivo `rel` do mod em `root`: o do overlay primeiro.
pub fn data_file(root: &Path, rel: &str) -> Option<PathBuf> {
    let over = overlay_of(root).and_then(|o| assets::find_case_insensitive(&o, rel));
    over.or_else(|| assets::find_case_insensitive(&content_root(root), rel)).filter(|p| p.is_file())
}

/// As etiquetas dos manifestos do mod em `path`: os do overlay primeiro. Um que não se lê já deu o aviso dele na descoberta.
fn read_tags(path: &Path) -> Tags {
    let mut tags = Tags::default();
    for dir in overlay_of(path).into_iter().chain([path.to_path_buf()]) {
        for file in [PACK_JSON, POLYMOD_META, CODENAME_META].map(|f| dir.join(f)) {
            if std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= MAX_META_BYTES)
                && let Some(v) = assets::read_text(&file).ok().and_then(|t| crate::json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok())
            {
                tags.read(&v);
            }
        }
    }
    tags
}

/// O mod em `path` saiu de um jogo completo (`imported_from_executable`) e não tem música nenhuma?
fn lost_songs(path: &Path) -> bool {
    let imported = || assets::read_text(path.join(CODENAME_META)).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).is_some_and(|v| v["imported_from_executable"] == true);
    let songs = |r: &PathBuf| assets::find_case_insensitive(r, "songs").is_some_and(|d| !assets::visible_dirs(&d).is_empty());
    path.join(CODENAME_META).is_file() && imported() && !roots_of(path).iter().any(songs)
}

/// Um arquivo que é da engine, e não do autor do mod.
fn is_engine_file(rel: &Path) -> bool {
    let name = rel.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name == "encounters.json" || name.ends_with(".encounters.json") || name == crate::note_kinds::FILE || name == crate::note_fx::FILE || name == crate::event_hooks::FILE || name == crate::song_cast::FILE || name == "modifiers.json" || name == crate::video::FILE || name == crate::hud_theme::FILE || name == crate::gimmicks::FILE || name == crate::mod_hub::data::FILE || name == crate::skins::FILE
}

/// Antes de trocar `old` por `new`: copia para o overlay os arquivos da engine que só existem na versão antiga. O que já está no
/// overlay fica. Devolve quantos copiou.
pub fn save_overlay(old: &Path, new: &Path) -> std::io::Result<usize> {
    fn walk(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (p, rel) = (e.path(), rel.join(e.file_name()));
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&p, &rel, out),
                Ok(t) if t.is_file() && is_engine_file(&rel) => out.push(rel),
                _ => {}
            }
        }
    }
    let Some(over) = overlay_of(old) else { return Ok(0) };
    let mut found = Vec::new();
    walk(&old.join("data"), Path::new("data"), &mut found);
    let mut n = 0;
    for rel in found.into_iter().filter(|r| !new.join(r).exists() && !over.join(r).exists()) {
        let to = over.join(&rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(old.join(&rel), to)?;
        n += 1;
    }
    Ok(n)
}

/// Extensões de script, na ordem de execução para o mesmo nome (Lua antes de HScript, como na Psych).
const SCRIPT_EXTS: [&str; 4] = ["lua", "hx", "hxc", "hscript"];

/// Pastas de scripts globais de gameplay (Psych/P-Slice/V-Slice e Codename), na ordem de execução por origem.
const GLOBAL_SCRIPT_DIRS: &[&str] = &["scripts", "data/scripts"];
/// Script global solto da Codename.
const GLOBAL_SCRIPT_FILES: &[&str] = &["data/global.lua", "data/global.hx", "data/global.hxc"];
/// Pastas de scripts de evento (Psych, Codename).
const EVENT_DIRS: &[&str] = &["custom_events", "data/events"];
/// Pastas de scripts de tipo de nota (Psych, Codename).
const NOTETYPE_DIRS: &[&str] = &["custom_notetypes", "data/notes"];
/// Pastas de scripts de stage (Psych, Codename, V-Slice).
const STAGE_DIRS: &[&str] = &["stages", "data/stages", "scripts/stages"];

/// Limite de tamanho para `pack.json` / `modsList.txt` (o resto é recusado sem ler).
const MAX_META_BYTES: u64 = 256 * 1024;

/// Metadados de `mods/<mod>/pack.json`. Campos ausentes ou de tipo errado ficam no padrão.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModPack {
    pub name: Option<String>,
    pub description: Option<String>,
    /// `color: [r, g, b]` (0..=255).
    pub color: Option<[u8; 3]>,
    pub restart: bool,
    pub runs_globally: bool,
}

impl ModPack {
    /// Lê os campos conhecidos; nunca falha depois do JSON ter sido aceito.
    fn from_value(v: &serde_json::Value) -> Self {
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let flag = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
        let color = v.get("color").and_then(|c| c.as_array()).and_then(|a| {
            if a.len() < 3 {
                return None;
            }
            let ch = |i: usize| a.get(i).and_then(|x| x.as_f64()).map(|f| f.clamp(0.0, 255.0) as u8);
            Some([ch(0)?, ch(1)?, ch(2)?])
        });
        Self { name: text("name"), description: text("description"), color, restart: flag("restart"), runs_globally: flag("runsGlobally") }
    }
}

/// `songs/<musica>/meta.json` da Codename. Campos ausentes ou de tipo errado ficam no padrão.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SongMeta {
    /// `name` (id) da música.
    pub name: Option<String>,
    /// `displayName` (nome no Freeplay).
    pub display_name: Option<String>,
    pub bpm: Option<f64>,
    /// `difficulties`, como estão no arquivo.
    pub difficulties: Vec<String>,
    /// `color` (`"#RRGGBB"`), se houver.
    pub color: Option<String>,
    /// `icon` (ícone no Freeplay).
    pub icon: Option<String>,
    pub needs_voices: Option<bool>,
    /// Sufixo do `Inst`/`Voices` em `song/`, com o `-` (`"-erect"`).
    pub inst_suffix: Option<String>,
    pub vocals_suffix: Option<String>,
}

impl SongMeta {
    pub(crate) fn from_value(v: &serde_json::Value) -> Self {
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let difficulties = v
            .get("difficulties")
            .and_then(|d| d.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).map(str::to_string).collect())
            .unwrap_or_default();
        let bpm = v.get("bpm").and_then(|b| b.as_f64()).filter(|b| b.is_finite() && *b > 0.0);
        Self {
            name: text("name"),
            display_name: text("displayName"),
            bpm,
            difficulties,
            color: text("color"),
            icon: text("icon").or_else(|| text("freeplayIcon")),
            needs_voices: v.get("needsVoices").and_then(|b| b.as_bool()),
            inst_suffix: text("instSuffix"),
            vocals_suffix: text("vocalsSuffix"),
        }
    }

    /// Campos de `self`; os que faltam vêm de `base` (o `meta` dentro do chart vence o `meta.json`).
    pub(crate) fn or(self, base: Self) -> Self {
        Self {
            name: self.name.or(base.name),
            display_name: self.display_name.or(base.display_name),
            bpm: self.bpm.or(base.bpm),
            difficulties: if self.difficulties.is_empty() { base.difficulties } else { self.difficulties },
            color: self.color.or(base.color),
            icon: self.icon.or(base.icon),
            needs_voices: self.needs_voices.or(base.needs_voices),
            inst_suffix: self.inst_suffix.or(base.inst_suffix),
            vocals_suffix: self.vocals_suffix.or(base.vocals_suffix),
        }
    }
}

/// Um mod encontrado em `mods/`, ativo ou não.
#[derive(Debug, Clone, PartialEq)]
pub struct ModInfo {
    /// Nome da pasta (`mods/<folder>`); `""` para a própria `mods/` global.
    pub folder: String,
    /// Raiz do conteúdo ([`content_root`]): quase sempre `mods/<folder>`, às vezes uma pasta dentro dela.
    pub path: PathBuf,
    pub enabled: bool,
    /// `pack.json` do mod, se existir e for válido.
    pub pack: Option<ModPack>,
    /// `true` para a própria pasta `mods/` (mod global da Psych).
    pub global: bool,
    /// `true` para `content/<mod>/` (NightmareVision).
    pub content: bool,
    /// O que o manifesto (ou o do overlay) declara: engine, compatibilidade e que mods ele muda.
    pub tags: Tags,
}

impl ModInfo {
    /// Nome para exibição: `pack.json` → `name`, senão o nome da pasta.
    pub fn display_name(&self) -> &str {
        match self.pack.as_ref().and_then(|p| p.name.as_deref()) {
            Some(n) if !n.trim().is_empty() => n,
            _ if self.global => MODS_DIR,
            _ => &self.folder,
        }
    }

    /// Identificador estável em [`ModPrefs`]: `mods/<pasta>`, `content/<pasta>` ou `mods` (global).
    pub fn id(&self) -> String {
        match (self.global, self.content) {
            (true, _) => MODS_DIR.to_string(),
            (false, true) => format!("{CONTENT_DIR}/{}", self.folder),
            (false, false) => format!("{MODS_DIR}/{}", self.folder),
        }
    }

    /// Pastas de conteúdo ([`CONTENT_DIRS`]) que existem neste mod.
    pub fn content_dirs(&self) -> Vec<&'static str> {
        CONTENT_DIRS.iter().copied().filter(|d| self.path.join(d).is_dir()).collect()
    }

    /// Overlay da engine, raiz do mod e as bibliotecas dela (`preload/`, `shared/`, `assets/shared/`...), só as que existem.
    fn roots(&self) -> impl Iterator<Item = PathBuf> + '_ {
        let over = overlay_of(&self.path).filter(|p| !self.global && p.is_dir());
        // Um jogo inteiro extraído à mão: os pacotes do `mods/` dele por cima, as bibliotecas de semana por baixo.
        let (above, below) = if self.global { Default::default() } else { crate::mod_download::import::extra_layers(&self.path) };
        let own = std::iter::once(self.path.clone()).chain(MOD_LIBRARIES.iter().map(|l| self.path.join(l)).filter(|p| p.is_dir()));
        over.into_iter().chain(above).chain(own).chain(below)
    }
}

/// Um script descoberto, com a origem (mod ou base).
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptFile {
    pub path: PathBuf,
    /// Pasta do mod de origem; `None` para `assets/`.
    pub source: Option<String>,
    pub kind: ScriptKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    /// `.lua`: hook para o sandbox.
    Lua,
    /// `.hx` / `.hxc` / `.hscript`: reconhecido, no-op + log.
    Haxe,
}

impl ScriptFile {
    /// Entrada para [`crate::script_entry`] (abre o arquivo e faz o log).
    pub fn open(&self, context: &str) -> ScriptEntry {
        script_entry::open(&self.path, context)
    }
}

/// Mods de uma raiz de jogo, já ordenados. Sem estado global: crie um por raiz.
#[derive(Debug, Clone)]
pub struct ModManager {
    game_root: PathBuf,
    /// Todos os mods em ordem de prioridade (maior primeiro), desativados inclusos.
    mods: Vec<ModInfo>,
    /// Quantos dos primeiros de `mods` são o dono da música e os que o mudam ([`for_song`](Self::for_song)). 0 = fora de uma música.
    inner: usize,
    warnings: Vec<String>,
}

impl ModManager {
    /// Só o base (`assets/`), sem mods.
    pub fn base_only(game_root: impl Into<PathBuf>) -> Self {
        Self { game_root: game_root.into(), mods: Vec::new(), inner: 0, warnings: Vec::new() }
    }

    /// Descobre os mods de `game_root/mods/`. Nunca falha.
    pub fn discover(game_root: impl Into<PathBuf>) -> Self {
        let mut me = Self::base_only(game_root);
        let mods_dir = me.game_root.join(MODS_DIR);
        if !mods_dir.is_dir() {
            me.discover_content();
            return me;
        }
        let mut found = me.subdirs(&mods_dir);
        let order = me.read_order(&mods_dir);

        for (name, enabled) in order {
            match found.iter().position(|f| f.eq_ignore_ascii_case(&name)) {
                Some(i) => {
                    let folder = found.remove(i);
                    let m = me.load_mod(&mods_dir, folder, enabled);
                    me.mods.push(m);
                }
                None => me.warn(format!("[mods] '{name}' está na lista, mas mods/{name}/ não existe; ignorado")),
            }
        }
        found.reverse(); // não listados: o último nome vence
        for folder in found {
            let m = me.load_mod(&mods_dir, folder, true);
            me.mods.push(m);
        }
        me.discover_content();
        if GLOBAL_CONTENT_DIRS.iter().any(|d| mods_dir.join(d).is_dir()) {
            me.mods.push(ModInfo { folder: String::new(), path: mods_dir, enabled: true, pack: None, global: true, content: false, tags: Tags::default() });
        }
        me
    }

    /// `content/<mod>/` do NightmareVision, ativos, em ordem alfabética inversa.
    fn discover_content(&mut self) {
        let dir = self.game_root.join(CONTENT_DIR);
        if !dir.is_dir() {
            return;
        }
        let mut found = self.subdirs(&dir);
        found.reverse();
        for folder in found {
            let mut m = self.load_mod(&dir, folder, true);
            m.content = true;
            self.mods.push(m);
        }
    }

    /// Descobre os mods na pasta de trabalho atual (onde fica `assets/`) e aplica as escolhas do menu de mods.
    pub fn discover_cwd() -> Self {
        let mut me = Self::discover(".");
        me.apply_prefs(&ModPrefs::load());
        me
    }

    /// Aplica ordem e ativação de `prefs`. Mods fora da lista mantêm a ordem e o estado da descoberta, depois dos
    /// listados. A `mods/` global fica sempre por último (como na Psych); só a ativação dela muda.
    pub fn apply_prefs(&mut self, prefs: &ModPrefs) {
        if prefs.mods.is_empty() {
            return;
        }
        let rank = |id: &str| {
            // Nome exato primeiro: no Linux `A` e `a` podem ser dois mods.
            let exact = prefs.mods.iter().position(|p| p.id == id);
            exact.or_else(|| prefs.mods.iter().position(|p| p.id.eq_ignore_ascii_case(id)))
        };
        for m in &mut self.mods {
            if let Some(p) = rank(&m.id()).and_then(|i| prefs.mods.get(i)) {
                m.enabled = p.enabled;
            }
        }
        // Ordenação estável: os não listados preservam a ordem entre si.
        self.mods.sort_by_cached_key(|m| (m.global, rank(&m.id()).unwrap_or(usize::MAX)));
    }

    /// Como os mods ficam durante uma música do mod em `dir`: ele na frente, e os outros atrás na ordem de sempre, para que um arquivo
    /// de mesmo nome de outro mod não entre no lugar do dele. Quem está acima e declara que muda este mod ([`Tags::patches`]) continua
    /// acima. Mod desligado, a `mods/` global ou desconhecido: `None`, a ordem de sempre.
    pub fn for_song(&self, dir: &Path) -> Option<Self> {
        use crate::mod_identity::canonical;
        let at = self.mods.iter().position(|m| m.enabled && !m.global && m.path.starts_with(dir))?;
        let owner = &self.mods[at];
        let names = [canonical(&owner.folder), canonical(owner.display_name())];
        let is_owner = |p: &String| p.eq_ignore_ascii_case(&owner.folder) || names.iter().any(|n| !n.is_empty() && *n == canonical(p));
        let mut mods: Vec<ModInfo> = self.mods[..at].iter().filter(|m| m.enabled && m.tags.patches.iter().any(is_owner)).cloned().collect();
        mods.push(owner.clone());
        let inner = mods.len();
        mods.extend(self.mods.iter().filter(|m| !mods[..inner].iter().any(|i| i.id() == m.id())).cloned().collect::<Vec<_>>());
        Some(Self { mods, inner, ..self.clone() })
    }

    /// Estado atual como [`ModPrefs`]. Entradas de `old` cujo mod não está mais no disco são mantidas no fim: um mod
    /// reinstalado volta como estava.
    pub fn to_prefs(&self, old: &ModPrefs) -> ModPrefs {
        let mut mods: Vec<ModPref> = self.mods.iter().map(|m| ModPref { id: m.id(), enabled: m.enabled }).collect();
        for p in &old.mods {
            if !mods.iter().any(|m| m.id.eq_ignore_ascii_case(&p.id)) {
                mods.push(p.clone());
            }
        }
        ModPrefs { mods }
    }

    /// Alterna o mod `index` (de [`all`](Self::all)); devolve o estado novo.
    pub fn toggle(&mut self, index: usize) -> Option<bool> {
        let m = self.mods.get_mut(index)?;
        m.enabled = !m.enabled;
        Some(m.enabled)
    }

    /// Sobe (`delta < 0`) ou desce (`delta > 0`) a prioridade do mod `index` uma posição; devolve a posição nova, ou
    /// `None` se não dá (ponta da lista ou `mods/` global, que é sempre a última).
    pub fn shift(&mut self, index: usize, delta: i32) -> Option<usize> {
        let to = index.checked_add_signed(delta.signum() as isize)?;
        let movable = |i: usize| self.mods.get(i).is_some_and(|m| !m.global);
        if to == index || !movable(index) || !movable(to) {
            return None;
        }
        self.mods.swap(index, to);
        Some(to)
    }

    pub fn game_root(&self) -> &Path {
        &self.game_root
    }

    /// Todos os mods encontrados (maior prioridade primeiro), desativados inclusos.
    pub fn all(&self) -> &[ModInfo] {
        &self.mods
    }

    /// Mods ativos, maior prioridade primeiro.
    pub fn active(&self) -> impl Iterator<Item = &ModInfo> {
        self.mods.iter().filter(|m| m.enabled)
    }

    /// `true` se nenhum mod ativo foi encontrado (só o base).
    pub fn is_base_only(&self) -> bool {
        self.active().next().is_none()
    }

    /// Avisos gerados na descoberta (os mesmos que saíram no `eprintln!`).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Raízes de busca: mods ativos (com `preload/`/`shared/`) e depois `assets/`.
    pub fn roots(&self) -> Vec<PathBuf> {
        self.active().flat_map(|m| m.roots().collect::<Vec<_>>()).chain(self.base_roots()).collect()
    }

    /// Raízes do base (`assets/`, `assets/preload/`, `assets/shared/`).
    pub fn base_roots(&self) -> Vec<PathBuf> {
        assets::ASSET_ROOTS.iter().map(|r| self.game_root.join(r)).collect()
    }

    /// Caminho de `rel` (ex.: `images/foo.png`): o mod ativo de maior
    /// prioridade que tiver o arquivo vence; senão, `assets/`. Caminhos
    /// absolutos ou com `..` são recusados.
    pub fn resolve(&self, rel: &str) -> Option<PathBuf> {
        let rel = clean_rel(rel)?;
        assets::find_in(&self.roots(), &rel)
    }

    /// Como [`resolve`](Self::resolve), mas sem mods: só `assets/`.
    pub fn resolve_base(&self, rel: &str) -> Option<PathBuf> {
        let rel = clean_rel(rel)?;
        assets::find_in(&self.base_roots(), &rel)
    }

    /// Remendos `_merge/<rel>` dos mods ativos (ex.: `data/characters/bf.json`), na ordem de aplicação: da **menor**
    /// para a **maior** prioridade, então o mod do topo escreve por último. Sem `_merge/`: vazio. Durante a música de um mod que tem o próprio
    /// `rel`, só valem os dele e os de quem o muda.
    pub fn merge_files(&self, rel: &str) -> Vec<PathBuf> {
        let Some(clean) = &clean_rel(rel) else { return Vec::new() };
        let rel = format!("{MERGE_DIR}/{clean}");
        let owned = self.mods[..self.inner].iter().any(|m| m.roots().any(|r| assets::find_case_insensitive(&r, clean).is_some()));
        let mods = if owned { &self.mods[..self.inner] } else { &self.mods[..] };
        let mut out: Vec<PathBuf> =
            mods.iter().filter(|m| m.enabled).filter_map(|m| assets::find_case_insensitive(&m.path, &rel)).filter(|p| p.is_file()).collect();
        out.reverse();
        out
    }

    /// Mod que fornece `rel` (`None` = vem do base ou não existe).
    pub fn provider(&self, rel: &str) -> Option<&ModInfo> {
        let rel = clean_rel(rel)?;
        self.active().find(|m| m.roots().any(|r| r.join(&rel).exists() || assets::find_case_insensitive(&r, &rel).is_some()))
    }

    /// Scripts globais de `scripts/`, na ordem de execução: primeiro o base
    /// (`assets/scripts`, `assets/preload/scripts`, `assets/shared/scripts`),
    /// depois os mods ativos da **menor** para a **maior** prioridade (o mod
    /// do topo roda por último). Dentro da pasta: ordem alfabética (sem
    /// diferenciar maiúsculas), `.lua` antes de `.hx` para o mesmo nome.
    /// Mesmo nome de arquivo em duas origens: fica só o de maior prioridade
    /// (como o `filesPushed` da Psych).
    ///
    /// Em cada origem, nesta ordem: `data/global.*` (Codename), `scripts/` (Psych/P-Slice/V-Slice) e
    /// `data/scripts/` (Codename).
    pub fn global_scripts(&self) -> Vec<ScriptFile> {
        self.scripts_in(GLOBAL_SCRIPT_DIRS, GLOBAL_SCRIPT_FILES)
    }

    /// Todos os scripts de evento (`custom_events/` e `data/events/`), na mesma ordem de [`global_scripts`](Self::global_scripts).
    pub fn custom_event_scripts(&self) -> Vec<ScriptFile> {
        self.scripts_in(EVENT_DIRS, &[])
    }

    /// Todos os scripts de tipo de nota (`custom_notetypes/` e `data/notes/`), na mesma ordem de [`global_scripts`](Self::global_scripts).
    pub fn custom_notetype_scripts(&self) -> Vec<ScriptFile> {
        self.scripts_in(NOTETYPE_DIRS, &[])
    }

    /// Scripts de um evento (`custom_events/` da Psych ou `data/events/` da Codename): no máximo um `.lua` e um
    /// HScript, cada um da origem de maior prioridade que o tiver; `.lua` primeiro.
    pub fn custom_event(&self, name: &str) -> Vec<ScriptFile> {
        self.named_scripts(EVENT_DIRS, name)
    }

    /// Scripts de um tipo de nota (`custom_notetypes/` ou `data/notes/`; mesma regra de [`custom_event`](Self::custom_event)).
    pub fn custom_notetype(&self, name: &str) -> Vec<ScriptFile> {
        self.named_scripts(NOTETYPE_DIRS, name)
    }

    /// Scripts de um stage (`stages/`, `data/stages/` da Codename, `scripts/stages/` do V-Slice), mesma regra de
    /// [`custom_event`](Self::custom_event).
    pub fn stage_scripts(&self, stage: &str) -> Vec<ScriptFile> {
        self.named_scripts(STAGE_DIRS, stage)
    }

    /// Scripts de tela da Codename (`data/states/<Estado>.hx`/`.lua`), mesma regra de [`custom_event`](Self::custom_event).
    pub fn state_scripts(&self, state: &str) -> Vec<ScriptFile> {
        self.named_scripts(&["data/states"], state)
    }

    /// Scripts de uma música (`songs/<musica>/scripts/`, Codename), na mesma ordem de
    /// [`global_scripts`](Self::global_scripts). O nome da pasta ignora maiúsculas.
    pub fn song_scripts(&self, song: &str) -> Vec<ScriptFile> {
        if !safe_name(song) {
            return Vec::new();
        }
        let sub = format!("songs/{song}/scripts");
        self.scripts_in(&[sub.as_str()], &[])
    }

    /// `songs/<musica>/meta.json` da Codename (do mod de maior prioridade que o tiver, senão do base).
    /// Ausente = `None`; inválido = aviso no terminal e `None`.
    pub fn song_meta(&self, song: &str) -> Option<SongMeta> {
        if !safe_name(song) {
            return None;
        }
        let path = self.resolve(&format!("songs/{song}/{CODENAME_META}"))?;
        let text = match read_small(&path) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("[mods] não consegui ler {}: {e}; ignorado", path.display());
                return None;
            }
        };
        match crate::json::read::<serde_json::Value>(&text, &path.display()) {
            Ok(v) if v.is_object() => Some(SongMeta::from_value(&v)),
            Ok(_) | Err(_) => {
                eprintln!("[mods] {} inválido; ignorado", path.display());
                None
            }
        }
    }

    /// Nomes de eventos disponíveis (`.lua`, HScript ou `.txt` em `custom_events/`; `.lua`/HScript em
    /// `data/events/`), sem repetir, em ordem alfabética.
    pub fn custom_event_names(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out: Vec<String> = Vec::new();
        for (dir, _) in self.script_dirs_high_first(EVENT_DIRS) {
            for path in list_files(&dir) {
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
                let ext = ext_lower(&path);
                let known = ext.as_deref().is_some_and(|e| e == "txt" || SCRIPT_EXTS.contains(&e));
                if known && seen.insert(stem.to_lowercase()) {
                    out.push(stem.to_string());
                }
            }
        }
        out.sort_by_key(|s| s.to_lowercase());
        out
    }

    // ---------------------------------------------------------------- interno

    fn warn(&mut self, msg: String) {
        eprintln!("{msg}");
        self.warnings.push(msg);
    }

    /// Nomes das subpastas visíveis, em ordem alfabética.
    fn subdirs(&mut self, dir: &Path) -> Vec<String> {
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) => {
                self.warn(format!("[mods] não consegui listar {}: {e}", dir.display()));
                return Vec::new();
            }
        };
        let mut v: Vec<String> = rd
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| !n.starts_with('.') && !GLOBAL_CONTENT_DIRS.iter().any(|c| c.eq_ignore_ascii_case(n)))
            .collect();
        v.sort();
        v
    }

    /// Ordem explícita `(nome, ativo)`: `modsList.txt` (raiz, depois `mods/`) ou `mods/pack.json`.
    fn read_order(&mut self, mods_dir: &Path) -> Vec<(String, bool)> {
        for list in [self.game_root.join(MODS_LIST), mods_dir.join(MODS_LIST)] {
            if let Some(text) = self.read_meta(&list) {
                return parse_mods_list(&text);
            }
        }
        let pack = mods_dir.join(PACK_JSON);
        let Some(text) = self.read_meta(&pack) else { return Vec::new() };
        match crate::json::read::<serde_json::Value>(&text, &pack.display()) {
            Ok(v) => parse_global_pack(&v),
            Err(e) => {
                self.warn(format!("[mods] {} inválido ({e}); ignorado", pack.display()));
                Vec::new()
            }
        }
    }

    /// Lê um arquivo pequeno de metadados. Ausente = `None` sem aviso; erro/grande demais = aviso.
    fn read_meta(&mut self, path: &Path) -> Option<String> {
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                self.warn(format!("[mods] não consegui ler {}: {e}; ignorado", path.display()));
                return None;
            }
        };
        if !meta.is_file() {
            return None;
        }
        if meta.len() > MAX_META_BYTES {
            self.warn(format!("[mods] {} tem mais de {MAX_META_BYTES} bytes; ignorado", path.display()));
            return None;
        }
        match std::fs::read(path) {
            Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            Err(e) => {
                self.warn(format!("[mods] não consegui ler {}: {e}; ignorado", path.display()));
                None
            }
        }
    }

    fn load_mod(&mut self, mods_dir: &Path, folder: String, enabled: bool) -> ModInfo {
        let path = content_root(&mods_dir.join(&folder));
        let pack_path = path.join(PACK_JSON);
        let pack = self.read_meta(&pack_path).and_then(|text| match crate::json::read::<serde_json::Value>(&text, &pack_path.display()) {
            Ok(v) if v.is_object() => Some(ModPack::from_value(&v)),
            Ok(_) => {
                self.warn(format!("[mods] {}: esperado um objeto JSON; ignorado", pack_path.display()));
                None
            }
            Err(e) => {
                self.warn(format!("[mods] {} inválido ({e}); ignorado", pack_path.display()));
                None
            }
        });
        let pack = pack.or_else(|| self.read_polymod_meta(&path)).or_else(|| self.read_codename_meta(&path));
        let tags = read_tags(&path);
        if enabled && lost_songs(&path) {
            self.warn(format!(
                "[mods] WARN: `{folder}` foi importado de um jogo completo e não tem nenhuma música em {}/songs/. Se o jogo tem músicas, \
                 reinstale o mod: importações antigas deixavam de fora a pasta {CONTENT_DIR}/",
                path.display()
            ));
        }
        ModInfo { folder, path, enabled, pack, global: false, content: false, tags }
    }

    /// `_polymod_meta.json` (V-Slice): `title` e `description` viram um [`ModPack`].
    fn read_polymod_meta(&mut self, mod_dir: &Path) -> Option<ModPack> {
        let path = mod_dir.join(POLYMOD_META);
        let text = self.read_meta(&path)?;
        match crate::json::read::<serde_json::Value>(&text, &path.display()) {
            Ok(v) if v.is_object() => {
                let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
                Some(ModPack { name: text("title"), description: text("description"), ..ModPack::default() })
            }
            Ok(_) | Err(_) => {
                self.warn(format!("[mods] {} inválido; ignorado", path.display()));
                None
            }
        }
    }

    /// `meta.json` na raiz do mod (Codename): `name`/`title` e `description` viram um [`ModPack`].
    fn read_codename_meta(&mut self, mod_dir: &Path) -> Option<ModPack> {
        let path = mod_dir.join(CODENAME_META);
        let text = self.read_meta(&path)?;
        match crate::json::read::<serde_json::Value>(&text, &path.display()) {
            Ok(v) if v.is_object() => {
                let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
                let mut pack = ModPack::from_value(&v);
                pack.name = pack.name.or_else(|| text("title"));
                Some(pack)
            }
            Ok(_) | Err(_) => {
                self.warn(format!("[mods] {} inválido; ignorado", path.display()));
                None
            }
        }
    }

    /// Raízes só dos mods ativos (com `preload/`/`shared/`), maior prioridade primeiro, sem `assets/`.
    pub fn mod_roots(&self) -> Vec<PathBuf> {
        self.active().flat_map(|m| m.roots().collect::<Vec<_>>()).collect()
    }

    /// Pastas `songs/` dos mods ativos que existem, maior prioridade primeiro.
    pub fn song_dirs(&self) -> Vec<PathBuf> {
        self.mod_roots().into_iter().map(|r| r.join("songs")).filter(|d| d.is_dir()).collect()
    }

    /// Resumo de uma linha para o log de abertura (`None` = só o base).
    pub fn summary(&self) -> Option<String> {
        let names: Vec<&str> = self.active().map(ModInfo::display_name).collect();
        let off = self.mods.iter().filter(|m| !m.enabled).count();
        (!names.is_empty() || off > 0).then(|| format!("[mods] {} ativo(s): {} ({off} desativado(s))", names.len(), names.join(", ")))
    }

    /// `(raiz, origem)` de cada origem, da maior para a menor prioridade (mods com `preload/`/`shared/`, depois o base).
    fn roots_high_first(&self) -> Vec<(PathBuf, Option<String>)> {
        let mods = self.active().flat_map(|m| {
            let src = Some(m.folder.clone());
            m.roots().map(move |r| (r, src.clone())).collect::<Vec<_>>()
        });
        mods.chain(self.base_roots().into_iter().map(|r| (r, None))).collect()
    }

    /// `(pasta, origem)` de cada `sub` em cada origem que a tiver (ignorando maiúsculas), maior prioridade primeiro;
    /// dentro de uma origem, na ordem de `subs`.
    fn script_dirs_high_first(&self, subs: &[&str]) -> Vec<(PathBuf, Option<String>)> {
        let mut out = Vec::new();
        for (root, source) in self.roots_high_first() {
            for sub in subs {
                if let Some(d) = assets::find_case_insensitive(&root, sub).filter(|d| d.is_dir()) {
                    out.push((d, source.clone()));
                }
            }
        }
        out
    }

    /// Scripts das pastas `subs` e dos arquivos soltos `files` (ex.: `data/global.hx`). Escolhe por prioridade
    /// (maior primeiro: mesmo caminho relativo em duas origens fica só o de cima) e depois inverte as origens para a
    /// execução. Dentro de uma origem: os arquivos soltos, depois cada pasta em ordem alfabética.
    fn scripts_in(&self, subs: &[&str], files: &[&str]) -> Vec<ScriptFile> {
        let mut seen = HashSet::new();
        let mut groups: Vec<Vec<ScriptFile>> = Vec::new();
        for (root, source) in self.roots_high_first() {
            let mut group = Vec::new();
            for rel in files {
                let Some(path) = assets::find_case_insensitive(&root, rel).filter(|p| p.is_file()) else { continue };
                if let Some(kind) = script_kind(&path) {
                    if seen.insert(rel.to_lowercase()) {
                        group.push(ScriptFile { path, source: source.clone(), kind });
                    }
                }
            }
            for sub in subs {
                let Some(dir) = assets::find_case_insensitive(&root, sub).filter(|d| d.is_dir()) else { continue };
                let mut found: Vec<ScriptFile> = list_files(&dir)
                    .into_iter()
                    .filter_map(|path| {
                        let kind = script_kind(&path)?;
                        let key = format!("{sub}/{}", path.file_name()?.to_str()?).to_lowercase();
                        seen.insert(key).then(|| ScriptFile { path, source: source.clone(), kind })
                    })
                    .collect();
                found.sort_by_cached_key(script_sort_key);
                group.extend(found);
            }
            groups.push(group);
        }
        groups.into_iter().rev().flatten().collect()
    }

    fn named_scripts(&self, subs: &[&str], name: &str) -> Vec<ScriptFile> {
        if !safe_name(name) {
            return Vec::new();
        }
        let dirs = self.script_dirs_high_first(subs);
        let mut out = Vec::new();
        let mut lua = None;
        let mut haxe = None;
        for (dir, source) in &dirs {
            for ext in SCRIPT_EXTS {
                let rel = format!("{name}.{ext}");
                let Some(path) = assets::find_case_insensitive(dir, &rel).filter(|p| p.is_file()) else { continue };
                let slot = if ext == "lua" { &mut lua } else { &mut haxe };
                if slot.is_none() {
                    *slot = script_kind(&path).map(|kind| ScriptFile { path, source: source.clone(), kind });
                }
            }
        }
        out.extend(lua);
        out.extend(haxe);
        out
    }
}

// -------------------------------------------------------------------- helpers

/// Lê um arquivo pequeno (até [`MAX_META_BYTES`]) como texto.
fn read_small(path: &Path) -> std::io::Result<String> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_META_BYTES {
        return Err(std::io::Error::other("grande demais"));
    }
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
}

fn strip_bom(s: &str) -> &str {
    s.trim_start_matches('\u{feff}')
}

/// Nome simples de arquivo/pasta (sem `/`, `\`, `..`, vazio).
fn safe_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && !n.contains('/') && !n.contains('\\') && !n.contains("..")
}

/// Normaliza um caminho relativo (`\` → `/`); recusa absolutos e `..`.
fn clean_rel(rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    if rel.starts_with('/') || rel.split('/').any(|p| p == "..") {
        return None;
    }
    let rel = rel.trim_start_matches("./").to_string();
    (!rel.is_empty()).then_some(rel)
}

/// `modsList.txt` da Psych: `(nome, ativo)` na ordem do arquivo. Linhas ruins são puladas.
pub fn parse_mods_list(text: &str) -> Vec<(String, bool)> {
    let mut seen = HashSet::new();
    strip_bom(text)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.split_once('|') {
            Some((name, flag)) => (name.trim().to_string(), flag.trim() != "0"),
            None => (l.to_string(), true),
        })
        .filter(|(n, _)| safe_name(n) && seen.insert(n.to_lowercase()))
        .collect()
}

/// `mods/pack.json` global: `{"mods": ["a", {"name": "b", "enabled": false}], "disabled": ["c"]}`.
pub fn parse_global_pack(v: &serde_json::Value) -> Vec<(String, bool)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let disabled: HashSet<String> = v
        .get("disabled")
        .and_then(|d| d.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).map(|s| s.trim().to_lowercase()).collect())
        .unwrap_or_default();
    if let Some(list) = v.get("mods").and_then(|m| m.as_array()) {
        for item in list {
            let (name, enabled) = match item {
                serde_json::Value::String(s) => (s.trim().to_string(), true),
                serde_json::Value::Object(o) => {
                    let Some(n) = o.get("name").and_then(|n| n.as_str()) else { continue };
                    (n.trim().to_string(), o.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true))
                }
                _ => continue,
            };
            if safe_name(&name) && seen.insert(name.to_lowercase()) {
                let enabled = enabled && !disabled.contains(&name.to_lowercase());
                out.push((name, enabled));
            }
        }
    }
    // `disabled` sem estar em `mods`: desativa também (no fim; posição não importa).
    let mut rest: Vec<&String> = disabled.iter().filter(|d| !seen.contains(*d)).collect();
    rest.sort();
    for name in rest {
        if safe_name(name) {
            out.push((name.clone(), false));
        }
    }
    out
}

fn ext_lower(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

fn script_kind(path: &Path) -> Option<ScriptKind> {
    match ext_lower(path)?.as_str() {
        "lua" => Some(ScriptKind::Lua),
        "hx" | "hxc" | "hscript" => Some(ScriptKind::Haxe),
        _ => None,
    }
}

/// Nome sem diferenciar maiúsculas, depois a ordem de [`SCRIPT_EXTS`].
fn script_sort_key(f: &ScriptFile) -> (String, usize) {
    let stem = f.path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_lowercase();
    let ext = ext_lower(&f.path).unwrap_or_default();
    let rank = SCRIPT_EXTS.iter().position(|e| *e == ext).unwrap_or(SCRIPT_EXTS.len());
    (stem, rank)
}

/// Arquivos regulares visíveis de uma pasta (sem recursão). Erro de leitura = vazio.
fn list_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pasta temporária única por teste, apagada no `Drop`.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("moonlua-mods-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("criar pasta temporária");
            Self(p)
        }
        fn file(&self, rel: &str, body: &str) -> PathBuf {
            let p = self.0.join(rel);
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir).expect("criar pasta");
            }
            std::fs::write(&p, body).expect("escrever arquivo");
            p
        }
        fn dir(&self, rel: &str) {
            std::fs::create_dir_all(self.0.join(rel)).expect("criar pasta");
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn active_names(m: &ModManager) -> Vec<String> {
        m.active().map(|i| if i.global { "<global>".to_string() } else { i.folder.clone() }).collect()
    }

    fn names(scripts: &[ScriptFile]) -> Vec<String> {
        scripts
            .iter()
            .map(|s| {
                let file = s.path.file_name().and_then(|f| f.to_str()).unwrap_or_default();
                format!("{}:{file}", s.source.as_deref().unwrap_or("base"))
            })
            .collect()
    }

    #[test]
    fn prefs_win_over_the_list_and_keep_unknown_and_missing_mods() {
        let t = Tmp::new("prefs");
        for d in ["mods/A", "mods/B", "mods/C", "mods/images", "content/N"] {
            t.dir(d);
        }
        t.file("modsList.txt", "A|1\nB|0\nC|1\n");
        let pref = |id: &str, enabled| ModPref { id: id.into(), enabled };
        let prefs = ModPrefs { mods: vec![pref("content/N", true), pref("mods/B", true), pref("mods/sumiu", false), pref("mods/A", false)] };
        let mut m = ModManager::discover(&t.0);
        m.apply_prefs(&prefs);
        let got: Vec<_> = m.all().iter().map(|i| (i.id(), i.enabled)).collect();
        // C não está nas escolhas: segue o modsList, depois dos citados. A pasta global fica no fim.
        let want = [("content/N", true), ("mods/B", true), ("mods/A", false), ("mods/C", true), ("mods", true)];
        assert_eq!(got, want.map(|(n, e)| (n.to_string(), e)));
        // Gravar e reaplicar dá o mesmo resultado, e o mod ausente continua lembrado.
        let saved = m.to_prefs(&prefs);
        assert_eq!(saved.mods.last(), Some(&pref("mods/sumiu", false)));
        let mut again = ModManager::discover(&t.0);
        again.apply_prefs(&saved);
        assert_eq!(again.all(), m.all());
        // Sem escolhas: nada muda.
        let mut plain = ModManager::discover(&t.0);
        plain.apply_prefs(&ModPrefs::default());
        assert_eq!(plain.all(), ModManager::discover(&t.0).all());
    }

    #[test]
    fn removing_a_mod_takes_its_overlay_and_nothing_else() {
        let t = Tmp::new("apagar");
        for f in ["mods/A/images/a.png", "mods/.overlay/A/data/x.json", "mods/.overlay/B/data/x.json", "mods/B/images/b.png", "mods/images/g.png", "assets/x.json", "fora/x.json"] {
            t.file(f, "{}");
        }
        let mods = t.0.join("mods");
        for bad in ["", ".", "..", "../fora", "../assets", "A/../../fora", "/etc", ".overlay", "images", "A/images", "A/", "..\\fora", "nao-existe"] {
            assert!(remove_mod(&mods, bad).is_err(), "{bad}");
        }
        remove_mod(&mods, "A").expect("apaga").join().expect("thread");
        let left = |p: &str| t.0.join(p).exists();
        assert!(!left("mods/A") && !left("mods/.overlay/A") && !left("mods/.staging"));
        assert!(["mods/.overlay/B/data/x.json", "mods/B/images/b.png", "mods/images/g.png", "assets/x.json", "fora/x.json"].iter().all(|p| left(p)));
        #[cfg(unix)]
        {
            // Um link em `mods/`: sai o link, fica o que ele aponta. Um overlay que é link para fora não é seguido.
            std::os::unix::fs::symlink(t.0.join("fora"), mods.join("L")).expect("link");
            remove_mod(&mods, "L").expect("apaga").join().expect("thread");
            assert!(!left("mods/L") && left("fora/x.json"));
            std::fs::create_dir_all(t.0.join("fora/B")).expect("pasta");
            std::fs::remove_dir_all(mods.join(".overlay")).expect("limpa");
            std::os::unix::fs::symlink(t.0.join("fora"), mods.join(".overlay")).expect("link");
            assert!(remove_mod(&mods, "B").is_err());
            assert!(left("mods/B/images/b.png") && left("fora/B"), "recusado inteiro");
        }
    }

    #[test]
    fn without_mods_dir_returns_base_silently() {
        let t = Tmp::new("nomods");
        t.file("assets/images/a.png", "base");
        t.file("modsList.txt", "fantasma|1\n"); // sem mods/: nem a lista é lida
        let m = ModManager::discover(&t.0);
        assert!(m.is_base_only());
        assert!(m.warnings().is_empty());
        assert_eq!(m.resolve("images/a.png"), Some(t.0.join("assets/images/a.png")));
        assert!(m.global_scripts().is_empty());
    }

    #[test]
    fn empty_mods_dir_and_readme_only_are_base_only() {
        let t = Tmp::new("empty");
        t.dir("mods");
        t.file("assets/data/x.json", "{}");
        let m = ModManager::discover(&t.0);
        assert!(m.is_base_only() && m.warnings().is_empty());
        t.file("mods/README.md", "docs");
        let m = ModManager::discover(&t.0);
        assert!(m.is_base_only() && m.warnings().is_empty());
        assert_eq!(m.resolve("data/x.json"), Some(t.0.join("assets/data/x.json")));
    }

    #[test]
    fn discovers_mods_pack_and_content_dirs() {
        let t = Tmp::new("discover");
        t.file(
            "mods/Cool Mod/pack.json",
            r#"{"name":"Cool","description":"d","color":[255,10,300],"restart":true,"runsGlobally":true}"#,
        );
        for d in CONTENT_DIRS {
            t.dir(&format!("mods/Cool Mod/{d}"));
        }
        t.dir("mods/.hidden");
        let m = ModManager::discover(&t.0);
        assert_eq!(active_names(&m), ["Cool Mod"]);
        let info = &m.all()[0];
        assert_eq!(info.display_name(), "Cool");
        assert_eq!(info.content_dirs(), CONTENT_DIRS.to_vec());
        let pack = info.pack.as_ref().expect("pack.json lido");
        assert_eq!(pack.color, Some([255, 10, 255]));
        assert!(pack.restart && pack.runs_globally);
        assert!(m.warnings().is_empty());
    }

    #[test]
    fn mods_list_sets_order_and_activation() {
        let t = Tmp::new("list");
        for d in ["aaa", "bbb", "ccc", "off"] {
            t.dir(&format!("mods/{d}"));
        }
        t.file("modsList.txt", "\u{feff}ccc|1\n\noff|0\naaa\nbad/../x|1\nccc|0\n");
        let m = ModManager::discover(&t.0);
        // listados na ordem do arquivo; `bbb` (não listado) entra ativo depois.
        assert_eq!(active_names(&m), ["ccc", "aaa", "bbb"]);
        assert!(m.all().iter().any(|i| i.folder == "off" && !i.enabled));
        assert!(m.warnings().is_empty());
    }

    #[test]
    fn mods_list_inside_mods_dir_and_missing_entry_warns() {
        let t = Tmp::new("listinside");
        t.dir("mods/real");
        t.file("mods/modsList.txt", "sumiu|1\nreal|1\n");
        let m = ModManager::discover(&t.0);
        assert_eq!(active_names(&m), ["real"]);
        assert_eq!(m.warnings().len(), 1);
    }

    #[test]
    fn without_list_order_is_reverse_alphabetical() {
        let t = Tmp::new("alpha");
        for d in ["alpha", "beta", "gamma"] {
            t.dir(&format!("mods/{d}"));
        }
        let m = ModManager::discover(&t.0);
        assert_eq!(active_names(&m), ["gamma", "beta", "alpha"]);
    }

    #[test]
    fn global_pack_json_orders_when_no_mods_list() {
        let t = Tmp::new("globalpack");
        for d in ["a", "b", "c", "d"] {
            t.dir(&format!("mods/{d}"));
        }
        t.file("mods/pack.json", r#"{"mods":["b",{"name":"a","enabled":true},{"name":"c","enabled":false},42],"disabled":["d"]}"#);
        let m = ModManager::discover(&t.0);
        assert_eq!(active_names(&m), ["b", "a"]);
        // modsList.txt tem precedência sobre mods/pack.json.
        t.file("modsList.txt", "d|1\n");
        let m = ModManager::discover(&t.0);
        assert_eq!(active_names(&m), ["d", "c", "b", "a"]);
    }

    #[test]
    fn override_priority_and_fallback_to_base() {
        let t = Tmp::new("override");
        let base = t.file("assets/images/a.png", "base");
        let shared = t.file("assets/shared/images/s.png", "base-shared");
        let low = t.file("mods/low/images/a.png", "low");
        let high = t.file("mods/high/images/a.png", "high");
        let low_only = t.file("mods/low/images/only.png", "low");
        let lib = t.file("mods/high/shared/images/lib.png", "lib");
        t.file("modsList.txt", "high|1\nlow|1\n");
        let m = ModManager::discover(&t.0);
        assert_eq!(m.resolve("images/a.png"), Some(high));
        assert_eq!(m.resolve("./images/only.png"), Some(low_only));
        assert_eq!(m.resolve("images/s.png"), Some(shared));
        assert_eq!(m.resolve("images/lib.png"), Some(lib));
        assert_eq!(m.resolve_base("images/a.png"), Some(base.clone()));
        assert_eq!(m.provider("images/a.png").map(|i| i.folder.as_str()), Some("high"));
        assert_eq!(m.resolve("images/nada.png"), None);
        assert_eq!(m.resolve("../etc/passwd"), None);
        assert_eq!(m.resolve("/etc/passwd"), None);

        // Desativar `high` faz `low` vencer; desativar os dois volta ao base.
        t.file("modsList.txt", "high|0\nlow|1\n");
        let m = ModManager::discover(&t.0);
        assert_eq!(m.resolve("images/a.png"), Some(low));
        t.file("modsList.txt", "high|0\nlow|0\n");
        let m = ModManager::discover(&t.0);
        assert!(m.is_base_only());
        assert_eq!(m.resolve("images/a.png"), Some(base));
    }

    #[test]
    fn global_mods_folder_is_lowest_priority_mod() {
        let t = Tmp::new("globalmod");
        let g = t.file("mods/images/g.png", "global");
        let named = t.file("mods/named/images/g.png", "named");
        let m = ModManager::discover(&t.0);
        assert_eq!(active_names(&m), ["named", "<global>"]);
        assert_eq!(m.resolve("images/g.png"), Some(named));
        std::fs::remove_dir_all(t.0.join("mods/named")).expect("remover mod");
        let m = ModManager::discover(&t.0);
        assert_eq!(m.resolve("images/g.png"), Some(g));
    }

    #[test]
    fn content_folder_and_polymod_meta() {
        let t = Tmp::new("content");
        t.file("content/nmv/images/a.png", "nmv");
        t.file("mods/vslice/_polymod_meta.json", r#"{"title":"Meu V-Slice","api_version":"0.1.0"}"#);
        t.file("mods/vslice/songs/test/Inst.ogg", "x");
        t.file("mods/images/a.png", "global");
        let m = ModManager::discover(&t.0);
        assert_eq!(active_names(&m), ["vslice", "nmv", "<global>"]);
        assert_eq!(m.all()[0].display_name(), "Meu V-Slice");
        assert!(m.all()[1].content);
        assert_eq!(m.resolve("images/a.png"), Some(t.0.join("content/nmv/images/a.png")));
        assert_eq!(m.song_dirs(), [t.0.join("mods/vslice/songs")]);
        assert!(m.summary().is_some_and(|s| s.contains("Meu V-Slice")));
        // Sem `mods/`, `content/` ainda vale.
        std::fs::remove_dir_all(t.0.join("mods")).expect("remover mods");
        let m = ModManager::discover(&t.0);
        assert_eq!(active_names(&m), ["nmv"]);
        assert!(ModManager::discover(t.0.join("nada")).summary().is_none());
    }

    #[test]
    fn codename_meta_json_for_mod_and_song() {
        let t = Tmp::new("cnemeta");
        t.file("mods/cne/meta.json", r#"{"title":"Mod Codename","description":"teste"}"#);
        t.file(
            "mods/cne/songs/Ballistic/meta.json",
            r##"{"name":"ballistic","displayName":"Ballistic (CNE)","bpm":150,"difficulties":["easy","normal","hard",3],"color":"#FF0000"}"##,
        );
        t.file("assets/songs/fresh/meta.json", r#"{"displayName":"Fresh","bpm":"rápido"}"#);
        t.file("mods/quebrado/meta.json", "{ não");
        t.file("mods/quebrado/songs/ruim/meta.json", "[]");
        let m = ModManager::discover(&t.0);
        let cne = m.all().iter().find(|i| i.folder == "cne").expect("mod cne");
        assert_eq!(cne.display_name(), "Mod Codename");
        assert_eq!(cne.pack.as_ref().and_then(|p| p.description.as_deref()), Some("teste"));
        assert_eq!(m.warnings().len(), 1, "meta.json do mod quebrado vira aviso");

        let meta = m.song_meta("ballistic").expect("meta da música (pasta ignora maiúsculas)");
        assert_eq!(meta.display_name.as_deref(), Some("Ballistic (CNE)"));
        assert_eq!(meta.bpm, Some(150.0));
        assert_eq!(meta.difficulties, ["easy", "normal", "hard"]);
        assert_eq!(meta.color.as_deref(), Some("#FF0000"));
        // Base: campo de tipo errado fica no padrão; JSON que não é objeto ou ausente = None, sem pânico.
        assert_eq!(m.song_meta("fresh").map(|s| (s.display_name, s.bpm)), Some((Some("Fresh".into()), None)));
        assert_eq!(m.song_meta("ruim"), None);
        assert_eq!(m.song_meta("nada"), None);
        assert_eq!(m.song_meta("../cne"), None);
        // pack.json continua tendo prioridade sobre meta.json.
        t.file("mods/cne/pack.json", r#"{"name":"Pelo pack"}"#);
        assert_eq!(ModManager::discover(&t.0).all().iter().find(|i| i.folder == "cne").map(|i| i.display_name().to_string()), Some("Pelo pack".into()));
    }

    #[test]
    fn codename_song_scripts_and_data_layout() {
        let t = Tmp::new("cnescripts");
        t.file("assets/songs/bopeebo/scripts/base.hx", "");
        t.file("mods/cne/songs/Bopeebo/scripts/b.lua", "");
        t.file("mods/cne/songs/Bopeebo/scripts/a.hx", "");
        t.file("mods/cne/songs/Bopeebo/scripts/leia.txt", "");
        t.file("mods/cne/songs/Bopeebo/scripts/base.hx", "do mod");
        t.file("mods/cne/data/global.hx", "");
        t.file("mods/cne/data/scripts/hud.hx", "");
        t.file("mods/cne/scripts/psych.lua", "");
        t.file("mods/cne/data/events/Flash.hx", "");
        t.file("mods/cne/data/events/Flash.json", "{}");
        t.file("mods/cne/data/notes/Hurt.lua", "");
        t.file("mods/cne/data/stages/stage.hx", "");
        t.file("mods/cne/data/states/MainMenuState.hx", "");
        let m = ModManager::discover(&t.0);

        // Mesmo arquivo no base e no mod: fica o do mod; ordem alfabética, `.lua` antes de `.hx` no mesmo nome.
        assert_eq!(names(&m.song_scripts("bopeebo")), ["cne:a.hx", "cne:b.lua", "cne:base.hx"]);
        assert!(m.song_scripts("../x").is_empty());
        assert!(m.song_scripts("outra").is_empty());

        assert_eq!(names(&m.global_scripts()), ["cne:global.hx", "cne:psych.lua", "cne:hud.hx"]);
        assert_eq!(names(&m.custom_event("Flash")), ["cne:Flash.hx"]);
        assert_eq!(m.custom_event_names(), ["Flash"]);
        assert_eq!(names(&m.custom_notetype("Hurt")), ["cne:Hurt.lua"]);
        assert_eq!(names(&m.stage_scripts("stage")), ["cne:stage.hx"]);
        assert_eq!(names(&m.state_scripts("MainMenuState")), ["cne:MainMenuState.hx"]);
        assert_eq!(m.resolve("data/stages/stage.hx"), Some(t.0.join("mods/cne/data/stages/stage.hx")));
    }

    #[test]
    fn malformed_json_warns_and_keeps_going() {
        let t = Tmp::new("malformed");
        t.file("mods/broken/pack.json", "{ isto não é json");
        t.file("mods/array/pack.json", "[1,2]");
        t.file("mods/pack.json", "{{{");
        t.file("mods/broken/images/x.png", "x");
        let m = ModManager::discover(&t.0);
        // pack.json global inválido = sem ordem explícita (alfabética inversa).
        assert_eq!(active_names(&m), ["broken", "array"]);
        assert!(m.all().iter().all(|i| i.pack.is_none()));
        assert_eq!(m.warnings().len(), 3);
        assert_eq!(m.resolve("images/x.png"), Some(t.0.join("mods/broken/images/x.png")));
    }

    #[test]
    fn merge_files_go_from_low_to_high_priority() {
        let t = Tmp::new("merge");
        let rel = "data/characters/bf.json";
        t.file("mods/top/_merge/data/characters/bf.json", "[]");
        t.file("mods/low/_merge/Data/Characters/BF.json", "[]"); // mod feito no Windows
        t.file("mods/off/_merge/data/characters/bf.json", "[]");
        t.file("mods/none/data/characters/bf.json", "{}"); // override comum, não remendo
        std::fs::write(t.0.join("modsList.txt"), "top|1\nnone|1\nlow|1\noff|0\n").expect("escrever");
        let m = ModManager::discover(&t.0);
        assert_eq!(
            m.merge_files(rel),
            [t.0.join("mods/low/_merge/Data/Characters/BF.json"), t.0.join("mods/top/_merge/data/characters/bf.json")]
        );
        // O remendo nunca é achado como se fosse o arquivo.
        assert_eq!(m.resolve(rel), Some(t.0.join("mods/none/data/characters/bf.json")));
        assert!(m.merge_files("data/characters/gf.json").is_empty());
        assert!(m.merge_files("../x").is_empty());
        assert!(ModManager::base_only(&t.0).merge_files(rel).is_empty());
    }

    #[test]
    fn a_song_sees_its_own_mod_first_and_then_the_usual_order() {
        let t = Tmp::new("song");
        for m in ["remendo", "vizinho", "dono", "fim"] {
            t.file(&format!("mods/{m}/images/a.png"), m);
            t.file(&format!("mods/{m}/_merge/data/a.json"), "[]");
        }
        t.file("mods/dono/data/a.json", "{}");
        t.file("mods/vizinho/images/b.png", "b");
        t.file("mods/vizinho/custom_events/E.lua", "");
        t.file("mods/dono/custom_events/E.lua", "");
        t.file("mods/remendo/_polymod_meta.json", r#"{"title":"R","dependencies":{"Dono":"1.0.0"}}"#);
        t.file("assets/images/c.png", "c");
        t.file("modsList.txt", "vizinho|1\nremendo|1\ndono|1\nfim|1\n");
        let m = ModManager::discover(&t.0);
        let s = m.for_song(&t.0.join("mods/dono")).expect("mod ligado");
        assert_eq!(active_names(&s), ["remendo", "dono", "vizinho", "fim"]);
        assert_eq!(names(&m.custom_event("E")), ["vizinho:E.lua"]);
        assert_eq!(names(&s.custom_event("E")), ["dono:E.lua"]);
        // O que ele não tem vem dos outros e, por fim, do jogo.
        assert_eq!(s.resolve("images/b.png"), Some(t.0.join("mods/vizinho/images/b.png")));
        assert_eq!(s.resolve("images/c.png"), Some(t.0.join("assets/images/c.png")));
        // Os remendos dos vizinhos não mexem no arquivo dele; num do jogo valem todos.
        let who = |v: Vec<PathBuf>| v.iter().filter_map(|p| p.strip_prefix(t.0.join("mods")).ok()?.iter().next()?.to_str().map(str::to_owned)).collect::<Vec<_>>();
        assert_eq!(who(s.merge_files("data/a.json")), ["dono", "remendo"]);
        assert_eq!(who(m.merge_files("data/a.json")), ["fim", "dono", "remendo", "vizinho"]);
        t.file("mods/fim/_merge/data/b.json", "[]");
        assert_eq!(who(s.merge_files("data/b.json")), ["fim"]);
        // Desligado ou desconhecido: a ordem de sempre.
        assert!(m.for_song(&t.0.join("mods/nada")).is_none());
        t.file("modsList.txt", "dono|0\n");
        assert!(ModManager::discover(&t.0).for_song(&t.0.join("mods/dono")).is_none());
    }

    #[test]
    fn tags_come_from_any_manifest_and_the_overlay_wins() {
        let t = Tmp::new("tags");
        t.file("mods/A/pack.json", r#"{"name":"A","engine":"Psych","compat":["NightmareVision"]}"#);
        t.file("mods/B/_polymod_meta.json", r#"{"title":"B","tags":["nmv"]}"#);
        t.file("mods/C/meta.json", r#"{"name":"C","engine":"NightmareVision"}"#);
        t.file("mods/D/images/x.png", "");
        t.file("mods/.overlay/D/pack.json", r#"{"engine":"NightmareVision"}"#);
        let m = ModManager::discover(&t.0);
        use crate::mod_engine::{all, ModEngine as E};
        let of = |n: &str| all(m.all().iter().find(|i| i.folder == n).expect("mod"));
        assert_eq!(of("A"), [E::Psych, E::NightmareVision]);
        assert_eq!(of("B"), [E::VSlice, E::NightmareVision]);
        assert_eq!(of("C"), [E::NightmareVision]);
        assert_eq!(of("D"), [E::NightmareVision]);
        assert!(m.warnings().is_empty());
    }

    #[test]
    fn garbage_mods_list_falls_back_safely() {
        let t = Tmp::new("garbage");
        t.dir("mods/ok");
        std::fs::write(t.0.join("modsList.txt"), [0xff, 0xfe, b'|', b'\n', b'|', b'1']).expect("escrever");
        let m = ModManager::discover(&t.0);
        assert_eq!(active_names(&m), ["ok"]);
    }

    #[test]
    fn global_scripts_order_and_dedup() {
        let t = Tmp::new("scripts");
        t.file("assets/scripts/base.lua", "");
        t.file("assets/scripts/shared.lua", "base");
        t.file("mods/low/scripts/b.hx", "");
        t.file("mods/low/scripts/B.lua", "");
        t.file("mods/low/scripts/shared.lua", "low");
        t.file("mods/low/scripts/notes.txt", "");
        t.file("mods/high/scripts/z.lua", "");
        t.file("mods/high/scripts/a.hxc", "");
        t.file("mods/high/scripts/shared.lua", "high");
        t.file("mods/off/scripts/never.lua", "");
        t.file("modsList.txt", "high|1\nlow|1\noff|0\n");
        let m = ModManager::discover(&t.0);
        let s = m.global_scripts();
        assert_eq!(names(&s), ["base:base.lua", "low:B.lua", "low:b.hx", "high:a.hxc", "high:shared.lua", "high:z.lua"]);
        assert_eq!(s[1].kind, ScriptKind::Lua);
        assert_eq!(s[2].kind, ScriptKind::Haxe);
        assert!(matches!(s[0].open("teste"), ScriptEntry::LuaHook(_)));
        assert!(matches!(s[2].open("teste"), ScriptEntry::HaxeNoOp(_)));
    }

    #[test]
    fn custom_events_and_notetypes() {
        let t = Tmp::new("events");
        t.file("assets/custom_events/Base Event.lua", "");
        t.file("mods/low/custom_events/Flash.lua", "low");
        t.file("mods/low/custom_events/Flash.hx", "low");
        t.file("mods/low/custom_events/Info.txt", "descrição");
        t.file("mods/high/custom_events/flash.lua", "high");
        t.file("mods/high/custom_notetypes/Hurt Note.lua", "");
        t.file("mods/high/custom_notetypes/Hurt Note.hx", "");
        t.file("modsList.txt", "high|1\nlow|1\n");
        let m = ModManager::discover(&t.0);

        let flash = m.custom_event("Flash");
        assert_eq!(names(&flash), ["high:flash.lua", "low:Flash.hx"]);
        assert_eq!(names(&m.custom_event("Base Event")), ["base:Base Event.lua"]);
        assert!(m.custom_event("../Flash").is_empty());
        assert!(m.custom_event("Nada").is_empty());
        assert_eq!(m.custom_event_names(), ["Base Event", "flash", "Info"]);
        assert_eq!(names(&m.custom_event_scripts()), ["base:Base Event.lua", "low:Flash.hx", "high:flash.lua"]);

        assert_eq!(names(&m.custom_notetype("hurt note")), ["high:Hurt Note.lua", "high:Hurt Note.hx"]);
        assert_eq!(m.custom_notetype_scripts().len(), 2);
    }

    #[test]
    fn parsers_reject_unsafe_names() {
        assert_eq!(parse_mods_list("a|1\n../x|1\nb\\c|1\n|1\n# comentário\nA|0\n"), [("a".to_string(), true)]);
        let v: serde_json::Value = serde_json::json!({"mods": ["ok", "../bad", {"enabled": true}], "disabled": "não é lista"});
        assert_eq!(parse_global_pack(&v), [("ok".to_string(), true)]);
        assert_eq!(clean_rel("images\\a.png").as_deref(), Some("images/a.png"));
        assert_eq!(clean_rel(""), None);
    }
}
