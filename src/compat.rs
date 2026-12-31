//! Compatibilidade com mods de outras engines: de onde um pacote veio, nomes de música e de áudio no formato que a engine procura,
//! charts com pequenos defeitos, personagens que só existiam no código do executável, e avisos do que não tem suporte.
//!
//! Nada aqui derruba o jogo: evento, tipo de nota ou shader desconhecido vira uma linha `WARN` e um comportamento neutro.

use crate::chart::Chart;
use crate::sparrow::SparrowAtlas;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Resumo FNV-1a de 64 bits: nomes de cache e aviso de mudança. Não é criptográfico.
pub fn fnv64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01B3))
}

// ------------------------------------------------------------------------------------------------ de onde veio

/// Engine do executável de que um mod saiu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    VSlice,
    Codename,
    /// Mods em `content/<mod>/`, ao lado de `assets/`.
    NightmareVision,
    /// Psych 0.7 em diante: tudo em `assets/shared`.
    PsychNew,
    /// Psych 0.4 a 0.6: `assets/preload`.
    PsychOld,
    Kade,
    /// Jogo base antigo (0.2.x) e o que mais guardar charts em `data/<música>/`.
    Legacy,
    Unknown,
}

impl Origin {
    /// Valor de `detected_engine` no `meta.json`.
    pub fn id(self) -> &'static str {
        match self {
            Self::VSlice => "v-slice",
            Self::Codename => "codename",
            Self::NightmareVision => "nightmarevision",
            Self::PsychNew => "psych-0.7+",
            Self::PsychOld => "psych-0.4-0.6",
            Self::Kade => "kade",
            Self::Legacy => "base-0.2",
            Self::Unknown => "unknown",
        }
    }

    /// Pelo conteúdo da pasta do jogo (a que tem `assets/` e `mods/`).
    pub fn detect(game: &Path) -> Self {
        let dir = |rel: &str| crate::assets::find_case_insensitive(game, rel).filter(|p| p.is_dir());
        if dir(crate::mods::CONTENT_DIR).is_some_and(|c| entries(&c).iter().any(|p| crate::mod_download::import::is_pack(p))) {
            return Self::NightmareVision;
        }
        let roots: Vec<PathBuf> = ["assets", "assets/preload", "assets/shared", "mods"].iter().filter_map(|r| dir(r)).collect();
        let packs = dir("mods").map(|m| entries(&m)).unwrap_or_default();
        let all: Vec<&PathBuf> = roots.iter().chain(packs.iter().filter(|p| p.is_dir())).collect();
        let any = |f: &dyn Fn(&Path) -> bool| all.iter().any(|r| f(r));
        let sub = |r: &Path, rel: &str| crate::assets::find_case_insensitive(r, rel).filter(|p| p.is_dir());
        let holds = |r: &Path, rel: &str, ext: &str| sub(r, rel).is_some_and(|d| entries(&d).iter().any(|p| has_ext(p, ext)));
        let songs = |r: &Path, rel: &str| sub(r, rel).map(|d| entries(&d)).unwrap_or_default();

        let metadata = |r: &Path| songs(r, "data/songs").iter().any(|d| entries(d).iter().any(|f| lower(f).contains("-metadata")));
        if any(&|r| r.join(crate::mods::POLYMOD_META).is_file() || holds(r, "data/levels", "json") || metadata(r)) {
            return Self::VSlice;
        }
        if any(&|r| songs(r, "songs").iter().any(|d| d.join("charts").is_dir()) || holds(r, "data/config", "xml") || r.join("data/global.hx").is_file()) {
            return Self::Codename;
        }
        // Os forks da Kade guardam o logo dela, e os charts dela têm campos próprios.
        let sample = charts_in(&all);
        let has = |key: &str| sample.iter().any(|c| c.get(key).is_some());
        let logo = |r: &Path| entries(&r.join("images")).iter().any(|p| lower(p).starts_with("kadeengine"));
        if any(&logo) || has("chartVersion") || has("eventObjects") {
            return Self::Kade;
        }
        let psych = |r: &Path| holds(r, "characters", "json") || holds(r, "weeks", "json") || holds(r, "stages", "json") || r.join("pack.json").is_file();
        let shared = roots.iter().filter(|r| lower(r) == "shared").any(|r| psych(r));
        if shared || sample.iter().any(|c| c.get("format").and_then(Value::as_str).is_some_and(|f| f.starts_with("psych_v1"))) {
            return Self::PsychNew;
        }
        if any(&psych) {
            return Self::PsychOld;
        }
        if sample.is_empty() { Self::Unknown } else { Self::Legacy }
    }
}

