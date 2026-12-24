//! Valida os assets oficiais do FNF v0.8 copiados para `assets/`, quando
//! existem. Sem eles (ex.: clone limpo, já que os assets não podem ser
//! redistribuídos), cada teste só retorna.

use moonlua_engine::alphabet::glyph_table;
use moonlua_engine::animate::AnimateAtlas;
use moonlua_engine::character::{CharacterData, RenderKind};
use moonlua_engine::chart::{Chart, Side};
use moonlua_engine::song::{discover_songs, find_chart, Difficulty};
use moonlua_engine::sparrow::SparrowAtlas;
use moonlua_engine::stage::StageData;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")
}

fn present(rel: &str) -> Option<PathBuf> {
    let p = root().join(rel);
    if p.exists() {
        Some(p)
    } else {
        eprintln!("(pulado: {rel} não existe)");
        None
    }
}

#[test]
fn characters_v08_and_atlases() {
    for (name, labels) in [("bf", ["Idle", "Left Miss"]), ("gf", ["Idle", "Crying"]), ("dad", ["Idle", "Right"])] {
        let Some(json) = present(&format!("preload/data/characters/{name}.json")) else { return };
        let data = CharacterData::from_any_str(name, &std::fs::read_to_string(json).unwrap()).unwrap();
        assert!(data.vslice);
        assert_eq!(data.render, RenderKind::AnimateAtlas);
        assert_eq!(data.image, format!("characters/{name}"));
        let Some(dir) = present(&format!("shared/images/characters/{name}")) else { return };
        let (atlas, images) = AnimateAtlas::from_dir(&dir).unwrap();
        assert!(images.iter().all(|p| p.exists()));
        for l in labels {
            let src = atlas.find(l).unwrap_or_else(|| panic!("{name}: rótulo {l}"));
            assert!(!atlas.collect(&src, 0).is_empty());
            let (min, max) = atlas.bounds(&src, 0).unwrap();
            assert!(max.x > min.x && max.y > min.y);
        }
        // Toda animação do JSON (do próprio atlas) existe no atlas.
        for a in data.animations.iter().filter(|a| a.sheet.is_none()) {
            assert!(atlas.find(&a.name).is_some(), "{name}: prefixo {}", a.name);
        }
    }
}

#[test]
fn stage_v08() {
    let Some(p) = present("preload/data/stages/mainStage.json") else { return };
    let d = StageData::from_any_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    assert!(d.feet_positions);
    let imgs: Vec<_> = d.layers.iter().map(|l| l.image.as_str()).collect();
    assert_eq!(imgs, ["stageback", "stagefront", "stagecurtains"]);
    for i in imgs {
        assert!(present(&format!("shared/images/{i}.png")).is_some());
    }
}

#[test]
fn bopeebo_v08_chart_and_audio() {
    let song = root().join("songs/bopeebo");
    if present("preload/data/songs/bopeebo/bopeebo-chart.json").is_none() || !song.join("Inst.ogg").exists() {
        return;
    }
    let entry = discover_songs(&root().join("songs")).into_iter().find(|s| s.name == "bopeebo").unwrap();
    assert_eq!(entry.charts, [true, true, true]);
    assert!(entry.has_inst && entry.has_voices);
    for d in Difficulty::ALL {
        let (chart_path, audio) = find_chart(&song, Some(d.as_str())).unwrap();
        assert_eq!(audio, song);
        let c = Chart::from_file_difficulty(&chart_path, Some(d.as_str())).unwrap();
        assert_eq!(c.name, "Bopeebo");
        assert_eq!(c.bpm, 100.0);
        assert_eq!(c.stage.as_deref(), Some("mainStage"));
        assert!(c.notes.iter().any(|n| n.side == Side::Player));
        assert!(c.notes.iter().any(|n| n.side == Side::Opponent));
    }
    for f in ["Voices-bf.ogg", "Voices-dad.ogg"] {
        assert!(song.join(f).exists());
    }
}

