//! Quem joga uma semana do Story Mode: os mods que deixam escolher o personagem na própria tela, com as músicas, os personagens da faixa, a cor e o
//! título de cada um.
//!
//! O V-Slice não tem essa escolha: o mod a desenha com um script e descreve cada personagem num JSON em `data/ui/storymenu/<pasta>/<id>.json`
//! (`songs`, `props`, `color`, `levelName`, `weekGraphic`, `nametag`). A pasta é da semana do mesmo mod que tem as músicas deles, e com menos de dois
//! personagens não há o que escolher. As setas vêm do script que lê a pasta. O id é também a variação das músicas (`<música>-metadata-<id>.json`).
//! Semana sem nada disso continua como sempre, mesmo com músicas que têm mixes: eles são do Freeplay.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use macroquad::prelude::{vec2, Color, Vec2};
use serde_json::Value;

use crate::assets;
use crate::hx_read::calls;
use crate::play::SongPick;
use crate::script_entry::{quoted, read_script, safe_name};
use crate::story::{parse_hex_color, parse_props, PropData, StoryWeek};

const FOLDER: &str = "data/ui/storymenu";

/// Uma imagem com o lugar dela.
#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    pub asset: String,
    pub scale: Vec2,
    pub offset: Vec2,
}

/// Um personagem com que a semana pode ser jogada.
#[derive(Debug, Clone, PartialEq)]
pub struct WeekPlayer {
    pub id: String,
    /// Nome para mostrar (`data/players/<id>.json`).
    pub label: String,
    /// `None` = a música comum.
    pub variation: Option<String>,
    pub songs: Vec<String>,
    pub props: Vec<PropData>,
    pub color: Option<Color>,
    pub level_name: Option<String>,
    pub title: Option<Badge>,
    pub nametag: Option<Badge>,
}

/// As setas: a folha, a animação parada e a do toque.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrows {
    pub asset: String,
    pub idle: String,
    pub press: String,
}

/// A escolha de uma semana.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WeekPlayers {
    /// O da música comum primeiro.
    pub all: Vec<WeekPlayer>,
    pub arrows: Option<Arrows>,
}

fn badge(v: &Value) -> Option<Badge> {
    let pair = |k: &str, d: f32| {
        let n = |i: usize| v.get(k).and_then(|p| p.get(i)).and_then(Value::as_f64).map(|n| n as f32).filter(|n| n.is_finite());
        vec2(n(0).unwrap_or(d), n(1).or(n(0)).unwrap_or(d))
    };
    Some(Badge { asset: v.get("assetPath")?.as_str()?.to_owned(), scale: pair("scale", 1.0), offset: pair("offsets", 0.0) })
}

/// Um `<id>.json` da pasta. `variation`: as músicas dele que têm versão própria.
fn parse(id: &str, v: &Value, label: String, own: impl Fn(&str) -> bool) -> Option<WeekPlayer> {
    let songs: Vec<String> = v.get("songs")?.as_array()?.iter().filter_map(|s| s.as_str().map(str::to_lowercase)).collect();
    let props = parse_props(v);
    if songs.is_empty() || props.is_empty() {
        return None;
    }
    Some(WeekPlayer {
        variation: songs.iter().any(|s| own(s)).then(|| id.to_owned()),
        id: id.to_owned(),
        label,
        props,
        color: v.get("color").and_then(Value::as_str).and_then(parse_hex_color),
        level_name: v.get("levelName").and_then(Value::as_str).map(str::to_owned),
        title: v.get("weekGraphic").and_then(badge),
        nametag: v.get("nametag").and_then(badge),
        songs,
    })
}

fn read(path: &Path) -> Option<Value> {
    crate::json::from_str(assets::read_text(path).ok()?.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[story] {}: {e}", path.display())).ok()
}

/// A metadata de uma música, comum ou de uma variação.
fn metadata(song: &str, variation: Option<&str>) -> Option<PathBuf> {
    let suffix = variation.map(|v| format!("-{v}")).unwrap_or_default();
    (safe_name(song) && variation.is_none_or(safe_name)).then(|| assets::find_asset(&format!("data/songs/{song}/{song}-metadata{suffix}.json"))).flatten()
}

/// `songName` de uma música na variação dada.
pub fn song_name(song: &str, variation: Option<&str>) -> Option<String> {
    Some(read(&metadata(song, variation)?)?.get("songName")?.as_str()?.to_owned())
}

fn players_in(dir: &Path) -> Vec<WeekPlayer> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    let mut all: Vec<WeekPlayer> = files
        .iter()
        .filter_map(|p| {
            let id = p.file_stem()?.to_str().filter(|n| safe_name(n))?;
            let known = assets::find_asset(&format!("data/players/{id}.json")).and_then(|p| read(&p));
            let label = known.as_ref().and_then(|v| v.get("name")?.as_str()).map_or_else(|| id.to_uppercase(), str::to_owned);
            parse(id, &read(p)?, label, |s| metadata(s, Some(id)).is_some())
        })
        .collect();
    all.sort_by_key(|p| p.variation.is_some());
    all
}

/// As setas que o script da pasta `folder` põe na tela: a primeira folha dele com uma animação parada (repete) e uma de toque.
fn parse_arrows(script: &str) -> Option<Arrows> {
    let text = |a: &&str| quoted(a.trim()).map(|q| q.0.to_owned());
    let asset = calls(script, "FunkinSprite.createSparrow").iter().find_map(|a| text(a.get(2)?))?;
    let mut anims = calls(script, "addByPrefix").into_iter().filter_map(|a| Some((text(a.get(1)?)?, a.get(3).is_some_and(|l| l.trim() == "true"))));
    let idle = anims.clone().find(|a| a.1)?.0;
    Some(Arrows { asset, press: anims.find(|a| !a.1).map_or_else(|| idle.clone(), |a| a.0), idle })
}

