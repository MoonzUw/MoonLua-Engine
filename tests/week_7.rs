//! Semana 7 do pacote oficial em `dependencies/<nome>/`: Story e Freeplay (Guns incluída), cenário e elenco de cada
//! personagem nos três lugares, e a regra que faltava: escolher o Boyfriend abre a música comum, nunca o mix de outro
//! personagem (o NENEMIXES traz Guns e Darnell só da Nene). Um teste só: cwd, ambiente e mods são do processo. Igual
//! nos dois builds.
//!
//! No fim, com o `funkin.assets` real em `dependencies/`, abre as três músicas com cada personagem.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::audio::voice_groups;
use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore, LOGICAL_HD};
use moonlua_engine::mods::ModManager;
use moonlua_engine::play::{load_song_from, load_song_pick, SongSource};
use moonlua_engine::scene::{scene_names, PlayScene};
use moonlua_engine::select_adapter::catalog::{self, BuildReport};
use moonlua_engine::select_adapter::scores::song_pick;
use moonlua_engine::select_adapter::select_roots;
use moonlua_engine::select_adapter::vfs::Roots;
use moonlua_engine::settings::{ModPref, ModPrefs};
use moonlua_engine::song::{active_weeks, find_song, Difficulty};
use moonlua_engine::story::{active_story_weeks, story_run_for, WeekEntry};
use moonz_select::assets::AssetBank;
use moonz_select::engine::{SpriteFrame, Vfs};
use moonz_select::ids::{CharId, FontId, SoundId, TextureId};
use moonz_select::state::data::Catalog;

const SONGS: [&str; 3] = ["ugh", "guns", "stress"];

struct FakeVfs(Roots, u32);
impl Vfs for FakeVfs {
    fn load_texture(&mut self, _: &str) -> Option<TextureId> { None }
    fn load_frames(&mut self, _: &str, _: &str) -> Option<Box<[SpriteFrame]>> { None }
    fn load_font(&mut self, _: &str) -> Option<FontId> { None }
    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId> {
        self.0.sound(logical)?;
        self.1 += 1;
        Some(SoundId(self.1))
    }
    fn release_texture(&mut self, _: TextureId) {}
    fn release_font(&mut self, _: FontId) {}
    fn placeholder_texture(&mut self) -> TextureId { TextureId(0) }
    fn default_font(&mut self) -> FontId { FontId(0) }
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

#[test]
fn week_7_opens_with_the_chosen_character() {
    let repo = std::env::current_dir().expect("cwd");
    let root = std::env::temp_dir().join(format!("moonlua-week7-{}", std::process::id()));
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

fn stage(root: &str, name: &str, bf_x: i32) {
    let slot = |z: i32, x: i32| format!(r#"{{"zIndex":{z},"position":[{x},800]}}"#);
    write(
        &format!("{root}/data/stages/{name}.json"),
        &format!(
            r#"{{"cameraZoom":0.9,"directory":"week7","props":[{{"name":"frente","assetPath":"{name}-frente","position":[0,0],"zIndex":1000}},
            {{"name":"fundo","assetPath":"{name}-fundo","position":[0,0],"zIndex":10}}],"characters":{{"bf":{},"dad":{},"gf":{}}}}}"#,
            slot(102, bf_x), slot(101, 200), slot(100, 600)
        ),
    );
    for i in ["frente", "fundo"] {
        write(&format!("dependencies/funkin-assets/week7/images/{name}-{i}.png"), "x");
    }
}

