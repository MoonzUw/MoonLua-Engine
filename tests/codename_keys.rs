//! O que as teclas fazem num mod da Codename de mentira: sprites que nascem, andam e somem, um que já estava no cenário, a limpeza no
//! reinício e na saída, e um script que faz a música recomeçar sozinha. Um teste só: a cwd e os mods são do processo.

use std::path::Path;

use moonlua_engine::audio::SongAudio;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderCmd, RenderList, Tex, TexId, TextMetrics, TextureStore};
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{load_song_pick, KeyFrame, PlayCtx, PlayFrame, PlayState, SongPick};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::script_keys::{Keys, Taps};

#[derive(Default)]
struct Store(u32, Vec<u32>);

impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        assert!(path.is_file());
        self.0 += 1;
        self.1.push(self.0);
        Ok(Tex { id: TexId(self.0), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w, h, reason: "não usado" })
    }
    fn release(&mut self, id: TexId) {
        self.1.retain(|t| *t != id.0);
    }
}

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.5
    }
}

fn write(rel: &str, body: impl AsRef<[u8]>) {
    let p = Path::new("mods").join(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn image(name: &str, prefixes: &[&str]) {
    let png = [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &64u32.to_be_bytes(), &64u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    write(&format!("cne/images/{name}.png"), png);
    if !prefixes.is_empty() {
        let frames: String = prefixes.iter().flat_map(|p| (0..4).map(move |i| format!(r#"<SubTexture name="{p}{i:04}" x="0" y="0" width="40" height="60"/>"#))).collect();
        write(&format!("cne/images/{name}.xml"), format!(r#"<TextureAtlas imagePath="a.png">{frames}</TextureAtlas>"#));
    }
}

fn person(id: &str) {
    image(&format!("characters/{id}"), &["parado", "esq", "baixo", "cima", "dir"]);
    write(
        &format!("cne/data/characters/{id}.xml"),
        format!(
            r##"<!DOCTYPE codename-engine-character>
<character sprite="{id}" icon="{id}" color="#102030" camx="10">
  <anim name="idle" anim="parado"/><anim name="singLEFT" anim="esq"/><anim name="singDOWN" anim="baixo"/><anim name="singUP" anim="cima"/><anim name="singRIGHT" anim="dir"/>
</character>"##
        ),
    );
}

const SCRIPT: &str = r#"
var bola; var lua; var n = 0; var voltas = 0;
function create() {
    lua = new FlxSprite(50, 60).loadGraphic(Paths.image('lua'));
    add(lua);
}
function update(e) {
    if (FlxG.keys.justPressed.Q) {
        n += 1;
        bola = new FlxSprite(100 * n, 200).loadGraphic(Paths.image('bola'));
        insert(0, bola);
    }
    if (FlxG.keys.justPressed.E && bola != null) FlxTween.tween(bola, {x: 900}, 1);
    if (FlxG.keys.justPressed.T) lua.alpha = 0.5;
    if (FlxG.keys.justPressed.Z) remove(bola);
}
function stepHit(s) { if (s == 24) lua.x = 300; }
function measureHit(m) { if (m == 4) { Conductor.songPosition = 0; health += 0.25; } }
function onSongEnd(e) { e.cancel(); }
"#;

struct Game {
    st: PlayState,
    settings: Settings,
    skin: NoteSkin2D,
    store: Store,
    ms: f64,
}

impl Game {
    fn open(dir: &Path) -> Self {
        let src = load_song_pick(dir, Some("hard"), &SongPick::default());
        let (settings, mut store) = (Settings::default(), Store::default());
        let scene = PlayScene::load_with(&mut store, &src.chart);
        let audio = SongAudio::silent(9000.0);
        Self { st: PlayState::from_parts(src, None, &settings, scene, audio), settings, skin: NoteSkin2D::fallback(), store, ms: 0.0 }
    }

    /// Um quadro de 16 ms de música, com o relógio de mentira: `offset` leva o tempo lido para onde se quer.
    fn frame(&mut self, hit: &str) -> bool {
        self.ms += 16.0;
        self.settings.offset_ms = (self.st.audio.position_ms() - self.ms) as _;
        let keys = KeyFrame { script: Taps { hit: Keys::named(hit), ..Taps::NONE }, ..Default::default() };
        let pc = PlayCtx { skin: &self.skin, settings: &self.settings, story: None, fps: 60, show_debug: false };
        let mut frame = PlayFrame::default();
        let loops = self.st.loops;
        self.st.step(0.016, &keys, &pc, &mut frame);
        self.st.sync_video(&mut self.store);
        let mut out = RenderList::default();
        self.st.render(&mut out, &Mono, &frame, &pc);
        for c in out.cmds() {
            if let RenderCmd::Quad { tex, .. } = c {
                assert!(*tex == TexId::WHITE || self.store.1.contains(&tex.0), "textura que já saiu");
            }
        }
        // A thread responde no quadro seguinte.
        std::thread::sleep(std::time::Duration::from_millis(3));
        let back = self.st.loops != loops;
        if back {
            self.ms = 0.0;
        }
        back
    }

    fn until(&mut self, ms: f64) {
        while self.ms < ms {
            assert!(!self.frame(""), "a música voltou antes da hora");
        }
    }

    fn guests(&self) -> usize {
        self.st.scene.guests().shown()
    }

    fn moon(&self) -> ([f32; 2], f32) {
        let s = &self.st.scene.stage;
        let i = s.data.layers.iter().position(|l| l.image.ends_with("lua")).expect("lua");
        s.layer_now(i)
    }
}

fn song(name: &str, rules: &str) {
    write(&format!("cne/songs/{name}/scripts/a.hx"), SCRIPT);
    write(&format!("cne/songs/{name}/meta.json"), r#"{"bpm": 120}"#);
    write(
        &format!("cne/songs/{name}/charts/hard.json"),
        r#"{"codenameChart": true, "stage": "sala", "scrollSpeed": 2, "noteTypes": [], "strumLines": [
            {"type": 0, "position": "dad", "characters": ["vilao"], "strumLinePos": 0.25, "notes": [{"time": 1000, "id": 0, "sLen": 0}]},
            {"type": 1, "position": "boyfriend", "characters": ["heroi"], "strumLinePos": 0.75, "notes": [{"time": 200000, "id": 1, "sLen": 0}]}], "events": []}"#,
    );
    write(".overlay/cne/data/gimmicks.json", rules);
}

#[test]
fn keys_bring_sprites_to_the_stage_and_a_script_takes_the_song_back() {
    let root = std::env::temp_dir().join(format!("moonlua-cne-keys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    // SAFETY: antes de qualquer outra thread deste processo.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("config")) };
    ["heroi", "vilao"].iter().for_each(|p| person(p));
    ["lua", "bola", "stages/sala/fundo"].iter().for_each(|i| image(i, &[]));
    write("cne/data/config/modpack.ini", "[Common]\nNAME=\"Cne\"\n");
    write("cne/data/stages/sala.xml", r#"<stage zoom="0.8" folder="stages/sala/"><sprite name="fundo" x="-50" y="-20" sprite="fundo"/><dad x="700" y="100"/><boyfriend x="100" y="120"/></stage>"#);
    song("musica", "{}");
    let dir = Path::new("mods/cne/songs/musica");

    let mut g = Game::open(dir);
    let loaded = g.store.1.len();
    g.until(400.0);
    assert!(g.st.scene.guests().is_empty() && g.moon() == ([50.0, 60.0], 1.0));

    // Dois sprites novos com a mesma imagem: uma textura só.
    g.frame("Q");
    g.until(600.0);
    g.frame("Q");
    g.until(800.0);
    assert_eq!((g.guests(), g.store.1.len()), (2, loaded + 1));
    // O segundo anda um segundo inteiro, e não de um salto.
    g.frame("E");
    g.until(1300.0);
    let xs = |g: &Game| (0..20).filter_map(|k| g.st.scene.guests().now(k)).filter(|n| n.1 > 0.0).map(|n| n.0[0]).collect::<Vec<_>>();
    let half = xs(&g);
    assert!(half[0] == 100.0 && half[1] > 300.0 && half[1] < 800.0, "{half:?}");
    g.until(2200.0);
    assert_eq!(xs(&g), [100.0, 900.0]);
    g.frame("Z");
    g.until(2400.0);
    assert_eq!(xs(&g), [100.0], "o que saiu de cena não se vê");

    // Um que já estava no cenário: a tecla muda a opacidade, e o passo da música que o leva para o lado ainda vale.
    g.frame("T");
    g.until(2700.0);
    assert_eq!(g.moon(), ([50.0, 60.0], 0.5));
    g.until(3300.0);
    assert_eq!(g.moon(), ([300.0, 60.0], 0.5));

    // A música volta sozinha no quarto compasso, com a vida e os sprites como estavam.
    let health = g.st.gameplay.stats.health;
    let mut frames = 0;
    while !g.frame("") {
        frames += 1;
        assert!(g.ms < 8300.0 && g.st.ending.is_none(), "não voltou: {} ms", g.ms);
    }
    assert!(frames > 100 && g.st.loops == 1);
    g.until(400.0);
    assert!((g.st.gameplay.stats.health - health - 0.25).abs() < 1e-6, "a vida que o script deu ao voltar conta uma vez");
    assert_eq!(xs(&g), [100.0]);
    assert!(g.st.gameplay.notes.iter().all(|n| n.state == moonlua_engine::rhythm::NoteState::Pending), "as notas voltam");
    // Outra volta inteira: o script ainda ouve as teclas e a música.
    g.frame("Q");
    g.until(700.0);
    assert_eq!(xs(&g).len(), 2);
    while !g.frame("") {
        assert!(g.ms < 8300.0, "a segunda volta");
    }
    assert_eq!(g.st.loops, 2);

    // Recomeçar limpa tudo, e devolve as texturas.
    let settings = g.settings.clone();
    g.st.restart(&settings);
    g.ms = -500.0;
    g.until(300.0);
    assert!(g.st.scene.guests().is_empty() && g.st.loops == 0 && g.moon() == ([50.0, 60.0], 1.0));
    assert_eq!(g.store.1.len(), loaded);
    g.frame("Q");
    g.until(600.0);
    assert_eq!(xs(&g), [100.0], "o script também recomeçou");
    // Sair no meio.
    let Game { st: mut state, mut store, .. } = g;
    state.release(&mut store);
    assert!(store.1.is_empty(), "{:?}", store.1);

    // Com um limite, ela acaba como as outras.
    song("curta", r#"{"songs": {"curta": {"loop": {"times": 0}}}}"#);
    let mut g = Game::open(Path::new("mods/cne/songs/curta"));
    while g.ms < 8600.0 {
        assert!(!g.frame(""));
    }
    assert_eq!(g.st.loops, 0);

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}
