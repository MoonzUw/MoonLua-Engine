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
use std::sync::{Arc, Mutex, OnceLock};

use crate::assets;
use crate::stage_setup::live::Pack;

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
    read_script(&stage_script_path(stage)?.0)
}

/// Caminho do script de um cenário e a raiz (mod ou base) em que ele está.
fn stage_script_path(stage: &str) -> Option<(PathBuf, PathBuf)> {
    if !safe_name(stage) {
        return None;
    }
    ["scripts/stages", "data/stages", "stages"].iter().find_map(|d| {
        let path = ["hxc", "hx"].iter().find_map(|ext| assets::find_asset(&format!("{d}/{stage}.{ext}")))?;
        let root = path.ancestors().nth(1 + d.split('/').count())?.to_path_buf();
        Some((path, root))
    })
}

/// Raiz do mod dono do cenário `stage` (o que tem o script dele).
pub fn stage_mod(stage: &str) -> Option<PathBuf> {
    stage_script_path(stage).map(|p| p.1)
}

/// `.hxc` soltos na raiz de um mod e em `scripts/modules/`.
fn module_files(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = [root.to_path_buf(), root.join("scripts/modules")]
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|d| d.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "hxc"))
        .collect();
    files.sort();
    files
}

/// Textos dos módulos com `mark` do mod dono do cenário e do dono do personagem.
pub(crate) fn mod_modules(stage: &str, character: &str, mark: &str) -> Vec<String> {
    let own = safe_name(character).then(|| assets::find_asset(&format!("scripts/characters/{character}.hxc"))).flatten();
    let own = own.and_then(|p| p.ancestors().nth(3).map(Path::to_path_buf));
    let mut roots: Vec<PathBuf> = stage_script_path(stage).map(|p| p.1).into_iter().chain(own).collect();
    roots.dedup();
    let texts = roots.iter().flat_map(|r| module_files(r)).filter_map(|p| read_script(&p));
    texts.filter(|t| t.contains("Module") && t.contains(mark)).collect()
}

/// Módulos com `mark` de cada mod ativo, na ordem de prioridade.
pub(crate) fn modules_by_mod(mark: &str) -> Vec<Vec<String>> {
    let texts = |root: &Path| module_files(root).into_iter().filter_map(|p| read_script(&p)).filter(|t| t.contains("Module") && t.contains(mark)).collect::<Vec<_>>();
    assets::mods().roots().iter().map(|r| texts(r)).filter(|t| !t.is_empty()).collect()
}

/// Módulos (`extends ...Module`) do mod dono do cenário que escrevem o ponto da câmera dos personagens: `(nome, texto)`. Eles
/// ficam na raiz do mod ou em `scripts/modules/`.
pub(crate) fn camera_modules(stage: &str) -> Vec<(String, String)> {
    let Some((_, root)) = stage_script_path(stage) else { return Vec::new() };
    let files = module_files(&root);
    let module = |t: &String| t.contains("Module") && t.contains(".cameraFocusPoint.x = ");
    files
        .iter()
        .filter_map(|p| Some((p.file_stem()?.to_str()?.to_owned(), read_script(p).filter(module)?)))
        .map(|(file, t)| {
            // O nome com que ele se registra (`super('X')`) ou, sem um, o do arquivo.
            let name = t.split_once("super(").and_then(|(_, r)| quoted(r.trim_start())).map(|q| q.0.to_owned());
            (name.unwrap_or(file), t)
        })
        .collect()
}