/// Os `.hxc` de `dir` e das subpastas, em ordem.
pub(crate) fn hxc_under(dir: PathBuf) -> Vec<PathBuf> {
    let mut open = vec![(dir, 0)];
    let mut files = Vec::new();
    while let Some((dir, depth)) = open.pop() {
        for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if p.is_dir() && depth < 4 {
                open.push((p, depth + 1));
            } else if p.extension().is_some_and(|e| e == "hxc") {
                files.push(p);
            }
        }
    }
    files.sort();
    files
}

fn arrows_of(root: &Path, folder: &str) -> Option<Arrows> {
    let mark = format!("ui/storymenu/{folder}/");
    hxc_under(root.join("scripts")).iter().filter_map(|p| read_script(p)).filter(|t| t.contains(&mark)).find_map(|t| parse_arrows(&t))
}

/// Dá a cada semana os personagens que o mod dela oferece.
pub fn attach(weeks: &mut [StoryWeek]) {
    for base in assets::find_all(FOLDER) {
        // `<raiz>/data/ui/storymenu`.
        let Some(root) = base.ancestors().nth(3) else { continue };
        let mut folders: Vec<PathBuf> = std::fs::read_dir(&base).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        folders.sort();
        for dir in folders {
            let all = players_in(&dir);
            if all.len() < 2 {
                continue;
            }
            let fits = |w: &&mut StoryWeek| {
                let same_mod = assets::find_case_insensitive(root, &format!("data/levels/{}.json", w.id)).is_some();
                same_mod && w.players.all.is_empty() && all.iter().all(|p| p.songs.iter().all(|s| w.songs.contains(s)))
            };
            let Some(week) = weeks.iter_mut().find(fits) else {
                eprintln!("[story] WARN pasta=\"{}\" motivo=\"nenhuma semana do mod tem as músicas destes personagens\" ação=ignorada", dir.display());
                continue;
            };
            let arrows = dir.file_name().and_then(|n| arrows_of(root, &n.to_string_lossy()));
            week.players = WeekPlayers { all, arrows };
        }
    }
}

// ------------------------------------------------------------------------------------------------ a variação de cada música da semana

/// Pastas das músicas da semana em andamento e a variação em que tocam. Os laços do jogo só guardam as pastas.
static PICKED: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

/// A semana que começa agora toca `songs` em `variation`.
pub fn choose(songs: &[PathBuf], variation: Option<&str>) {
    let all = variation.map(|v| songs.iter().map(|s| (s.clone(), v.to_owned())).collect()).unwrap_or_default();
    *PICKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = all;
}

/// O que foi escolhido para a música em `dir`.
pub fn pick_for(dir: &Path) -> SongPick {
    let all = PICKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    SongPick { variation: all.iter().find(|p| p.0 == dir).map(|p| p.1.clone()), ..SongPick::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_is_read_whole_and_bad_ones_are_left_out() {
        let v = |t: &str| serde_json::from_str::<Value>(t).expect("json");
        let good = v(r##"{"nametag": {"assetPath": "a/b", "scale": [0.5, 0.25], "offsets": [-6, 1]}, "weekGraphic": {"assetPath": "t"}, "songs": ["Um", "dois"],
            "props": [{"assetPath": "p/x", "animations": [{"name": "idle", "prefix": "i"}]}], "color": "#413CAE", "levelName": "OUTRA"}"##);
        let p = parse("ana", &good, "Ana".into(), |s| s == "um").expect("personagem");
        assert_eq!((p.variation.as_deref(), p.songs.len(), p.level_name.as_deref()), (Some("ana"), 2, Some("OUTRA")));
        assert_eq!(p.nametag, Some(Badge { asset: "a/b".into(), scale: vec2(0.5, 0.25), offset: vec2(-6.0, 1.0) }));
        assert_eq!(p.title.map(|t| (t.scale, t.offset)), Some((Vec2::ONE, Vec2::ZERO)));
        assert_eq!(parse("ana", &good, "Ana".into(), |_| false).expect("personagem").variation, None);
        for bad in ["{}", r#"{"songs": []}"#, r#"{"songs": ["um"], "props": []}"#, r#"{"songs": 3}"#, "[]"] {
            assert_eq!(parse("x", &v(bad), String::new(), |_| true), None, "{bad}");
        }
    }

    #[test]
    fn arrows_come_from_the_script() {
        let script = "l = FunkinSprite.createSparrow(0, 0, 'menu/setas');\nl.animation.addByPrefix(\"idle\", \"Fica\", 24, true);\nl.animation.addByPrefix(\"select\", \"Toca\", 24, false);";
        assert_eq!(parse_arrows(script), Some(Arrows { asset: "menu/setas".into(), idle: "Fica".into(), press: "Toca".into() }));
        assert_eq!(parse_arrows("nada"), None);
    }

    #[test]
    fn only_the_songs_of_the_week_carry_the_choice() {
        let dir = |n: &str| PathBuf::from(format!("so-aqui/{n}"));
        choose(&[dir("a"), dir("b")], Some("ana"));
        assert_eq!(pick_for(&dir("b")).variation.as_deref(), Some("ana"));
        assert_eq!(pick_for(&dir("c")), SongPick::default());
        choose(&[dir("a")], None);
        assert_eq!(pick_for(&dir("a")), SongPick::default());
    }
}
