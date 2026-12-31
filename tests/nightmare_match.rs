//! As mecânicas de um cenário do NightmareVision com alguém jogando: a nota que envenena, a que se deixa passar, o medidor cortado por
//! `clipRect`, a esquiva pela barra de espaço e quanto cada nota vale. Um teste só: a cwd e os mods são do processo.

use std::path::Path;

use moonlua_engine::audio::SongAudio;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderCmd, RenderList, Tex, TexId, TextMetrics, TextureStore};
use moonlua_engine::modifiers::Mechanics;
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{load_song_pick, KeyFrame, PlayCtx, PlayFrame, PlayState, SongPick};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::script_keys::{Keys, Taps};
use moonlua_engine::settings::Settings;

#[derive(Default)]
struct Store(Vec<String>);

impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.0.push(path.file_stem().expect("nome").to_string_lossy().into_owned());
        Ok(Tex { id: TexId(self.0.len() as u32), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        self.0.push(String::new());
        Ok(Tex { id: TexId(self.0.len() as u32), w: w as f32, h: h as f32 })
    }
    fn release(&mut self, _: TexId) {}
}

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.5
    }
}

fn write(rel: &str, body: impl AsRef<[u8]>) {
    let p = Path::new("mods/turno").join(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

/// Um PNG de verdade, 64×64, numa cor só: a arte dos ícones é decodificada.
fn png() -> Vec<u8> {
    let crc = |b: &[u8]| !b.iter().fold(!0u32, |c, v| (0..8).fold(c ^ u32::from(*v), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }));
    let chunk = |kind: &[u8], data: &[u8]| [&(data.len() as u32).to_be_bytes()[..], kind, data, &crc(&[kind, data].concat()).to_be_bytes()].concat();
    let raw: Vec<u8> = (0..64).flat_map(|_| std::iter::once(0).chain([200, 40, 90, 255].repeat(64))).collect();
    let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), v| ((a + u32::from(*v)) % 65521, (b + a + u32::from(*v)) % 65521));
    let n = raw.len() as u16;
    let z = [&[0x78, 1, 1][..], &n.to_le_bytes(), &(!n).to_le_bytes(), &raw, &(b << 16 | a).to_be_bytes()].concat();
    let head = [&64u32.to_be_bytes()[..], &64u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    [b"\x89PNG\r\n\x1a\n".to_vec(), chunk(b"IHDR", &head), chunk(b"IDAT", &z), chunk(b"IEND", &[])].concat()
}