#[test]
fn menu_sparrows_and_alphabet() {
    for (file, prefixes) in [
        ("preload/images/gfDanceTitle.xml", vec!["gfDance"]),
        ("preload/images/logoBumpin.xml", vec!["logo bumpin"]),
        ("preload/images/mainmenu/storymode.xml", vec!["storymode idle", "storymode selected"]),
        ("preload/images/mainmenu/freeplay.xml", vec!["freeplay idle", "freeplay selected"]),
        ("preload/images/mainmenu/options.xml", vec!["options idle", "options selected"]),
        ("shared/images/characters/BOYFRIEND.xml", vec!["BF idle dance", "BF NOTE LEFT0", "BF NOTE LEFT MISS"]),
    ] {
        let Some(p) = present(file) else { return };
        let atlas = SparrowAtlas::from_file(&p).unwrap();
        for pre in prefixes {
            assert!(!atlas.frames_with_prefix(pre).is_empty(), "{file}: {pre}");
        }
        assert!(p.with_extension("png").exists());
    }
    let Some(p) = present("preload/images/alphabet.xml") else { return };
    let atlas = SparrowAtlas::from_file(&p).unwrap();
    let t = glyph_table(&atlas, ('A'..='Z').chain("!?.-'".chars()));
    assert!(('A'..='Z').all(|c| t.contains_key(&c)));
    let Some(dir) = present("preload/images/title-screen-text") else { return };
    let (atlas, _) = AnimateAtlas::from_dir(&dir).unwrap();
    assert!(atlas.find("Idle").is_some() && atlas.find("Confirm").is_some());
}

#[test]
fn weeks_2_and_3_content() {
    use moonlua_engine::song::{load_weeks, order_by_weeks};
    use moonlua_engine::stage::{find_layer_atlas_dir, find_layer_image};

    let songs = [
        ("spookeez", "spooky", "spookyMansion"),
        ("south", "spooky", "spookyMansion"),
        ("monster", "monster", "spookyMansion"),
        ("pico", "pico", "phillyTrain"),
        ("philly-nice", "pico", "phillyTrain"),
        ("blammed", "pico", "phillyTrain"),
    ];
    if present("preload/data/songs/spookeez/spookeez-chart.json").is_none() {
        return;
    }
    for (song, opponent, stage) in songs {
        let dir = root().join("songs").join(song);
        for d in Difficulty::ALL {
            let (chart_path, audio) = find_chart(&dir, Some(d.as_str())).unwrap_or_else(|| panic!("{song}: chart"));
            assert_eq!(audio, dir);
            let c = Chart::from_file_difficulty(&chart_path, Some(d.as_str())).unwrap();
            assert_eq!(c.player2.as_deref(), Some(opponent), "{song}");
            assert_eq!(c.stage.as_deref(), Some(stage), "{song}");
            assert!(!c.notes.is_empty() && !c.bpm_changes.is_empty(), "{song}");
        }
        for f in ["Inst.ogg".to_string(), "Voices-bf.ogg".to_string(), format!("Voices-{opponent}.ogg")] {
            assert!(dir.join(&f).exists(), "{song}/{f}");
        }
    }
    // Monster tem várias mudanças de BPM.
    let (p, _) = find_chart(&root().join("songs/monster"), Some("hard")).unwrap();
    assert!(Chart::from_file_difficulty(&p, Some("hard")).unwrap().bpm_changes.len() > 5);

    // Personagens: cada animação do JSON existe no gráfico.
    for name in ["spooky", "monster", "pico"] {
        let Some(json) = present(&format!("preload/data/characters/{name}.json")) else { return };
        let data = CharacterData::from_any_str(name, &std::fs::read_to_string(json).unwrap()).unwrap();
        match data.render {
            RenderKind::AnimateAtlas => {
                let (atlas, _) = AnimateAtlas::from_dir(&root().join("shared/images").join(&data.image)).unwrap();
                for a in &data.animations {
                    assert!(atlas.find(&a.name).is_some(), "{name}: {}", a.name);
                }
            }
            RenderKind::Sparrow => {
                let atlas = SparrowAtlas::from_file(root().join("shared/images").join(format!("{}.xml", data.image))).unwrap();
                for a in &data.animations {
                    assert!(!atlas.frames_with_prefix(&a.name).is_empty(), "{name}: {}", a.name);
                }
            }
        }
    }

    // Stages: props existem (precisa rodar da raiz do projeto, como o jogo).
    std::env::set_current_dir(env!("CARGO_MANIFEST_DIR")).unwrap();
    let spooky = StageData::from_any_str(&std::fs::read_to_string(root().join("preload/data/stages/spookyMansion.json")).unwrap()).unwrap();
    let bg = &spooky.layers[0];
    assert_eq!(bg.name, "halloweenBG");
    let dir = find_layer_atlas_dir(&bg.image, spooky.directory.as_deref()).expect("halloween_bg");
    let (atlas, _) = AnimateAtlas::from_dir(&dir).unwrap();
    for a in &bg.animations {
        assert!(atlas.find(&a.prefix).is_some(), "halloween_bg: {}", a.prefix);
    }
    let philly = StageData::from_any_str(&std::fs::read_to_string(root().join("preload/data/stages/phillyTrain.json")).unwrap()).unwrap();
    for l in &philly.layers {
        assert!(find_layer_image(&l.image, philly.directory.as_deref()).is_some(), "philly: {}", l.image);
    }
    assert!(philly.layers.iter().any(|l| l.name == "train") && philly.layers.iter().any(|l| l.name == "lights"));
    for s in ["week2/sounds/thunder_1.ogg", "week2/sounds/thunder_2.ogg", "week3/sounds/train_passes.ogg"] {
        assert!(present(s).is_some());
    }

    // Freeplay na ordem das semanas.
    let weeks = load_weeks(&root().join("preload/data/levels"));
    let mut list = discover_songs(&root().join("songs"));
    order_by_weeks(&mut list, &weeks);
    let names: Vec<_> = list.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["bopeebo", "spookeez", "south", "monster", "pico", "philly-nice", "blammed"]);
}