/// Todos os `.hxc` soltos do mod dono do cenário, `(nome, texto)`: as telas (`class X extends MusicBeat...`) pelo nome da
/// classe, os módulos pelo nome com que se registram.
pub(crate) fn loose_scripts(stage: &str) -> Vec<(String, String)> {
    let Some((_, root)) = stage_script_path(stage) else { return Vec::new() };
    let texts = module_files(&root).into_iter().filter_map(|p| read_script(&p));
    texts
        .filter_map(|t| {
            let head = t.lines().find_map(|l| l.trim_start().strip_prefix("class "))?.to_owned();
            let class = head.split_whitespace().next()?.to_owned();
            let module = head.contains("Module").then(|| t.split_once("super(").and_then(|(_, r)| quoted(r.trim_start())).map(|q| q.0.to_owned())).flatten();
            Some((module.unwrap_or(class), t))
        })
        .collect()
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

/// O arquivo que [`song_script_for`] lê.
pub(crate) fn song_script_path(song: &str, variation: Option<&str>) -> Option<PathBuf> {
    let text = song_script_for(song, variation)?;
    let named = assets::find_asset(&format!("scripts/songs/{song}.hxc"));
    named.into_iter().chain(scripts_in("scripts/songs")).find(|p| read_script(p).is_some_and(|t| t == text))
}

/// O arquivo do script de um cenário.
pub(crate) fn stage_script_file(stage: &str) -> Option<PathBuf> {
    stage_script_path(stage).map(|p| p.0)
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

/// Scripts da Codename em `root` que falam da biblioteca nativa `library`, pelo caminho dentro do mod.
pub(crate) fn callers(root: &Path, library: &str) -> Vec<String> {
    /// Pastas de scripts são rasas, e um mod não tem milhares deles.
    const DEEP: usize = 6;
    const MANY: usize = 2000;
    let mut out = Vec::new();
    let mut open = vec![(root.join("data"), 0), (root.join("songs"), 0), (root.join("scripts"), 0), (root.join("source"), 0)];
    let mut seen = 0;
    while let Some((dir, depth)) = open.pop() {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if depth < DEEP {
                    open.push((p, depth + 1));
                }
                continue;
            }
            let script = p.extension().is_some_and(|x| ["hx", "hxs", "hsc", "lua"].iter().any(|k| x.eq_ignore_ascii_case(k)));
            seen += usize::from(script);
            if script && seen <= MANY && !library.is_empty() && read_script(&p).is_some_and(|t| t.contains("getFunction") && t.contains(library)) {
                out.push(p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

/// As bibliotecas nativas que `source` pede: `NdllUtil.getFunction("biblioteca", "função", ...)`.
fn native_calls(source: &str) -> Vec<(String, String)> {
    let quoted = |s: &str| s.split(['"', '\'']).skip(1).step_by(2).take(2).map(str::to_owned).collect::<Vec<_>>();
    source.match_indices("NdllUtil.getFunction(").filter_map(|(i, _)| <[String; 2]>::try_from(quoted(source[i..].lines().next()?)).ok()).map(|[a, b]| (a, b)).collect()
}

/// A música da Codename percorrida com os scripts do mod dono dela ([`crate::stage_setup::codename`]). `None` = o cenário não é da
/// Codename.
///
/// Na ordem em que ela os carrega: os soltos em `songs/`, os da música, o do cenário, os dos eventos e os dos tipos de nota.
pub fn codename_scene(chart: &crate::chart::Chart, stage: &str, mechanics: bool, rules: &crate::gimmicks::GimmickFile) -> Option<(crate::stage_setup::codename::Output, Arc<Pack>)> {
    let info = chart.codename.as_ref()?;
    let mut data = crate::codename_xml::find_stage(stage)?;
    if let Some(s) = info.spots {
        data.reseat(s);
    }
    let song_dir = assets::find_song_dir(&assets::songs_dir(), &info.folder);
    let root = assets::owner_of(&song_dir).and_then(|i| Some(crate::mods::content_root(&assets::mod_owners().get(i)?.dir)));
    let mut files: Vec<PathBuf> = Vec::new();
    let mut folder = |dir: PathBuf| {
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "hx")).collect();
        found.sort();
        files.extend(found);
    };
    if let Some(r) = &root {
        folder(r.join("songs"));
        folder(song_dir.join("scripts"));
    }
    let named = |dir: &str, name: &str| safe_name(name).then(|| assets::find_asset(&format!("{dir}/{name}.hx"))).flatten();
    files.extend(named("data/stages", stage));
    let mut names: Vec<&str> = Vec::new();
    for e in &chart.events {
        let name = e.value.get("psych").and_then(|v| v.as_str()).unwrap_or(&e.kind);
        // As trocas de personagem são da cena.
        if name != crate::scene::CHANGE_CHARACTER && !names.contains(&name) {
            names.push(name);
        }
    }
    files.extend(names.iter().filter_map(|n| named("data/events", n)));
    let kinds: std::collections::BTreeSet<&str> = chart.notes.iter().filter_map(|n| n.kind.as_deref()).collect();
    files.extend(kinds.into_iter().filter_map(|k| named("data/notes", k)));
    let label = |p: &Path| root.as_ref().and_then(|r| p.strip_prefix(r).ok()).unwrap_or(p).to_string_lossy().replace('\\', "/").trim_end_matches(".hx").to_owned();
    files.iter().for_each(|p| log_once(p, || format!("[hx] {}: acompanhado na carga", p.display())));
    let scripts: Vec<(String, String)> = files.iter().filter_map(|p| {
        let name = label(p);
        let fixes = rules.fixes.get(&name).into_iter().flatten();
        let text = fixes.fold(read_script(p)?, |t, [from, to]| if from.is_empty() { t } else { t.replace(from, to) });
        Some((name, text))
    }).collect();
    let global = root.as_ref().and_then(|r| read_script(&r.join("data/global.hx")));
    // `API_VERSION` do `modpack.ini`: sem ele, o mod é antigo.
    let ini = root.as_ref().and_then(|r| read_script(&r.join("data/config/modpack.ini"))).unwrap_or_default();
    let api = ini.lines().find_map(|l| l.trim().strip_prefix("API_VERSION")?.trim_start_matches(['=', ' ']).trim().parse::<u32>().ok());
    let crowd = api.is_none_or(|v| v < 4);
    for (library, function) in global.iter().flat_map(|g| native_calls(g)) {
        let of = root.as_ref().and_then(|r| r.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // O que o mod disse que não faz falta não é um problema a mostrar: fica só a nota.
        let (mark, instead) = rules.native.get(&function).map_or((" WARN", "a música segue sem ela"), |i| ("", i));
        crate::song::warn_once(format!("[mods]{mark} mod=\"{of}\" biblioteca nativa=\"{library}\" função=\"{function}\" onde=\"data/global.hx\" motivo=\"código de máquina de terceiros não é executado\" ação=\"{instead}\""));
    }
    let screens = root.as_ref().map(|r| own_states(r)).unwrap_or_default();
    let own = root.as_ref().is_some_and(|r| crate::mod_hub::exists(r));
    if let (false, Some(of)) = (screens.is_empty(), root.as_ref().and_then(|r| r.file_name())) {
        crate::song::warn_once(format!("[mods] mod=\"{}\" telas próprias=\"{}\" onde=\"data/states\" motivo=\"são estados inteiros da Codename e não são executados\" ação=\"{}\"", of.to_string_lossy(), screens.join(", "), if own { "semanas, loja, músicas e fichas em Mods, tecla M" } else { "valem os menus da engine; as músicas estão no Freeplay" }));
    }
    let song = rules.song(&info.folder);
    let (keys, own) = scripts_by_keys(&chart.name, &scripts, rules, song);
    let started = std::time::Instant::now();
    let pack = Pack {
        chart: chart.clone(),
        stage_name: stage.to_owned(),
        stage: data,
        scripts,
        global,
        library: |path| path.split('/').all(safe_name).then(|| assets::find_asset(&format!("{path}.hx"))).flatten().and_then(|p| read_script(&p)),
        shader: |name| safe_name(name).then(|| assets::find_asset(&format!("shaders/{name}.frag"))).flatten().and_then(|p| read_script(&p)),
        character: crate::character::CharacterData::find_json,
        mechanics,
        crowd,
        replaced: rules.replaces.clone(),
        hud: rules.hud.clone(),
        still: rules.still.clone(),
        shaders: rules.shaders.clone(),
        statics: info.statics.clone(),
        keys,
        own,
        night: false,
    };
    // Avaliar é recursivo: pilha de sobra, e um script estragado não derruba o jogo.
    let follow = |frames: bool| {
        let run = || crate::stage_setup::codename::run(&pack.input(frames), &crate::stage_setup::disk_art());
        std::thread::scope(|s| std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, run).ok()?.join().ok()?)
    };
    let mut out = follow(true);
    if out.is_none() {
        out = follow(false);
        if out.is_some() {
            crate::song::warn_once(format!("[codename] WARN música=\"{}\" hook=\"update/postUpdate\" motivo=\"um script caiu num quadro\" ação=\"a música é acompanhada sem eles\"", chart.name));
        }
    }
    if out.is_none() {
        crate::song::warn_once(format!("[codename] WARN música=\"{}\": os scripts não puderam ser acompanhados; vale só o XML do cenário", chart.name));
    } else if crate::gfx::stream::debug_on() {
        eprintln!("[codename] {}: scripts acompanhados em {:.0} ms", chart.name, started.elapsed().as_secs_f64() * 1000.0);
    }
    if let Some(o) = &mut out {
        o.over = own_screen(&pack, "GameOverSubstate", true);
        o.pause = own_screen(&pack, "PauseSubState", false).map(|s| s.0);
    }
    out.map(|o| (o, Arc::new(pack)))
}

/// A folha de setas de um `noteskins/<nome>.hx` do NightmareVision: o que o `bfSkin()` dele devolve. As duas metades do campo usam a
/// mesma, porque a engine tem um jogo de setas por música.
pub fn noteskin_sheet(name: &str) -> Option<String> {
    let path = safe_name(name).then(|| ["hx", "hxs"].iter().find_map(|x| assets::find_asset(&format!("noteskins/{name}.{x}")))).flatten()?;
    let text = read_script(&path)?;
    let script = crate::hx_read::Script::parse(&text);
    let given = |f: &str| Some(quoted(script.body(f)?.split_once("return")?.1.trim_start())?.0.to_owned());
    let own = given("bfSkin").or_else(|| given("dadSkin"))?;
    if given("dadSkin").is_some_and(|d| d != own) {
        crate::song::warn_once(format!("[noteskin] WARN script=\"{}\" motivo=\"cada lado pede uma folha\" ação=\"as do jogador valem nos dois\"", path.display()));
    }
    Some(own)
}

/// O script que monta o cenário `stage` à maneira do NightmareVision: `stages/<cenário>.hxs`, ou um `.hx` com `onLoad()`.
pub fn nightmare_stage(stage: &str) -> Option<PathBuf> {
    if !safe_name(stage) {
        return None;
    }
    assets::find_asset(&format!("stages/{stage}.hxs")).or_else(|| {
        let p = assets::find_asset(&format!("stages/{stage}.hx"))?;
        read_script(&p)?.contains("function onLoad(").then_some(p)
    })
}

/// A música do NightmareVision percorrida com os scripts do mod do cenário ([`crate::stage_setup::codename::nightmare`]).
/// `None` = o cenário não é dele.
///
/// Na ordem dele: os de `scripts/`, os da música, o do cenário e os dos eventos.
pub fn nightmare_scene(chart: &crate::chart::Chart, stage: &str, mechanics: bool, rules: &crate::gimmicks::GimmickFile) -> Option<(crate::stage_setup::codename::Output, Arc<Pack>)> {
    use crate::chart::{CodenameInfo, Strumline};
    use crate::stage_setup::{GIRLFRIEND, OPPONENT, PLAYER};
    let main = nightmare_stage(stage)?;
    let mut data = crate::stage::StageData::find_json(stage).unwrap_or_else(|| {
        crate::song::warn_once(format!("[nmv] WARN música=\"{}\" cenário=\"{stage}\" falta=\"lugares do cenário\" pedido=\"stages/{stage}.json\" procurado=\"{}\" ação=\"valem os lugares de sempre\"", chart.name, assets::searched(&format!("stages/{stage}.json"))));
        crate::stage::StageData { layers: Vec::new(), ..crate::stage::StageData::builtin_stage() }
    });
    data.night_slots();
    let root = main.parent().and_then(Path::parent).map(Path::to_path_buf)?;
    let script = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("hxs") || e.eq_ignore_ascii_case("hx"));
    let mut files: Vec<PathBuf> = Vec::new();
    let mut folder = |dir: PathBuf| {
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| script(p)).collect();
        found.sort();
        files.extend(found);
    };
    folder(root.join("scripts"));
    if let Some(song) = chart.files.song.as_deref().filter(|s| safe_name(s)) {
        folder(root.join("data").join(song));
        folder(root.join("songs").join(song));
    }
    files.push(main);
    let kinds: std::collections::BTreeSet<&str> = chart.events.iter().map(|e| e.value.get("psych").and_then(|v| v.as_str()).unwrap_or(&e.kind)).collect();
    let named = |dir: &str, name: &str| safe_name(name).then(|| ["hxs", "hx"].iter().find_map(|x| assets::find_asset(&format!("{dir}/{name}.{x}")))).flatten();
    files.extend(kinds.into_iter().filter_map(|k| named("custom_events", k).or_else(|| named("events", k))));
    files.iter().for_each(|p| log_once(p, || format!("[nmv] {}: acompanhado na carga", p.display())));
    let label = |p: &Path| p.strip_prefix(&root).unwrap_or(p).to_string_lossy().replace('\\', "/");
    let scripts: Vec<(String, String)> = files.iter().filter_map(|p| Some((label(p), read_script(p)?))).collect();
    let (bf, dad, gf, _) = crate::scene::scene_names(chart);
    let line = |seat: usize, id: String, player: bool| Strumline { seat, spot: seat, characters: vec![id], across: if player { 0.75 } else { 0.25 }, player, notes: Vec::new() };
    let mut lines = vec![line(OPPONENT, dad, false), line(PLAYER, bf, true)];
    if chart.has_girlfriend() && !data.hide_girlfriend {
        lines.push(line(GIRLFRIEND, gf, false));
    }
    let folder = chart.files.song.clone().unwrap_or_else(|| chart.name.clone());
    // Sem mecânicas a música é percorrida como se todas as notas fossem acertadas, e ninguém a acompanha.
    let (mut keys, mut own) = (Vec::new(), Vec::new());
    if mechanics {
        keys = scripts_by_keys(&chart.name, &scripts, rules, None).0;
        for (path, text) in &scripts {
            let keyed = keys.iter().any(|k| k.0 == *path);
            own.extend(crate::script_keys::hooks_of_night(text, keyed).into_iter().map(|h| (path.clone(), h)));
        }
    }
    let started = std::time::Instant::now();
    let pack = Pack {
        chart: crate::chart::Chart { codename: Some(CodenameInfo { folder, lines, ..Default::default() }), ..chart.clone() },
        stage_name: stage.to_owned(),
        stage: data,
        scripts,
        global: None,
        library: |_| None,
        shader: |name| safe_name(name).then(|| assets::find_asset(&format!("shaders/{name}.frag"))).flatten().and_then(|p| read_script(&p)),
        character: crate::character::CharacterData::find_json,
        mechanics,
        crowd: false,
        replaced: rules.replaces.clone(),
        hud: rules.hud.clone(),
        still: rules.still.clone(),
        shaders: rules.shaders.clone(),
        statics: Vec::new(),
        keys,
        own,
        night: true,
    };
    let follow = |frames: bool| {
        let run = || crate::stage_setup::codename::run(&pack.input(frames), &crate::stage_setup::disk_art());
        std::thread::scope(|s| std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, run).ok()?.join().ok()?)
    };
    let out = follow(true).or_else(|| follow(false));
    let Some(mut out) = out else {
        crate::song::warn_once(format!("[nmv] WARN música=\"{}\" cenário=\"{stage}\" motivo=\"o script não pôde ser acompanhado\" ação=\"fica sem as camadas\"", chart.name));
        return None;
    };
    eprintln!("[nmv] música=\"{}\" cenário=\"{stage}\": {} props, {} mudanças, em {:.0} ms", chart.name, out.setup.props.len(), out.setup.cues.len(), started.elapsed().as_secs_f64() * 1000.0);
    out.live = mechanics && pack.follows_match();
    Some((out, Arc::new(pack)))
}

