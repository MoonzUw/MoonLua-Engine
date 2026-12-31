//! Deteção da engine/formato de um mod pelo **conteúdo** da pasta (nunca pelo nome dela).
//!
//! Cada pista (arquivo de metadados, layout de pastas, formato dos JSON/XML, extensão dos scripts) soma pontos
//! para uma engine; vence a de maior pontuação, desde que passe de [`MIN_SCORE`] e não haja empate. Senão o mod
//! é [`ModEngine::Unknown`], e continua a funcionar: o selo só informa, não muda como o mod é carregado.
//!
//! Tudo aqui é limitado (entradas por pasta, profundidade, bytes lidos) e tolerante: pasta ilegível ou JSON
//! quebrado contam como "sem pista". Roda só ao abrir o menu de mods, nunca no arranque nem por frame.
//!
//! Mods da P-Slice usam o layout da Psych e aparecem como `Psych`.

use std::path::{Path, PathBuf};

use crate::assets;
use crate::mods::{ModInfo, CODENAME_META, MERGE_DIR, PACK_JSON, POLYMOD_META};

/// Engine/formato de origem de um mod.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModEngine {
    VSlice,
    Codename,
    Psych,
    NightmareVision,
    Unknown,
}

impl ModEngine {
    /// A engine que um manifesto diz: `"NightmareVision"`, `"nightmare-vision"`, `"NMV"`, `"Psych Engine 0.7.3"`... Outra palavra: `None`.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let letters: String = tag.chars().filter(|c| c.is_ascii_alphabetic()).map(|c| c.to_ascii_lowercase()).collect();
        let name = letters.strip_suffix("engine").unwrap_or(&letters);
        Some(match name {
            "nightmarevision" | "nmv" => Self::NightmareVision,
            "vslice" => Self::VSlice,
            "psych" | "pslice" => Self::Psych,
            "codename" | "cne" => Self::Codename,
            _ => return None,
        })
    }

    /// Chave do perfil de efeitos dela ([`crate::note_fx`]).
    pub fn id(self) -> &'static str {
        match self {
            Self::VSlice => "vslice",
            Self::Codename => "codename",
            Self::Psych => "psych",
            Self::NightmareVision => "nightmarevision",
            Self::Unknown => "",
        }
    }

    /// Texto do selo no menu de mods.
    pub fn label(self) -> &'static str {
        match self {
            Self::VSlice => "V-Slice",
            Self::Codename => "Codename",
            Self::Psych => "Psych",
            Self::NightmareVision => "NightmareVision",
            Self::Unknown => crate::settings::tr("Desconhecida", "Unknown"),
        }
    }

    /// Cor do selo (`0xRRGGBBAA`).
    pub fn badge_color(self) -> u32 {
        match self {
            Self::VSlice => 0x1E88_E5FF,
            Self::Codename => 0x8E44_ADFF,
            Self::Psych => 0xC2_185BFF,
            Self::NightmareVision => 0xB234_1EFF,
            Self::Unknown => 0x5A5A_66FF,
        }
    }
}

/// Pontuação mínima para afirmar uma engine (uma pista fraca sozinha não basta).
pub const MIN_SCORE: u32 = 3;
/// Entradas olhadas por pasta.
const MAX_ENTRIES: usize = 256;
/// Subpastas de música abertas para olhar o layout.
const MAX_SONGS: usize = 24;
/// Arquivos JSON abertos por pasta.
const MAX_JSON: usize = 4;
/// Maior JSON lido por inteiro.
const MAX_JSON_BYTES: u64 = 256 * 1024;
/// Profundidade da procura de scripts (`scripts/songs/x/y.hxc`).
const SCRIPT_DEPTH: usize = 3;

/// O que o manifesto de um mod declara (campos opcionais; ver [`Tags::read`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tags {
    /// `engine`: vence o que a pasta sugere.
    pub engine: Option<ModEngine>,
    /// `compat` e `tags`: as engines com que ele também combina.
    pub compat: Vec<ModEngine>,
    /// `dependencies`, `optionalDependencies` (Polymod) e `patches`: os mods que ele existe para mudar.
    pub patches: Vec<String>,
}