/// Os primeiros charts antigos (`data/<música>/*.json`): o objeto da música de cada um.
fn charts_in(roots: &[&PathBuf]) -> Vec<Value> {
    let songs = roots.iter().flat_map(|r| entries(&r.join("data"))).filter(|p| p.is_dir());
    let files = songs.flat_map(|d| entries(&d)).flat_map(|p| if p.is_dir() { entries(&p) } else { vec![p] }).filter(|p| has_ext(p, "json"));
    files.take(24).filter_map(|p| song_object(&read_chart(&p)?).cloned()).take(8).collect()
}

fn song_object(root: &Value) -> Option<&Value> {
    let song = root.get("song").filter(|s| s.is_object()).unwrap_or(root);
    song.get("notes").is_some_and(Value::is_array).then_some(song)
}

fn read_chart(path: &Path) -> Option<Value> {
    parse_chart(&String::from_utf8_lossy(&std::fs::read(path).ok()?)).ok()
}

/// Um chart antigo de verdade, com notas (e não um diálogo ou um `events.json`)?
pub(crate) fn is_old_chart(path: &Path) -> bool {
    let has_notes = |v: Value| song_object(&v).and_then(|s| s["notes"].as_array()).is_some_and(|n| !n.is_empty());
    lower(path) != "events.json" && read_chart(path).is_some_and(has_notes)
}

pub(crate) fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}

pub(crate) fn lower(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub(crate) fn has_ext(p: &Path, ext: &str) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

// ------------------------------------------------------------------------------------------------ charts

/// JSON de um chart, com o defeito mais comum dos antigos perdoado: lixo depois do último `}` (o jogo base cortava a sobra ao
/// ler, então ninguém notava).
pub fn parse_chart(text: &str) -> Result<Value, serde_json::Error> {
    crate::json::from_str(text)
}

/// Conserta tipos trocados no objeto da música de um chart antigo: números como texto, listas `null`, nome e BPM ausentes. Devolve
/// se mudou alguma coisa.
pub fn repair_song(root: &mut Value) -> bool {
    let song = if root.get("song").is_some_and(Value::is_object) { &mut root["song"] } else { root };
    let Some(map) = song.as_object_mut() else { return false };
    let mut changed = false;
    let mut set = |map: &mut serde_json::Map<String, Value>, key: &str, v: Value| {
        map.insert(key.into(), v);
        changed = true;
    };
    for key in ["bpm", "speed"] {
        if let Some(n) = map.get(key).and_then(Value::as_str).and_then(|s| s.trim().replace(',', ".").parse::<f64>().ok()) {
            set(map, key, json!(n));
        }
    }
    let good = |v: Option<&Value>| v.and_then(Value::as_f64).is_some_and(|b| b.is_finite() && b > 0.0);
    // Um BPM numérico impossível é um erro do chart, não de tipo: quem lê recusa.
    if map.get("bpm").and_then(Value::as_f64).is_none() {
        let section = map.get("notes").and_then(Value::as_array).into_iter().flatten().filter_map(|s| s.get("bpm")).find(|b| good(Some(b))).cloned();
        set(map, "bpm", section.unwrap_or(json!(100)));
    }
    if !good(map.get("speed")) {
        set(map, "speed", json!(1));
    }
    for key in ["notes", "events"] {
        if map.get(key).is_some_and(|v| !v.is_array()) {
            set(map, key, json!([]));
        }
    }
    for key in ["song", "player1", "player2", "player3", "gfVersion", "stage"] {
        match map.get(key) {
            Some(Value::String(_)) | None => {}
            // Uma lista ou `null` no lugar do nome: vale o padrão.
            Some(_) => {
                map.remove(key);
                changed = true;
            }
        }
    }
    if map.contains_key("gfVersion")
        && let Some(other) = map.remove("player3")
    {
        // Os dois são o mesmo campo (a Psych antiga usava `player3`), e o leitor recusa a repetição.
        if map.get("gfVersion") != Some(&other) {
            crate::song::warn_once(format!("[chart] WARN: gfVersion ({}) e player3 ({other}) no mesmo chart; vale o gfVersion (para trocar: data/{})", map["gfVersion"], crate::song_cast::FILE));
        }
        changed = true;
    }
    if let Some(Value::String(s)) = map.get("needsVoices") {
        let on = s.trim() == "true";
        map.insert("needsVoices".into(), json!(on));
        changed = true;
    }
    changed
}

// ------------------------------------------------------------------------------------------------ nomes

/// `Paths.formatToSongPath` da Psych: minúsculas, espaço vira `-`, e a pontuação que não cabe num nome de arquivo sai.
pub fn song_path(name: &str) -> String {
    let kept = name.trim().chars().filter(|c| !"~&\\;:<>#.,'\"%?!/".contains(*c));
    let joined: String = kept.flat_map(char::to_lowercase).map(|c| if c.is_whitespace() { '-' } else { c }).collect();
    let mut out = String::with_capacity(joined.len());
    for c in joined.chars() {
        if c != '-' || !out.ends_with('-') {
            out.push(c);
        }
    }
    out.trim_matches('-').to_string()
}

/// Nome de áudio que a engine procura: `Inst.ogg`, `Voices.ogg`, `Voices-Player.ogg`, `Inst-erect.ogg`... `None` = não é Inst nem voz.
pub fn audio_name(file: &str) -> Option<String> {
    let (stem, ext) = file.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    let low = stem.trim().to_lowercase();
    // `Bopeebo_Inst.ogg`, das primeiras versões.
    let low = ["_inst", "_voices"].iter().find(|s| low.ends_with(*s)).map_or(low.clone(), |s| s[1..].to_string());
    let rest = |base: &str| low.strip_prefix(base).filter(|r| r.is_empty() || r.starts_with(['-', '_', ' '])).map(|r| r.replace(['_', ' '], "-"));
    let (base, rest) = rest("inst").map(|r| ("Inst", r)).or_else(|| rest("voices").map(|r| ("Voices", r)))?;
    let rest = match rest.as_str() {
        "-player" => "-Player".into(),
        "-opponent" => "-Opponent".into(),
        _ => rest,
    };
    Some(format!("{base}{rest}.{ext}"))
}

/// O que [`normalize_songs`] encontrou.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SongReport {
    pub songs: usize,
    pub charts: usize,
    pub renamed: usize,
    /// Charts regravados por [`repair_song`].
    pub repaired: usize,
    pub warnings: Vec<String>,
}

