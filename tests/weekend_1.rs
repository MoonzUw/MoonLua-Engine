//! Weekend 1 do pacote oficial em `dependencies/<nome>/`: Story e Freeplay, o dono de cada música e mix (a comum é do
//! Pico, `bf` é do Boyfriend, `nene` é do mod), o enquadramento do Darnell, o que os cenários definem fora do JSON e a
//! ordem das notas em relação à barra de vida no `PlayState`. Um teste só: cwd, ambiente e mods são do processo. Igual
//! nos dois builds.
//!
//! No fim, com o `funkin.assets` real em `dependencies/`, abre as quatro músicas com cada personagem.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::audio::{voice_groups, SongAudio};
use moonlua_engine::chart::{Direction, Side};
use moonlua_engine::gfx::{Blend, Filter, FontId, GfxError, RenderCmd, RenderList, Tex, TexId, TextMetrics, TextureStore, LOGICAL_HD};
use moonlua_engine::mods::ModManager;
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{load_song_from, load_song_pick, PlayCtx, PlayFrame, PlayState, SongSource};
use moonlua_engine::render::{strum_x, NOTE_SIZE, STRUM_Y, VIRTUAL_H, VIRTUAL_W};
use moonlua_engine::rhythm::{Conductor, NoteState};
use moonlua_engine::scene::{scene_names, Focus, PlayScene};
use moonlua_engine::select_adapter::catalog::{self, BuildReport};
use moonlua_engine::select_adapter::scores::song_pick;
use moonlua_engine::select_adapter::select_roots;
use moonlua_engine::select_adapter::vfs::Roots;
use moonlua_engine::settings::{ModPref, ModPrefs, Settings};
use moonlua_engine::song::{active_weeks, Difficulty};
use moonlua_engine::sparrow::SparrowAtlas;
use moonlua_engine::story::{active_story_weeks, story_run_for, WeekEntry};
use moonz_select::assets::AssetBank;
use moonz_select::engine::{SpriteFrame, Vfs};
use moonz_select::ids::{CharId, FontId as SelectFont, SoundId, TextureId};
use moonz_select::state::data::Catalog;

const SONGS: [&str; 4] = ["darnell", "lit-up", "2hot", "blazin"];

struct FakeVfs(Roots, u32);
impl Vfs for FakeVfs {
    fn load_texture(&mut self, _: &str) -> Option<TextureId> { None }
    fn load_frames(&mut self, _: &str, _: &str) -> Option<Box<[SpriteFrame]>> { None }
    fn load_font(&mut self, _: &str) -> Option<SelectFont> { None }
    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId> {
        self.0.sound(logical)?;
        self.1 += 1;
        Some(SoundId(self.1))
    }
    fn release_texture(&mut self, _: TextureId) {}
    fn release_font(&mut self, _: SelectFont) {}
    fn placeholder_texture(&mut self) -> TextureId { TextureId(0) }
    fn default_font(&mut self) -> SelectFont { SelectFont(0) }
    fn texture_size(&self, _: TextureId) -> (f32, f32) { (8.0, 8.0) }
}

/// Guarda de onde veio cada textura e com que filtro; acusa liberação dupla.
#[derive(Default)]
struct Store {
    loaded: Vec<(PathBuf, Filter)>,
    live: HashSet<u32>,
}
impl Store {
    fn stem(&self, id: TexId) -> String {
        self.loaded[id.0 as usize - 1].0.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}
impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, f: Filter) -> Result<Tex, GfxError> {
        if !path.is_file() {
            return Err(GfxError::Size { w: 0, h: 0, reason: "ausente" });
        }
        self.loaded.push((path.to_path_buf(), f));
        self.live.insert(self.loaded.len() as u32);
        Ok(Tex { id: TexId(self.loaded.len() as u32), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w: 0, h: 0, reason: "não usado" })
    }
    fn release(&mut self, id: TexId) {
        assert!(self.live.remove(&id.0), "textura devolvida duas vezes");
    }
}

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn level(name: &str, songs: &[&str]) -> String {
    let props = r#"[{"assetPath": "storymenu/props/x", "animations": [{"name": "idle", "prefix": "idle"}]}]"#;
    format!(r#"{{"name": "{name}", "titleAsset": "storymenu/titles/x", "songs": {songs:?}, "props": {props}}}"#)
}

/// Chart (uma nota em `t`) + metadata + `Inst` da variação (`""` = comum), num pacote ou mod.
fn song(data: &str, audio: &str, id: &str, var: &str, t: u32, chars: [&str; 3], stage: &str, style: &str) {
    let [p, g, o] = chars;
    let dash = if var.is_empty() { String::new() } else { format!("-{var}") };
    let n = format!(r#"[{{"t":{t},"d":0,"l":400}}]"#);
    write(&format!("{data}/data/songs/{id}/{id}-chart{dash}.json"), &format!(r#"{{"notes":{{"easy":{n},"normal":{n},"hard":{n}}},"events":[]}}"#));
    write(
        &format!("{data}/data/songs/{id}/{id}-metadata{dash}.json"),
        &format!(
            r#"{{"songName":"{id}","playData":{{"difficulties":["easy","normal","hard"],"songVariations":[],"stage":"{stage}","noteStyle":"{style}",
            "characters":{{"player":"{p}","girlfriend":"{g}","opponent":"{o}"}},"ratings":{{"hard":3}}}},"timeChanges":[{{"t":0,"bpm":100}}]}}"#
        ),
    );
    write(&format!("{audio}/songs/{id}/Inst{dash}.ogg"), "x");
}