fn image(name: &str, prefixes: &[&str]) {
    write(&format!("images/{name}.png"), png());
    if !prefixes.is_empty() {
        let frames: String = prefixes.iter().flat_map(|p| (0..4).map(move |i| format!(r#"<SubTexture name="{p}{i:04}" x="0" y="0" width="40" height="60"/>"#))).collect();
        write(&format!("images/{name}.xml"), format!(r#"<TextureAtlas imagePath="a.png">{frames}</TextureAtlas>"#));
    }
}

fn person(id: &str, at: [i32; 2]) {
    image(&format!("characters/{id}"), &["parado", "esq", "baixo", "cima", "dir"]);
    let anims: Vec<String> = [("idle", "parado"), ("singLEFT", "esq"), ("singDOWN", "baixo"), ("singUP", "cima"), ("singRIGHT", "dir")]
        .iter()
        .map(|(a, n)| format!(r#"{{"anim":"{a}","name":"{n}","fps":24,"loop":false,"indices":[],"offsets":[0,0]}}"#))
        .collect();
    write(
        &format!("characters/{id}.json"),
        format!(r#"{{"image":"characters/{id}","healthicon":"rosto","position":[{},{}],"camera_position":[0,0],"scale":1,"sing_duration":4,"flip_x":false,"no_antialiasing":false,"healthbar_colors":[1,2,3],"animations":[{}]}}"#, at[0], at[1], anims.join(",")),
    );
}

const STAGE: &str = r#"
var veneno:Float = 0;
var susto:Float = 0;
var perigo:Bool = false;
var fugiu:Bool = true;
var medidor:FlxSprite;
var corte:FlxRect;
function onLoad() {
    corte = new FlxRect(0, 0, 0, 100);
    medidor = new FlxSprite(100, 50).loadGraphic(Paths.image("medidor"));
    medidor.frames = Paths.getSparrowAtlas("medidor");
    medidor.animation.addByPrefix("cheio", "cheio", 1, true);
    medidor.animation.play("cheio");
    medidor.cameras = [game.camHUD];
    medidor.clipRect = corte;
    add(medidor);
    PlayState.instance.healthGain = 0;
    PlayState.instance.healthLoss = 2;
}
function goodNoteHit(note) { if (note.noteType == "Acida") veneno += 0.2; }
function noteMiss(note) {
    function sobe(t) { susto = t.value; }
    FlxTween.num(susto, susto + 30, 0.2, {onUpdate: sobe});
}
function onUpdate(delta:Float) {
    game.health -= veneno * delta;
    corte.width = susto;
    if (perigo && FlxG.keys.justPressed.SPACE) fugiu = true;
}
function onEvent(n, v1, v2) { if (n == "Golpe") { perigo = true; fugiu = false; } }
function onBeatHit() {
    if (perigo && curBeat == 10) {
        perigo = false;
        if (!fugiu) { boyfriend.load("ferido"); boyfriend.playAnim("singUP", true); game.health -= 0.1; }
    }
}
"#;

struct Game {
    st: PlayState,
    settings: Settings,
    skin: NoteSkin2D,
    store: Store,
    ms: f64,
}

impl Game {
    fn open(level: Mechanics) -> Self {
        let mut src = load_song_pick(Path::new("mods/turno/songs/canto"), Some("hard"), &SongPick::default());
        src.chart.files.modifiers.mechanics = level;
        let (settings, mut store) = (Settings::default(), Store::default());
        let scene = PlayScene::load_with(&mut store, &src.chart);
        Self { st: PlayState::from_parts(src, None, &settings, scene, SongAudio::silent(9000.0)), settings, skin: NoteSkin2D::fallback(), store, ms: -1900.0 }
    }

    /// Um quadro de 16 ms de música, com o relógio de mentira. Devolve o que foi desenhado.
    fn frame(&mut self, lane: Option<usize>, space: bool) -> RenderList {
        self.ms += 16.0;
        self.settings.offset_ms = (self.st.audio.position_ms() - self.ms) as _;
        let mut keys = KeyFrame::default();
        if let Some(l) = lane {
            keys.lanes.pressed[l] = true;
            keys.lanes.held[l] = true;
        }
        if space {
            keys.script = Taps { hit: Keys::named("SPACE"), ..Taps::NONE };
        }
        let pc = PlayCtx { skin: &self.skin, settings: &self.settings, story: None, fps: 60, show_debug: false };
        let mut frame = PlayFrame::default();
        self.st.step(0.016, &keys, &pc, &mut frame);
        self.st.sync_video(&mut self.store);
        let mut out = RenderList::default();
        self.st.render(&mut out, &Mono, &frame, &pc);
        // A thread responde no quadro seguinte.
        std::thread::sleep(std::time::Duration::from_millis(3));
        out
    }

    fn until(&mut self, ms: f64) -> RenderList {
        let mut out = self.frame(None, false);
        while self.ms < ms {
            out = self.frame(None, false);
        }
        out
    }

    fn health(&self) -> f64 {
        self.st.gameplay.stats.health
    }

    /// Largura do medidor na tela.
    fn meter(&self, out: &RenderList) -> f32 {
        let id = TexId(self.store.0.iter().position(|n| n == "medidor").expect("carregado") as u32 + 1);
        out.cmds().iter().find_map(|c| if let RenderCmd::Quad { tex, pos, .. } = c { (*tex == id).then(|| pos[1][0] - pos[0][0]) } else { None }).expect("desenhado")
    }
}

#[test]
fn the_player_decides_what_the_stage_script_does() {
    let root = std::env::temp_dir().join(format!("moonlua-nmv-match-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    // SAFETY: antes de qualquer outra thread deste processo.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("config")) };
    ["heroi", "vilao", "moca", "ferido"].iter().for_each(|p| person(p, [0, 0]));
    image("medidor", &["cheio"]);
    write("custom_notetypes/Acida.hxs", "function setupNote(note) { note.ignoreNote = true; }");
    write("stages/turno.json", r#"{"directory":"","defaultZoom":1,"isPixelStage":false,"boyfriend":[800,300],"girlfriend":[500,200],"opponent":[200,250],"hide_girlfriend":false,"camera_boyfriend":[0,0],"camera_opponent":[0,0],"camera_girlfriend":[0,0],"camera_speed":1}"#);
    write("stages/turno.hxs", STAGE);
    write("songs/canto/Inst.ogg", "");
    write(
        "data/canto/canto-hard.json",
        r#"{"song":{"song":"Canto","bpm":120,"speed":2,"needsVoices":false,"player1":"heroi","player2":"vilao","gfVersion":"moca","stage":"turno","notes":[
            {"mustHitSection":true,"sectionBeats":4,"sectionNotes":[[1008,0,0],[1504,1,0,"Acida"]]},{"mustHitSection":true,"sectionBeats":4,"sectionNotes":[[3008,2,0]]}],
            "events":[[4000,[["Golpe","",""]]]]}}"#,
    );

    // O acerto não dá vida nesta música, e o veneno só corre depois de alguém tocar a nota.
    let mut g = Game::open(Mechanics::default());
    let out = g.until(992.0);
    assert_eq!((g.meter(&out), g.st.loops), (0.0, 0), "a contagem não é um recomeço");
    g.frame(Some(0), false);
    g.until(1488.0);
    assert_eq!((g.health(), g.st.gameplay.stats.sicks), (1.0, 1));
    g.frame(Some(1), false);
    g.until(2512.0);
    assert!((g.health() - 0.8).abs() < 0.02, "um segundo a 0,2 por segundo: {}", g.health());

    // A nota perdida custa o dobro, e enche o medidor.
    let before = g.health();
    let out = g.until(3504.0);
    assert_eq!(g.st.gameplay.stats.misses, 1);
    let lost = before - g.health() - 0.2 * (3504.0 - 2512.0) / 1000.0;
    assert!((0.08..0.3).contains(&lost), "{lost}");
    assert!((g.meter(&out) - 30.0).abs() < 1.0, "{}", g.meter(&out));

    // O golpe: sem a barra de espaço, machuca e troca o personagem; a pose é a do novo.
    g.until(4900.0);
    let before = g.health();
    g.until(5100.0);
    assert!((before - g.health() - 0.14).abs() < 0.03, "{before} -> {}", g.health());
    assert_eq!((g.st.scene.boyfriend.name.as_str(), g.st.scene.boyfriend.current_anim()), ("ferido", "singUP"));

    // De novo, limpo e desviando.
    let settings = g.settings.clone();
    g.st.restart(&settings);
    g.ms = -1900.0;
    let out = g.until(4500.0);
    assert!(g.meter(&out) > 0.0 && (g.health() - 1.0).abs() < 0.3, "o veneno não passou de uma vida para a outra: {}", g.health());
    g.frame(None, true);
    let before = g.health();
    g.until(5200.0);
    assert_eq!((g.health(), g.st.scene.boyfriend.name.as_str()), (before, "heroi"));

    // Sem mecânicas ninguém acompanha: a música é a mesma, sem custo.
    let mut g = Game::open(Mechanics::Off);
    g.until(1488.0);
    g.frame(Some(1), false);
    let before = g.health();
    g.until(2512.0);
    assert_eq!(g.health(), before);

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(&root);
}