/// Troca o nome sem nunca passar por cima de outro arquivo; pastas que já existem recebem o conteúdo.
fn rename_into(from: &Path, to: &Path) -> std::io::Result<bool> {
    if from == to {
        return Ok(false);
    }
    let same = from.canonicalize().ok() == to.canonicalize().ok() && to.exists();
    if same || !to.exists() {
        std::fs::rename(from, to)?;
        return Ok(true);
    }
    if from.is_dir() && to.is_dir() {
        for e in entries(from) {
            if let Some(n) = e.file_name() {
                rename_into(&e, &to.join(n))?;
            }
        }
        // Só sai se tudo coube.
        let _ = std::fs::remove_dir(from);
        return Ok(true);
    }
    Ok(false)
}

/// Pastas e arquivos de música com os nomes que a engine procura, e charts antigos lidos e consertados. `mod_dir` = raiz do mod
/// (`songs/`, `data/`). V-Slice e Codename já têm nomes próprios: neles só o áudio é conferido.
pub fn normalize_songs(mod_dir: &Path, origin: Origin) -> std::io::Result<SongReport> {
    let mut r = SongReport::default();
    let old = !matches!(origin, Origin::VSlice | Origin::Codename);
    let (songs, data) = (mod_dir.join("songs"), mod_dir.join("data"));
    if old {
        // `music/Bopeebo_Inst.ogg` do jogo de 2020.
        for f in entries(&mod_dir.join("music")) {
            let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let Some((song, part)) = stem.rsplit_once('_').filter(|(_, p)| ["inst", "voices"].contains(&p.to_lowercase().as_str())) else { continue };
            let dir = songs.join(song_path(song));
            std::fs::create_dir_all(&dir)?;
            if let Some(n) = audio_name(&format!("{part}.{}", f.extension().unwrap_or_default().to_string_lossy())) {
                r.renamed += usize::from(rename_into(&f, &dir.join(n))?);
            }
        }
        for d in entries(&songs).into_iter().filter(|p| p.is_dir()) {
            let name = song_path(&d.file_name().unwrap_or_default().to_string_lossy());
            if !name.is_empty() {
                r.renamed += usize::from(rename_into(&d, &songs.join(name))?);
            }
        }
    }
    let ids: BTreeSet<String> = entries(&songs).iter().filter(|p| p.is_dir()).map(|p| lower(p)).collect();
    r.songs = ids.len();
    for id in &ids {
        for f in entries(&songs.join(id)).into_iter().filter(|p| p.is_file()) {
            let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let Some(want) = audio_name(&name) else { continue };
            r.renamed += usize::from(rename_into(&f, &f.with_file_name(&want))?);
            if want.starts_with("Inst") && !want.ends_with(".ogg") && !f.with_file_name(&want).with_extension("ogg").exists() {
                r.warnings.push(format!("songs/{id}/{name}: sem versão em .ogg; para ouvi-la é preciso ter o `ffmpeg` instalado"));
            }
        }
    }
    if !old {
        return Ok(r);
    }
    // `data/<música>/`, `data/songs/<música>/` e qualquer outra pasta de `data/` que agrupe as músicas (`data/songData/<música>/`).
    let mut homes = vec![data.clone()];
    homes.extend(entries(&data).into_iter().filter(|p| p.is_dir() && !ids.contains(&song_path(&p.file_name().unwrap_or_default().to_string_lossy()))));
    for root in homes {
        let place = root.strip_prefix(mod_dir).unwrap_or(&root).display().to_string().replace('\\', "/");
        let mut found = BTreeSet::new();
        for d in entries(&root).into_iter().filter(|p| p.is_dir()) {
            let id = song_path(&d.file_name().unwrap_or_default().to_string_lossy());
            // Outras pastas de `data/` (personagens, diálogos...) ficam como estão.
            if ids.contains(&id) {
                r.renamed += usize::from(rename_into(&d, &root.join(&id))?);
                found.insert(id);
            }
        }
        for id in found {
            let to = root.join(&id);
            for f in entries(&to).into_iter().filter(|p| has_ext(p, "json")) {
                let stem = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let mut f = f;
                let want = f.with_file_name(format!("{}.json", song_path(&stem)));
                if want != f && rename_into(&f, &want)? {
                    r.renamed += 1;
                    f = want;
                }
                check_chart(&f, &format!("{place}/{id}"), &mut r)?;
            }
        }
    }
    // Charts ao lado do áudio: `songs/<música>/<música>-hard.json` ou `songs/<música>/charts/hard.json`.
    for id in &ids {
        for at in [format!("songs/{id}"), format!("songs/{id}/charts")] {
            for f in entries(&mod_dir.join(&at)).into_iter().filter(|p| has_ext(p, "json")) {
                check_chart(&f, &at, &mut r)?;
            }
        }
    }
    if r.songs > 0 && r.charts == 0 {
        r.warnings.push(format!("{} música(s) e nenhum chart em data/ nem em songs/: só dá para ouvir", r.songs));
    }
    Ok(r)
}

