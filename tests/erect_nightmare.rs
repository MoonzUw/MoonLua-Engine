//! Erect e Nightmare numa pasta de jogo de verdade (cwd): descoberta por variação, por chart comum e por arquivo da Psych;
//! o que toca quando falta chart, Inst ou cenário; recordes separados; e o visual declarado do cenário. Os mods têm nomes
//! inventados. Um teste só: a cwd é do processo.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::audio::SongAudio;
use moonlua_engine::gfx::{Blend, Filter, GfxError, Tex, TexId, TextureStore};
use moonlua_engine::mods::ModManager;
use moonlua_engine::play::{load_audio, load_song_pick, PlayState, SongPick, SongSource};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::select_adapter::scores::SaveScores;
use moonlua_engine::select_adapter::vfs::Roots;
use moonlua_engine::select_adapter::{catalog, select_roots};
use moonlua_engine::settings::{PlayDetails, SaveData, Settings};
use moonlua_engine::song::Difficulty;
use moonlua_engine::stage::Stage;
use moonz_select::assets::AssetBank;
use moonz_select::engine::{SpriteFrame, Vfs};
use moonz_select::ids::{FontId, SoundId, TextureId};
use moonz_select::state::data::{Catalog, ScoreKey, ScoreStore, SongDef};

struct PathVfs(Roots);
impl Vfs for PathVfs {
    fn load_texture(&mut self, _: &str) -> Option<TextureId> { None }
    fn load_frames(&mut self, _: &str, _: &str) -> Option<Box<[SpriteFrame]>> { None }
    fn load_font(&mut self, _: &str) -> Option<FontId> { None }
    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId> { self.0.sound(logical).map(|_| SoundId(1)) }
    fn release_texture(&mut self, _: TextureId) {}
    fn release_font(&mut self, _: FontId) {}
    fn placeholder_texture(&mut self) -> TextureId { TextureId(0) }
    fn default_font(&mut self) -> FontId { FontId(0) }
    fn texture_size(&self, _: TextureId) -> (f32, f32) { (300.0, 150.0) }
}

#[derive(Default)]
struct Store(HashMap<u32, ()>, u32);
impl TextureStore for Store {
    fn load_image(&mut self, _: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.1 += 1;
        self.0.insert(self.1, ());
        Ok(Tex { id: TexId(self.1), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w, h, reason: "não usado" })
    }
    fn release(&mut self, id: TexId) {
        assert!(self.0.remove(&id.0).is_some());
    }
}