fn synthetic() {
    let base = "assets/preload";
    write(&format!("{base}/data/levels/week1.json"), &level("W1", &["bopeebo"]));
    song(base, "assets", "bopeebo", "", 100, ["bf", "gf", "dad"], "comum", "funkin");
    write(&format!("{base}/data/players/bf.json"), r#"{"name":"BF","ownedChars":["bf","bf-holding-gf"],"showUnownedChars":true,"charSelect":{"position":4}}"#);
    write(&format!("{base}/data/players/pico.json"), r#"{"name":"Pico","ownedChars":["pico-playable"],"charSelect":{"position":3}}"#);

    // ---- mod no formato do NENEMIXES: Guns (semana 7) e Darnell (weekend 1) só com a variação da Nene.
    let m = "mods/mix";
    write(&format!("{m}/_polymod_meta.json"), r#"{"title":"M"}"#);
    write(&format!("{m}/data/players/nene.json"), r#"{"name":"N","ownedChars":["nene"],"charSelect":{"position":8}}"#);
    song(m, m, "guns", "nene", 5000, ["nene", "cass", "tankman"], "tankmanBattlefieldErect", "funkin");
    song(m, m, "darnell", "nene", 6000, ["nene", "cass", "darnell"], "phillyStreetsErect", "funkin");
    write(&format!("{m}/_merge/data/songs/guns/guns-metadata.json"), r#"[{"op":"add","path":"/playData/songVariations/-","value":"nene"}]"#);
    set_mods(&[("mix", true)]);

    // Sem o pacote só existe o mix da Nene. Era o que a tela abria para o Boyfriend: agora é só dela.
    assert!(play("bf", "guns", "hard").is_none());
    assert_eq!(cast(&play("nene", "guns", "hard").expect("nene"))[0], "nene");

    // ---- pacote: semana 7 (o weekend 1 tem teste próprio: `weekend_1.rs`).
    let (pack, data) = ("dependencies/funkin-assets", "dependencies/funkin-assets/preload");
    write(&format!("{data}/data/levels/week7.json"), &level("W7", &SONGS));
    for (id, t, bf, gf) in [("ugh", 1000, "bf", "gf-tankmen"), ("guns", 1001, "bf", "gf-tankmen"), ("stress", 1002, "bf-holding-gf", "pico-speaker")] {
        song(data, pack, id, "", t, [bf, gf, "tankman"], "tankmanBattlefield", "funkin");
        song(data, pack, id, "pico", t + 1000, ["pico-playable", "nene-tankmen", "tankman"], "tankmanBattlefieldErect", "funkin");
    }
    for c in ["bf", "bf-holding-gf", "pico-playable", "gf-tankmen", "nene-tankmen", "pico-speaker", "tankman", "darnell"] {
        character(data, c, "");
    }
    for c in ["nene", "cass"] {
        character(m, c, "");
    }
    stage(data, "tankmanBattlefield", 1000);
    stage(data, "tankmanBattlefieldErect", 1300);
    for (who, zoom, title) in [(m, 0.7, "DO MIX"), ("mods/outro", 0.5, "DO OUTRO")] {
        write(&format!("{who}/_merge/data/stages/tankmanBattlefield.json"), &format!(r#"[{{"op":"replace","path":"/cameraZoom","value":{zoom}}}]"#));
        write(&format!("{who}/_merge/data/levels/week7.json"), &format!(r#"[{{"op":"replace","path":"/name","value":"{title}"}}]"#));
    }

    // ---- Story e Freeplay.
    set_mods(&[("mix", true), ("outro", true)]);
    assert_eq!(week_ids(), ["week1", "week7"]);
    assert_eq!(week_songs("week7"), SONGS);
    let (cat, _) = select();
    assert_eq!(cat.songs.iter().map(|s| &*s.key).collect::<Vec<_>>(), ["bopeebo", "ugh", "guns", "stress", "darnell"]);

    // ---- quem foi escolhido decide variação, elenco, cenário e áudio, em qualquer dificuldade e ordem de mods.
    let bf = ["", "bf", "gf-tankmen", "tankman", "tankmanBattlefield"];
    for order in [["mix", "outro"], ["outro", "mix"]] {
        set_mods(&[(order[0], true), (order[1], true)]);
        for diff in ["easy", "normal", "hard"] {
            for id in ["ugh", "guns"] {
                let s = play("bf", id, diff).expect(id);
                assert_eq!(cast(&s), bf, "{id} {diff}");
                assert!(s.chart.player_voice.is_none() && s.audio_dir.ends_with(format!("{pack}/songs/{id}")), "{}", s.audio_dir.display());
            }
            assert_eq!(cast(&play("bf", "stress", diff).expect("stress"))[1..3], ["bf-holding-gf", "pico-speaker"]);
            let pico = play("pico", "guns", diff).expect("pico");
            assert_eq!(cast(&pico), ["pico", "pico-playable", "nene-tankmen", "tankman", "tankmanBattlefieldErect"]);
            let nene = play("nene", "guns", diff).expect("nene");
            assert_eq!(cast(&nene), ["nene", "nene", "cass", "tankman", "tankmanBattlefieldErect"]);
            assert!(nene.audio_dir.ends_with("mods/mix/songs/guns"));
        }
        assert_eq!(cast(&story("guns")), bf);
        // Darnell só existe como mix da Nene: ninguém mais cai nele.
        assert!(play("bf", "darnell", "hard").is_none() && play("pico", "darnell", "hard").is_none());
        assert_eq!(cast(&play("nene", "darnell", "hard").expect("nene"))[0], "nene");
        assert!(play("nene", "ugh", "hard").is_none(), "sem mix dela");
    }

    // ---- cena: cada um no lugar dele, no cenário da variação, com os remendos na ordem do menu de mods.
    for (order, zoom, title) in [(["mix", "outro"], 0.7, "DO MIX"), (["outro", "mix"], 0.5, "DO OUTRO")] {
        set_mods(&[(order[0], true), (order[1], true)]);
        assert_eq!(active_story_weeks()[1].name, title);
        for (ch, st, bf_x, z, who) in [
            ("bf", "tankmanBattlefield", 1000.0, zoom, ["gf-tankmen", "tankman", "bf"]),
            ("pico", "tankmanBattlefieldErect", 1300.0, 0.9, ["nene-tankmen", "tankman", "pico-playable"]),
        ] {
            let mut store = Store::default();
            let mut scene = PlayScene::load_with(&mut store, &play(ch, "guns", "hard").expect(ch).chart);
            assert_eq!((scene.stage.name.as_str(), scene.stage.data.default_zoom), (st, z));
            let q = drawn(&scene, &store);
            let (back, front) = (format!("{st}-fundo"), format!("{st}-frente"));
            assert_eq!(q.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), [&*back, who[0], who[1], who[2], &*front]);
            // Pés (idle 10×20) no ponto do cenário: espectador, oponente, jogador.
            assert_eq!([q[1].1, q[2].1, q[3].1], [[595.0, 780.0], [195.0, 780.0], [bf_x - 5.0, 780.0]]);
            scene.release(&mut store);
            assert!(store.live.is_empty());
        }
    }

    // ---- a música comum sem o hard e o mix com ele: a escolha "default" continua na comum.
    let n = r#"[{"t":1001,"d":0,"l":0}]"#;
    write(&format!("{data}/data/songs/guns/guns-chart.json"), &format!(r#"{{"notes":{{"easy":{n},"normal":{n}}},"events":[]}}"#));
    assert_eq!(cast(&play("bf", "guns", "hard").expect("bf")), bf);
    let dir = assets::find_song_dir(&assets::songs_dir(), "guns");
    let (chart, audio) = find_song(&dir, Some("hard"), Some("default")).expect("comum");
    assert!(chart.ends_with("guns-chart.json") && audio.ends_with(format!("{pack}/songs/guns")), "{}", chart.display());

    // ---- mod desligado no `mods.json`: some a Nene, e a semana 7 não muda.
    set_mods(&[("mix", false), ("outro", false)]);
    assert!(play("nene", "guns", "hard").is_none());
    assert_eq!(cast(&play("bf", "guns", "normal").expect("bf")), bf);
    assert!(!select().0.songs.iter().any(|s| &*s.key == "darnell"));
}

/// Com o pacote oficial ligado no projeto (`dependencies/<nome>`): elenco, cenário, imagens e vozes de verdade.
fn real_pack(repo: &Path) {
    std::env::set_current_dir(repo).expect("cwd");
    set_mods(&[("nenemixes", true)]);
    if !Path::new("assets").is_dir() || !active_weeks().iter().any(|w| w.id == "week7") {
        eprintln!("(pulado: a semana 7 não está em dependencies/)");
        return;
    }
    assert_eq!(week_songs("week7"), SONGS);
    for p in &active_story_weeks().iter().find(|w| w.id == "week7").expect("week7").props {
        assert!(assets::find_image(&p.asset).is_some(), "{}", p.asset);
    }
    let (common, erect) = ("tankmanBattlefield", "tankmanBattlefieldErect");
    for (id, bf, pico) in [
        ("ugh", ["", "bf", "gf-tankmen", "tankman", common], ["pico", "pico-playable", "nene-tankmen", "tankman", erect]),
        ("guns", ["", "bf", "gf-tankmen", "tankman", common], ["pico", "pico-playable", "nene-tankmen", "tankman", erect]),
        ("stress", ["", "bf-holding-gf", "pico-speaker", "tankman", common], ["pico", "pico-holding-nene", "otis-speaker", "tankman-bloody", erect]),
    ] {
        check_real(id, &story(id), bf);
        for diff in ["easy", "normal", "hard"] {
            check_real(id, &play("bf", id, diff).expect(id), bf);
            check_real(id, &play("pico", id, diff).expect(id), pico);
        }
    }
    if let Some(s) = play("neneplayer", "guns", "hard") {
        check_real("guns", &s, ["nene", "nene-playable", "cassandra-boom-week7", "tankman", erect]);
        eprintln!("(NENEMIXES conferido)");
    }
    eprintln!("(semana 7 real conferida)");
}

fn check_real(id: &str, src: &SongSource, want: [&str; 5]) {
    let (c, tag) = (&src.chart, format!("{id} ({})", want[1]));
    assert_eq!(cast(src), want, "{tag}");
    assert!(!c.notes.is_empty() && c.bpm > 0.0, "{tag}");
    let inst = c.variation.as_ref().map_or("Inst.ogg".into(), |v| format!("Inst-{v}.ogg"));
    assert!(src.audio_dir.join(&inst).is_file(), "{tag}: {inst}");
    // O primeiro grupo de vozes com algum arquivo é o que toca: tem que trazer os dois cantores.
    let groups = voice_groups(Some(want[1]), Some(want[3]), c.variation.as_deref());
    let has = |alts: &[String]| alts.iter().any(|f| src.audio_dir.join(f).is_file());
    let used = groups.iter().find(|g| g.iter().any(|(a, _)| has(a))).unwrap_or_else(|| panic!("{tag}: sem vozes"));
    assert!(used.len() == 2 && used.iter().all(|(a, _)| has(a)), "{tag}: falta uma voz em {used:?}");

    let mut store = Store::default();
    let mut s = PlayScene::load_with(&mut store, c);
    assert_eq!(s.stage.name, want[4], "{tag}: cenário trocado");
    let solid = s.stage.data.layers.iter().filter(|l| l.fallback.is_some()).count();
    assert_eq!(s.stage.loaded_textures() + solid, s.stage.data.layers.len(), "{tag}: camada sem imagem");
    let d = &s.stage.data;
    let gf = s.girlfriend.as_ref().unwrap_or_else(|| panic!("{tag}: sem espectador"));
    for (ch, name, p) in [(&s.boyfriend, want[1], d.boyfriend), (gf, want[2], d.girlfriend), (&s.opponent, want[3], d.opponent)] {
        assert!(ch.name == name && ch.has_sprite(), "{tag}: {} no lugar de {name}", ch.name);
        // Pés no ponto do cenário (menos os `offsets` globais do personagem).
        let (size, o) = (ch.size(), ch.data.global_offset);
        let feet = [ch.pos.x + size.x / 2.0 - o[0], ch.pos.y + size.y - o[1]];
        assert!((feet[0] - p[0]).abs() < 0.01 && (feet[1] - p[1]).abs() < 0.01, "{tag}: {name} em {feet:?}, não {p:?}");
    }
    let names: Vec<String> = drawn(&s, &store).into_iter().map(|(n, _)| n).collect();
    assert!(names.len() > 3, "{tag}: {names:?}");
    s.release(&mut store);
    assert!(store.live.is_empty(), "{tag}: textura sobrando");
}
