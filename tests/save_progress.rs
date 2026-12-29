//! O progresso de um mod do primeiro recorde à reinstalação: apagado pelo menu, arquivado no save e reencontrado. Um teste só: a cwd
//! e a pasta de configuração são do processo.

use std::path::Path;

use moonlua_engine::assets;
use moonlua_engine::audio::MenuAudio;
use moonlua_engine::menu::{MenuContext, MenuInput};
use moonlua_engine::mods::ModManager;
use moonlua_engine::mods_menu::ModsState;
use moonlua_engine::save::{Play, SaveData, BASE};
use moonlua_engine::settings::{config_dir, PlayDetails, SAVE_FILE};
use moonlua_engine::song::Difficulty;

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn install(folder: &str, gb: u64) {
    write(&format!("mods/{folder}/songs/its-a-me/its-a-me.json"), r#"{"song":{"song":"x","bpm":100,"notes":[]}}"#);
    write(&format!("mods/{folder}/.moonlua-meta.json"), &format!(r#"{{"source":"gamebanana","id":{gb},"name":"Madness"}}"#));
    assets::set_mods(ModManager::discover("."));
}

fn play(score: i64, chart: &str) -> Play<'static> {
    let details = Some(PlayDetails { accuracy: 95.0, misses: 3 });
    Play { song: "its-a-me", difficulty: "normal", score, details, rank: Some("great".into()), chart: Some(chart.into()) }
}

#[test]
fn progress_survives_deleting_and_reinstalling() {
    let root = std::env::temp_dir().join(format!("moonlua-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: único teste deste binário; nenhuma outra thread lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");
    write("assets/songs/bopeebo/bopeebo.json", r#"{"song":{"song":"x","bpm":100,"notes":[]}}"#);
    write("mods/.overlay/madness/data/its-a-me/encounters.json", "{}");
    install("madness", 7);

    // Cada partida vai para o disco na hora, no mod certo.
    let mut save = SaveData::load();
    assert!(save.submit_song_play(play(5000, "a")));
    assert!(save.submit_song("bopeebo", Difficulty::Hard, 10));
    let read = || SaveData::load();
    assert_eq!(read().song_score("its-a-me", Difficulty::Normal), 5000);
    assert_eq!(read().mods.keys().collect::<Vec<_>>(), [BASE, "gb-7"]);

    // Apaga pelo menu: Delete, Apagar, Enter.
    let mut ctx = MenuContext::new(MenuAudio::silent());
    let mut menu = ModsState::new();
    menu.on_enter(&mut ctx);
    for f in [|i: &mut MenuInput| i.remove = true, |i: &mut MenuInput| i.right = true, |i: &mut MenuInput| i.accept = true] {
        let mut i = MenuInput::default();
        f(&mut i);
        menu.update(&i, 0.016, &mut ctx);
    }
    assert!(!Path::new("mods/madness").exists() && !Path::new("mods/.overlay/madness").exists() && menu.changed());
    assert!(assets::mods().all().is_empty());
    let gone = read();
    assert!(!gone.mods["gb-7"].installed && gone.mods[BASE].installed);
    assert_eq!(gone.mods["gb-7"].songs["its-a-me"]["normal"].best.score, 5000, "arquivado, não apagado");
    assert_eq!(gone.song_score("its-a-me", Difficulty::Normal), 0, "a música não existe mais no jogo");

    // Reinstalado com outro nome de pasta: o mesmo mod, o mesmo histórico, também com o chart mudado.
    install("madness-7", 7);
    let mut back = read();
    assert_eq!((back.song_score("its-a-me", Difficulty::Normal), back.song_rank("its-a-me", "normal")), (5000, Some("great")));
    assert!(back.submit_song_play(play(900, "b")));
    let entry = &read().mods["gb-7"].songs["its-a-me"]["normal"];
    assert_eq!((entry.best.score, entry.history[0].score), (900, 5000));
    assert!(read().mods["gb-7"].installed);

    // Queda de energia no meio de uma gravação: a cópia assume.
    let file = config_dir().join(SAVE_FILE);
    let text = std::fs::read_to_string(&file).expect("save");
    std::fs::write(&file, &text[..text.len() / 2]).expect("corta");
    let saved = read();
    assert!(saved.mods["gb-7"].songs["its-a-me"]["normal"].best.score > 0 && saved.mods.contains_key(BASE));

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(&root);
}
