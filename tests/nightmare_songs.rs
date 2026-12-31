//! Músicas do NightmareVision nos três layouts que ele já teve, lado a lado com mods das outras engines, e o áudio que falta: aviso com
//! os caminhos, nunca a música de outro no lugar. Um teste só: a cwd e os mods são do processo.
//!
//! Com `MOONLUA_REAL_GAME=<pasta de um jogo completo>`, também importa esse jogo e confere cada música dele.

use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::audio::SongAudio;
use moonlua_engine::mod_download::import::import_executable_mod;
use moonlua_engine::mod_engine::{detect, ModEngine};
use moonlua_engine::mods::ModManager;
use moonlua_engine::play::{load_song_pick, SongPick, SongSource};
use moonlua_engine::select_adapter::select_roots;
use moonlua_engine::song::{active_weeks, available_difficulties, chart_places, discover_songs_with_mods, folder_of_audio, missing_inst};

fn write(rel: &str, body: &[u8]) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn chart(name: &str) -> Vec<u8> {
    format!(r#"{{"song":{{"song":"{name}","bpm":160,"speed":3,"needsVoices":true,"player1":"bf","player2":"dad","notes":[{{"mustHitSection":true,"sectionNotes":[[0,1,0]]}}]}}}}"#).into_bytes()
}

fn dir(name: &str) -> PathBuf {
    assets::find_song_dir(&assets::songs_dir(), name)
}

fn load(name: &str) -> SongSource {
    load_song_pick(&dir(name), Some("hard"), &SongPick { variation: Some("default".into()), ..SongPick::default() })
}

/// O `Inst` que o gameplay abre e o que o Freeplay toca de amostra.
fn sounds(name: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    let src = load(name);
    let (inst, _) = SongAudio::stem_files(&src.audio_dir, false, &Default::default());
    let roots = select_roots();
    let sample = ["", "song/", "audio/"].iter().find_map(|s| roots.sound(&format!("songs/{name}/{s}Inst")));
    (inst, sample)
}

fn names() -> Vec<String> {
    discover_songs_with_mods(&assets::songs_dir()).into_iter().filter(|s| s.has_any_chart()).map(|s| s.name).collect()
}

#[test]
fn nightmarevision_songs_and_missing_audio() {
    let root = std::env::temp_dir().join(format!("moonlua-nmv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    let ogg = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/silence.ogg")).expect("ogg");

    // O jogo base, com o Tutorial que nunca pode tocar no lugar de outra música.
    write("assets/songs/tutorial/Inst.ogg", &ogg);
    write("assets/songs/tutorial/tutorial.json", &chart("Tutorial"));

    // 1. Jogo completo: o conteúdo todo em `content/<mod>/`, e em `assets/` só o que é da engine. Outro pacote está desligado.
    let game = "baixado/Jogo v1/";
    let put = |rel: &str, body: &[u8]| write(&format!("{game}{rel}"), body);
    put("Jogo.exe", b"MZ");
    put("modsList.txt", b"Fundo|1\nVelho|0");
    put("assets/preload/characters/bf.json", b"{}");
    put("assets/songs/.gitkeep", b"");
    put("content/Fundo/weeks/semana.json", br#"{"songs":[["My World","106",[1,2,3]],["Locked In","173",[1,2,3]]],"difficulties":"Hard","weekName":"Breach"}"#);
    for (id, title) in [("my-world", "My World"), ("locked-in", "Locked In")] {
        put(&format!("content/Fundo/songs/{id}/Inst.ogg"), &ogg);
        put(&format!("content/Fundo/songs/{id}/Voices.ogg"), &ogg);
        put(&format!("content/Fundo/data/{id}/{id}-hard.json"), &chart(title));
        put(&format!("content/Fundo/data/{id}/metadata.json"), br#"{"composers":["x"]}"#);
    }
    put("content/Fundo/custom_notetypes/Acid Note.hxs", b"function x() {}");
    put("content/Velho/songs/velha/Inst.ogg", &ogg);
    put("content/Velho/data/velha/velha-hard.json", &chart("Velha"));
    let r = import_executable_mod(Path::new("baixado"), Path::new("mods/fundo")).expect("importar");
    assert_eq!((r.origin.id(), r.songs.songs, r.songs.charts), ("nightmarevision", 2, 2), "{:?}", r.songs);
    assert!(Path::new("mods/fundo/custom_notetypes/Acid Note.hxs").is_file() && !Path::new("mods/fundo/songs/velha").exists());

    // 2. `content/` do próprio jogo: chart ao lado do áudio, e o layout de agora (`charts/`, `audio/`, `data/weeks/`).
    write("content/v1/songs/satin/Inst.ogg", &ogg);
    write("content/v1/songs/satin/satin-hard.json", &chart("Satin"));
    write("content/v1/songs/satin/events.json", br#"{"song":{"events":[],"notes":[]}}"#);
    write("content/v1/weeks/w.json", br#"{"songs":[["Satin","mom",[1,2,3]]]}"#);
    write("content/v1/characters/x.json", br#"{"animations":[],"image":"x"}"#);
    write("content/v2/songs/nova/audio/Inst.ogg", &ogg);
    write("content/v2/songs/nova/audio/Voices.ogg", &ogg);
    write("content/v2/songs/nova/charts/hard.json", &chart("nova"));
    write("content/v2/songs/nova/data/meta.json", br#"{"displayName":"Nova!","difficulties":["Hard"],"freeplayIcon":"nv"}"#);
    write("content/v2/data/weeks/nv.json", br#"{"songs":[["Nova","nv",[1,2,3]]],"difficulties":["Hard"],"weekName":"NV"}"#);

    // 3. As outras engines, que continuam como eram.
    write("mods/psych/pack.json", br#"{"name":"P"}"#);
    write("mods/psych/songs/psy/Inst.ogg", &ogg);
    write("mods/psych/data/psy/psy-hard.json", &chart("Psy"));
    write("mods/cne/songs/cod/song/Inst.ogg", &ogg);
    write("mods/cne/songs/cod/charts/hard.json", &chart("Cod"));
    write("mods/cne/songs/cod/meta.json", br#"{"displayName":"Cod","bpm":160}"#);
    write("mods/vs/_polymod_meta.json", br#"{"title":"V","api_version":"0.8.0"}"#);
    write("mods/vs/songs/vsl/Inst.ogg", &ogg);
    write("mods/vs/data/songs/vsl/vsl-chart.json", br#"{"version":"2.0.0","scrollSpeed":{"hard":2},"events":[],"notes":{"hard":[{"t":0,"d":1}]}}"#);
    write("mods/vs/data/songs/vsl/vsl-metadata.json", br#"{"songName":"Vsl","timeChanges":[{"t":0,"bpm":100}],"playData":{"difficulties":["hard"],"characters":{"player":"bf","opponent":"dad"},"stage":"mainStage"}}"#);

    // 4. Mods antigos: maiúsculas do Windows, pasta de dados com outra pontuação, áudio em WAV, e um sem áudio nenhum.
    write("mods/antigo/songs/Improbable-Outset/INST.OGG", &ogg);
    write("mods/antigo/data/improbable-outset/Improbable-Outset-Hard.json", &chart("Improbable Outset"));
    write("mods/antigo/songs/dadbattle/Inst.ogg", &ogg);
    write("mods/antigo/data/dad-battle/dad-battle-hard.json", &chart("Dad Battle"));
    write("mods/antigo/songs/so-wav/Inst.wav", b"RIFFx");
    write("mods/antigo/data/so-wav/so-wav-hard.json", &chart("So Wav"));
    write("mods/antigo/songs/muda/InstNoSFX.ogg", &ogg);
    write("mods/antigo/data/muda/muda-hard.json", &chart("Muda"));
    // 5. O jogo inteiro largado em `mods/`, sem importar.
    write("mods/solto/Jogo.exe", b"MZ");
    write("mods/solto/assets/preload/images/a.png", b"x");
    write("mods/solto/content/Pacote/songs/solta/Inst.ogg", &ogg);
    write("mods/solto/content/Pacote/data/solta/solta-hard.json", &chart("Solta"));

    let all = ["cod", "dadbattle", "Improbable-Outset", "locked-in", "muda", "my-world", "nova", "psy", "satin", "so-wav", "solta", "tutorial", "vsl"];
    assert_eq!(names(), all);
    for (song, title, inst) in [
        ("my-world", "My World", "mods/fundo/songs/my-world/Inst.ogg"),
        ("satin", "Satin", "content/v1/songs/satin/Inst.ogg"),
        ("nova", "Nova!", "content/v2/songs/nova/audio/Inst.ogg"),
        ("psy", "Psy", "mods/psych/songs/psy/Inst.ogg"),
        ("cod", "Cod", "mods/cne/songs/cod/song/Inst.ogg"),
        ("vsl", "Vsl", "mods/vs/songs/vsl/Inst.ogg"),
        ("Improbable-Outset", "Improbable Outset", "mods/antigo/songs/Improbable-Outset/INST.OGG"),
        ("dadbattle", "Dad Battle", "mods/antigo/songs/dadbattle/Inst.ogg"),
        ("so-wav", "So Wav", "mods/antigo/songs/so-wav/Inst.wav"),
        ("solta", "Solta", "mods/solto/content/Pacote/songs/solta/Inst.ogg"),
        ("tutorial", "Tutorial", "assets/songs/tutorial/Inst.ogg"),
    ] {
        let src = load(song);
        let (played, sample) = sounds(song);
        let end = |p: Option<PathBuf>| p.map(|p| p.strip_prefix("./").unwrap_or(&p).to_path_buf());
        assert_eq!((src.chart.name.as_str(), end(played), end(sample)), (title, Some(inst.into()), Some(inst.into())), "{song}");
        assert_eq!(folder_of_audio(&src.audio_dir).as_deref(), Some(song), "a chave do recorde é a pasta da música");
        assert_eq!(missing_inst(&dir(song)), None, "{song}");
    }
    for song in ["my-world", "locked-in", "satin", "nova"] {
        assert_eq!(available_difficulties(&dir(song)), ["hard"], "{song}");
    }
    let weeks = active_weeks();
    for (song, week) in [("my-world", "Breach"), ("nova", "NV"), ("satin", "w")] {
        assert_eq!(weeks.iter().find(|w| w.songs.iter().any(|s| s == song)).map(|w| w.name.as_str()), Some(week), "{song}");
    }
    let mods = assets::mods();
    let engine = |id: &str| detect(mods.all().iter().find(|m| m.id() == id).expect("mod"));
    for id in ["mods/fundo", "content/v1", "content/v2"] {
        assert_eq!(engine(id), ModEngine::NightmareVision, "{id}");
    }
    assert_eq!((engine("mods/psych"), engine("mods/cne"), engine("mods/vs")), (ModEngine::Psych, ModEngine::Codename, ModEngine::VSlice));

    // Sem `Inst`: fica muda, e o aviso diz onde se procurou e o que há lá.
    assert_eq!(sounds("muda"), (None, None));
    let why = missing_inst(&dir("muda")).expect("aviso");
    for part in ["WARN", "música=\"muda\"", "mods/antigo/songs/muda/{,song/,audio/}Inst.{ogg,wav,mp3,flac,m4a}", "assets/songs/muda/", "InstNoSFX.ogg"] {
        assert!(why.contains(part), "falta {part}: {why}");
    }
    assert!(!why.contains("tutorial"), "{why}");
    write("mods/antigo/songs/sem-chart/Inst.ogg", &ogg);
    assets::clear_listing_cache();
    assert!(chart_places(&dir("sem-chart")).contains("mods/antigo/data/sem-chart"), "{}", chart_places(&dir("sem-chart")));

    // Um mod importado por uma versão que largava `content/`: avisa, e só ele.
    write("mods/perdido/meta.json", br#"{"name":"Perdido","imported_from_executable":true}"#);
    write("mods/perdido/images/a.png", b"x");
    let m = ModManager::discover(".");
    assert_eq!(m.warnings().iter().filter(|w| w.contains("nenhuma música")).count(), 1, "{:?}", m.warnings());
    assert!(m.warnings().iter().any(|w| w.contains("`perdido`") && w.contains("reinstale")));

    if let Some(real) = std::env::var_os("MOONLUA_REAL_GAME").map(PathBuf::from) {
        let r = import_executable_mod(&real, Path::new("mods/jogo-real")).expect("importar o jogo real");
        eprintln!("{r:?}");
        assets::set_mods(ModManager::discover("."));
        let own = |s: &str| dir(s).starts_with("./mods/jogo-real");
        let songs: Vec<String> = names().into_iter().filter(|s| own(s)).collect();
        assert_eq!(songs.len(), r.songs.songs);
        for s in songs {
            let (inst, sample) = sounds(&s);
            let src = load(&s);
            let week = active_weeks().into_iter().find(|w| w.songs.contains(&s)).map(|w| w.name);
            eprintln!("{s}: {} | {} notas | {:?} | {inst:?} | {week:?}", src.chart.name, src.chart.notes.len(), available_difficulties(&dir(&s)));
            assert!(inst.is_some_and(|p| p.starts_with("./mods/jogo-real")) && sample.is_some(), "{s}");
            assert!(src.label.contains("mods/jogo-real") && !src.chart.notes.is_empty(), "{s}");
        }
    }
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(&root);
}
