//! Tutorial do pacote oficial em `dependencies/<nome>/`: primeira semana do Story, nas três dificuldades, com a GF de
//! oponente, e os gatilhos do Newgrounds no fim da semana. Um teste só: cwd, ambiente, mods e o cliente do Newgrounds são
//! do processo. Igual nos dois builds. Sem conta conectada as medalhas só esperam na fila: nada vai para a rede.
//!
//! No fim, com o `funkin.assets` real ligado em `dependencies/`, joga o chart oficial inteiro.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use moonlua_engine::assets;
use moonlua_engine::audio::SongAudio;
use moonlua_engine::chart::Side;
use moonlua_engine::mods::ModManager;
use moonlua_engine::newgrounds::{self, MedalState};
use moonlua_engine::play::{load_song_from, PlayState};
use moonlua_engine::rhythm::{LaneInput, NoteState};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::{SaveData, Settings};
use moonlua_engine::song::{active_weeks, discover_songs_with_mods, order_by_weeks, Difficulty};
use moonlua_engine::story::{active_story_weeks, story_run_for, StoryRun, WeekEntry};

const MEDALS: [(&str, u64); 10] = [
    ("tutorial", 1),
    ("tutorial-hard", 2),
    ("tutorial:fc", 3),
    ("tutorial-hard:fc", 4),
    ("week:tutorial", 5),
    ("week:tutorial-hard", 6),
    ("week:tutorial:fc", 7),
    ("week:tutorial-hard:fc", 8),
    ("tutorial-easy", 9),
    ("week:week1", 10),
];

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn week(data: &str, audio: &str, id: &str, song: &str, opponent: &str) {
    write(&format!("{data}/data/levels/{id}.json"), &format!(r#"{{"name":"{id}","songs":["{song}"]}}"#));
    // Nota da GF, duas do jogador (a segunda longa).
    let notes = r#"[{"t":100,"d":4},{"t":600,"d":0},{"t":1200,"d":2,"l":300}]"#;
    write(
        &format!("{data}/data/songs/{song}/{song}-chart.json"),
        &format!(r#"{{"notes":{{"easy":{notes},"normal":{notes},"hard":{notes}}},"events":[]}}"#),
    );
    write(
        &format!("{data}/data/songs/{song}/{song}-metadata.json"),
        &format!(
            r#"{{"songName":"{song}","playData":{{"difficulties":["easy","normal","hard"],"stage":"mainStage",
            "characters":{{"player":"bf","opponent":"{opponent}"}}}},"timeChanges":[{{"t":0,"bpm":100}}]}}"#
        ),
    );
    write(&format!("{audio}/songs/{song}/Inst.ogg"), "x");
}

fn rescan() {
    assets::set_mods(ModManager::discover("."));
}

fn entries() -> Vec<WeekEntry> {
    active_story_weeks().into_iter().map(|w| WeekEntry::new(w, &assets::songs_dir())).collect()
}

/// Uma semana do começo ao fim, com as mesmas chamadas do `main.rs` e do `wgpu_host.rs` no fim de cada música. Acerta
/// tudo, menos as `skip` primeiras notas do jogador.
fn play_week(mut run: StoryRun, skip: usize) -> StoryRun {
    let mut save = SaveData::default();
    let d = run.difficulty;
    while let Some(dir) = run.current_song() {
        let src = load_song_from(dir, Some(d.as_str()));
        let (scene, audio) = (PlayScene::placeholder(&src.chart), SongAudio::silent(src.chart.end_ms()));
        let end = src.chart.end_ms() + 1000.0;
        let mut state = PlayState::from_parts(src, Some(d), &Settings::default(), scene, audio);
        let mut mine: Vec<usize> =
            (0..state.gameplay.notes.len()).filter(|i| state.gameplay.notes[*i].note.side == Side::Player).collect();
        mine.sort_by(|a, b| state.gameplay.notes[*a].note.time_ms.total_cmp(&state.gameplay.notes[*b].note.time_ms));
        mine.drain(..skip);
        let mut t = -100.0;
        while t < end {
            let mut lanes = LaneInput { held: [true; 4], ..Default::default() };
            for n in mine.iter().map(|i| &state.gameplay.notes[*i]) {
                if n.state == NoteState::Pending && (n.note.time_ms - t).abs() <= 8.0 {
                    lanes.pressed[n.note.direction.index()] = true;
                }
            }
            state.gameplay.update(t, &lanes);
            t += 8.0;
        }
        state.save_score(&mut save);
        let (score, misses) = (state.gameplay.stats.score, state.gameplay.stats.misses);
        assert!(score != 0, "a partida não contou");
        run.finish_song(score, misses);
    }
    run
}