impl Tags {
    /// Texto, lista de textos ou objeto (valem as chaves). O que não se entende é ignorado: uma etiqueta qualquer não é um erro.
    fn words(v: &serde_json::Value) -> Vec<&str> {
        match v {
            serde_json::Value::String(s) => s.split(',').map(str::trim).filter(|s| !s.is_empty()).collect(),
            serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str().or_else(|| x["name"].as_str())).map(str::trim).filter(|s| !s.is_empty()).collect(),
            serde_json::Value::Object(o) => o.keys().map(String::as_str).collect(),
            _ => Vec::new(),
        }
    }

    /// Junta o que `v` (um manifesto) diz. O que já estava vence.
    pub fn read(&mut self, v: &serde_json::Value) {
        let engine = v["engine"].as_str().or_else(|| v["engine"]["name"].as_str()).and_then(ModEngine::from_tag);
        // A importação viu o jogo inteiro; na pasta que ela monta, um mod do NightmareVision é igual a um da Psych.
        let seen = || v["detected_engine"].as_str().and_then(ModEngine::from_tag).filter(|e| *e == ModEngine::NightmareVision);
        self.engine = self.engine.or(engine).or_else(seen);
        for e in [&v["compat"], &v["tags"]].into_iter().flat_map(Self::words).filter_map(ModEngine::from_tag) {
            if !self.compat.contains(&e) {
                self.compat.push(e);
            }
        }
        for p in [&v["dependencies"], &v["optionalDependencies"], &v["patches"]].into_iter().flat_map(Self::words) {
            if !self.patches.iter().any(|o| o == p) {
                self.patches.push(p.to_owned());
            }
        }
    }
}

/// Engine do mod `info`: a que o manifesto declara, ou a que a pasta sugere.
pub fn detect(info: &ModInfo) -> ModEngine {
    info.tags.engine.unwrap_or_else(|| pick(&scores(&info.path, info.content)))
}

/// Todas as engines de `info`: a dele primeiro, e as que ele declara em `compat`/`tags`.
pub fn all(info: &ModInfo) -> Vec<ModEngine> {
    let mut out = vec![detect(info)];
    out.extend(info.tags.compat.iter().filter(|e| **e != out[0]).copied().collect::<Vec<_>>());
    out
}

/// Como [`detect`], por pasta. `in_content` = o mod está em `content/` (layout do NightmareVision).
pub fn detect_dir(dir: &Path, in_content: bool) -> ModEngine {
    pick(&scores(dir, in_content))
}

fn pick(scores: &[(ModEngine, u32)]) -> ModEngine {
    let best = scores.iter().map(|(_, s)| *s).max().unwrap_or(0);
    let mut top = scores.iter().filter(|(_, s)| *s == best);
    match (top.next(), top.next()) {
        (Some((engine, _)), None) if best >= MIN_SCORE => *engine,
        _ => ModEngine::Unknown,
    }
}

/// Pontos de cada engine (público para diagnóstico e testes).
pub fn scores(dir: &Path, in_content: bool) -> [(ModEngine, u32); 4] {
    // `preload/` e `shared/` do mod contam como a raiz dele, igual à resolução de assets.
    let roots: Vec<PathBuf> =
        std::iter::once(dir.to_path_buf()).chain(["preload", "shared"].iter().filter_map(|l| sub(dir, l))).collect();
    [
        (ModEngine::VSlice, vslice(dir, &roots)),
        (ModEngine::Codename, codename(dir, &roots)),
        // O NightmareVision nasceu da Psych e usa as mesmas pastas: em `content/`, elas não dizem que o mod é da Psych.
        (ModEngine::Psych, if in_content { 0 } else { psych(dir, &roots) }),
        (ModEngine::NightmareVision, pts(in_content, 5) + nightmarevision(&roots)),
    ]
}

/// O layout próprio da versão atual: `songs/<x>/charts` com `audio/`, e semanas em JSON dentro de `data/`.
fn nightmarevision(roots: &[PathBuf]) -> u32 {
    let own = |d: &PathBuf| sub(d, "audio").is_some() && sub(d, "charts").is_some_and(|c| !entries(&c).is_empty());
    pts(any(roots, |r| song_dirs(r, "songs").iter().any(own)), 9) + pts(any(roots, |r| json_in(r, "data/weeks", |v| v.get("songs").is_some_and(|x| x.is_array()))), 3)
}

