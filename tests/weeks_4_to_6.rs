//! Semanas 4, 5 e 6 do pacote oficial em `dependencies/<nome>/`: registro no Story e no Freeplay (o Tutorial, a 7 e o weekend 1 têm testes próprios),
//! prioridade do `mods.json`, `_merge/` de semana, metadata e cenário, escolha de personagem/mix, os três lugares do
//! cenário e as setas da música. Um teste só: cwd, ambiente e mods são do processo. Igual nos dois builds.
//!
//! No fim, com o `funkin.assets` real ligado em `dependencies/`, abre as nove músicas e os mixes delas.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::audio::voice_groups;
use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore, LOGICAL_HD};
use moonlua_engine::mods::ModManager;
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{load_song_from, load_song_pick, SongSource};
use moonlua_engine::scene::{scene_names, PlayScene};
use moonlua_engine::select_adapter::catalog::{self, BuildReport};
use moonlua_engine::select_adapter::scores::song_pick;
use moonlua_engine::select_adapter::select_roots;
use moonlua_engine::select_adapter::vfs::Roots;
use moonlua_engine::settings::{ModPref, ModPrefs};
use moonlua_engine::song::{active_weeks, discover_songs_with_mods, order_by_weeks, Difficulty};
use moonlua_engine::story::{active_story_weeks, story_run_for, WeekEntry};
use moonz_select::assets::AssetBank;
use moonz_select::engine::{SpriteFrame, Vfs};
use moonz_select::ids::{CharId, FontId, SoundId, TextureId};
use moonz_select::state::data::Catalog;

const SONGS: [(&str, [&str; 3]); 3] = [
    ("week4", ["satin-panties", "high", "milf"]),
    ("week5", ["cocoa", "eggnog", "winter-horrorland"]),
    ("week6", ["senpai", "roses", "thorns"]),
];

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

/// O que o Freeplay entrega ao gameplay quando `ch` escolhe `song` no hard. `None` = ele não vê a música.
fn play(ch: &str, song: &str) -> Option<SongSource> {
    let (cat, rep) = select();
    let i = cat.chars.iter().position(|c| &*c.key == ch)?;
    let s = cat.songs.iter().find(|s| &*s.key == song)?;
    let e = s.entries.iter().find(|e| cat.chars[i].can_play(e.players_mask) && cat.diff_name(e.diff) == "hard")?;
    let pick = song_pick(&cat, &rep.players, e.variation, CharId(i as _));
    Some(load_song_pick(&assets::find_song_dir(&assets::songs_dir(), song), Some("hard"), &pick))
}