#[test]
fn week2_voices_decode_without_eos_flag() {
    use moonlua_engine::audio::decode_tolerant;
    let Some(p) = present("songs/spookeez/Voices-spooky.ogg") else { return };
    let d = decode_tolerant(&p).expect("Voices-spooky.ogg");
    let secs = d.duration().as_secs_f64();
    assert!(secs > 98.0, "duração {secs}");
}

#[test]
fn note_skin_v08_atlases() {
    use moonlua_engine::noteskin::NoteFrames;
    let Some(notes) = present("shared/images/notes.xml") else { return };
    let atlas = SparrowAtlas::from_file(notes).unwrap();
    assert!(NoteFrames::resolve_notes(&atlas).iter().all(Option::is_some));
    let Some(strums) = present("shared/images/noteStrumline.xml") else { return };
    let atlas = SparrowAtlas::from_file(strums).unwrap();
    for (stat, press, confirm, hold) in NoteFrames::resolve_strums(&atlas) {
        assert!(stat.is_some());
        assert_eq!((press.len(), confirm.len(), hold.len()), (4, 4, 4));
    }
    assert!(present("shared/images/NOTE_hold_assets.png").is_some());
}

#[test]
fn story_weeks_v08() {
    use moonlua_engine::story::load_story_weeks;
    let Some(levels) = present("preload/data/levels") else { return };
    let weeks = load_story_weeks(&levels);
    let ids: Vec<_> = weeks.iter().map(|w| w.id.as_str()).collect();
    assert!(ids.starts_with(&["week1"]) || ids.contains(&"week1"), "{ids:?}");
    for w in &weeks {
        assert!(!w.songs.is_empty() && !w.props.is_empty(), "{}", w.id);
        for p in &w.props {
            if present(&format!("preload/images/{}.xml", p.asset)).is_none() {
                continue;
            }
            let atlas = SparrowAtlas::from_file(root().join(format!("preload/images/{}.xml", p.asset))).unwrap();
            for a in &p.anims {
                assert!(!atlas.frames_with_prefix(&a.prefix).is_empty(), "{}: {}", p.asset, a.prefix);
            }
        }
    }
}

#[test]
fn mods_button_is_built_from_the_official_story_mode_letters() {
    use moonlua_engine::button_text::{build, read_png};
    let Some(png) = present("preload/images/mainmenu/storymode.png") else { return };
    let Some(xml) = present("preload/images/mainmenu/storymode.xml") else { return };
    let source = SparrowAtlas::from_file(xml).unwrap();
    let (sheet, atlas) = build(&read_png(&png).unwrap(), &source).expect("botão MODS");
    if let Some(out) = std::env::var_os("MOONLUA_DUMP_MODS_BUTTON") {
        let bytes: Vec<u8> = sheet.px.iter().flatten().copied().collect();
        std::fs::write(out, bytes).unwrap();
        eprintln!("{}x{}", sheet.w, sheet.h);
    }
    for (name, like) in [("mods idle", "storymode idle"), ("mods selected", "storymode selected")] {
        let (ours, theirs) = (atlas.frames_with_prefix(name), source.frames_with_prefix(like));
        assert_eq!(ours.len(), theirs.len(), "{name}: mesma animação");
        // Mesma altura (escala) do botão oficial e uma palavra de 4 letras de largura.
        let (a, b) = (&atlas.frames[ours[0]], &source.frames[theirs[0]]);
        assert_eq!(a.frame_height, b.frame_height);
        assert!((0.4..0.7).contains(&(a.frame_width / b.frame_width)), "{name}: {} / {}", a.frame_width, b.frame_width);
    }
}
