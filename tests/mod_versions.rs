//! Um mod que muda de versão e de pasta: o progresso e os arquivos da engine (`encounters.json`...) vão com ele. Um teste só: a cwd e
//! a pasta de configuração são do processo.

use std::path::Path;

use moonlua_engine::audio::MenuAudio;
use moonlua_engine::menu::{MenuContext, MenuInput};
use moonlua_engine::mods::{self, ModManager};
use moonlua_engine::mods_menu::ModsState;
use moonlua_engine::save::{Play, SaveData};
use moonlua_engine::song::Difficulty;
use moonlua_engine::{assets, overlay_store};

const CHART: &str = r#"{"song":{"song":"x","bpm":100,"notes":[]}}"#;

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn install(folder: &str, files: &[(&str, &str)]) {
    for (rel, body) in files.iter().chain(&[("songs/its-a-me/its-a-me.json", CHART)]) {
        write(&format!("mods/{folder}/{rel}"), body);
    }
    assets::set_mods(ModManager::discover("."));
}

fn delete_by_menu() {
    let mut ctx = MenuContext::new(MenuAudio::silent());
    let mut menu = ModsState::new();
    menu.on_enter(&mut ctx);
    for f in [|i: &mut MenuInput| i.remove = true, |i: &mut MenuInput| i.right = true, |i: &mut MenuInput| i.accept = true] {
        let mut i = MenuInput::default();
        f(&mut i);
        menu.update(&i, 0.016, &mut ctx);
    }
}

#[test]
fn a_mod_keeps_its_progress_and_overlay_across_versions() {
    let root = std::env::temp_dir().join(format!("moonlua-versions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: único teste deste binário; nenhuma outra thread lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");
    write("assets/images/x.txt", "");
    let read = || SaveData::load();
    let score = || read().song_score("its-a-me", Difficulty::Normal);

    // Extraído à mão, sem id do GameBanana, com um ajuste da engine.
    install("marios-madness-v2-0-1", &[("pack.json", r#"{"name":"Marios Madness v2.0.1"}"#)]);
    write("mods/.overlay/marios-madness-v2-0-1/data/its-a-me/encounters.json", r#"{"v":1}"#);
    assert!(SaveData::load().submit_song_play(Play { song: "its-a-me", difficulty: "normal", score: 5000, ..Play::default() }));
    assert_eq!(read().mods.keys().collect::<Vec<_>>(), ["marios-madness"]);

    delete_by_menu();
    assert!(!Path::new("mods/marios-madness-v2-0-1").exists() && !Path::new("mods/.overlay/marios-madness-v2-0-1").exists());
    assert!(!read().mods["marios-madness"].installed);
    let kept = overlay_store::list(Path::new("."));
    assert_eq!((kept.len(), kept[0].manifest.name.as_str()), (1, "Marios Madness v2.0.1"));

    // Volta como 2.1, por um mirror: outra pasta, outro nome, agora com id (só no `meta.json`).
    let folder = "friday-night-funkin-marios-madness";
    install(folder, &[("meta.json", r#"{"source":"mirror","gb_id":359554,"name":"Friday Night Funkin': Mario's Madness V2.1"}"#)]);
    assert_eq!(score(), 5000);
    let back = &read().mods["marios-madness"];
    assert_eq!((back.installed, back.gb_id, back.folder.as_str()), (true, Some(359_554), folder));
    let enc = format!("mods/.overlay/{folder}/data/its-a-me/encounters.json");
    assert_eq!(std::fs::read_to_string(&enc).expect("overlay de volta"), r#"{"v":1}"#);

    // A pasta mudou de nome fora do jogo: o overlay vai junto.
    std::fs::rename(format!("mods/{folder}"), "mods/marios_madness_v2.1").expect("rename");
    assets::set_mods(ModManager::discover("."));
    assert!(Path::new("mods/.overlay/marios_madness_v2.1/data/its-a-me/encounters.json").is_file() && !Path::new(&enc).exists());
    assert_eq!(score(), 5000);

    // A guarda de caminho continua: nada fora de `mods/` é apagado nem copiado.
    write("fora/pack.json", "{}");
    for bad in ["..", "../fora", "/", ".", ".overlay", "a/b", "", "nao-existe"] {
        assert!(mods::remove_mod(Path::new("mods"), bad).is_err(), "{bad}");
    }
    assert!(Path::new("fora/pack.json").is_file() && overlay_store::list(Path::new(".")).len() == 1);

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(&root);
}