/// Personagem Sparrow. O primeiro quadro do atlas (`aaa`) é maior que o idle: não pode servir de medida.
fn character(root: &str, name: &str, extra: &str) {
    write(
        &format!("{root}/data/characters/{name}.json"),
        &format!(r#"{{"assetPath":"characters/{name}","animations":[{{"name":"singLEFT","prefix":"aaa","offsets":[4,2]}},{{"name":"idle","prefix":"idle"}}]{extra}}}"#),
    );
    write(&format!("{root}/images/characters/{name}.png"), "x");
    write(
        &format!("{root}/images/characters/{name}.xml"),
        r#"<TextureAtlas><SubTexture name="aaa0000" x="0" y="0" width="50" height="60"/><SubTexture name="idle0000" x="0" y="0" width="10" height="20"/></TextureAtlas>"#,
    );
}

fn set_mods(order: &[(&str, bool)]) {
    let mut m = ModManager::discover(".");
    m.apply_prefs(&ModPrefs { mods: order.iter().map(|(id, enabled)| ModPref { id: format!("mods/{id}"), enabled: *enabled }).collect() });
    assets::set_mods(m);
}

fn select() -> (Catalog, BuildReport) {
    let roots = select_roots();
    let mut vfs = FakeVfs(roots.clone(), 0);
    let mut bank = AssetBank::new(&mut vfs);
    catalog::build(&mut bank, &mut vfs, &roots, &assets::songs_dir())
}

/// Texturas do mundo na ordem em que aparecem, com o canto do quad.
fn drawn(scene: &PlayScene, store: &Store) -> Vec<(String, [f32; 2])> {
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    scene.render_world(&mut out);
    assert_eq!((out.legacy_count(), out.skipped()), (0, 0));
    out.cmds()
        .iter()
        .filter_map(|c| match c {
            RenderCmd::Quad { tex, pos, .. } if *tex != TexId::WHITE => {
                let min = |k: usize| pos.iter().map(|p| p[k]).fold(f32::MAX, f32::min);
                Some((store.stem(*tex), [min(0), min(1)]))
            }
            _ => None,
        })
        .collect()
}

/// O que o Freeplay entrega ao gameplay quando `ch` escolhe `song` em `diff`. `None` = ele não vê a música.
fn play(ch: &str, song: &str, diff: &str) -> Option<SongSource> {
    let (cat, rep) = select();
    let i = cat.chars.iter().position(|c| &*c.key == ch)?;
    let s = cat.songs.iter().find(|s| &*s.key == song)?;
    let e = s.entries.iter().find(|e| cat.chars[i].can_play(e.players_mask) && cat.diff_name(e.diff) == diff)?;
    let pick = song_pick(&cat, &rep.players, e.variation, CharId(i as _));
    Some(load_song_pick(&assets::find_song_dir(&assets::songs_dir(), song), Some(diff), &pick))
}

fn story(song: &str) -> SongSource {
    load_song_from(&assets::find_song_dir(&assets::songs_dir(), song), Some("hard"))
}

/// `(variação, jogador, espectador, oponente, cenário)` que o gameplay vai montar.
fn cast(s: &SongSource) -> [String; 5] {
    let (p1, p2, gf, stage) = scene_names(&s.chart);
    [s.chart.variation.clone().unwrap_or_default(), p1, gf, p2, stage]
}

fn week_ids() -> Vec<String> {
    active_story_weeks().into_iter().map(|w| w.id).collect()
}

fn week_songs(week: &str) -> Vec<String> {
    let entries: Vec<WeekEntry> = active_story_weeks().into_iter().map(|w| WeekEntry::new(w, &assets::songs_dir())).collect();
    let run = story_run_for(&entries, week, Difficulty::Hard).unwrap_or_else(|| panic!("{week} trancada"));
    run.songs.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect()
}

/// Caixa (x mínimo, x máximo) na tela das texturas chamadas `tex`, com a câmera atual da cena.
fn on_screen(scene: &PlayScene, store: &Store, tex: TexId) -> [f32; 2] {
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    scene.render_world(&mut out);
    let view = scene.camera.view();
    let mut x = [f32::MAX, f32::MIN];
    for c in out.cmds() {
        if let RenderCmd::Quad { tex: t, pos, .. } = c {
            if *t == tex {
                for p in pos {
                    let p = view.apply(*p, LOGICAL_HD);
                    x = [x[0].min(p[0]), x[1].max(p[0])];
                }
            }
        }
    }
    assert!(x[0] < x[1], "{} não foi desenhado", store.stem(tex));
    x
}

/// Câmera já no alvo que a cena pede em `ms`.
fn settle(scene: &mut PlayScene, src: &SongSource, ms: f64) {
    scene.update(1.0 / 60.0, ms, &Conductor::new(&src.chart), &src.chart, false, false);
    scene.camera.snap();
}

fn close(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01
}

#[test]
fn weekend_1_opens_with_the_chosen_character() {
    let repo = std::env::current_dir().expect("cwd");
    let root = std::env::temp_dir().join(format!("moonlua-weekend1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: único teste deste binário; nenhuma outra thread lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");
    synthetic();
    real_pack(&repo);
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}

const PACK: &str = "dependencies/funkin-assets";
const DATA: &str = "dependencies/funkin-assets/preload";

fn stage(name: &str, props: &[(&str, &str, i32)]) {
    let mut p: Vec<String> = props
        .iter()
        .map(|(n, asset, z)| format!(r#"{{"name":"{n}","assetPath":"{asset}","position":[0,0],"zIndex":{z},"scale":[1,1]}}"#))
        .collect();
    p.push(r#"{"name":"frente","assetPath":"frente","position":[0,0],"zIndex":690}"#.into());
    write(
        &format!("{DATA}/data/stages/{name}.json"),
        &format!(
            r#"{{"cameraZoom":0.5,"directory":"weekend1","props":[{}],"characters":{{
            "bf":{{"zIndex":400,"position":[2000,1200],"cameraOffsets":[-350,-100]}},
            "dad":{{"zIndex":350,"position":[900,1300],"cameraOffsets":[500,-100]}},
            "gf":{{"zIndex":300,"position":[1400,1100],"cameraOffsets":[0,20]}}}}}}"#,
            p.join(",")
        ),
    );
    for (_, asset, _) in props.iter().chain(&[("", "frente", 0)]).filter(|p| !p.1.starts_with('#')) {
        write(&format!("{PACK}/weekend1/images/{asset}.png"), "x");
    }
}

fn synthetic() {
    let base = "assets/preload";
    write(&format!("{base}/data/levels/week1.json"), &level("W1", &["bopeebo"]));
    song(base, "assets", "bopeebo", "", 100, ["bf", "gf", "dad"], "comum", "funkin");
    write(&format!("{base}/data/players/bf.json"), r#"{"name":"BF","ownedChars":["bf"],"showUnownedChars":true,"charSelect":{"position":4}}"#);
    write(&format!("{base}/data/players/pico.json"), r#"{"name":"Pico","ownedChars":["pico-playable","pico-blazin"],"charSelect":{"position":3}}"#);

    write(&format!("{DATA}/data/levels/weekend1.json"), &level("WE1", &SONGS));
    write(&format!("{DATA}/data/levels/week7.json"), &level("W7", &["ugh"]));
    song(DATA, PACK, "ugh", "", 1, ["bf", "gf", "dad"], "comum", "funkin");
    for (i, id) in SONGS[..3].iter().enumerate() {
        song(DATA, PACK, id, "", 5000 + i as u32, ["pico-playable", "nene", "darnell"], "phillyStreets", "funkin");
    }
    song(DATA, PACK, "blazin", "", 5003, ["pico-blazin", "nene", "darnell-blazin"], "phillyBlazin", "funkin");
    for id in ["darnell", "lit-up"] {
        song(DATA, PACK, id, "bf", 6000, ["bf", "gf", "darnell"], "phillyStreetsErect", "funkin");
    }
    for c in ["bf", "gf", "dad", "pico-playable", "pico-blazin", "nene", "darnell", "darnell-blazin"] {
        character(DATA, c, "");
    }
    stage("phillyStreets", &[("solid", "#8E9191", 0), ("phillySkyline", "linha", 20), ("luz", "luz", 50), ("luz_lightmap", "brilho", 50)]);
    stage("phillyStreetsErect", &[("grey1", "cinza1", 91), ("grey2", "cinza2", 91)]);
    stage("phillyBlazin", &[("skyAdditive", "ceu-claro", 11), ("lightning", "raio", 20), ("foregroundMultiply", "rua", 31), ("additionalLighten", "#FFFFFF", 40)]);
    for sky in ["phillyStreets/phillySkybox", "phillyStreets/erect/phillySkybox", "phillyBlazin/skyBlur"] {
        write(&format!("{PACK}/weekend1/images/{sky}.png"), "x");
    }

    // ---- mod no formato do NENEMIXES, e outro que remenda a semana e o cenário.
    let m = "mods/mix";
    write(&format!("{m}/_polymod_meta.json"), r#"{"title":"M"}"#);
    write(&format!("{m}/data/players/nene.json"), r#"{"name":"N","ownedChars":["nene-playable"],"charSelect":{"position":8}}"#);
    song(m, m, "darnell", "nene", 7000, ["nene-playable", "cass", "darnell"], "phillyStreetsErect", "funkin");
    character(m, "nene-playable", "");
    character(m, "cass", "");
    for (who, name, alpha) in [(m, "DO MIX", 0.25), ("mods/outro", "DO OUTRO", 0.75)] {
        write(&format!("{who}/_merge/data/levels/weekend1.json"), &format!(r#"[{{"op":"replace","path":"/name","value":"{name}"}}]"#));
        write(&format!("{who}/_merge/data/stages/phillyStreets.json"), &format!(r#"[{{"op":"add","path":"/props/3/alpha","value":{alpha}}}]"#));
    }

    // ---- registro, na ordem das semanas.
    set_mods(&[("mix", true), ("outro", true)]);
    assert_eq!(week_ids(), ["week1", "week7", "weekend1"]);
    assert_eq!(week_songs("weekend1"), SONGS);
    let (cat, _) = select();
    assert_eq!(cat.songs.iter().map(|s| &*s.key).collect::<Vec<_>>(), ["bopeebo", "ugh", "darnell", "lit-up", "2hot", "blazin"]);

    // ---- cada um só com o que é dele, em qualquer dificuldade e ordem de mods.
    for order in [["mix", "outro"], ["outro", "mix"]] {
        set_mods(&[(order[0], true), (order[1], true)]);
        for diff in ["easy", "normal", "hard"] {
            for id in &SONGS[..3] {
                let common = ["", "pico-playable", "nene", "darnell", "phillyStreets"];
                assert_eq!(cast(&play("pico", id, diff).expect(id)), common, "{id} {diff}");
                assert_eq!(cast(&story(id)), common, "{id} no Story");
            }
            assert_eq!(cast(&play("pico", "blazin", diff).expect("blazin")), ["", "pico-blazin", "nene", "darnell-blazin", "phillyBlazin"]);
            for id in ["darnell", "lit-up"] {
                let s = play("bf", id, diff).expect(id);
                assert_eq!(cast(&s), ["bf", "bf", "gf", "darnell", "phillyStreetsErect"], "{id} {diff}");
                assert!(s.chart.player_voice.is_none() && s.audio_dir.ends_with(format!("{PACK}/songs/{id}")));
            }
            assert!(play("bf", "2hot", diff).is_none() && play("bf", "blazin", diff).is_none(), "só do Pico");
            assert_eq!(cast(&play("nene", "darnell", diff).expect("nene")), ["nene", "nene-playable", "cass", "darnell", "phillyStreetsErect"]);
            assert!(play("nene", "lit-up", diff).is_none());
        }
    }
    // Uma semana comum continua do Boyfriend.
    assert_eq!(cast(&play("bf", "ugh", "hard").expect("ugh"))[1], "bf");

    // ---- `_merge/` na ordem do menu, por cima do que a engine ajusta no cenário.
    for (order, name, alpha) in [(["mix", "outro"], "DO MIX", 0.25), (["outro", "mix"], "DO OUTRO", 0.75)] {
        set_mods(&[(order[0], true), (order[1], true)]);
        assert_eq!(active_story_weeks()[2].name, name);
        let mut store = Store::default();
        let mut s = PlayScene::load_with(&mut store, &story("darnell").chart);
        let l = &s.stage.data.layers[s.stage.layer_index("luz_lightmap").expect("brilho")];
        assert_eq!((l.blend, l.alpha), (Blend::Additive, alpha));
        s.release(&mut store);
    }
    set_mods(&[("mix", false), ("outro", false)]);
    assert!(play("nene", "darnell", "hard").is_none());

    stages();
    darnell_framing();
    notes_and_health_bar();
}

fn stages() {
    let mut store = Store::default();
    let layer = |s: &PlayScene, n: &str| s.stage.data.layers[s.stage.layer_index(n).unwrap_or_else(|| panic!("{n}"))].clone();

    let mut s = PlayScene::load_with(&mut store, &story("darnell").chart);
    let names: Vec<String> = drawn(&s, &store).into_iter().map(|(n, _)| n).collect();
    // Céu em ladrilhos de 64 px até 2922 px, atrás do resto; personagens por `zIndex`.
    let sky = names.iter().filter(|n| *n == "phillySkybox").count();
    assert_eq!(sky, 46);
    assert_eq!(names[sky..], ["linha", "luz", "brilho", "nene", "darnell", "pico-playable", "frente"]);
    assert_eq!((layer(&s, "luz").blend, layer(&s, "luz").alpha), (Blend::Alpha, 1.0));
    assert_eq!((layer(&s, "luz_lightmap").blend, layer(&s, "luz_lightmap").alpha), (Blend::Additive, 0.6));
    s.release(&mut store);

    let mut s = PlayScene::load_with(&mut store, &play("bf", "darnell", "hard").expect("bf").chart);
    assert_eq!((layer(&s, "grey1").blend, layer(&s, "grey2").blend), (Blend::Additive, Blend::Multiply));
    s.release(&mut store);

    // Blazin': os clarões (um deles branco, do tamanho da tela) apagados.
    let src = story("blazin");
    let mut s = PlayScene::load_with(&mut store, &src.chart);
    let names: Vec<String> = drawn(&s, &store).into_iter().map(|(n, _)| n).filter(|n| n != "skyBlur").collect();
    assert_eq!(names, ["nene", "darnell-blazin", "pico-blazin", "frente"]);
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    s.render_world(&mut out);
    // Riscos de chuva também são quads brancos, mas finos.
    let covers = |p: &[[f32; 2]; 4]| (p[2][0] - p[0][0]).abs() > 400.0 && (p[2][1] - p[0][1]).abs() > 400.0;
    assert!(!out.cmds().iter().any(|c| matches!(c, RenderCmd::Quad { tex: TexId::WHITE, pos, .. } if covers(pos))), "clarão branco aceso");
    assert!(out.cmds().iter().any(|c| matches!(c, RenderCmd::Quad { tex: TexId::WHITE, .. })), "sem chuva");
    // Sem `FocusCamera`: câmera parada no espectador, também depois de reiniciar.
    let want = s.focus_point(Focus::Girlfriend) + macroquad::prelude::vec2(50.0, -90.0);
    assert_eq!(s.camera.pos, want);
    settle(&mut s, &src, 9000.0);
    assert_eq!(s.camera.pos, want);
    s.reset();
    assert_eq!(s.camera.pos, want);
    s.release(&mut store);
    assert!(store.live.is_empty());
}

fn darnell_framing() {
    // Alvo em texto (Lit Up), deslocamento lateral do evento e ponto fixo (-1).
    let mut src = story("lit-up");
    let ev = |t: f64, v: &str| moonlua_engine::chart::SongEvent { time_ms: t, kind: "FocusCamera".into(), value: serde_json::from_str(v).expect("json") };
    src.chart.events = vec![
        ev(0.0, r#"{"char":1}"#),
        ev(1000.0, r#"{"char":"0","x":"0","y":"0"}"#),
        ev(2000.0, r#"{"char":"1","x":"-100","y":"0"}"#),
        ev(3000.0, r#"{"char":2,"x":100,"y":105}"#),
        ev(4000.0, r#"{"char":-1,"x":700,"y":300}"#),
        ev(5000.0, r#"1"#),
    ];
    let mut store = Store::default();
    let mut s = PlayScene::load_with(&mut store, &src.chart);
    // Pés em (900, 1300), idle 10×20, `cameraOffsets` do cenário (500, -100).
    let darnell = [900.0 + 500.0, 1290.0 - 100.0];
    assert!(close(s.camera.pos.into(), darnell));
    for (ms, focus, at) in [
        (500.0, Focus::Opponent, darnell),
        (1500.0, Focus::Player, [2000.0 - 350.0, 1190.0 - 100.0]),
        (2500.0, Focus::Opponent, [darnell[0] - 100.0, darnell[1]]),
        (3500.0, Focus::Girlfriend, [1400.0 + 100.0, 1090.0 + 20.0 + 105.0]),
        (4500.0, Focus::Opponent, [700.0, 300.0]),
        (5500.0, Focus::Opponent, darnell),
    ] {
        settle(&mut s, &src, ms);
        assert!(s.focus == focus && close(s.camera.pos.into(), at), "{ms}: {:?} em {:?}, não {at:?}", s.focus, s.camera.pos);
    }
    s.release(&mut store);
}

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.5
    }
}

/// A ordem do HUD, como no V-Slice: barra de vida, ícones e placar, depois receptoras e notas. E o sustain segurado
/// não passa da receptora.
fn notes_and_health_bar() {
    const XML: &str = r#"<TextureAtlas><SubTexture name="noteLeft0001" x="0" y="0" width="154" height="157"/>
      <SubTexture name="noteDown0001" x="0" y="0" width="157" height="154"/><SubTexture name="noteUp0001" x="0" y="0" width="157" height="154"/>
      <SubTexture name="noteRight0001" x="0" y="0" width="154" height="157"/></TextureAtlas>"#;
    let (head, hold) = (Tex { id: TexId(9001), w: 157.0, h: 157.0 }, Tex { id: TexId(9002), w: 800.0, h: 200.0 });
    let skin = NoteSkin2D::from_parts(Some((SparrowAtlas::parse(XML).expect("xml"), head)), None, None, Some(hold));
    let player_x = strum_x(Side::Player, Direction::Left);
    for (id, downscroll, middlescroll) in
        ["darnell", "blazin"].into_iter().flat_map(|s| [(s, false, false), (s, true, false), (s, false, true), (s, true, true)])
    {
        let tag = format!("{id} down={downscroll} middle={middlescroll}");
        let settings = Settings { downscroll, middlescroll, ..Settings::default() };
        let src = story(id);
        let t = src.chart.notes[0].time_ms;
        let mut store = Store::default();
        let scene = PlayScene::load_with(&mut store, &src.chart);
        let audio = SongAudio::silent(src.chart.end_ms() + 2000.0);
        let mut state = PlayState::from_parts(src, Some(Difficulty::Hard), &settings, scene, audio);
        let ctx = PlayCtx { skin: &skin, settings: &settings, story: None, fps: 60, show_debug: false };
        let mut out = RenderList::default();
        // Quads de uma textura do HUD: `(índice na lista, x do centro, y mínimo, y máximo)`.
        let quads = |out: &RenderList, tex: TexId| -> Vec<(usize, f32, f32, f32)> {
            let span = |p: &[[f32; 2]; 4], k: usize| p.iter().fold((f32::MAX, f32::MIN), |a, v| (a.0.min(v[k]), a.1.max(v[k])));
            let hit = |(i, c): (usize, &RenderCmd)| match c {
                RenderCmd::Quad { tex: q, pos, .. } if *q == tex => {
                    let (x, y) = (span(pos, 0), span(pos, 1));
                    Some((i, (x.0 + x.1) / 2.0, y.0, y.1))
                }
                _ => None,
            };
            out.cmds().iter().enumerate().filter_map(hit).collect()
        };

        // Nota passando na altura da barra: desenhada depois, a barra, os ícones e o placar não a escondem.
        let bar_y = VIRTUAL_H * if downscroll { 0.11 } else { 0.89 };
        let strum_y = if downscroll { VIRTUAL_H - STRUM_Y } else { STRUM_Y };
        let mut frame = PlayFrame { speed: 1.0, ..Default::default() };
        let probe = {
            frame.song_ms = t - 100.0;
            out.begin(LOGICAL_HD);
            state.render(&mut out, &Mono, &frame, &ctx);
            let n = quads(&out, head.id)[0];
            ((n.2 + n.3) / 2.0 - strum_y).abs() / 100.0 // px por ms
        };
        frame.song_ms = t - ((bar_y - strum_y).abs() / probe) as f64;
        out.begin(LOGICAL_HD);
        state.render(&mut out, &Mono, &frame, &ctx);
        let notes = quads(&out, head.id);
        let bar = quads(&out, TexId::WHITE).into_iter().find(|q| (q.3 - q.2 - 26.0).abs() < 0.01 && (q.1 - VIRTUAL_W / 2.0).abs() < 0.01).expect("barra").0;
        assert!(notes.iter().any(|n| n.2 < bar_y && bar_y < n.3), "{tag}: {notes:?}");
        assert!(notes.iter().chain(&quads(&out, hold.id)).all(|n| n.0 > bar), "{tag}: a barra esconde a nota");
        let last_world = out.cmds().iter().rposition(|c| matches!(c, RenderCmd::Quad { tex, .. } if tex.0 < 9000 && *tex != TexId::WHITE && store.stem(*tex) == "frente"));
        assert!(last_world.is_some_and(|w| w < notes[0].0), "{tag}: cenário por cima das notas");
        assert!(out.cmds()[bar..].iter().any(|c| matches!(c, RenderCmd::Text { .. })), "{tag}: placar antes da barra");

        // Faixas do jogador: no meio em Blazin' (e no middlescroll), à direita no resto.
        let centered = middlescroll || id == "blazin";
        assert_eq!((notes[0].1 - player_x).abs() > NOTE_SIZE, centered, "{tag}: x = {}", notes[0].1);

        // Sustain segurado: nada antes da receptora, e a cabeça some.
        state.gameplay.notes[0].state = NoteState::Holding;
        frame.song_ms = t + 200.0;
        out.begin(LOGICAL_HD);
        state.render(&mut out, &Mono, &frame, &ctx);
        let trail = quads(&out, hold.id);
        assert!(!trail.is_empty() && quads(&out, head.id).is_empty(), "{tag}");
        let clipped = |q: &(usize, f32, f32, f32)| if downscroll { q.3 <= strum_y + 0.01 } else { q.2 >= strum_y - 0.01 };
        assert!(trail.iter().all(clipped), "{tag}: {trail:?} passa da receptora em {strum_y}");
        state.release(&mut store);
        assert!(store.live.is_empty(), "{tag}");
    }
}

/// Com o pacote oficial ligado no projeto (`dependencies/<nome>`): elenco, cenário, imagens, vozes e câmera de verdade.
fn real_pack(repo: &Path) {
    std::env::set_current_dir(repo).expect("cwd");
    set_mods(&[("nenemixes", true)]);
    if !Path::new("assets").is_dir() || !active_weeks().iter().any(|w| w.id == "weekend1") {
        eprintln!("(pulado: o weekend 1 não está em dependencies/)");
        return;
    }
    assert_eq!(week_songs("weekend1"), SONGS);
    for p in &active_story_weeks().iter().find(|w| w.id == "weekend1").expect("weekend1").props {
        assert!(assets::find_image(&p.asset).is_some(), "{}", p.asset);
    }
    for id in SONGS {
        let want = match id {
            "blazin" => ["", "pico-blazin", "nene", "darnell-blazin", "phillyBlazin"],
            _ => ["", "pico-playable", "nene", "darnell", "phillyStreets"],
        };
        check_real(id, &story(id), want);
        for diff in ["easy", "normal", "hard"] {
            check_real(id, &play("pico", id, diff).expect(id), want);
            match play("bf", id, diff) {
                Some(s) => check_real(id, &s, ["bf", "bf", "gf", "darnell", "phillyStreetsErect"]),
                None => assert!(matches!(id, "2hot" | "blazin"), "{id}"),
            }
        }
    }
    if let Some(s) = play("neneplayer", "darnell", "hard") {
        check_real("darnell", &s, ["nene", "nene-playable", "cassandra-boom", "darnell", "phillyStreetsErect"]);
        eprintln!("(NENEMIXES conferido)");
    }
    // Lit Up grava quase todos os alvos como texto: a câmera tem que voltar ao Darnell no terceiro evento.
    let lit = story("lit-up");
    assert_eq!(lit.chart.events.iter().filter(|e| e.focus_target().is_some()).count(), 28);
    assert_eq!([0.0, 6000.0, 11000.0].map(|t| PlayScene::camera_focus_at(&lit.chart, t)), [Focus::Opponent, Focus::Player, Focus::Opponent]);
    eprintln!("(weekend 1 real conferido)");
}

fn check_real(id: &str, src: &SongSource, want: [&str; 5]) {
    let (c, tag) = (&src.chart, format!("{id} ({})", want[1]));
    assert_eq!(cast(src), want, "{tag}");
    assert!(!c.notes.is_empty() && c.bpm > 0.0, "{tag}");
    let inst = c.variation.as_ref().map_or("Inst.ogg".into(), |v| format!("Inst-{v}.ogg"));
    assert!(src.audio_dir.join(&inst).is_file(), "{tag}: {inst}");
    if id != "blazin" {
        // (Blazin' é instrumental.)
        let groups = voice_groups(Some(want[1]), Some(want[3]), c.variation.as_deref());
        let has = |alts: &[String]| alts.iter().any(|f| src.audio_dir.join(f).is_file());
        let used = groups.iter().find(|g| g.iter().any(|(a, _)| has(a))).unwrap_or_else(|| panic!("{tag}: sem vozes"));
        assert!(used.len() == 2 && used.iter().all(|(a, _)| has(a)), "{tag}: falta uma voz em {used:?}");
    }

    let mut store = Store::default();
    let mut s = PlayScene::load_with(&mut store, c);
    assert_eq!(s.stage.name, want[4], "{tag}: cenário trocado");
    assert!(s.stage.data.layers.iter().any(|l| l.tile_w > 0.0 || l.motion.repeat[0]), "{tag}: sem céu");
    let solid = s.stage.data.layers.iter().filter(|l| l.fallback.is_some()).count();
    assert_eq!(s.stage.loaded_textures() + solid, s.stage.data.layers.len(), "{tag}: camada sem imagem");
    let d = &s.stage.data;
    let gf = s.girlfriend.as_ref().unwrap_or_else(|| panic!("{tag}: sem espectador"));
    for (ch, name, p) in [(&s.boyfriend, want[1], d.boyfriend), (gf, want[2], d.girlfriend), (&s.opponent, want[3], d.opponent)] {
        assert!(ch.name == name && ch.has_sprite(), "{tag}: {} no lugar de {name}", ch.name);
        // Pés no ponto do cenário (menos os `offsets` globais do personagem).
        let (size, o) = (ch.size(), ch.data.global_offset);
        let feet = [ch.pos.x + size.x / 2.0 - o[0], ch.pos.y + size.y - o[1]];
        assert!(close(feet, p), "{tag}: {name} em {feet:?}, não {p:?}");
    }

    // Darnell no quadro, na horizontal, com a câmera nele (em Blazin', parada): inteiro no idle; cantando, o braço pode
    // passar um pouco da borda (14 px no `singLEFT`, pela geometria do próprio JSON).
    let sheet = |name: &str| {
        let dir = if name == "darnell" { "darnell" } else { "darnellBlazin" };
        let i = store.loaded.iter().position(|(p, _)| p.parent().is_some_and(|d| d.ends_with(format!("characters/{dir}"))));
        TexId(i.expect("folha do Darnell") as u32 + 1)
    };
    let tex = sheet(want[3]);
    settle(&mut s, src, 1.0);
    let poses = [None, Some(Direction::Left), Some(Direction::Down), Some(Direction::Up), Some(Direction::Right)];
    for pose in poses {
        if let Some(d) = pose {
            s.opponent.sing(d, false);
        }
        let x = on_screen(&s, &store, tex);
        eprintln!("[quadro] {tag} {}: x {:.0}..{:.0}", s.opponent.current_anim(), x[0], x[1]);
        let seen = (x[1].min(VIRTUAL_W) - x[0].max(0.0)) / (x[1] - x[0]);
        assert!(seen >= if pose.is_none() { 1.0 } else { 0.9 }, "{tag}: {} fora do quadro ({x:?})", s.opponent.current_anim());
    }
    s.release(&mut store);
    assert!(store.live.is_empty(), "{tag}: textura sobrando");
}