fn write(p: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    let p = p.as_ref();
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

/// Uma nota por dificuldade; o tempo dela diz qual tocou.
fn vchart(diffs: &[(&str, u32)]) -> String {
    let notes: Vec<String> = diffs.iter().map(|(d, t)| format!(r#""{d}":[{{"t":{t},"d":0}}]"#)).collect();
    format!(r#"{{"version":"2.0.0","scrollSpeed":{{"default":1}},"events":[],"notes":{{{}}}}}"#, notes.join(","))
}

/// `chars` = o miolo de `characters`; `play` = o resto de `playData`.
fn vmeta(diffs: &[&str], chars: &str, play: &str) -> String {
    format!(
        r#"{{"songName":"S","timeChanges":[{{"t":0,"bpm":120}}],"playData":{{"difficulties":{diffs:?},"characters":{{{chars}}}{play}}}}}"#
    )
}

const WHO: &str = r#""player":"bf","girlfriend":"gf","opponent":"rival""#;

fn diffs<'a>(cat: &'a Catalog, s: &SongDef) -> Vec<(&'a str, &'a str)> {
    s.entries.iter().map(|e| (cat.variation_name(e.variation), cat.diff_name(e.diff))).collect()
}

fn pick(variation: &str, difficulty: Option<&str>) -> SongPick {
    SongPick { variation: Some(variation.into()), difficulty: difficulty.map(str::to_owned), ..Default::default() }
}

fn dir(song: &str) -> PathBuf {
    assets::find_song_dir(&assets::songs_dir(), song)
}

/// Carrega como o Select: a dificuldade especial vai no `pick` e a clássica fica em Hard.
fn load(song: &str, variation: &str, difficulty: &str) -> SongSource {
    let special = Difficulty::parse(difficulty).is_none().then_some(difficulty);
    load_song_pick(&dir(song), Some(special.map_or(difficulty, |_| "hard")), &pick(variation, special))
}

/// `(tempo da nota, dificuldade que tocou, variação)`.
fn played(s: &SongSource) -> (f64, Option<&str>, Option<&str>) {
    (s.chart.notes[0].time_ms, s.chart.files.difficulty.as_deref(), s.chart.variation.as_deref())
}

#[test]
fn erect_and_nightmare_from_the_catalog_to_the_record() {
    let root = std::env::temp_dir().join(format!("moonlua-erectnm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: teste único deste binário.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");

    write("assets/preload/data/players/bf.json", r#"{"name":"BF","ownedChars":["bf"],"showUnownedChars":true,"charSelect":{"position":4}}"#);
    let classic = [("easy", 1), ("normal", 2), ("hard", 3)];
    let names = ["easy", "normal", "hard"];
    let song = |base: &str, id: &str, var: &str, chart: &str, meta: &str| {
        let v = if var.is_empty() { String::new() } else { format!("-{var}") };
        write(format!("{base}/data/songs/{id}/{id}-chart{v}.json"), chart);
        write(format!("{base}/data/songs/{id}/{id}-metadata{v}.json"), meta);
    };
    let common = |id: &str| {
        song("assets/preload", id, "", &vchart(&classic), &vmeta(&names, WHO, r#","stage":"plaza","noteStyle":"pixel""#));
        write(format!("assets/songs/{id}/Inst.ogg"), "x");
    };
    for id in ["so-classica", "completa", "sem-audio", "inst-comum", "incompleta", "escondida"] {
        common(id);
    }
    let m = "mods/inventado";
    let both = vchart(&[("nightmare", 50), ("erect", 40)]);
    // Áudio com outro nome, dito pela metadata.
    song(m, "completa", "erect", &both, &vmeta(&["nightmare", "erect"], &format!(r#"{WHO},"instrumental":"turbo""#), r#","stage":"plazaErect""#));
    write(format!("{m}/songs/completa/Inst-turbo.ogg"), "x");
    // Variação sem o Inst dela, e uma que diz usar o comum.
    song(m, "sem-audio", "erect", &both, &vmeta(&["erect", "nightmare"], WHO, ""));
    song(m, "inst-comum", "erect", &both, &vmeta(&["erect", "nightmare"], &format!(r#"{WHO},"instrumental":"""#), ""));
    // Metadata magra, cenário que não existe e Nightmare prometido sem chart.
    song(m, "incompleta", "erect", &vchart(&[("erect", 40)]), &vmeta(&["erect", "nightmare"], "", r#","stage":"naoExiste""#));
    write(format!("{m}/songs/incompleta/Inst-erect.ogg"), "x");
    // O chart comum traz Erect, e a metadata esqueceu.
    song(m, "escondida", "", &vchart(&[("erect", 40), ("easy", 1), ("normal", 2), ("hard", 3)]), &vmeta(&names, WHO, ""));
    // Psych: dificuldade em arquivo próprio, com áudio próprio.
    let psych = include_str!("fixtures/psych_chart.json");
    for f in ["luta.json", "luta-nightmare.json", "luta-erect.json"] {
        write(format!("{m}/data/luta/{f}"), psych);
    }
    write(format!("{m}/songs/luta/Inst.ogg"), "x");
    write(format!("{m}/songs/luta/Inst-erect.ogg"), "x");

    // ---- cenários: o do mod só diz a mistura e a cor no script, e herda o zoom.
    let prop = |n: &str, z: i32| {
        write(format!("assets/images/{n}.png"), "x");
        format!(r#"{{"name":"{n}","assetPath":"{n}","zIndex":{z},"position":[0,0]}}"#)
    };
    write("assets/data/stages/plaza.json", format!(r#"{{"version":"1.0.0","name":"p","cameraZoom":0.7,"props":[{}]}}"#, prop("chao", 1)));
    let props = [prop("chaoErect", 1), prop("veu", 9)].join(",");
    write(format!("{m}/data/stages/plazaErect.json"), format!(r#"{{"version":"1.0.0","name":"pe","props":[{props}]}}"#));
    write(
        format!("{m}/scripts/stages/plazaErect.hxc"),
        "class P extends Stage {\n function new() { super('plazaErect'); }\n function buildStage() {\n super.buildStage();\n \
         getNamedProp('veu').blend = 0;\n getNamedProp('veu').alpha = 0.35;\n if (x) { getNamedProp('chaoErect').alpha = 0; }\n }\n \
         function onUpdate(e) { getNamedProp('chaoErect').alpha = 0.1; }\n}\n",
    );
    assets::set_mods(ModManager::discover("."));

    // ---- Freeplay
    let roots = select_roots();
    let mut vfs = PathVfs(roots.clone());
    let mut bank = AssetBank::new(&mut vfs);
    let (cat, _) = catalog::build(&mut bank, &mut vfs, &roots, &assets::songs_dir());
    let get = |k: &str| cat.songs.iter().find(|s| &*s.key == k).unwrap_or_else(|| panic!("sem {k}"));
    let base = names.map(|d| ("default", d)).to_vec();
    let with = |extra: &[(&'static str, &'static str)]| [&base[..], extra].concat();
    assert_eq!(diffs(&cat, get("so-classica")), base);
    assert_eq!(diffs(&cat, get("completa")), with(&[("erect", "erect"), ("erect", "nightmare")]));
    assert_eq!(diffs(&cat, get("sem-audio")), base, "sem o Inst dela não entra");
    assert_eq!(diffs(&cat, get("inst-comum")), with(&[("erect", "erect"), ("erect", "nightmare")]));
    assert_eq!(diffs(&cat, get("incompleta")), with(&[("erect", "erect")]), "Nightmare sem chart não entra");
    assert_eq!(diffs(&cat, get("escondida")), with(&[("default", "erect")]));
    assert_eq!(diffs(&cat, get("luta")), [("default", "normal"), ("default", "erect"), ("default", "nightmare")]);
    assert_eq!(cat.diff_names.iter().map(|d| &**d).collect::<Vec<_>>(), ["easy", "normal", "hard", "erect", "nightmare"]);

    // ---- charts: o pedido, e o que toca quando ele falta
    assert_eq!(played(&load("so-classica", "default", "hard")), (3.0, Some("hard"), None));
    let full = load("completa", "erect", "nightmare");
    assert_eq!(played(&full), (50.0, Some("nightmare"), Some("erect")));
    assert_eq!(played(&load("completa", "erect", "erect")), (40.0, Some("erect"), Some("erect")));
    assert_eq!(played(&load("incompleta", "erect", "nightmare")), (40.0, Some("erect"), Some("erect")), "o mais parecido");
    for (id, var) in [("so-classica", "erect"), ("so-classica", "default"), ("sem-audio", "erect")] {
        assert_eq!(played(&load(id, var, "nightmare")), (3.0, Some("hard"), None), "{id} {var}: a música comum inteira");
    }
    // Chart da variação ilegível: a comum toca.
    let broken = format!("{m}/data/songs/inst-comum/inst-comum-chart-erect.json");
    write(&broken, "{lixo");
    assert_eq!(played(&load("inst-comum", "erect", "erect")), (3.0, Some("hard"), None));
    write(&broken, &both);

    // ---- a variação herda da música comum o que não diz
    let thin = load("incompleta", "erect", "erect").chart;
    assert_eq!((thin.player1.as_deref(), thin.player2.as_deref(), thin.gf.as_deref()), (Some("bf"), Some("rival"), Some("gf")));
    assert_eq!((thin.stage.as_deref(), thin.note_style.as_deref()), (Some("plaza"), Some("pixel")));
    assert_eq!(full.chart.stage.as_deref(), Some("plazaErect"), "o que existe fica");

    // ---- áudio: os arquivos não são ogg, então o aviso diz qual foi escolhido
    let inst = |s: &SongSource| {
        let a = load_audio(&s.chart, &s.audio_dir);
        a.warnings().iter().find_map(|w| Some(w.split("/Inst").nth(1)?.split(".ogg").next()?.to_owned())).unwrap_or_default()
    };
    assert_eq!(inst(&full), "-turbo");
    assert_eq!(inst(&load("inst-comum", "erect", "erect")), "");
    assert_eq!(inst(&load("so-classica", "default", "hard")), "");
    assert_eq!(inst(&load("luta", "default", "nightmare")), "-erect", "Psych: Nightmare usa a música do Erect");
    assert_eq!(inst(&load("luta", "default", "normal")), "");

    // ---- recordes: música, variação e dificuldade à parte; o fallback não conta como o que foi pedido
    let mut save = SaveData::default();
    let mut finish = |id: &str, var: &str, diff: &str, score: i64, misses: u32| {
        let special = Difficulty::parse(diff).is_none().then_some(diff);
        let src = load(id, var, diff);
        let scene = PlayScene::placeholder(&src.chart);
        let asked = Difficulty::parse(diff).unwrap_or(Difficulty::Hard);
        let mut s = PlayState::from_parts(src, Some(asked), &Settings::default(), scene, SongAudio::silent(1000.0)).with_pick(&pick(var, special));
        s.gameplay.stats.register_hit(moonlua_engine::rhythm::Judgement::Sick);
        (0..misses).for_each(|_| s.gameplay.stats.register_miss());
        s.gameplay.stats.score = score;
        s.save_score(&mut save)
    };
    assert!(finish("completa", "erect", "nightmare", 900, 1));
    assert!(finish("completa", "erect", "erect", 700, 3));
    assert!(finish("completa", "default", "hard", 500, 0));
    assert!(!finish("completa", "erect", "nightmare", 800, 0), "pior: fica o recorde com os erros dele");
    assert!(finish("so-classica", "erect", "nightmare", 300, 0));
    let of = |id: &str, d: &str| (save.song_score_named(id, d), save.song_details(id, d));
    let row = |score, accuracy, misses| (score, Some(PlayDetails { accuracy, misses }));
    assert_eq!(of("completa-erect", "nightmare"), row(900, 50.0, 1));
    assert_eq!(of("completa-erect", "erect"), row(700, 25.0, 3));
    assert_eq!(of("completa", "hard"), row(500, 100.0, 0));
    assert_eq!(of("completa-erect", "hard"), (0, None));
    assert_eq!((of("so-classica", "hard"), of("so-classica", "nightmare")), (row(300, 100.0, 0), (0, None)));
    let mut scores = SaveScores::default();
    scores.rebuild(&cat, &save);
    let shown = |i: usize| {
        let (s, e) = (get("completa"), &get("completa").entries[i]);
        scores.get(ScoreKey { song: s.id, variation: e.variation, diff: e.diff }).map(|r| (r.score, r.completion))
    };
    assert_eq!([shown(1), shown(2), shown(3), shown(4)], [None, Some((500, 1.0)), Some((700, 0.25)), Some((900, 0.5))]);

    // ---- cenário
    let mut store = Store::default();
    let mut stage = Stage::load_with(&mut store, "plazaErect");
    let layer = |n: &str| stage.data.layers.iter().find(|l| l.name == n).expect("camada");
    assert_eq!(stage.data.default_zoom, 0.7, "zoom herdado");
    assert_eq!((layer("veu").blend, layer("veu").alpha), (Blend::Additive, 0.35));
    assert_eq!(layer("chaoErect").alpha, 1.0, "condição e onUpdate não valem");
    assert_eq!(stage.loaded_textures(), 2);
    stage.release(&mut store);
    let mut plain = Stage::load_with(&mut store, "plaza");
    assert_eq!((plain.data.default_zoom, plain.data.camera_filter), (0.7, None));
    plain.release(&mut store);
    assert!(store.0.is_empty());

    std::env::set_current_dir(std::env::temp_dir()).expect("cwd");
    let _ = std::fs::remove_dir_all(root);
}