/// Polymod + `data/` do FNF v0.5+.
fn vslice(dir: &Path, roots: &[PathBuf]) -> u32 {
    let mut s = 0;
    if let Some(p) = file(dir, POLYMOD_META) {
        s += if read_json(&p).is_some_and(|v| v.is_object()) { 6 } else { 4 };
    }
    s += pts(sub(dir, MERGE_DIR).is_some() || sub(dir, "_append").is_some(), 3);
    s += pts(
        any(roots, |r| {
            song_dirs(r, "data/songs").iter().any(|d| {
                let id = lower_name(d);
                files(d, "json").iter().any(|f| {
                    let n = lower_name(f);
                    n.starts_with(&format!("{id}-metadata")) || n.starts_with(&format!("{id}-chart"))
                })
            })
        }),
        5,
    );
    s += pts(any(roots, |r| has_files(r, "data/levels", "json")), 3);
    s += pts(any(roots, |r| has_files(r, "data/players", "json")), 2);
    s += pts(any(roots, |r| json_in(r, "data/characters", |v| v.get("assetPath").is_some())), 3);
    s += pts(any(roots, |r| json_in(r, "data/stages", |v| v.get("props").is_some())), 3);
    s += pts(any(roots, |r| sub(r, "scripts").is_some_and(|d| has_ext_deep(&d, "hxc", SCRIPT_DEPTH))), 4);
    s
}

/// `songs/<x>/charts` + dados em XML.
fn codename(dir: &Path, roots: &[PathBuf]) -> u32 {
    let mut s = 0;
    s += pts(any(roots, |r| song_dirs(r, "songs").iter().any(|d| sub(d, "charts").is_some_and(|c| !entries(&c).is_empty()))), 5);
    s += pts(any(roots, |r| song_dirs(r, "songs").iter().any(|d| sub(d, "song").is_some())), 2);
    s += pts(any(roots, |r| song_dirs(r, "songs").iter().any(|d| file(d, CODENAME_META).is_some())), 2);
    s += pts(any(roots, |r| has_files(r, "data/characters", "xml")), 4);
    s += pts(any(roots, |r| has_files(r, "data/stages", "xml")), 3);
    s += pts(any(roots, |r| has_files(r, "data/weeks", "xml") || has_files(r, "data/weeks/weeks", "xml")), 3);
    s += pts(any(roots, |r| has_files(r, "data/config", "ini") || has_files(r, "data/config", "xml")), 3);
    s += pts(any(roots, |r| has_files(r, "data/states", "hx") || file(r, "data/global.hx").is_some()), 3);
    // `meta.json` na raiz é pista fraca: outras engines também usam o nome.
    s + pts(file(dir, CODENAME_META).is_some(), 1)
}

/// Layout da Psych Engine (e dos forks dela, como a P-Slice).
fn psych(dir: &Path, roots: &[PathBuf]) -> u32 {
    let mut s = 0;
    if let Some(v) = file(dir, PACK_JSON).and_then(|p| read_json(&p)) {
        let known = ["name", "description", "restart", "runsGlobally", "color"].iter().any(|k| v.get(k).is_some());
        s += pts(known, 4);
    }
    s += pts(any(roots, |r| json_in(r, "weeks", |v| v.get("songs").is_some_and(|x| x.is_array()))), 4);
    s += pts(any(roots, |r| json_in(r, "characters", |v| v.get("animations").is_some() && v.get("image").is_some())), 4);
    s += pts(any(roots, |r| has_files(r, "stages", "json") || has_files(r, "stages", "lua")), 2);
    s += pts(any(roots, |r| sub(r, "custom_events").is_some()), 3);
    s += pts(any(roots, |r| sub(r, "custom_notetypes").is_some()), 3);
    s += pts(any(roots, |r| has_files(r, "scripts", "lua")), 2);
    // Charts em `data/<musica>/<musica>[-dif].json`.
    s += pts(
        any(roots, |r| {
            song_dirs(r, "data").iter().any(|d| {
                let id = lower_name(d);
                files(d, "json").iter().any(|f| {
                    let n = lower_name(f);
                    n == format!("{id}.json") || n.starts_with(&format!("{id}-"))
                })
            })
        }),
        3,
    );
    s
}

