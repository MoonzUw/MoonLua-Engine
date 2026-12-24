//! Música no layout da Codename Engine do disco até o `PlayState` e o catálogo do Select, pelos
//! mesmos caminhos que os dois backends usam (`play::load_song_from`, `catalog::build`).

use std::fs;
use std::path::{Path, PathBuf};

use moonlua_engine::audio::SongAudio;
use moonlua_engine::chart::Side;
use moonlua_engine::lua_runtime::LuaScripts;
use moonlua_engine::mods::ModManager;
use moonlua_engine::play::{load_song_from, PlayState};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::song::{discover_songs, Difficulty};

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("moonlua-codename-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        Self(p)
    }

    fn file(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().expect("pasta")).expect("mkdir");
        fs::write(p, text).expect("write");
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn chart(opponent: &str, time: f64) -> String {
    format!(
        r#"{{"codenameChart": true, "scrollSpeed": 1.5, "strumLines": [
            {{"type": 0, "position": "dad", "characters": ["{opponent}"], "notes": [{{"time": {time}, "id": 1, "sLen": 0, "type": 0}}]}},
            {{"type": 1, "position": "boyfriend", "characters": ["bf"], "notes": [{{"time": {time}, "id": 2, "sLen": 0, "type": 0}}]}}]}}"#
    )
}

fn song(t: &Tmp) -> PathBuf {
    let d = "assets/songs/winter horrorland";
    t.file(&format!("{d}/charts/normal.json"), &chart("monster", 100.0));
    t.file(&format!("{d}/charts/pico/hard.json"), &chart("darnell", 300.0));
    // Chart antigo na mesma pasta, como nas músicas da própria Codename.
    t.file(
        &format!("{d}/charts/hard.json"),
        r#"{"song": {"song": "Winter-Horrorland", "bpm": 159, "player2": "monster", "notes": [{"mustHitSection": true, "sectionNotes": [[200, 1, 0]]}]}}"#,
    );
    t.file(&format!("{d}/meta.json"), r##"{"displayName": "Winter!", "bpm": 159, "icon": "monster", "color": "#FFFFFF"}"##);
    t.file(&format!("{d}/meta-pico.json"), r#"{"displayName": "Winter (Pico)", "bpm": 90, "instSuffix": "-pico"}"#);
    t.file(&format!("{d}/events.json"), r#"{"events": [{"name": "Play Animation", "time": 50, "params": [1, "hey", true]}]}"#);
    t.file(&format!("{d}/events-pico.json"), r#"{"events": [{"name": "BPM Change", "time": 1000, "params": [180]}]}"#);
    t.file(&format!("{d}/scripts/a.lua"), "");
    for f in ["Inst.ogg", "Inst-pico.ogg", "Voices.ogg"] {
        t.file(&format!("{d}/song/{f}"), "x");
    }
    t.0.join(d)
}

#[test]
fn loads_every_difficulty_and_variant() {
    let t = Tmp::new("load");
    let dir = song(&t);

    let s = load_song_from(&dir, Some("normal"));
    assert_eq!((s.chart.name.as_str(), s.chart.bpm, s.chart.player2.as_deref()), ("Winter!", 159.0, Some("monster")));
    assert_eq!(s.audio_dir, dir.join("song"));
    assert_eq!(s.chart.variation, None);
    assert_eq!(s.chart.events.iter().filter(|e| e.kind == "PlayAnimation").count(), 1, "events.json");

    let s = load_song_from(&dir, Some("hard"));
    assert_eq!(s.chart.notes.iter().map(|n| (n.time_ms, n.side)).collect::<Vec<_>>(), [(200.0, Side::Player)]);
    assert_eq!((s.audio_dir, s.chart.events.len()), (dir.join("song"), 1));

    let s = load_song_from(&dir, Some("pico-hard"));
    assert_eq!((s.chart.name.as_str(), s.chart.player2.as_deref()), ("Winter (Pico)", Some("darnell")));
    assert_eq!(s.chart.variation.as_deref(), Some("pico"), "Inst-pico.ogg");
    assert_eq!(s.chart.bpm_changes.iter().map(|c| c.bpm).collect::<Vec<_>>(), [90.0, 180.0], "só o events-pico.json");

    // Dificuldade ausente e o caminho direto do .json caem no mesmo carregamento.
    assert_eq!(load_song_from(&dir, Some("easy")).chart.notes[0].time_ms, 100.0);
    let direct = load_song_from(&dir.join("charts/normal.json"), None);
    assert_eq!((direct.chart.name.as_str(), direct.audio_dir), ("Winter!", dir.join("song")));
}

#[test]
fn legacy_chart_in_a_plain_charts_folder_is_untouched() {
    let t = Tmp::new("plain");
    let old = r#"{"song": {"song": "A", "bpm": 120, "notes": []}}"#;
    t.file("coisas/charts/a/a.json", old);
    t.file("coisas/charts/a/events.json", r#"{"song": {"events": [[1, [["Hey!", "BF", ""]]]]}}"#);
    let s = load_song_from(&t.0.join("coisas/charts/a/a.json"), None);
    assert_eq!((s.chart.name.as_str(), s.chart.events.len()), ("A", 1));
    assert!(s.chart.codename.is_none());
    assert_eq!(s.audio_dir, t.0.join("coisas/charts/a"));
}

#[test]
fn score_key_and_scripts_use_the_song_folder() {
    let t = Tmp::new("ids");
    let dir = song(&t);
    let src = load_song_from(&dir, Some("normal"));
    let found = LuaScripts::discover_with(&ModManager::discover(&t.0), &src.chart, &[]);
    assert_eq!(found, [dir.join("scripts/a.lua")], "o displayName não é o nome da pasta");
    let scene = PlayScene::placeholder(&src.chart);
    let state = PlayState::from_parts(src, Some(Difficulty::Normal), &Settings::default(), scene, SongAudio::silent(1000.0));
    assert_eq!(state.song_id(), "winter horrorland");
}

#[test]
fn freeplay_lists_codename_songs() {
    let t = Tmp::new("list");
    song(&t);
    let list = discover_songs(&t.0.join("assets/songs"));
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].charts, [false, true, true]);
    assert!(list[0].has_inst && list[0].has_voices);
    assert_eq!(list[0].extra_difficulties, ["pico-hard"]);
}

/// Confere uma pasta `songs/` da Codename de verdade: `MOONLUA_CNE_SONGS=<pasta> cargo test`.
/// Sem a variável, não faz nada.
#[test]
fn real_codename_songs() {
    let Some(root) = std::env::var_os("MOONLUA_CNE_SONGS") else { return };
    let songs = discover_songs(Path::new(&root));
    assert!(!songs.is_empty());
    for s in songs {
        assert!(s.has_any_chart() && s.has_inst, "{}", s.name);
        for d in moonlua_engine::song::available_difficulties(&s.dir) {
            let src = load_song_from(&s.dir, Some(&d));
            assert_ne!(src.label, "demo embutido", "{} {d}", s.name);
            assert!(!src.chart.notes.is_empty(), "{} {d}", s.name);
            let count = |side| src.chart.notes.iter().filter(|n| n.side == side).count();
            println!(
                "CNE|{}|{d}|{}|{}|{}|{}|{}|{}",
                s.name, src.chart.bpm, count(Side::Opponent), count(Side::Player), src.chart.player2.as_deref().unwrap_or("-"),
                src.chart.events.len(), src.audio_dir.join("Inst.ogg").is_file()
            );
        }
    }
}
