//! Overlay de mods no Select, na pasta de jogo de verdade (cwd): nomes com maiúsculas trocadas, atlas trocado só em
//! parte, semanas e charts da Psych, dificuldades especiais do V-Slice e `_merge/` em `data/players`. Os mods têm nomes
//! inventados: nada aqui depende de um mod específico. Um teste só para o que usa a cwd. Igual nos dois builds.

use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::mods::ModManager;
use moonlua_engine::play::{load_song_pick, PlayState};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::audio::SongAudio;
use moonlua_engine::select_adapter::catalog;
use moonlua_engine::select_adapter::scores::{custom_difficulty, resolve_play, song_pick, SaveScores};
use moonlua_engine::select_adapter::select_roots;
use moonlua_engine::select_adapter::vfs::{AtlasSource, Roots};
use moonlua_engine::settings::{SaveData, Settings};
use moonlua_engine::song::Difficulty;
use moonlua_engine::sparrow::SparrowAtlas;
use moonz_select::assets::AssetBank;
use moonz_select::engine::{SpriteFrame, Vfs};
use moonz_select::ids::{CharId, FontId, SoundId, TextureId};
use moonz_select::state::data::{Catalog, ScoreKey, ScoreStore, SongDef};

/// Só diz o que existe: cada textura carregada guarda o caminho.
struct PathVfs(Roots, Vec<PathBuf>);
impl Vfs for PathVfs {
    fn load_texture(&mut self, logical: &str) -> Option<TextureId> {
        self.1.push(self.0.image(logical)?);
        Some(TextureId(self.1.len() as u32))
    }
    fn load_frames(&mut self, _: &str, _: &str) -> Option<Box<[SpriteFrame]>> { None }
    fn load_font(&mut self, _: &str) -> Option<FontId> { None }
    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId> { self.0.sound(logical).map(|_| SoundId(1)) }
    fn release_texture(&mut self, _: TextureId) {}
    fn release_font(&mut self, _: FontId) {}
    fn placeholder_texture(&mut self) -> TextureId { TextureId(0) }
    fn default_font(&mut self) -> FontId { FontId(0) }
    fn texture_size(&self, _: TextureId) -> (f32, f32) { (300.0, 150.0) }
}

fn write(p: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    let p = p.as_ref();
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

/// Só o cabeçalho de um PNG: basta para o tamanho.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("moonlua-overlay-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("raiz");
    d
}

const XML: &str = r#"<TextureAtlas imagePath="x.png"><SubTexture name="idle0000" x="0" y="0" width="100" height="50"/></TextureAtlas>"#;

#[test]
fn overlay_prefers_the_mod_then_the_game_then_the_fallback() {
    let b = tmp("roots");
    let (hi, lo, game) = (b.join("mods/hi"), b.join("mods/lo"), b.join("assets"));
    let roots = Roots { mods: vec![hi.clone(), lo.clone()], deps: vec![], fallback: vec![game.clone(), game.join("preload")] };
    let g = |f: &str| game.join("preload/images").join(f);
    write(g("a/x.png"), png(100, 50));
    write(g("a/x.xml"), XML);
    let sheet = |r: &Roots| match r.atlas("a/x") {
        Some(AtlasSource::Sparrow(xml)) => r.sheet_image(&xml, &SparrowAtlas::from_file(&xml).unwrap(), "a/x"),
        other => panic!("{other:?}"),
    };
    assert_eq!(sheet(&roots), Some(g("a/x.png")), "sem mod, a detecção de sempre");

    // Mod só com o PNG recolore o atlas do jogo; pequeno demais para o XML (ou ilegível), fica o do jogo.
    for (body, wins) in [(png(100, 50), true), (png(99, 50), false), (b"lixo".to_vec(), false)] {
        write(lo.join("images/a/x.png"), body);
        assert_eq!(sheet(&roots), Some(if wins { lo.join("images/a/x.png") } else { g("a/x.png") }), "{wins}");
    }
    // Mod com o atlas inteiro usa a própria imagem, não a de um mod abaixo nem a do jogo.
    write(hi.join("images/a/x.xml"), XML);
    write(hi.join("images/a/x.png"), png(10, 10));
    assert_eq!(sheet(&roots), Some(hi.join("images/a/x.png")));
    // E os atlas de baixo continuam à mão para os rótulos que ele não tem.
    assert_eq!(roots.atlases("a/x"), [AtlasSource::Sparrow(hi.join("images/a/x.xml")), AtlasSource::Sparrow(g("a/x.xml"))]);

    // Maiúsculas trocadas: o mod vence o jogo, e o nome exato vence na mesma camada.
    write(g("b/icon.png"), png(1, 1));
    write(lo.join("images/B/Icon.PNG"), png(1, 1));
    assets::clear_listing_cache();
    assert_eq!(roots.image("b/icon"), Some(lo.join("images/B/Icon.PNG")));
    write(lo.join("images/b/icon.png"), png(1, 1));
    assets::clear_listing_cache();
    assert_eq!(roots.image("b/icon"), Some(lo.join("images/b/icon.png")));
    assert_eq!(roots.image("../assets/preload/images/b/ICON"), None, "sem sair da raiz na busca tolerante");
    let _ = std::fs::remove_dir_all(b);
}

