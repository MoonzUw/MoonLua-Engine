//! Entrypoint único de scripts de mod, despachado pela extensão:
//!
//! - `.hx` / `.hxc` (HScript da Psych / V-Slice): **no-op + log**. O arquivo
//!   não é lido nem executado; o log sai uma vez por caminho.
//! - `.lua` (Psych Engine): **hook** registrado para o sandbox Lua. Só o
//!   caminho é guardado aqui; quem executa é o runtime Lua (sandbox).
//! - Qualquer outra coisa: ignorada.
//!
//! Nada aqui entra em pânico: caminhos inválidos viram [`ScriptEntry::Ignored`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::assets;

/// Tamanho máximo aceito para um script (o resto é recusado sem ler).
pub const MAX_SCRIPT_BYTES: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptEntry {
    /// Script Lua a ser executado no sandbox.
    LuaHook(PathBuf),
    /// HScript reconhecido e descartado (no-op).
    HaxeNoOp(PathBuf),
    /// Extensão desconhecida, arquivo ausente/grande demais etc.
    Ignored,
}

impl ScriptEntry {
    pub fn lua_path(&self) -> Option<&Path> {
        match self {
            ScriptEntry::LuaHook(p) => Some(p),
            _ => None,
        }
    }
}

/// Classifica um caminho só pela extensão (sem tocar no disco).
pub fn classify(path: &Path) -> ScriptEntry {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("lua") => ScriptEntry::LuaHook(path.to_path_buf()),
        Some("hx" | "hxc" | "hscript") => ScriptEntry::HaxeNoOp(path.to_path_buf()),
        _ => ScriptEntry::Ignored,
    }
}

/// Abre um script do disco: confere arquivo regular e tamanho, classifica e
/// faz o log do no-op de HScript (uma vez por caminho).
pub fn open(path: &Path, context: &str) -> ScriptEntry {
    let Ok(meta) = std::fs::metadata(path) else { return ScriptEntry::Ignored };
    if !meta.is_file() || meta.len() > MAX_SCRIPT_BYTES {
        log_once(path, || format!("[script] {}: ignorado (não é arquivo ou > {MAX_SCRIPT_BYTES} bytes)", path.display()));
        return ScriptEntry::Ignored;
    }
    let entry = classify(path);
    match &entry {
        ScriptEntry::HaxeNoOp(p) => {
            log_once(p, || format!("[hx] {context}: {} reconhecido; HScript não é executado (no-op)", p.display()));
        }
        ScriptEntry::LuaHook(p) => {
            log_once(p, || format!("[lua] {context}: hook {}", p.display()));
        }
        ScriptEntry::Ignored => {}
    }
    entry
}

/// Scripts de um stage, nas pastas da Psych (`stages/`), da Codename
/// (`data/stages/`) e do V-Slice (`scripts/stages/`). Nomes com `/`, `\`, `..` ou vazios são recusados.
pub fn stage_scripts(stage: &str) -> Vec<ScriptEntry> {
    if !safe_name(stage) {
        return Vec::new();
    }
    let candidates = [
        format!("stages/{stage}.lua"),
        format!("stages/{stage}.hx"),
        format!("data/stages/{stage}.lua"),
        format!("data/stages/{stage}.hx"),
        format!("data/stages/{stage}.hxc"),
        format!("scripts/stages/{stage}.lua"),
        format!("scripts/stages/{stage}.hxc"),
        format!("scripts/stages/{stage}.hx"),
    ];
    candidates
        .iter()
        .filter_map(|rel| assets::find_asset(rel))
        .map(|p| open(&p, &format!("stage {stage}")))
        .filter(|e| *e != ScriptEntry::Ignored)
        .collect()
}

/// Personagem que o script de `character` põe como camada "normal" (`normalChar = ...fetchCharacter('<id>')`), a que
/// aparece no clarão dos personagens `-dark` do V-Slice e de mods. O script não é executado: só esse nome é lido.
pub fn normal_layer(character: &str) -> Option<String> {
    parse_normal_layer(&character_script(character)?).filter(|n| n != character)
}

/// Deslocamento da camada normal em relação ao personagem: `normalChar.setPosition(this.x + 1, this.y - 18.5)`. Sem essa
/// linha, ou com uma conta que não se sabe fazer, zero.
pub fn normal_offset(character: &str) -> [f32; 2] {
    character_script(character).and_then(|s| parse_normal_offset(&s)).unwrap_or_default()
}