// ---------------------------------------------------------------- pistas

fn pts(hit: bool, n: u32) -> u32 {
    if hit { n } else { 0 }
}

fn any(roots: &[PathBuf], f: impl Fn(&Path) -> bool) -> bool {
    roots.iter().any(|r| f(r))
}

fn sub(root: &Path, rel: &str) -> Option<PathBuf> {
    assets::find_case_insensitive(root, rel).filter(|p| p.is_dir())
}

fn file(root: &Path, rel: &str) -> Option<PathBuf> {
    assets::find_case_insensitive(root, rel).filter(|p| p.is_file())
}

/// Entradas visíveis, em ordem alfabética (resultado igual em qualquer sistema de arquivos).
fn entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> =
        rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).take(MAX_ENTRIES).collect();
    v.sort();
    v
}

fn lower_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn has_ext(p: &Path, ext: &str) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    entries(dir).into_iter().filter(|p| has_ext(p, ext) && p.is_file()).collect()
}

fn has_files(root: &Path, rel: &str, ext: &str) -> bool {
    sub(root, rel).is_some_and(|d| !files(&d, ext).is_empty())
}

/// Pastas dentro de `rel` (as músicas de `songs/`, `data/songs/` ou `data/`).
fn song_dirs(root: &Path, rel: &str) -> Vec<PathBuf> {
    sub(root, rel).map(|d| entries(&d).into_iter().filter(|p| p.is_dir()).take(MAX_SONGS).collect()).unwrap_or_default()
}

fn has_ext_deep(dir: &Path, ext: &str, depth: usize) -> bool {
    let list = entries(dir);
    list.iter().any(|p| has_ext(p, ext) && p.is_file())
        || (depth > 0 && list.iter().any(|p| p.is_dir() && has_ext_deep(p, ext, depth - 1)))
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    if std::fs::metadata(path).ok()?.len() > MAX_JSON_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    crate::json::from_str(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}')).ok()
}