fn vchart(diffs: &[(&str, u32)]) -> String {
    let notes: Vec<String> = diffs.iter().map(|(d, t)| format!(r#""{d}":[{{"t":{t},"d":0}}]"#)).collect();
    let speed: Vec<String> = diffs.iter().map(|(d, _)| format!(r#""{d}":1"#)).collect();
    format!(r#"{{"version":"2.0.0","scrollSpeed":{{{}}},"events":[],"notes":{{{}}}}}"#, speed.join(","), notes.join(","))
}

fn vmeta(title: &str, opponent: &str, diffs: &[&str]) -> String {
    format!(
        r#"{{"songName":"{title}","timeChanges":[{{"t":0,"bpm":120}}],"playData":{{"difficulties":{diffs:?},"stage":"mainStage",
        "characters":{{"player":"bf","girlfriend":"gf","opponent":"{opponent}"}},"ratings":{{"nightmare":9}}}}}}"#
    )
}

fn diffs<'a>(cat: &'a Catalog, s: &SongDef) -> Vec<(&'a str, &'a str)> {
    s.entries.iter().map(|e| (cat.variation_name(e.variation), cat.diff_name(e.diff))).collect()
}

#[test]
fn select_reads_what_psych_and_vslice_mods_bring() {
    let root = tmp("select");
    // SAFETY: o outro teste deste binário não lê o ambiente nem usa a cwd.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");

    // ---- jogo
    write("assets/preload/data/players/bf.json", r#"{"name":"BF","ownedChars":["bf"],"showUnownedChars":true,"charSelect":{"position":4}}"#);
    let s = "assets/preload/data/songs/night";
    write(format!("{s}/night-chart.json"), vchart(&[("easy", 100), ("normal", 200), ("hard", 300)]));
    // "erect" na metadata comum sem chart dela: não pode aparecer.
    write(format!("{s}/night-metadata.json"), vmeta("Night", "mom-car", &["easy", "normal", "hard", "erect"]));
    write("assets/songs/night/Inst.ogg", "x");
    write("assets/images/freeplay/icons/mompixel.png", "x");
    // ---- mod do V-Slice: variação com dificuldades próprias e um remendo no Boyfriend.
    let v = "mods/variado";
    write(format!("{v}/data/songs/night/night-chart-erect.json"), vchart(&[("erect", 400), ("nightmare", 500)]));
    write(format!("{v}/data/songs/night/night-metadata-erect.json"), vmeta("Night Erect", "mom", &["erect", "nightmare"]));
    write(format!("{v}/songs/night/Inst-erect.ogg"), "x");
    write(format!("{v}/_merge/data/players/bf.json"), r#"[{"op":"replace","path":"/name","value":"Remendado"}]"#);
    // ---- mod da Psych: pasta em kebab-case, semana, dificuldade extra e um .json que não é chart.
    let p = "mods/psicado";
    let chart = include_str!("fixtures/psych_chart.json");
    for f in ["big-fight.json", "big-fight-insane.json"] {
        write(format!("{p}/data/big-fight/{f}"), chart);
    }
    write(format!("{p}/data/big-fight/big-fight-dialogue.json"), r#"{"dialogue":[]}"#);
    write(format!("{p}/songs/big-fight/Inst.ogg"), "x");
    write(format!("{p}/weeks/w.json"), r#"{"songs":[["Big Fight","rival",[1,2,3]]],"storyName":"Rivals","weekName":"W","difficulties":"Normal, Insane"}"#);
    write(format!("{p}/images/icons/icon-rival.png"), "x");
    // Sem semana: título e oponente saem do chart; o ícone, do JSON do oponente.
    write(format!("{p}/data/solta/solta.json"), chart.replace("\"dad\",\n    \"gfVersion", "\"boss\",\n    \"gfVersion"));
    write(format!("{p}/songs/solta/Inst.ogg"), "x");
    write(format!("{p}/characters/boss.json"), r#"{"image":"characters/boss","healthicon":"rival","animations":[]}"#);
    assets::set_mods(ModManager::discover("."));

    let roots = select_roots();
    let mut vfs = PathVfs(roots.clone(), Vec::new());
    let mut bank = AssetBank::new(&mut vfs);
    let (cat, rep) = catalog::build(&mut bank, &mut vfs, &roots, &assets::songs_dir());
    let song = |k: &str| cat.songs.iter().find(|s| &*s.key == k).unwrap_or_else(|| panic!("sem {k}"));
    let icon = |s: &SongDef| {
        let f = bank.frames(s.icon)[0];
        (vfs.1.get((f.tex.0 as usize).wrapping_sub(1)).map(|p| p.file_name().unwrap().to_string_lossy().into_owned()), f.full)
    };
    assert_eq!(&*cat.chars[0].name, "Remendado");

    // ---- V-Slice
    let night = song("night");
    let common = [("default", "easy"), ("default", "normal"), ("default", "hard")];
    assert_eq!(diffs(&cat, night), [&common[..], &[("erect", "erect"), ("erect", "nightmare")]].concat());
    assert_eq!(cat.diff_names.iter().map(|d| &**d).collect::<Vec<_>>(), ["easy", "normal", "hard", "erect", "nightmare", "insane"]);
    assert_eq!((night.entries[4].stars, icon(night).0.as_deref()), (9, Some("mompixel.png")), "mom-car -> mom");

    // ---- Psych
    let fight = song("big-fight");
    assert_eq!((&*fight.title, &*fight.week_label), ("Big Fight", "Rivals"));
    assert_eq!(diffs(&cat, fight), [("default", "normal"), ("default", "insane")]);
    assert_eq!(fight.entries[0].bpm, 120.0);
    assert_eq!(icon(fight), (Some("icon-rival.png".into()), [150.0, 150.0]), "primeiro dos dois quadros");
    let solta = song("solta");
    assert_eq!((&*solta.title, icon(solta).0.as_deref()), ("Test Psych", Some("icon-rival.png")));

    // ---- a dificuldade especial chega ao chart, ao recorde e aos resultados, sem misturar com o Hard.
    let e = &night.entries[4];
    let mut pick = song_pick(&cat, &rep.players, e.variation, CharId(0));
    pick.difficulty = custom_difficulty(&cat, e.diff);
    let (key, d) = resolve_play(&cat, night.id, e.variation, e.diff).expect("jogável");
    assert_eq!((key.as_str(), d, pick.difficulty.as_deref()), ("night", Difficulty::Hard, Some("nightmare")));
    assert_eq!(custom_difficulty(&cat, night.entries[2].diff), None);
    let src = load_song_pick(&assets::find_song_dir(&assets::songs_dir(), &key), Some(d.as_str()), &pick);
    assert_eq!((src.chart.notes[0].time_ms, src.chart.variation.as_deref()), (500.0, Some("erect")));
    let scene = PlayScene::placeholder(&src.chart);
    let mut state = PlayState::from_parts(src, Some(d), &Settings::default(), scene, SongAudio::silent(1000.0)).with_pick(&pick);
    state.gameplay.stats.score = 777;
    assert_eq!(state.results_params(false).difficulty_id, "nightmare");
    let mut save = SaveData::default();
    assert!(state.save_score(&mut save));
    assert_eq!((save.song_score("night-erect", Difficulty::Hard), save.song_score_named("night-erect", "nightmare")), (0, 777));
    let mut scores = SaveScores::default();
    scores.rebuild(&cat, &save);
    let score = |i: usize| scores.get(ScoreKey { song: night.id, variation: night.entries[i].variation, diff: night.entries[i].diff }).map(|r| r.score);
    assert_eq!((score(4), score(3), score(2)), (Some(777), None, None));

    std::env::set_current_dir(std::env::temp_dir()).expect("cwd");
    let _ = std::fs::remove_dir_all(root);
}