/// A tela que algum script troca com `<classe>.script = "caminho"`, percorrida até ficar parada.
fn own_screen(pack: &Pack, class: &str, accepts: bool) -> Option<(crate::stage_setup::DefeatScreen, Option<String>)> {
    let path = pack.scripts.iter().find_map(|(_, t)| {
        let (_, rest) = t.split_once(&format!("{class}.script"))?;
        let line = rest.lines().next()?;
        Some(line.split(['"', '\'']).nth(1)?.trim_end_matches(".hx").to_owned())
    })?;
    let text = (pack.library)(&path)?;
    let run = || crate::stage_setup::codename::screen(&pack.input(true), &path, &text, accepts, &crate::stage_setup::disk_art());
    let screen = std::thread::scope(|s| std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, run).ok()?.join().ok()?);
    if screen.is_none() {
        crate::song::warn_once(format!("[codename] WARN música=\"{}\" tela=\"{path}\" motivo=\"não sobrou nada para mostrar\" ação=\"a tela comum\"", pack.chart.name));
    }
    screen
}

/// Os `ModState` do mod, pelo nome.
fn own_states(root: &Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(root.join("data/states")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "hx")).filter_map(|p| Some(p.file_stem()?.to_string_lossy().into_owned())).collect();
    all.sort();
    all
}