fn common(song: &str) -> SongSource {
    load_song_from(&assets::find_song_dir(&assets::songs_dir(), song), Some("hard"))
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

fn week_ids() -> Vec<String> {
    active_story_weeks().into_iter().map(|w| w.id).collect()
}

#[test]
fn weeks_4_5_and_6_reach_story_freeplay_and_gameplay() {
    let repo = std::env::current_dir().expect("cwd");
    let root = std::env::temp_dir().join(format!("moonlua-weeks-{}", std::process::id()));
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

fn synthetic() {
    // ---- jogo: só a semana 1, como no projeto.
    let base = "assets/preload";
    write(&format!("{base}/data/levels/week1.json"), &level("W1", &["bopeebo"]));
    song(base, "assets", "bopeebo", "", 100, ["bf", "gf", "dad"], "comum", "funkin");
    write(&format!("{base}/data/players/bf.json"), r#"{"name":"BF","ownedChars":["bf","bf-car"],"showUnownedChars":true,"charSelect":{"position":4}}"#);
    write(&format!("{base}/data/players/pico.json"), r#"{"name":"Pico","ownedChars":["pico"],"charSelect":{"position":3}}"#);
    for c in ["bf", "gf", "dad", "pico"] {
        character(base, c, "");
    }

    // Sem o pacote: nada de semana trancada.
    set_mods(&[]);
    assert_eq!(week_ids(), ["week1"]);

    // ---- pacote completo: também tem semanas que ainda não são expostas.
    let (pack, data) = ("dependencies/funkin-assets", "dependencies/funkin-assets/preload");
    for (week, songs) in SONGS {
        write(&format!("{data}/data/levels/{week}.json"), &level(week, &songs));
        for (i, s) in songs.iter().enumerate() {
            song(data, pack, s, "", 1000 + i as u32, ["bf-car", "gf", "mom"], "limo", if week == "week6" { "pixel" } else { "funkin" });
        }
    }
    for (week, s) in [("week1", "bopeebo"), ("sserafim", "spaghetti")] {
        write(&format!("{data}/data/levels/{week}.json"), &level("DO PACOTE", &[s]));
        song(data, pack, s, "", 9000, ["bf", "gf", "dad"], "limo", "funkin");
    }
    // Mix oficial de uma semana antiga: fica de fora junto com ela.
    song(data, pack, "bopeebo", "pico", 9100, ["pico", "gf", "dad"], "limo", "funkin");
    character(data, "bf-car", r#","offsets":[3,5]"#);
    character(data, "mom", r#","scale":2,"offsets":[1,0]"#);
    let slot = |z: i32, x: i32, y: i32, extra: &str| format!(r#"{{"zIndex":{z},"position":[{x},{y}]{extra}}}"#);
    write(
        &format!("{data}/data/stages/limo.json"),
        &format!(
            r#"{{"cameraZoom":0.9,"directory":"week4","props":[{},{},{},{},{}],"characters":{{"bf":{},"dad":{},"gf":{}}}}}"#,
            r#"{"name":"frente","assetPath":"frente","position":[0,0],"zIndex":500}"#,
            r#"{"name":"entre","assetPath":"entre","position":[0,0],"zIndex":210}"#,
            r#"{"name":"limusine","assetPath":"limusine","position":[0,0],"zIndex":150}"#,
            r#"{"name":"falta","assetPath":"nao-existe","position":[0,0],"zIndex":20}"#,
            r#"{"name":"ceu","assetPath":"ceu","position":[0,0],"zIndex":10,"isPixel":true}"#,
            slot(300, 900, 800, ""),
            slot(200, 300, 800, r#","scale":1.5,"alpha":0.5"#),
            slot(100, 600, 700, ""),
        ),
    );
    for i in ["frente", "entre", "limusine", "ceu", "weeb/setas", "weeb/pontas"] {
        write(&format!("{pack}/week4/images/{i}.png"), "x");
    }
    write(&format!("{pack}/week4/images/weeb/setas.xml"),
        r#"<TextureAtlas><SubTexture name="n0001" x="0" y="0" width="17" height="17"/></TextureAtlas>"#);
    let dirs = ["left", "down", "up", "right"];
    let keys = |suffix: &[&str]| {
        dirs.iter().flat_map(|d| suffix.iter().map(move |s| format!(r#""{d}{s}":{{"prefix":"n"}}"#))).collect::<Vec<_>>().join(",")
    };
    write(&format!("{data}/data/notestyles/pixel.json"), &format!(
        r#"{{"fallback":"funkin","assets":{{"note":{{"assetPath":"week4:weeb/setas","scale":6,"isPixel":true,"data":{{{}}}}},
        "noteStrumline":{{"assetPath":"week4:weeb/setas","scale":6,"isPixel":true,"data":{{{}}}}},
        "holdNote":{{"assetPath":"week4:weeb/pontas","scale":6,"isPixel":true,"offsets":[2,1]}}}}}}"#,
        keys(&[""]), keys(&["Static", "Press", "Confirm", "ConfirmHold"])
    ));

    // ---- dois mods: o mix (só a variação) e remendos concorrentes.
    let m = "mods/mix";
    write(&format!("{m}/_polymod_meta.json"), r#"{"title":"M"}"#);
    write(&format!("{m}/data/players/nene.json"), r#"{"name":"N","ownedChars":["nene","nene-car"],"charSelect":{"position":8}}"#);
    character(m, "nene-car", r#","flipX":true"#);
    song(m, m, "high", "nene", 5000, ["nene-car", "gf", "mom"], "limoErect", "funkin");
    for (who, name, zoom, song_name) in [(m, "DO MIX", 0.7, "MIX"), ("mods/outro", "DO OUTRO", 0.5, "OUTRO")] {
        write(&format!("{who}/_merge/data/levels/week4.json"), &format!(r#"[{{"op":"replace","path":"/name","value":"{name}"}}]"#));
        write(&format!("{who}/_merge/data/stages/limo.json"), &format!(r#"[{{"op":"replace","path":"/cameraZoom","value":{zoom}}}]"#));
        write(&format!("{who}/_merge/data/songs/milf/milf-metadata.json"), &format!(r#"[{{"op":"replace","path":"/songName","value":"{song_name}"}}]"#));
    }

    // ---- registro: 4, 5 e 6, na ordem, no Story e no Freeplay. Nada mais do pacote.
    set_mods(&[("mix", true), ("outro", true)]);
    assert_eq!(week_ids(), ["week1", "week4", "week5", "week6"]);
    let weeks = active_story_weeks();
    assert_eq!(weeks[0].name, "W1", "a semana de `assets/` vence a do pacote");
    let entries: Vec<WeekEntry> = weeks.into_iter().map(|w| WeekEntry::new(w, &assets::songs_dir())).collect();
    for (week, songs) in SONGS {
        let run = story_run_for(&entries, week, Difficulty::Hard).unwrap_or_else(|| panic!("{week} trancada"));
        let names: Vec<_> = run.songs.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
        assert_eq!(names, songs, "{week}");
    }
    let mut list = discover_songs_with_mods(&assets::songs_dir());
    order_by_weeks(&mut list, &active_weeks());
    let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
    let all: Vec<&str> = std::iter::once("bopeebo").chain(SONGS.iter().flat_map(|(_, s)| *s)).collect();
    assert_eq!(names, all);
    let (cat, _) = select();
    assert_eq!(cat.songs.iter().map(|s| &*s.key).collect::<Vec<_>>(), all, "Freeplay do Select");
    assert!(!assets::find_song_dir(&assets::songs_dir(), "spaghetti").exists());
    assert!(assets::find_asset("data/songs/spaghetti/spaghetti-chart.json").is_none());
    assert!(assets::find_asset("data/levels/sserafim.json").is_none());
    // As semanas 1 a 3 do pacote também trazem Erect/Nightmare e os mixes; a música comum continua a de `assets/`.
    assert!(cat.songs[0].entries.iter().any(|e| cat.variation_name(e.variation) == "default"), "semana 1 sem a música comum");

    // ---- prioridade do menu de mods: semana, metadata e cenário seguem a mesma ordem.
    for (order, name, zoom, title) in [(["mix", "outro"], "DO MIX", 0.7, "MIX"), (["outro", "mix"], "DO OUTRO", 0.5, "OUTRO")] {
        set_mods(&[(order[0], true), (order[1], true)]);
        assert_eq!(active_story_weeks()[1].name, name);
        let src = common("milf");
        assert_eq!(src.chart.name, title);
        let mut store = Store::default();
        let mut scene = PlayScene::load_with(&mut store, &src.chart);
        assert_eq!(scene.stage.data.default_zoom, zoom);
        scene.release(&mut store);
    }
    set_mods(&[("mix", true), ("outro", false)]);

    // ---- personagem e variação: a Nene leva o mix; BF e Story ficam com a música do pacote.
    let who = |s: &SongSource| (s.chart.notes[0].time_ms, s.chart.player1.clone().unwrap_or_default(), s.chart.variation.clone());
    let nene = play("nene", "high").expect("nene em high");
    assert_eq!(who(&nene), (5000.0, "nene-car".into(), Some("nene".into())));
    assert!(nene.audio_dir.ends_with("mods/mix/songs/high"));
    let bf = play("bf", "high").expect("bf em high");
    assert_eq!(who(&bf), (1001.0, "bf-car".into(), None));
    assert!(bf.audio_dir.ends_with("funkin-assets/songs/high"), "{}", bf.audio_dir.display());
    assert_eq!(who(&common("high")), who(&bf));
    assert!(play("nene", "cocoa").is_none(), "sem mix dela");

    // ---- cena: cada lugar com o personagem e os ajustes dele, na ordem do `zIndex`.
    let mut store = Store::default();
    let mut scene = PlayScene::load_with(&mut store, &nene.chart);
    let gf = scene.girlfriend.as_ref().expect("gf");
    assert_eq!([scene.boyfriend.name.as_str(), gf.name.as_str(), scene.opponent.name.as_str()], ["nene-car", "gf", "mom"]);
    assert_eq!([scene.boyfriend.data.scale, gf.data.scale, scene.opponent.data.scale], [1.0, 1.0, 3.0]);
    assert_eq!([scene.boyfriend.alpha, gf.alpha, scene.opponent.alpha], [1.0, 1.0, 0.5]);
    let q = drawn(&scene, &store);
    let order: Vec<&str> = q.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(order, ["ceu", "gf", "limusine", "mom", "entre", "nene-car", "frente"]);
    // Pés no ponto do cenário, medidos pelo idle (10×20) e não pelo primeiro quadro do atlas (50×60).
    assert_eq!(q[5].1, [900.0 - 5.0, 800.0 - 20.0]);
    // Oponente: escala 2·1.5; os `offsets` globais entram na posição e, com a escala, no desenho (como no v0.8).
    assert_eq!(q[3].1, [300.0 - 15.0 + 1.0 + 3.0, 800.0 - 60.0]);
    // Cantar mexe só em quem canta, com o offset da animação na escala dele.
    scene.opponent.sing(moonlua_engine::chart::Direction::Left, false);
    let q2 = drawn(&scene, &store);
    assert_eq!(q2[3].1, [q[3].1[0] - 4.0 * 3.0, q[3].1[1] - 2.0 * 3.0]);
    assert_eq!((&q2[1], &q2[5]), (&q[1], &q[5]));
    assert_eq!((scene.boyfriend.current_anim(), scene.opponent.current_anim()), ("idle", "singLEFT"));
    let filter = |s: &Store, n: &str| s.loaded.iter().find(|(p, _)| p.file_stem().is_some_and(|f| f == n)).map(|l| l.1);
    assert_eq!((filter(&store, "ceu"), filter(&store, "limusine")), (Some(Filter::Nearest), Some(Filter::Linear)));
    assert!(scene.note_skin.is_none(), "estilo comum");
    scene.release(&mut store);
    assert!(store.live.is_empty());

    // ---- setas da semana 6: só naquela música, e devolvidas com a cena.
    let shared = NoteSkin2D::fallback();
    let mut scene = PlayScene::load_with(&mut store, &common("senpai").chart);
    let skin = scene.skin_or(&shared);
    let dir = moonlua_engine::chart::Direction::Up;
    assert!(skin.has_note(dir) && skin.has_strum(dir) && skin.has_hold(dir) && !shared.has_note(dir));
    assert_eq!(filter(&store, "pontas"), Some(Filter::Nearest));
    scene.release(&mut store);
    assert!(store.live.is_empty() && !scene.skin_or(&shared).has_note(dir));

    // ---- o que falta mesmo cai no substituto: sem as setas do estilo, as comuns; o resto da cena continua.
    std::fs::remove_file(format!("{pack}/week4/images/weeb/setas.png")).expect("rm");
    let mut scene = PlayScene::load_with(&mut store, &common("senpai").chart);
    assert!(scene.note_skin.is_none() && scene.opponent.has_sprite() && scene.stage.loaded_textures() == 4);
    scene.release(&mut store);
    assert!(store.live.is_empty());

    // Copiar uma semana para `assets/` vence o pacote.
    song(base, "assets", "milf", "", 77, ["bf", "gf", "dad"], "limo", "funkin");
    assert_eq!(common("milf").chart.notes[0].time_ms, 77.0);
}

/// Com o pacote oficial ligado no projeto (`dependencies/<nome>`): tudo que as três semanas pedem existe.
fn real_pack(repo: &Path) {
    std::env::set_current_dir(repo).expect("cwd");
    set_mods(&[("nenemixes", true)]);
    if !Path::new("assets").is_dir() || !active_weeks().iter().any(|w| w.id == "week4") {
        eprintln!("(pulado: funkin.assets completo não está em dependencies/)");
        return;
    }
    let ids = week_ids();
    assert!(SONGS.iter().all(|(w, _)| ids.iter().any(|i| i == w)), "{ids:?}");
    let entries: Vec<WeekEntry> = active_story_weeks().into_iter().map(|w| WeekEntry::new(w, &assets::songs_dir())).collect();
    for (week, songs) in SONGS {
        assert_eq!(story_run_for(&entries, week, Difficulty::Hard).expect(week).songs.len(), 3);
        for p in &entries.iter().find(|w| w.week.id == week).expect(week).week.props {
            assert!(assets::find_image(&p.asset).is_some(), "{week}: {}", p.asset);
        }
        for id in songs {
            let mut runs = vec![("story", common(id))];
            runs.extend(["bf", "pico", "neneplayer"].into_iter().filter_map(|ch| Some((ch, play(ch, id)?))));
            for (who, src) in runs {
                check_real(id, who, &src);
            }
        }
    }
}

fn check_real(id: &str, who: &str, src: &SongSource) {
    let (c, tag) = (&src.chart, format!("{id} ({who})"));
    assert!(!c.notes.is_empty(), "{tag}");
    assert!(c.bpm > 0.0 && c.variation.as_deref() != Some("erect"), "{tag}");
    let (p1, p2, _, stage) = scene_names(c);
    let owner = match who {
        "pico" => "pico",
        "neneplayer" => "nene-playable",
        _ => "bf",
    };
    assert!(p1.starts_with(owner), "{tag}: {p1}");
    let inst = c.variation.as_ref().map_or("Inst.ogg".into(), |v| format!("Inst-{v}.ogg"));
    assert!(src.audio_dir.join(&inst).is_file(), "{tag}: {inst}");
    let voices = voice_groups(Some(&p1), Some(&p2), c.variation.as_deref());
    let found = voices.iter().flatten().flat_map(|(alts, _)| alts).any(|f| src.audio_dir.join(f).is_file());
    assert!(found, "{tag}: sem vozes");

    let mut store = Store::default();
    let mut s = PlayScene::load_with(&mut store, c);
    assert_eq!(s.stage.name, stage, "{tag}: cenário trocado");
    let solid = s.stage.data.layers.iter().filter(|l| l.fallback.is_some()).count();
    assert_eq!(s.stage.loaded_textures() + solid, s.stage.data.layers.len(), "{tag}: camada sem imagem");
    for ch in [Some(&s.boyfriend), Some(&s.opponent), s.girlfriend.as_ref()] {
        let ch = ch.unwrap_or_else(|| panic!("{tag}: sem espectador"));
        assert!(ch.has_sprite(), "{tag}: {} é um boneco", ch.name);
    }
    // Pés de cada um no ponto do cenário (menos os `offsets` globais dele).
    let d = &s.stage.data;
    let gf = s.girlfriend.as_ref().expect("gf");
    for (ch, p) in [(&s.boyfriend, d.boyfriend), (&s.opponent, d.opponent), (gf, d.girlfriend)] {
        let (size, o) = (ch.size(), ch.data.global_offset);
        let feet = [ch.pos.x + size.x / 2.0 - o[0], ch.pos.y + size.y - o[1]];
        assert!((feet[0] - p[0]).abs() < 0.01 && (feet[1] - p[1]).abs() < 0.01, "{tag}: {} em {feet:?}, não {p:?}", ch.name);
    }
    assert_eq!(s.note_skin.is_some(), c.note_style.as_deref() == Some("pixel"), "{tag}");
    s.release(&mut store);
    assert!(store.live.is_empty(), "{tag}: textura sobrando");
}