/// Algum dos primeiros JSON de `rel` satisfaz `f`.
fn json_in(root: &Path, rel: &str, f: impl Fn(&serde_json::Value) -> bool) -> bool {
    sub(root, rel).is_some_and(|d| files(&d, "json").iter().take(MAX_JSON).any(|p| read_json(p).is_some_and(|v| f(&v))))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("moonlua-engine-detect-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("pasta temporária");
            Self(p)
        }
        fn with(tag: &str, files: &[(&str, &str)]) -> Self {
            let t = Self::new(tag);
            for (rel, body) in files {
                let p = t.0.join(rel);
                std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
                std::fs::write(p, body).expect("arquivo");
            }
            t
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn vslice_by_meta_or_only_by_layout() {
        let t = Tmp::with("vs1", &[("_polymod_meta.json", r#"{"title":"X","api_version":"0.8.4"}"#)]);
        assert_eq!(detect_dir(&t.0, false), ModEngine::VSlice);
        // Sem metadados: só o layout de `data/songs` e os `.hxc`.
        let t = Tmp::with("vs2", &[("data/songs/foo/foo-metadata.json", "{}"), ("scripts/songs/foo.hxc", "")]);
        assert_eq!(detect_dir(&t.0, false), ModEngine::VSlice);
    }

    #[test]
    fn codename_by_charts_and_xml() {
        let t = Tmp::with("cne1", &[("songs/foo/charts/hard.json", "{}"), ("songs/foo/song/Inst.ogg", "")]);
        assert_eq!(detect_dir(&t.0, false), ModEngine::Codename);
        let t = Tmp::with("cne2", &[("data/characters/x.xml", "<character/>")]);
        assert_eq!(detect_dir(&t.0, false), ModEngine::Codename);
    }

    #[test]
    fn psych_by_pack_weeks_and_charts() {
        let t = Tmp::with("ps1", &[("pack.json", r#"{"name":"X","runsGlobally":false}"#)]);
        assert_eq!(detect_dir(&t.0, false), ModEngine::Psych);
        let t = Tmp::with("ps2", &[("data/foo/foo-hard.json", "{}"), ("songs/foo/Inst.ogg", "")]);
        assert_eq!(detect_dir(&t.0, false), ModEngine::Psych);
        // Pastas em maiúsculas (mod feito no Windows).
        let t = Tmp::with("ps3", &[("Weeks/w.json", r#"{"songs":[["foo","dad",[0,0,0]]]}"#)]);
        assert_eq!(detect_dir(&t.0, false), ModEngine::Psych);
    }

    #[test]
    fn folder_name_is_ignored_and_weak_or_tied_clues_are_unknown() {
        let t = Tmp::with(
            "names",
            &[
                ("psych-engine-mod/_polymod_meta.json", r#"{"title":"V"}"#),
                ("V-Slice/custom_events/a.lua", ""),
                ("Codename/images/a.png", ""),
                ("vazio/leia.txt", ""),
                ("so-meta/meta.json", "{}"),
                ("empate/custom_events/a.lua", ""),
                ("empate/data/stages/a.xml", "<stage/>"),
            ],
        );
        let of = |n: &str| detect_dir(&t.0.join(n), false);
        assert_eq!(of("psych-engine-mod"), ModEngine::VSlice);
        assert_eq!(of("V-Slice"), ModEngine::Psych);
        for n in ["Codename", "vazio", "so-meta", "empate", "nao-existe"] {
            assert_eq!(of(n), ModEngine::Unknown, "{n}");
        }
    }

    #[test]
    fn mixed_mod_goes_to_the_strongest_evidence() {
        // Port da Codename que manteve um `pack.json` velho da Psych.
        let t = Tmp::with(
            "mixed",
            &[
                ("pack.json", r#"{"name":"X"}"#),
                ("songs/foo/charts/hard.json", "{}"),
                ("songs/foo/meta.json", "{}"),
                ("data/characters/x.xml", "<character/>"),
            ],
        );
        assert_eq!(detect_dir(&t.0, false), ModEngine::Codename);
    }

    #[test]
    fn content_folder_is_nightmarevision_unless_the_mod_says_otherwise() {
        let t = Tmp::with("nmv", &[("a/custom_events/a.lua", ""), ("b/_polymod_meta.json", "{}")]);
        assert_eq!(detect_dir(&t.0.join("a"), true), ModEngine::NightmareVision);
        assert_eq!(detect_dir(&t.0.join("b"), true), ModEngine::VSlice);
    }

    #[test]
    fn a_manifest_tag_is_read_in_any_shape_and_junk_is_ignored() {
        let read = |v: serde_json::Value| {
            let mut t = Tags::default();
            t.read(&v);
            t
        };
        let nmv = Some(ModEngine::NightmareVision);
        for v in [serde_json::json!("NightmareVision"), "nightmare-vision".into(), "Nightmare Vision Engine 1.0".into(), "NMV".into(), serde_json::json!({"name": "nmv"})] {
            assert_eq!(read(serde_json::json!({"engine": v.clone()})).engine, nmv, "{v}");
        }
        for v in [serde_json::json!("NightmareVision, horror"), serde_json::json!(["horror", "NMV", 3, "nmv"]), serde_json::json!({"nightmarevision": "*"})] {
            assert_eq!(read(serde_json::json!({"compat": v.clone()})).compat, [ModEngine::NightmareVision], "{v}");
            assert_eq!(read(serde_json::json!({"tags": v.clone()})).compat, [ModEngine::NightmareVision], "{v}");
        }
        assert_eq!(read(serde_json::json!({"engine": 7, "tags": null, "compat": [[]], "dependencies": 1})), Tags::default());
        assert_eq!(read(serde_json::json!({"dependencies": {"base": "1.0"}, "patches": ["base", "Outro"]})).patches, ["base", "Outro"]);
    }

    #[test]
    fn broken_files_never_panic() {
        let t = Tmp::with("broken", &[("pack.json", "{"), ("weeks/a.json", "nada"), ("characters/a.json", "[]")]);
        assert_eq!(detect_dir(&t.0, false), ModEngine::Unknown);
    }
}