/// Scripts que perguntam teclas, com o que cada um recebe, e os ganchos deles que dependem delas.
///
/// O que uma mecânica da engine já faz não conta: as funções de `replaces` e, com a de escrever palavras, a função que lê a letra
/// digitada. Só uma tecla que não se conhece é um `WARN`, uma vez por script.
#[allow(clippy::type_complexity)]
fn scripts_by_keys(title: &str, scripts: &[(String, String)], rules: &crate::gimmicks::GimmickFile, song: Option<&crate::gimmicks::SongRules>) -> (Vec<(String, crate::script_keys::Keys)>, Vec<(String, &'static str)>) {
    use crate::script_keys::{hooks_of_keys, Asked, Keys};
    let types = song.is_some_and(|s| s.typing.is_some());
    let covered = |name: &str, body: &str| rules.replaces.contains(name) || types && body.contains("firstJustPressed");
    let (mut keys, mut own) = (Vec::new(), Vec::new());
    for (path, text) in scripts.iter().filter(|(p, _)| !rules.replaces.contains(p)) {
        let asked = Asked::of(text, &covered);
        if !asked.unknown.is_empty() {
            let names: Vec<&str> = asked.unknown.iter().map(String::as_str).collect();
            crate::song::warn_once(format!("[codename] WARN música=\"{title}\" script=\"{path}\" teclas=\"{}\" motivo=\"nome desconhecido\" ação=\"nunca apertadas\"", names.join(", ")));
        }
        let given = asked.keys.only(Keys::shared());
        if given.is_empty() {
            continue;
        }
        let kept = asked.keys.only(Keys::engine());
        let names = |k: Keys| k.names().collect::<Vec<_>>().join(", ");
        let rest = if kept.is_empty() { String::new() } else { format!(" da_engine=\"{}\"", names(kept)) };
        let given_names = if given == Keys::shared() { "todas".to_owned() } else { names(given) };
        crate::song::warn_once(format!("[codename] música=\"{title}\" script=\"{path}\" teclas=\"{given_names}\"{rest} ação=repassadas"));
        own.extend(hooks_of_keys(text).into_iter().map(|h| (path.clone(), h)));
        keys.push((path.clone(), given));
    }
    (keys, own)
}

pub(crate) fn read_script(path: &Path) -> Option<String> {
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

    #[test]
    fn native_functions_are_read_from_the_call() {
        let src = "static var a = NdllUtil.getFunction('lib', \"fn_a\", 4);\nNdllUtil.getFunction(nome, outro);\nNdllUtil.getFunction(\"b\", \"c\")(1);";
        assert_eq!(native_calls(src), [("lib".to_owned(), "fn_a".to_owned()), ("b".to_owned(), "c".to_owned())]);
    }
}