fn parse_normal_offset(script: &str) -> Option<[f32; 2]> {
    let env = ["this.x", "this.y", "x", "y"].map(|k| (k.to_string(), 0.0)).into();
    let args = script.lines().find_map(|l| l.trim().strip_prefix("normalChar.setPosition("))?;
    let (x, y) = args.rsplit_once(')')?.0.split_once(',')?;
    Some([crate::support::eval(x, &env)?, crate::support::eval(y, &env)?])
}

/// Texto do script V-Slice de um personagem (mods ativos e depois a base).
pub(crate) fn character_script(character: &str) -> Option<String> {
    let path = safe_name(character).then(|| assets::find_asset(&format!("scripts/characters/{character}.hxc"))).flatten()?;
    read_script(&path)
}

/// Texto do script (`.hxc`/`.hx`) de um cenário (mods ativos e depois a base), para ler as constantes dele ([`crate::stage_look`]).
pub(crate) fn stage_script(stage: &str) -> Option<String> {
    if !safe_name(stage) {
        return None;
    }
    let dirs = ["scripts/stages", "data/stages", "stages"];
    let path = dirs.iter().find_map(|d| ["hxc", "hx"].iter().find_map(|ext| assets::find_asset(&format!("{d}/{stage}.{ext}"))))?;
    read_script(&path)
}

/// Texto do script (`.hxc`) de uma música: `<id>.hxc` ou, com outro nome de arquivo, o que se registra com `super('<id>')`.
pub(crate) fn song_script(song: &str) -> Option<String> {
    if !safe_name(song) {
        return None;
    }
    let named = assets::find_asset(&format!("scripts/songs/{song}.hxc")).and_then(|p| read_script(&p));
    let header = [format!("super('{song}')"), format!("super(\"{song}\")")];
    named.or_else(|| scripts_in("scripts/songs").iter().filter_map(|p| read_script(p)).find(|t| header.iter().any(|h| t.contains(h))))
}

/// Texto do script de uma conversa (`scripts/dialogue/conversations/`).
pub(crate) fn dialogue_script(id: &str) -> Option<String> {
    let path = safe_name(id).then(|| assets::find_asset(&format!("scripts/dialogue/conversations/{id}.hxc"))).flatten()?;
    read_script(&path)
}

/// Texto do script da música na variação tocada: o que se registra com ela (`super('<id>', {variation: '<x>'})`) ou, sem um,
/// o da música comum.
pub(crate) fn song_script_for(song: &str, variation: Option<&str>) -> Option<String> {
    if !safe_name(song) {
        return None;
    }
    let own = variation.filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default"));
    own.and_then(|v| scripts_in("scripts/songs").iter().filter_map(|p| read_script(p)).find(|t| registered_as(t, song).is_some_and(|r| r == Some(v))))
        .or_else(|| song_script(song).filter(|t| registered_as(t, song).is_none_or(|r| r.is_none())))
}

/// `super('<song>'[, {variation: '<x>'}])`: `Some(variação)` se o script é desta música.
fn registered_as<'a>(script: &'a str, song: &str) -> Option<Option<&'a str>> {
    script.match_indices("super(").find_map(|(i, call)| {
        let (id, rest) = quoted(script[i + call.len()..].trim_start())?;
        let args = &rest[..rest.find(')')?];
        (id == song).then(|| args.split_once("variation").and_then(|(_, v)| quoted(v.trim_start().strip_prefix(':')?.trim_start())).map(|(v, _)| v))
    })
}

/// Todos os `.hxc` de `dir`, dos mods e da base.
fn scripts_in(dir: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = assets::find_all(dir)
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flat_map(|dir| dir.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "hxc"))
        .collect();
    files.sort();
    files
}

fn read_script(path: &Path) -> Option<String> {
    let small = std::fs::metadata(path).ok()?.len() <= MAX_SCRIPT_BYTES;
    small.then(|| std::fs::read_to_string(path).ok()).flatten()
}

/// Script de personagem que define `class`, para achar a classe base de `character`: primeiro os nomes mais genéricos dele
/// (`x-dark` -> `x`), depois as pastas de scripts dos mods e da base.
pub(crate) fn class_script(character: &str, class: &str) -> Option<String> {
    let header = format!("class {class} ");
    let defines = |text: &String| text.lines().any(|l| l.trim_start().starts_with(&header));
    let related = crate::character::variant_chain(character).skip(1).filter_map(character_script).find(defines);
    related.or_else(|| {
        scripts_in("scripts/characters").iter().filter_map(|p| read_script(p)).find(defines)
    })
}

