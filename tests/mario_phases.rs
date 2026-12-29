//! As fases Mario Sing And Game Rhythm 9, No Hope, Unbeatable e o fim de All-Stars do Mario's Madness, com os scripts que vão no overlay e arte de
//! mentira: início, trocas, reinício, faxina no fim, e o que acontece quando a placa recusa folhas. Um teste só: a cwd é do
//! processo.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use mlua::{Lua, MultiValue, Value};
use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore};
use moonlua_engine::play::{load_song_pick, SongPick};
use moonlua_engine::rhythm::Conductor;
use moonlua_engine::scene::PlayScene;

/// Uma placa que conta o que tem e recusa o que passar do teto.
struct Store {
    next: u32,
    live: BTreeSet<u32>,
    room: usize,
    refused: usize,
}

impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        assert!(path.is_file(), "{}", path.display());
        if self.live.len() >= self.room {
            self.refused += 1;
            return Err(GfxError::Size { w: 64, h: 64, reason: "não cabe na placa" });
        }
        self.next += 1;
        self.live.insert(self.next);
        Ok(Tex { id: TexId(self.next), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w, h, reason: "não usado" })
    }
    fn release(&mut self, id: TexId) {
        self.live.remove(&id.0);
    }
}

fn write(rel: &str, body: impl AsRef<[u8]>) {
    let p = Path::new("mods").join(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn sheet(image: &str, prefixes: &BTreeSet<String>) {
    let png = [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &64u32.to_be_bytes(), &64u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    write(&format!("amostra/images/{image}.png"), png);
    if !prefixes.is_empty() {
        let frames: String = prefixes.iter().flat_map(|p| (0..30).map(move |i| format!(r#"<SubTexture name="{p}{i:04}" x="0" y="0" width="10" height="10"/>"#))).collect();
        write(&format!("amostra/images/{image}.xml"), format!("<TextureAtlas imagePath=\"a.png\">{frames}</TextureAtlas>"));
    }
}

/// Roda o `onCreate` do script com tudo de mentira e escreve cada imagem que ele pede, com os quadros que ele usa.
fn art_for(script: &str) {
    type Asked = Rc<RefCell<(BTreeMap<String, String>, BTreeMap<String, BTreeSet<String>>)>>;
    let lua = Lua::new();
    let asked: Asked = Rc::default();
    let text = |v: Option<&Value>| v.and_then(|v| v.to_string().ok()).unwrap_or_default();
    for name in ["makeLuaSprite", "makeAnimatedLuaSprite", "loadGraphic"] {
        let a = asked.clone();
        let f = lua.create_function(move |_, v: MultiValue| {
            let (tag, image) = (text(v.front()), text(v.get(1)));
            if !image.is_empty() {
                a.borrow_mut().1.entry(image.clone()).or_default();
                a.borrow_mut().0.insert(tag, image);
            }
            Ok(())
        });
        lua.globals().set(name, f.expect("função")).expect("global");
    }
    for name in ["addAnimationByPrefix", "addAnimationByIndices"] {
        let a = asked.clone();
        let f = lua.create_function(move |_, v: MultiValue| {
            let (tag, prefix) = (text(v.front()), text(v.get(2)));
            let mut a = a.borrow_mut();
            if let Some(image) = a.0.get(&tag).cloned() {
                a.1.entry(image).or_default().insert(prefix);
            }
            Ok(())
        });
        lua.globals().set(name, f.expect("função")).expect("global");
    }
    lua.load("bpm, songName, flashingLights, crochet = 120, 'x', true, 500 setmetatable(_G, { __index = function() return function() return 0 end end })").exec().expect("mentira");
    lua.load(script).exec().expect("script");
    lua.load("if rawget(_G, 'onCreate') then onCreate() end if rawget(_G, 'onCreatePost') then onCreatePost() end").exec().expect("onCreate");
    let asked = asked.borrow();
    assert!(!asked.1.is_empty(), "o script pede arte");
    asked.1.iter().for_each(|(image, prefixes)| sheet(image, prefixes));
}

type Event<'a> = (f64, &'a str, &'a str, &'a str);

fn song(name: &str, title: &str, stage: &str, cast: [&str; 3], events: &[Event<'_>], end: f64) {
    write(&format!("amostra/songs/{name}/Inst.ogg"), "x");
    write(&format!("amostra/stages/{stage}.json"), r#"{"directory":"","defaultZoom":0.8,"isPixelStage":false,"boyfriend":[770,100],"girlfriend":[400,130],"opponent":[100,100],"hide_girlfriend":false}"#);
    let events: Vec<String> = events.iter().map(|(t, n, a, b)| format!(r#"[{},[["{n}","{a}","{b}"]]]"#, t * 1000.0)).collect();
    write(
        &format!("amostra/data/{name}/{name}-hard.json"),
        format!(
            r#"{{"song":{{"song":"{title}","bpm":120,"stage":"{stage}","player1":"{}","player2":"{}","gfVersion":"{}","events":[{}],
                "notes":[{{"mustHitSection":true,"sectionNotes":[[100,0,0],[{},1,0]]}}]}}}}"#,
            cast[0], cast[1], cast[2], events.join(","), end * 1000.0
        ),
    );
    for id in cast {
        actor(id);
    }
}

fn actor(id: &str) {
    sheet(&format!("characters/{id}"), &["Parado", "Outro", "Canta"].map(String::from).into());
    let anim = |name: &str, prefix: &str| format!(r#"{{"anim":"{name}","name":"{prefix}","fps":24,"loop":false,"indices":[],"offsets":[0,0]}}"#);
    write(
        &format!("amostra/characters/{id}.json"),
        format!(
            r#"{{"image":"characters/{id}","scale":1,"position":[0,0],"camera_position":[0,0],"healthicon":"x","healthbar_colors":[10,20,30],"sing_duration":4,"flip_x":false,"no_antialiasing":false,"animations":[{},{},{}]}}"#,
            anim("idle", "Parado"), anim("idle-alt", "Outro"), anim("singLEFT", "Canta")
        ),
    );
}

struct Run {
    scene: PlayScene,
    store: Store,
    conductor: Conductor,
    chart: moonlua_engine::chart::Chart,
    ms: f64,
}

impl Run {
    fn new(song: &str, room: usize) -> Self {
        let src = load_song_pick(Path::new(&format!("mods/amostra/songs/{song}")), Some("hard"), &SongPick::default());
        assert!(src.chart.stage.is_some(), "{}", src.label);
        let mut store = Store { next: 0, live: BTreeSet::new(), room, refused: 0 };
        let scene = PlayScene::load_with(&mut store, &src.chart);
        Self { scene, store, conductor: Conductor::new(&src.chart), chart: src.chart, ms: 0.0 }
    }

    fn to(&mut self, seconds: f64) {
        while self.ms < seconds * 1000.0 {
            self.ms = (self.ms + 20.0).min(seconds * 1000.0);
            self.scene.update(0.02, self.ms, &self.conductor, &self.chart, false, false);
        }
    }

    fn shown(&self) -> Vec<&str> {
        let s = &self.scene.stage;
        (0..s.data.layers.len()).filter(|i| s.layer_now(*i).1 > 0.0).map(|i| s.data.layers[i].image.rsplit('/').next().unwrap_or_default()).collect()
    }

    fn has(&self, image: &str) -> bool {
        self.shown().contains(&image)
    }

    /// Desenha e confere: nada de número estragado, nada de textura que já saiu da placa.
    fn draw(&self) -> Vec<String> {
        let mut out = RenderList::default();
        self.scene.render_world(&mut out);
        self.scene.stage.render_on_screen(&mut out, &self.scene.camera, true);
        let mut texts = Vec::new();
        for c in out.cmds() {
            match c {
                RenderCmd::Quad { pos, tex, .. } => {
                    assert!(pos.iter().flatten().all(|v| v.is_finite()), "{:.0} ms", self.ms);
                    assert!(*tex == TexId::WHITE || self.store.live.contains(&tex.0), "{:.0} ms: textura {} fora da placa", self.ms, tex.0);
                }
                RenderCmd::Text { start, len, .. } => texts.push(out.text_of(*start, *len).to_string()),
                _ => {}
            }
        }
        texts
    }

    /// Volta ao começo sem carregar nada, e depois solta tudo.
    fn restart_and_leave(mut self, first: &str) {
        self.draw();
        let (loaded, name) = (self.store.next, self.scene.opponent.name.clone());
        self.scene.reset();
        self.ms = 0.0;
        self.to(0.5);
        assert_eq!(self.scene.opponent.name, first, "reiniciou com {name}");
        assert_eq!(self.store.next, loaded, "o reinício não carrega nada");
        self.draw();
        self.scene.release(&mut self.store);
        assert_eq!(self.store.live.len(), 0, "ficou textura na placa");
    }
}

#[test]
fn the_three_phases_play_restart_and_clean_up() {
    let overlay = Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/.overlay/friday-night-funkin-marios-madness");
    let read = |rel: &str| std::fs::read_to_string(overlay.join(rel));
    let files = ["stages/somari.lua", "stages/castlestar.lua", "stages/nesbeat.lua", "stages/allfinal.lua", "custom_events/Show Song.lua", "data/hud.json", "data/songcast.json", "data/eventhooks.json", "custom_events/Ocultar HUD.lua"];
    let bodies: Vec<String> = files.iter().filter_map(|f| read(f).ok()).collect();
    if bodies.len() < files.len() {
        eprintln!("sem o overlay do Mario's Madness: nada a testar");
        return;
    }
    let root = std::env::temp_dir().join(format!("moonlua-fases-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    write("amostra/pack.json", r#"{"name":"Amostra"}"#);
    for (f, body) in files.iter().zip(&bodies) {
        write(&format!(".overlay/amostra/{f}"), body);
    }
    bodies[..4].iter().for_each(|b| art_for(b));

    let tu = "Triggers Universal";
    song("mario-sing-and-game-rythm-9", "MARIO SING AND GAME RYTHM 9", "somari", ["pikafriend", "somari", "gf"], &[
        (4.0, "Show Song", "", ""), (8.0, "Show Song", "1", ""), (12.0, tu, "1", "full"), (16.0, tu, "1", "none"), (18.0, tu, "1", "left"), (20.0, tu, "1", "double"),
        (22.0, tu, "1", "none"),
    ], 30.0);
    song("no-hope", "No Hope", "castlestar", ["bfnew", "devilmario", "gf"], &[
        (4.0, "Show Song", "", ""), (7.0, "Show Song", "1", ""), (12.0, tu, "3", ""), (13.0, "Ocultar HUD", "2", ""), (20.0, "Char Attack", "", ""), (30.0, tu, "0", ""),
        (34.0, "Change Character", "1", "devilmario"), (40.0, tu, "1", ""), (50.0, tu, "2", ""),
    ], 60.0);
    song("unbeatable", "Unbeatable", "nesbeat", ["ycbu_bf", "mrSYS", "gf"], &[
        (8.0, tu, "0.5", ""), (8.1, "Show Song", "", ""), (15.0, "Show Song", "1", ""), (20.0, tu, "1", ""), (24.0, tu, "2", ""), (30.0, tu, "3", ""), (32.0, tu, "4", ""), (40.0, tu, "11", "0"), (44.0, tu, "11", "1"),
        (45.0, tu, "11", "2"), (46.0, tu, "11", "3"), (47.0, tu, "11", "4"),
    ], 70.0);
    let ta = "Triggers All-Stars";
    song("all-stars", "All-Stars", "allfinal", ["bfASsad", "ultra", "gf"], &[
        (10.0, ta, "3", "0"), (10.2, "Show Song", "", ""), (13.0, "Show Song", "1", ""), (14.0, ta, "3", "4"), (24.0, ta, "4", "0"), (24.2, "Show Song", "", ""),
        (27.0, "Show Song", "1", ""), (30.0, ta, "4", "14"), (40.0, ta, "4", "15"), (45.0, ta, "4", "7"), (50.0, ta, "4", "8"),
    ], 60.0);
    ["bf_ultrafinale", "mario_ultra2"].iter().for_each(|id| actor(id));
    ["hunter", "koopa", "mrSYSwb"].iter().for_each(|id| actor(id));
    // O rascunho que o mod esqueceu na pasta não é a música.
    write("amostra/data/unbeatable/unbeatable-oldchart.json", r#"{"song":{"song":"rascunho","bpm":1,"stage":"rascunho","player1":"x","player2":"y","notes":[]}}"#);

    // ---- Mario Sing And Game Rhythm 9
    let mut run = Run::new("mario-sing-and-game-rythm-9", usize::MAX);
    assert!(run.scene.rings.is_some(), "anéis no lugar da vida");
    run.to(3.0);
    assert!(!run.has("title"), "{:?}", run.shown());
    run.to(6.0);
    assert!(run.has("title"));
    run.to(11.0);
    assert!(!run.has("title"), "{:?}", run.shown());
    let count = |run: &Run| run.shown().len();
    let open = count(&run);
    run.to(13.0);
    let dark = run.shown().iter().map(|s| s.to_string()).collect::<Vec<_>>();
    run.to(17.0);
    assert_eq!(count(&run), open, "o holofote sai inteiro; antes era {dark:?}");
    run.to(19.0);
    run.draw();
    run.to(30.0);
    assert_eq!(count(&run), open);
    run.restart_and_leave("somari");

    // ---- No Hope
    let mut run = Run::new("no-hope", usize::MAX);
    run.to(1.5);
    assert!(run.scene.hud_alpha < 0.01, "o HUD começa escondido");
    run.to(5.5);
    assert!(run.draw().iter().any(|t| t == "No Hope"), "{:?}", run.draw());
    run.to(11.5);
    assert!(!run.draw().iter().any(|t| t == "No Hope"));
    assert!(!run.has("warning"));
    run.to(12.6);
    assert!(run.has("warning"), "{:?}", run.shown());
    run.to(19.0);
    assert!(run.scene.hud_alpha > 0.99 && !run.has("warning"), "{} {:?}", run.scene.hud_alpha, run.shown());
    run.to(21.0);
    assert!(run.has("Powerstar_Mario_v2_AssetsFINAL1") && run.scene.opponent.alpha == 0.0, "o golpe toma o lugar dele");
    run.to(29.0);
    assert!(!run.has("Powerstar_Mario_v2_AssetsFINAL1") && run.scene.opponent.alpha == 1.0, "{:?}", run.shown());
    run.to(60.0);
    run.restart_and_leave("devilmario");

    // ---- Unbeatable
    let mut run = Run::new("unbeatable", usize::MAX);
    run.to(10.0);
    assert!(run.draw().iter().any(|t| t == "Unbeatable (Level 1)"), "{:?}", run.draw());
    assert_eq!(run.scene.opponent.name, "mrSYS");
    assert!(run.has("bars") || !run.shown().is_empty());
    run.to(27.0);
    assert_eq!(run.scene.opponent.name, "hunter");
    let hunt = run.shown().iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    run.to(43.0);
    let after = run.shown().iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    assert!(hunt.difference(&after).count() >= 3, "árvore, mato e chão saem de cena: {hunt:?} {after:?}");
    run.to(50.0);
    assert_eq!(run.scene.opponent.name, "koopa");
    run.draw();
    run.to(70.0);
    run.restart_and_leave("mrSYS");

    // ---- All-Stars: o cartão muda de nome a cada ato, e as três folhas de 256 MB só estão em cena na hora delas.
    let mut run = Run::new("all-stars", usize::MAX);
    let sheets = ["Act3_Ultra_M_Head2", "Act_4_Voiceline", "Act_4_FINALE_DEATH"];
    for (t, title, want) in [
        (11.5, Some("All-Stars (Act 3)"), [false; 3]), (18.0, None, [true, false, false]), (25.5, Some("All-Stars (Act 4)"), [false; 3]),
        (32.0, None, [false, true, false]), (43.0, None, [false; 3]), (47.0, None, [false, false, true]), (58.0, None, [false; 3]),
    ] {
        run.to(t);
        assert_eq!(sheets.map(|s| run.has(s)), want, "{t} s");
        let texts = run.draw();
        assert_eq!(texts.iter().find(|t| t.starts_with("All-Stars")).map(String::as_str), title, "{t} s: {texts:?}");
    }
    run.restart_and_leave("ultra");

    // ---- A placa cheia: quase tudo é recusado, e a música anda do mesmo jeito.
    for (song, room) in [("mario-sing-and-game-rythm-9", 2), ("no-hope", 6), ("unbeatable", 6), ("all-stars", 6), ("unbeatable", 0)] {
        let mut run = Run::new(song, room);
        assert!(run.store.refused > 0, "{song}");
        for t in [6.0, 12.6, 21.0, 27.0, 45.0, 60.0] {
            run.to(t);
            run.draw();
        }
        assert!(run.store.live.len() <= room);
        run.scene.reset();
        run.scene.release(&mut run.store);
        assert_eq!(run.store.live.len(), 0, "{song}");
    }
}
