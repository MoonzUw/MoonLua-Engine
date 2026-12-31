//! Pastas de mod largadas em `mods/` sem passar pelo importador: o layout do Mario's Madness (charts em `data/songData/`), raiz
//! aninhada, jogo inteiro extraído à mão, `pack.json` torto e o overlay da engine. Um teste só: a cwd é do processo.

use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::compat::{normalize_songs, Origin};
use moonlua_engine::lua_runtime::LuaScripts;
use moonlua_engine::mods::ModManager;
use moonlua_engine::play::{load_song_pick, SongPick};
use moonlua_engine::song::{available_difficulties, discover_songs_with_mods};

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn chart(name: &str) -> String {
    format!(r#"{{"song":{{"song":"{name}","bpm":160,"speed":3,"player1":"bf","player2":"dad","notes":[{{"mustHitSection":true,"sectionNotes":[[0,1,0]]}}]}}}}"#)
}

fn song_dir(name: &str) -> PathBuf {
    assets::find_song_dir(&assets::songs_dir(), name)
}

fn plays(song: &str) -> String {
    load_song_pick(&song_dir(song), None, &SongPick::default()).chart.name
}

#[test]
fn folders_dropped_in_mods_just_work() {
    let root = std::env::temp_dir().join(format!("moonlua-loose-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");

    // 1. `data/songData/<música>/`, com uma dificuldade fora do comum, uma sobra do autor, um chart de outro nome e um script.
    for (song, title) in [("its-a-me", "Its a me"), ("unbeatable", "Unbeatable")] {
        write(&format!("mods/madness/songs/{song}/Inst.ogg"), "x");
        write(&format!("mods/madness/data/songData/{song}/{song}.json"), &chart(title));
    }
    write("mods/madness/data/songData/unbeatable/unbeatable-oldchart.json", &chart("Unbeatable"));
    write("mods/madness/data/songData/unbeatable/unbeatable-insane.json", &chart("Unbeatable"));
    write("mods/madness/data/songData/unbeatable/events.json", r#"{"song":{"events":[],"notes":[]}}"#);
    write("mods/madness/data/songData/its-a-me/script.lua", "function onCreate() end");
    write("mods/madness/songs/somari/Inst.ogg", "x");
    write("mods/madness/data/songData/somari/desc.json", r#"{"texto":"nada"}"#);
    write("mods/madness/data/songData/somari/outro-nome.json", &chart("Somari"));
    write("mods/madness/songs/so-audio/Inst.ogg", "x");
    // 2. `mods/<mod>/<mod v2.0>/...`, com vírgula sobrando no pack.json.
    write("mods/aninhado/Mod v2.0/pack.json", "{\"name\": \"Aninhado\",}");
    write("mods/aninhado/Mod v2.0/songs/Funda!/Inst.ogg", "x");
    write("mods/aninhado/Mod v2.0/data/funda/funda.json", &chart("Funda!"));
    write("mods/aninhado/leia-me.txt", "oi");
    // 3. O jogo inteiro, com biblioteca de semana e um pacote no `mods/` dele.
    write("mods/jogo/Jogo.exe", "MZ");
    write("mods/jogo/assets/songs/semana/Inst.ogg", "x");
    write("mods/jogo/assets/data/semana/semana.json", &chart("Semana"));
    write("mods/jogo/assets/week2/images/fundo2.png", "x");
    write("mods/jogo/mods/Extra/images/extra.png", "x");
    // 4. Um pack.json que não tem conserto não leva os outros mods.
    write("mods/quebrado/pack.json", "isto não é json {{{");
    write("mods/quebrado/images/q.png", "x");

    let names = || discover_songs_with_mods(&assets::songs_dir()).into_iter().filter(|s| s.has_any_chart()).map(|s| s.name).collect::<Vec<_>>();
    let all = ["Funda!", "its-a-me", "semana", "somari", "unbeatable"];
    assert_eq!(names(), all);
    assert_eq!((plays("its-a-me"), plays("somari"), plays("Funda!"), plays("semana")), ("Its a me".into(), "Somari".into(), "Funda!".into(), "Semana".into()));
    assert_eq!(available_difficulties(&song_dir("unbeatable")), ["normal", "insane"]);
    let scripts = LuaScripts::discover(&load_song_pick(&song_dir("its-a-me"), None, &SongPick::default()).chart, &[]);
    assert!(scripts.iter().any(|p| p.ends_with("songData/its-a-me/script.lua")), "{scripts:?}");
    for image in ["fundo2", "extra", "q"] {
        assert!(assets::find_image(image).is_some(), "{image}");
    }
    let mods = assets::mods();
    let nested = mods.all().iter().find(|m| m.folder == "aninhado").expect("aninhado");
    assert_eq!((nested.display_name(), nested.id().as_str()), ("Aninhado", "mods/aninhado"));

    // O overlay vence o chart do mod, também na raiz aninhada, e reler a pasta não perde nem repete nada.
    write("mods/.overlay/aninhado/data/funda/funda.json", &chart("Funda do overlay"));
    write("mods/novo/songs/nova/Inst.ogg", "x");
    write("mods/novo/songs/nova/nova.json", &chart("Nova"));
    for _ in 0..2 {
        assets::set_mods(ModManager::discover("."));
        assert_eq!(names(), ["Funda!", "its-a-me", "nova", "semana", "somari", "unbeatable"]);
        assert_eq!(plays("Funda!"), "Funda do overlay");
    }

    // A importação conta e conserta os charts agrupados.
    let r = normalize_songs(Path::new("mods/madness"), Origin::PsychOld).expect("normaliza");
    assert_eq!((r.songs, r.charts), (4, 5), "{r:?}");

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(&root);
}