fn parse_normal_layer(script: &str) -> Option<String> {
    script.lines().map(str::trim).filter(|l| !l.starts_with("//")).find_map(|l| {
        let value = l.strip_prefix("normalChar")?.trim_start().strip_prefix('=')?;
        let arg = value.split_once("fetchCharacter(")?.1.trim_start();
        let quote = arg.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let name = arg[1..].split_once(quote)?.0;
        safe_name(name).then(|| name.to_string())
    })
}

/// Texto entre aspas no começo de `s` e o que vem depois.
pub(crate) fn quoted(s: &str) -> Option<(&str, &str)> {
    let quote = s.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    s[1..].split_once(quote)
}

/// Nome simples de arquivo (sem separadores, `..` ou controle).
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn log_once(path: &Path, msg: impl FnOnce() -> String) {
    static SEEN: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(HashSet::new()));
    // Mutex envenenado: ainda dá para usar o conjunto.
    let mut set = match seen.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    if set.insert(path.to_path_buf()) {
        eprintln!("{}", msg());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_layer_comes_from_the_character_script() {
        let script = "class X {\n\tvar normalChar:BaseCharacter;\n\t//normalChar = P.fetchCharacter('velho');\n\tfunction onCreate() {\n\t\tnormalChar = CharacterDataParser.fetchCharacter('bf');\n\t\tnormalChar.zIndex = 199;\n";
        assert_eq!(parse_normal_layer(script).as_deref(), Some("bf"));
        assert_eq!(parse_normal_layer("normalChar = P.fetchCharacter(\"nene-layer\");").as_deref(), Some("nene-layer"));
        for bad in ["", "normalChar.alpha = 1;", "other = P.fetchCharacter('bf');", "normalChar = P.fetchCharacter('../x');", "normalChar = P.fetchCharacter("] {
            assert_eq!(parse_normal_layer(bad), None, "{bad}");
        }
        assert_eq!(normal_layer("../x"), None);
    }

    #[test]
    fn normal_offset_comes_from_set_position() {
        let at = |args: &str| parse_normal_offset(&format!("\tnormalChar.setPosition({args});\n"));
        assert_eq!(at("this.x + 1, this.y - 18.5"), Some([1.0, -18.5]));
        assert_eq!(at("this.x, this.y"), Some([0.0, 0.0]));
        for bad in ["this.x + foo, this.y", "this.x"] {
            assert_eq!(at(bad), None, "{bad}");
        }
        assert_eq!(parse_normal_offset("//normalChar.setPosition(this.x + 9, this.y);"), None);
    }

    #[test]
    fn song_scripts_know_their_variation() {
        let sky = "super('roses',\n      {\n        variation: 'sky'\n      });";
        assert_eq!(registered_as(sky, "roses"), Some(Some("sky")));
        assert_eq!(registered_as("super(\"roses\");", "roses"), Some(None));
        assert_eq!(registered_as(sky, "senpai"), None);
        assert_eq!(registered_as("super.onCreate(event); super(", "roses"), None);
        assert_eq!(song_script_for("../x", Some("sky")), None);
    }

    #[test]
    fn classifies_by_extension() {
        assert_eq!(classify(Path::new("a/b.lua")), ScriptEntry::LuaHook("a/b.lua".into()));
        assert_eq!(classify(Path::new("x.HXC")), ScriptEntry::HaxeNoOp("x.HXC".into()));
        assert_eq!(classify(Path::new("x.hx")), ScriptEntry::HaxeNoOp("x.hx".into()));
        assert_eq!(classify(Path::new("x.json")), ScriptEntry::Ignored);
        assert_eq!(classify(Path::new("semext")), ScriptEntry::Ignored);
    }

    #[test]
    fn open_missing_or_dir_is_ignored() {
        assert_eq!(open(Path::new("/nao/existe.hxc"), "t"), ScriptEntry::Ignored);
        assert_eq!(open(&std::env::temp_dir(), "t"), ScriptEntry::Ignored);
    }

    #[test]
    fn open_real_files() {
        let dir = std::env::temp_dir().join(format!("moonlua_entry_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let hx = dir.join("s.hxc");
        let lua = dir.join("s.lua");
        let _ = std::fs::write(&hx, "class S extends Stage {}");
        let _ = std::fs::write(&lua, "function onBeatHit() end");
        assert!(matches!(open(&hx, "t"), ScriptEntry::HaxeNoOp(_)));
        assert_eq!(open(&lua, "t").lua_path(), Some(lua.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsafe_stage_names_rejected() {
        for n in ["", "..", "a/b", "..\\x", "a\nb"] {
            assert!(!safe_name(n), "{n:?}");
            assert!(stage_scripts(n).is_empty());
        }
        assert!(safe_name("phillyTrain"));
    }
}