/// Medalhas ganhas até agora (na fila, à espera do login), quando chegarem a `n`.
fn won(n: usize) -> BTreeSet<u64> {
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        let rows = newgrounds::medals(&mut 0).map(|v| v.rows).unwrap_or_default();
        let ids: BTreeSet<u64> = rows.iter().filter(|r| r.state == MedalState::Sending).map(|r| r.id).collect();
        if ids.len() >= n || Instant::now() > limit {
            return ids;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn tutorial_opens_the_story_mode_and_fires_its_medals() {
    let repo = std::env::current_dir().expect("cwd");
    let root = std::env::temp_dir().join(format!("moonlua-tutorial-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: único teste deste binário; nenhuma outra thread lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");
    synthetic();
    medals();
    real_pack(&repo);
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}

fn synthetic() {
    week("assets/preload", "assets", "week1", "bopeebo", "dad");
    rescan();
    assert_eq!(active_story_weeks().len(), 1, "sem o pacote, nada de semana trancada");

    week("dependencies/fnf/preload", "dependencies/fnf", "tutorial", "tutorial", "gf");
    // Mod que só traz um mix do Tutorial: a pasta dele não pode esconder a música do pacote.
    write("mods/mix/_polymod_meta.json", r#"{"title":"M"}"#);
    write("mods/mix/songs/tutorial/Inst-mix.ogg", "x");
    rescan();

    let weeks = entries();
    assert_eq!(weeks.iter().map(|w| w.week.id.as_str()).collect::<Vec<_>>(), ["tutorial", "week1"]);
    assert!(!weeks[0].is_locked());
    for d in Difficulty::ALL {
        let run = story_run_for(&weeks, "tutorial", d).expect("semana");
        let src = load_song_from(&run.songs[0], Some(d.as_str()));
        assert_eq!((run.songs.len(), src.chart.notes.len()), (1, 3), "{d:?}");
        assert!(src.audio_dir.join("Inst.ogg").is_file(), "{d:?}: {}", src.audio_dir.display());
        let scene = PlayScene::placeholder(&src.chart);
        assert!(scene.opponent.name == "gf" && scene.girlfriend.is_none(), "a GF é a oponente");
    }
    let mut list = discover_songs_with_mods(&assets::songs_dir());
    order_by_weeks(&mut list, &active_weeks());
    assert_eq!(list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["tutorial", "bopeebo"], "Freeplay");
}

fn medals() {
    let medals = MEDALS.map(|(k, id)| format!("{k:?}:{id}")).join(",");
    // Outro `app_id`: nunca o projeto de verdade.
    write("cfg/newgrounds.json", &format!(r#"{{"enabled":true,"app_id":"1:teste","medals":{{{medals}}}}}"#));
    newgrounds::init();
    let run = |d| story_run_for(&entries(), "tutorial", d).expect("semana");

    let easy = play_week(run(Difficulty::Easy), 1);
    assert!(easy.misses > 0);
    assert_eq!(won(3), BTreeSet::from([1, 5, 9]), "com erro, no easy: sem `:fc` e sem `-hard`");

    let hard = play_week(run(Difficulty::Hard), 0);
    assert_eq!(hard.misses, 0);
    assert_eq!(won(9), (1..=9).collect(), "Full Combo no hard: tudo, menos a semana 1");
}

/// Com o pacote oficial ligado no projeto (`dependencies/<nome>`): imagens, vozes e o chart de verdade.
fn real_pack(repo: &Path) {
    std::env::set_current_dir(repo).expect("cwd");
    rescan();
    let weeks = entries();
    if !Path::new("assets").is_dir() || !weeks.iter().any(|w| w.week.id == "tutorial") {
        eprintln!("(pulado: o Tutorial não está em dependencies/)");
        return;
    }
    let w = &weeks[0];
    assert_eq!((w.week.id.as_str(), w.week.songs.as_slice()), ("tutorial", ["tutorial".to_string()].as_slice()));
    let title = w.week.title_asset.as_deref().expect("título");
    for image in w.week.props.iter().map(|p| p.asset.as_str()).chain([title]) {
        assert!(assets::find_image(image).is_some(), "{image}");
    }
    for d in Difficulty::ALL {
        let run = story_run_for(&weeks, "tutorial", d).expect("semana");
        let src = load_song_from(&run.songs[0], Some(d.as_str()));
        for f in ["Inst.ogg", "Voices-bf.ogg", "Voices-gf.ogg"] {
            assert!(src.audio_dir.join(f).is_file(), "{d:?}: {f}");
        }
        let scene = PlayScene::placeholder(&src.chart);
        assert_eq!((scene.opponent.name.as_str(), scene.stage.name.as_str()), ("gf", "mainStage"), "{d:?}");
        assert_eq!(play_week(run, 0).misses, 0, "{d:?}: o chart oficial aceita Full Combo");
    }
}