/// Lê um chart antigo; se só o conserto o salvar, grava o consertado.
fn check_chart(path: &Path, at: &str, r: &mut SongReport) -> std::io::Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    let Ok(mut root) = parse_chart(&text) else {
        r.warnings.push(format!("{at}/{name}: JSON inválido; ignorado"));
        return Ok(());
    };
    if song_object(&root).is_none() || name == "events.json" {
        // Diálogo, eventos, metadados.
        return Ok(());
    }
    r.charts += 1;
    let changed = repair_song(&mut root) || serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).is_err();
    if changed {
        std::fs::write(path, root.to_string())?;
        r.repaired += 1;
    }
    if let Err(e) = Chart::from_json_str(&root.to_string()) {
        r.warnings.push(format!("{at}/{name}: {e}"));
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ personagens

/// JSON (formato Psych) de um personagem cuja folha existe mas cujas animações estavam no código do executável: os nomes dos
/// quadros dizem quase sempre qual é qual. `None` = não dá para saber.
pub fn guess_character(name: &str, image: &str, atlas: &SparrowAtlas) -> Option<Value> {
    let names: BTreeSet<&str> = atlas.frames.iter().map(|f| f.name.trim_end_matches(|c: char| c.is_ascii_digit())).collect();
    let noise = ["miss", "alt", "dead", "die", "dodge", "attack", "shoot", "hold", "scared", "hey", "confirm", "retry"];
    let find = |word: &str| {
        let fits = |n: &&&str| {
            let l = n.to_lowercase();
            let words: Vec<&str> = l.split(|c: char| !c.is_alphanumeric()).collect();
            words.iter().any(|w| *w == word || w.strip_prefix("sing") == Some(word)) && !noise.iter().any(|x| l.contains(x))
        };
        names.iter().filter(fits).min_by_key(|n| (!n.to_lowercase().contains("note"), n.len())).copied()
    };
    let miss = |word: &str| {
        names.iter().filter(|n| { let l = n.to_lowercase(); l.contains("miss") && l.contains(word) }).min_by_key(|n| n.len()).copied()
    };
    let idle = names.iter().filter(|n| { let l = n.to_lowercase(); l.contains("idle") && !l.contains("alt") }).min_by_key(|n| n.len()).copied();
    // `BF NOTE LEFT` também é o começo de `BF NOTE LEFT MISS`: o `0` do primeiro quadro separa os dois.
    let exact = |p: &str| if names.iter().any(|n| *n != p && n.starts_with(p)) { format!("{p}0") } else { p.to_string() };
    let anim = |anim: String, p: &str| json!({"anim": anim, "name": exact(p), "fps": 24, "loop": false, "indices": [], "offsets": [0, 0]});
    let mut anims = vec![anim("idle".into(), idle?)];
    let mut sings = 0;
    for dir in ["left", "down", "up", "right"] {
        if let Some(p) = find(dir) {
            sings += 1;
            anims.push(anim(format!("sing{}", dir.to_uppercase()), p));
        }
        if let Some(p) = miss(dir) {
            anims.push(anim(format!("sing{}miss", dir.to_uppercase()), p));
        }
    }
    (sings >= 3).then(|| {
        json!({
            "animations": anims, "image": image, "scale": 1, "sing_duration": 4, "healthicon": name, "position": [0, 0],
            "camera_position": [0, 0], "flip_x": name.starts_with("bf"), "no_antialiasing": name.contains("pixel"),
            "healthbar_colors": [161, 161, 161]
        })
    })
}

/// Cria `characters/<nome>.json` para os personagens que os charts pedem e que só têm a folha. Devolve os criados.
pub fn fill_characters(mod_dir: &Path) -> Vec<String> {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let sheets: Vec<PathBuf> = entries(&mod_dir.join("images/characters")).into_iter().filter(|p| has_ext(p, "xml")).collect();
    let mut wanted = BTreeSet::new();
    let songs = entries(&mod_dir.join("songs")).into_iter().flat_map(|d| [d.join("charts"), d]);
    for d in entries(&mod_dir.join("data")).into_iter().chain(entries(&mod_dir.join("data/songs"))).chain(songs).filter(|p| p.is_dir()) {
        for f in entries(&d).into_iter().filter(|p| has_ext(p, "json")) {
            let Some(root) = read_chart(&f) else { continue };
            let Some(song) = song_object(&root) else { continue };
            wanted.extend(["player1", "player2", "gfVersion", "player3"].iter().filter_map(|k| song.get(*k)?.as_str().map(str::to_owned)));
        }
    }
    let mut made = Vec::new();
    for name in wanted.into_iter().filter(|n| crate::script_entry::safe_name(n)) {
        let known = [format!("characters/{name}.json"), format!("data/characters/{name}.json"), format!("data/characters/{name}.xml")];
        if known.iter().any(|k| crate::assets::find_case_insensitive(mod_dir, k).is_some()) || matches!(&*name, "bf" | "gf" | "dad") {
            continue;
        }
        let want = plain(&name);
        let stem = |p: &PathBuf| plain(&p.file_stem().unwrap_or_default().to_string_lossy());
        let close: Vec<&PathBuf> = sheets.iter().filter(|p| want.len() >= 4 && stem(p).contains(&want)).collect();
        let Some(sheet) = sheets.iter().find(|p| stem(p) == want).or_else(|| Some(*close.first().filter(|_| close.len() == 1)?)) else { continue };
        let image = format!("characters/{}", sheet.file_stem().unwrap_or_default().to_string_lossy());
        let Some(v) = SparrowAtlas::from_file(sheet).ok().and_then(|a| guess_character(&name, &image, &a)) else { continue };
        let to = mod_dir.join("characters").join(format!("{name}.json"));
        let write = std::fs::create_dir_all(mod_dir.join("characters")).and_then(|()| std::fs::write(&to, format!("{v:#}")));
        match write {
            Ok(()) => made.push(name),
            Err(e) => eprintln!("[compat] WARN: {}: {e}", to.display()),
        }
    }
    made
}

// ------------------------------------------------------------------------------------------------ o que não tem suporte

/// Tipos de nota que [`crate::character::Character::sing_kind`] conhece.
pub(crate) const NOTES: [&str; 5] = ["Alt Animation", "No Animation", "noanim", crate::scene::GF_SING, crate::scene::HEY];
/// Eventos que a cena entende, além dos que têm script `.lua`.
const EVENTS: [&str; 22] =
    [
        "FocusCamera", "ZoomCamera", "PlayAnimation", "SetCameraBop", "SetTargetBopSpeed", "SetHealthIcon", "ScrollSpeed", "Hey!", "Play Animation", "Alt Idle Animation",
        "Change Character", "Add Camera Zoom", "Screen Shake", "Camera Follow Pos", "Set Property", "Change Scroll Speed", "Set Cam Zoom", "Set Cam Pos", "Camera Bop", "BPM Change", "Continuous BPM Change", "",
    ];

/// Nomes de eventos do chart que não fazem nada aqui, e de tipos de nota sem regra própria. `scripted` = o nome tem um `.lua`.
pub fn unsupported(chart: &Chart, scripted: &dyn Fn(&str, bool) -> bool) -> (BTreeSet<String>, BTreeSet<String>) {
    let events = chart.events.iter().map(|e| e.kind.as_str()).filter(|k| !EVENTS.contains(k) && !scripted(k, false));
    let notes = chart.notes.iter().filter_map(|n| n.kind.as_deref()).filter(|k| !NOTES.contains(k) && !scripted(k, true));
    (events.map(str::to_owned).collect(), notes.map(str::to_owned).collect())
}

/// Uma linha por evento e por tipo de nota que ficará neutro nesta música. `ruled` = o tipo de nota tem regra
/// ([`crate::note_kinds`]); `mentioned` = um script Lua da música cita o nome (`if n == 'Troca'`).
pub fn warn_unsupported(chart: &Chart, ruled: &dyn Fn(&str) -> bool, mentioned: &dyn Fn(&str) -> bool) {
    let mods = crate::assets::mods();
    let lua = |list: Vec<crate::mods::ScriptFile>| list.iter().any(|s| s.kind == crate::mods::ScriptKind::Lua);
    let scripted = |k: &str, note: bool| {
        let own = crate::script_entry::safe_name(k) && if note { lua(mods.custom_notetype(k)) } else { lua(mods.custom_event(k)) };
        own || (note && ruled(k)) || mentioned(k)
    };
    for line in report(chart, &scripted) {
        crate::song::warn_once(line);
    }
}

/// Os avisos, com nome, quantidade, primeira vez e um exemplo dos valores: o que é preciso para dar suporte.
fn report(chart: &Chart, scripted: &dyn Fn(&str, bool) -> bool) -> Vec<String> {
    const MAX: usize = 16;
    let (events, notes) = unsupported(chart, scripted);
    let mut out = Vec::new();
    for name in &events {
        let of = || chart.events.iter().filter(|e| e.kind == *name);
        let Some(first) = of().min_by(|a, b| a.time_ms.total_cmp(&b.time_ms)) else { continue };
        let (v1, v2) = crate::lua_runtime::event_values(first);
        let short = |s: &str| s.chars().filter(|c| !c.is_control()).take(40).collect::<String>();
        out.push(format!(
            "[compat] WARN evento=\"{name}\" música=\"{}\" vezes={} primeiro={:.1}s valor1=\"{}\" valor2=\"{}\" ação=ignorado",
            chart.name,
            of().count(),
            first.time_ms / 1000.0,
            short(&v1),
            short(&v2)
        ));
    }
    for name in &notes {
        let n = chart.notes.iter().filter(|n| n.kind.as_deref() == Some(name));
        out.push(format!("[compat] WARN nota=\"{name}\" música=\"{}\" vezes={} ação=nota comum", chart.name, n.count()));
    }
    if out.len() > MAX {
        let more = out.len() - MAX;
        out.truncate(MAX);
        out.push(format!("[compat] WARN música=\"{}\" e mais {more} evento(s) ou nota(s) sem suporte", chart.name));
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct Tmp(pub PathBuf);
    impl Tmp {
        pub(crate) fn new(tag: &str, files: &[(&str, &str)]) -> Self {
            let p = std::env::temp_dir().join(format!("moonlua-compat-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("pasta");
            for (rel, body) in files {
                let f = p.join(rel);
                std::fs::create_dir_all(f.parent().expect("pai")).expect("pasta");
                std::fs::write(f, body).expect("arquivo");
            }
            Self(p)
        }
        pub(crate) fn has(&self, rel: &str) -> bool {
            // Exato, mesmo em disco que não diferencia maiúsculas.
            let p = self.0.join(rel);
            entries(p.parent().expect("pai")).contains(&p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const CHART: &str = r#"{"song":{"song":"Dad Battle","bpm":180,"speed":2,"notes":[{"mustHitSection":true,"sectionNotes":[[0,1,0]]}]}}"#;

    #[test]
    fn origin_comes_from_the_layout() {
        let kade = CHART.replace("\"bpm\"", "\"chartVersion\":\"KE1\",\"bpm\"");
        let v1 = CHART.replace("\"bpm\"", "\"format\":\"psych_v1\",\"bpm\"");
        for (files, want) in [
            (vec![("assets/data/songs/a/a-metadata.json", "{}")], Origin::VSlice),
            (vec![("mods/m/_polymod_meta.json", "{}")], Origin::VSlice),
            (vec![("assets/songs/a/charts/hard.json", "{}")], Origin::Codename),
            (vec![("assets/shared/characters/x.json", "{}"), ("mods/readme.txt", "")], Origin::PsychNew),
            (vec![("assets/shared/data/a/a.json", v1.as_str())], Origin::PsychNew),
            (vec![("assets/preload/weeks/w.json", "{}")], Origin::PsychOld),
            (vec![("mods/pack/characters/x.json", "{}")], Origin::PsychOld),
            (vec![("assets/data/dad-battle/dad-battle.json", kade.as_str())], Origin::Kade),
            (vec![("assets/preload/images/KadeEngineLogo.png", "")], Origin::Kade),
            (vec![("assets/data/dad-battle/dad-battle.json", CHART)], Origin::Legacy),
            (vec![("assets/preload/characters/x.json", "{}"), ("content/Mod/data/a/a-hard.json", CHART)], Origin::NightmareVision),
            (vec![("assets/preload/characters/x.json", "{}"), ("content/leia.txt", "")], Origin::PsychOld),
            (vec![("assets/images/a.png", "")], Origin::Unknown),
        ] {
            let t = Tmp::new("origem", &files);
            assert_eq!(Origin::detect(&t.0), want, "{files:?}");
        }
    }

    #[test]
    fn names_follow_the_psych_rules() {
        assert_eq!(song_path(" Dad Battle "), "dad-battle");
        assert_eq!(song_path("It's a Me! (Mario)"), "its-a-me-(mario)");
        assert_eq!(song_path("Mr. L -  Remix"), "mr-l-remix");
        for (file, want) in [
            ("inst.OGG", Some("Inst.ogg")),
            ("Voices-player.ogg", Some("Voices-Player.ogg")),
            ("voices_opponent.ogg", Some("Voices-Opponent.ogg")),
            ("Voices-bf-erect.ogg", Some("Voices-bf-erect.ogg")),
            ("Bopeebo_Inst.ogg", Some("Inst.ogg")),
            ("Instructions.ogg", None),
            ("leia", None),
        ] {
            assert_eq!(audio_name(file).as_deref(), want, "{file}");
        }
    }

    #[test]
    fn songs_and_charts_get_the_names_the_engine_looks_for() {
        let bad = r#"{"song":{"song":"Dad Battle","bpm":"180","speed":null,"events":null,"player2":["x"],"gfVersion":"gf","player3":"gf","notes":[{"mustHitSection":true,"sectionNotes":[[0,1,0],[500,5,250]]}]}}lixo"#;
        let t = Tmp::new("nomes", &[
            ("songs/Dad Battle/inst.ogg", "i"),
            ("songs/Dad Battle/voices.ogg", "v"),
            ("data/Dad Battle/Dad Battle-hard.json", bad),
            ("data/Dad Battle/dad-battle.json", CHART),
            ("data/Dad Battle/dialogue.json", r#"{"dialogue":[]}"#),
            ("data/dad-battle/quebrado.json", "{nada"),
            ("data/Outra Coisa/x.json", "{}"),
            ("music/Bopeebo_Inst.ogg", "b"),
            ("songs/so-wav/Inst.wav", "w"),
        ]);
        let r = normalize_songs(&t.0, Origin::Legacy).expect("normalizar");
        for f in ["songs/dad-battle/Inst.ogg", "songs/dad-battle/Voices.ogg", "data/dad-battle/dad-battle-hard.json", "data/dad-battle/dad-battle.json", "songs/bopeebo/Inst.ogg", "data/Outra Coisa/x.json"] {
            assert!(t.has(f), "{f}");
        }
        assert_eq!((r.songs, r.charts, r.repaired), (3, 2, 1), "{r:?}");
        assert_eq!(r.warnings.len(), 2, "{:?}", r.warnings);
        // O consertado abre, com as notas e a velocidade padrão.
        let c = Chart::from_file(t.0.join("data/dad-battle/dad-battle-hard.json")).expect("chart");
        assert_eq!((c.bpm, c.speed, c.notes.len(), c.player2.as_deref()), (180.0, 1.0, 2, None));
        // Rodar de novo não muda nada.
        let again = normalize_songs(&t.0, Origin::Legacy).expect("de novo");
        assert_eq!((again.renamed, again.repaired), (0, 0));
    }

    #[test]
    fn two_folders_of_one_song_become_one() {
        let t = Tmp::new("junta", &[("songs/A B/Inst.ogg", "1"), ("songs/a-b/Inst.ogg", "2"), ("songs/A B/Voices.ogg", "v")]);
        normalize_songs(&t.0, Origin::PsychOld).expect("normalizar");
        // Nunca por cima: o que já tinha o nome certo fica.
        assert_eq!(std::fs::read_to_string(t.0.join("songs/a-b/Inst.ogg")).ok().as_deref(), Some("2"));
        assert!(t.has("songs/a-b/Voices.ogg"));
    }

    #[test]
    fn characters_from_the_old_code_are_guessed_from_their_sheet() {
        let frame = |n: &str| format!(r#"<SubTexture name="{n}0000" x="0" y="0" width="1" height="1"/>"#);
        let names = ["Whitty idle dance BLACK", "Whitty Sing Note LEFT", "Whitty Sing Note DOWN", "whitty sing note UP", "Whitty sing note RIGHT", "Whitty Sing Note LEFT MISS"];
        let xml = format!("<TextureAtlas>{}</TextureAtlas>", names.iter().map(|n| frame(n)).collect::<String>());
        let chart = CHART.replace("\"bpm\"", "\"player1\":\"bf\",\"player2\":\"whitty\",\"bpm\"");
        let t = Tmp::new("boneco", &[("images/characters/WhittySprites.xml", &xml), ("images/characters/outro.xml", "<TextureAtlas/>"), ("data/a/a.json", &chart)]);
        assert_eq!(fill_characters(&t.0), ["whitty"]);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(t.0.join("characters/whitty.json")).expect("json")).expect("json");
        assert_eq!(v["image"], "characters/WhittySprites");
        let of = |a: &str| v["animations"].as_array().expect("lista").iter().find(|x| x["anim"] == a).map(|x| x["name"].clone());
        assert_eq!(of("singLEFT"), Some("Whitty Sing Note LEFT0".into()), "o miss tem o mesmo começo");
        assert_eq!((of("singUP"), of("singLEFTmiss")), (Some("whitty sing note UP".into()), Some("Whitty Sing Note LEFT MISS".into())));
        assert!(crate::character::CharacterData::from_json_str(&v.to_string()).is_ok());
        // Já existe: não mexe. Folha sem as animações: não inventa.
        assert!(fill_characters(&t.0).is_empty());
        let prop = format!("<TextureAtlas>{}</TextureAtlas>", frame("arvore idle"));
        assert!(guess_character("x", "x", &SparrowAtlas::parse(&prop).expect("xml")).is_none());
    }

    #[test]
    fn unknown_events_and_notes_are_listed_not_fatal() {
        let json = r#"{"song":{"song":"T","bpm":100,"events":[[0,[["Hey!","",""],["Explode","1",""]]]],"notes":[{"mustHitSection":true,"sectionNotes":[[0,1,0,"Bomba"],[9,1,0,"Hurt Note"],[20,2,0]]}]}}"#;
        let c = Chart::from_json_str(json).expect("chart");
        let (events, notes) = unsupported(&c, &|k, note| note && k == "Hurt Note");
        assert_eq!(events.into_iter().collect::<Vec<_>>(), ["Explode"]);
        assert_eq!(notes.into_iter().collect::<Vec<_>>(), ["Bomba"]);
    }
}
