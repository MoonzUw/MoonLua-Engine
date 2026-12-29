//! O que os scripts da Codename fazem a cada quadro, num mod de mentira: `update()` acompanhado na carga e ao vivo, um script que trava
//! e outro que não acaba, barra de vida própria, peças do HUD, compasso 3/4, margem da janela, câmera que se soma, papéis, Game Over
//! e pausa do mod. Um teste só: a cwd e os mods são do processo.

use std::path::Path;

use moonlua_engine::audio::SongAudio;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderList, Tex, TexId, TextMetrics, TextureStore, LOGICAL_HD};
use moonlua_engine::gimmicks::GimmickFile;
use moonlua_engine::hud_look::PartLook;
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{load_song_pick, KeyFrame, PlayCtx, PlayFrame, PlayState, SongPick};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::stage_setup::{Change, HudPart};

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
import funkin.game.GameOverSubstate;
GameOverSubstate.script = 'data/scripts/fim';
PauseSubState.script = 'data/scripts/pausa';
public static var comoVilao = false;
var barra; var placar; var sol; var acordou = false; var relogio;
function create() { sol = new FlxSprite(100, 50).loadGraphic(Paths.image('sol')); add(sol); }
function postCreate() {
    barra = new FlxBar(200, 30, FlxBarFillDirection.RIGHT_TO_LEFT, 300, 10);
    barra.createFilledBar(0xFF101010, 0xFF20C040);
    barra.cameras = [camHUD];
    add(barra);
    placar = new FunkinText(20, 20, 400, '0', 24);
    placar.cameras = [camHUD];
    add(placar);
    iconP1.visible = false;
    healthBar.alpha = 0.5;
    scoreTxt.y -= 40;
    pintar(0x204060, 2);
}
function update(e) {
    sol.x += 60 * e;
    barra.percent = health * 50;
    placar.text = StringTools.lpad(Std.string(misses), '0', 3);
    if (accuracy > 0 && accuracy < 0.8 && !acordou) {
        acordou = true;
        relogio = new FlxTimer().start(0.5, () -> gameOver());
    }
}
function measureHit(m) { if (m == 2) sol.alpha = 0.25; }
"#;

/// Um `update()` que não acaba: os outros seguem.
const ENDLESS: &str = "var n = 0; function update(e) { while (true) while (true) n += 1; }";

#[test]
fn frame_hooks_bars_screens_and_roles_of_a_codename_mod() {
    let root = std::env::temp_dir().join(format!("moonlua-cne-frames-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    // SAFETY: antes de qualquer outra thread deste processo.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("config")) };
    ["heroi", "vilao"].iter().for_each(|p| person(p));
    image("stages/sala/fundo", &[]);
    ["sol", "caveira", "lado"].iter().for_each(|i| image(i, &[]));
    write("cne/data/config/modpack.ini", "[Common]\nNAME=\"Cne\"\nAPI_VERSION=1\n");
    write("cne/data/stages/sala.xml", r#"<stage zoom="0.8" folder="stages/sala/"><sprite name="fundo" x="-50" y="-20" sprite="fundo" scroll="0.7"/><dad x="700" y="100"/><boyfriend x="100" y="120"/></stage>"#);
    write("cne/songs/musica/scripts/a.hx", SCRIPT);
    write("cne/songs/musica/scripts/b.hx", ENDLESS);
    write("cne/data/scripts/fim.hx", "function create(e) { e.cancel(); FlxG.sound.play(Paths.sound('fim')); c = new FlxSprite(10, 20).loadGraphic(Paths.image('caveira')); add(c); } function update() { if (controls.ACCEPT) c.x = 500; }");
    write("cne/data/scripts/pausa.hx", "function create(e) { l = new FlxSprite(0, 720).loadGraphic(Paths.image('lado')); add(l); FlxTween.tween(l, {y: 0}, 1); }");
    write("cne/songs/musica/meta.json", r#"{"displayName": "Música", "bpm": 120}"#);
    write(
        "cne/songs/musica/charts/hard.json",
        r#"{"codenameChart": true, "stage": "sala", "scrollSpeed": 2, "noteTypes": [], "strumLines": [
            {"type": 0, "position": "dad", "characters": ["vilao"], "strumLinePos": 0.25, "notes": [{"time": 3000, "id": 0, "sLen": 0}]},
            {"type": 1, "position": "boyfriend", "characters": ["heroi"], "strumLinePos": 0.75, "notes": [{"time": 6000, "id": 2, "sLen": 0}, {"time": 7000, "id": 1, "sLen": 0}, {"time": 60000, "id": 1, "sLen": 0}]}],
          "events": [{"name": "Time Signature Change", "time": 0, "params": [3, 4]}, {"name": "Camera Movement", "time": 0, "params": [0]},
            {"name": "Camera Position", "time": 1000, "params": [0, 100, true, 8, "linear", "In", true]}]}"#,
    );
    write(
        ".overlay/cne/data/gimmicks.json",
        r#"{"hud": {"margin": "pintar"}, "songs": {"Musica": {"roles": {"default": {"set": {"comoVilao": false}}, "vilao": {"line": 0, "set": {"comoVilao": true}}}}}}"#,
    );
    let dir = Path::new("mods/cne/songs/musica");

    // O chart: compassos de três beats e o pulso da câmera neles.
    let src = load_song_pick(dir, Some("hard"), &SongPick::default());
    let info = src.chart.codename.clone().expect("Codename");
    assert_eq!((info.measures.as_slice(), info.measure_at(23.0).0.floor(), info.measure_at(24.0)), (&[(0.0, 3.0)][..], 1.0, (2.0, 24.0)));
    let bop = src.chart.events.iter().find(|e| e.kind == "SetCameraBop").expect("um pulso por compasso");
    assert_eq!(bop.value["rate"], 3.0);

    // Os papéis são dificuldades a mais, com o jogador na outra linha.
    assert_eq!(moonlua_engine::song::available_difficulties(dir), ["hard", "vilao-hard"]);
    let other = load_song_pick(dir, Some("vilao-hard"), &SongPick::default()).chart;
    assert_eq!((other.player1.as_deref(), other.player2.as_deref()), (Some("vilao"), Some("heroi")));
    let info = other.codename.clone().expect("Codename");
    assert_eq!((info.spots, info.statics.as_slice()), (Some([1, 0, 2]), &[("comoVilao".to_string(), true)][..]));
    assert_eq!(other.notes.iter().filter(|n| n.side == moonlua_engine::chart::Side::Player).count(), 1, "as notas do vilão são do jogador");

    // Na carga: o script que não acaba é desligado sozinho e os outros seguem.
    let rules = GimmickFile::of_mod(Path::new("mods/cne"));
    let (out, _) = moonlua_engine::script_entry::codename_scene(&src.chart, "sala", true, &rules).expect("acompanhada");
    assert!(out.live, "lê a precisão num update");
    assert!(out.warnings.iter().any(|w| w.contains("scripts/b") && w.contains("ação=desligado")), "{:?}", out.warnings);
    assert!(out.handled.contains("Time Signature Change"), "3/4 não é mais um aviso");
    let sun: Vec<f32> = out.setup.cues.iter().filter_map(|c| if let Change::PropPos(_, p) = c.change { Some(p[0]) } else { None }).collect();
    assert!(sun.len() > 20 && sun.windows(2).all(|w| w[1] > w[0]), "o sol anda a cada quadro: {}", sun.len());
    let margin = out.setup.cues.iter().find(|c| matches!(c.change, Change::Margin([0x20, 0x40, 0x60]))).expect("a margem");
    assert_eq!(margin.seconds, 2.0);
    let dim = out.setup.cues.iter().find(|c| matches!(c.change, Change::PropAlpha(_, a) if a == 0.25)).expect("measureHit");
    assert_eq!(dim.at_ms, 3000.0, "o terceiro compasso de 3/4 a 120");
    let (over, pause) = (out.over.expect("Game Over do mod").0, out.pause.expect("pausa do mod"));
    assert_eq!((over.props.len(), over.sounds.len(), over.choices.len()), (1, 1, 1));
    assert!(over.choices[0].cues.iter().any(|c| matches!(c.change, Change::PropPos(0, p) if p[0] == 500.0)), "o que o Enter faz");
    assert!(pause.cues.iter().any(|c| c.seconds == 1.0 && matches!(c.change, Change::PropPos(0, p) if p[1] == 0.0)));

    let mut store = Store::default();
    let scene = PlayScene::load_with(&mut store, &src.chart);
    let loaded = store.0;
    let mut settings = Settings::default();
    let skin = NoteSkin2D::fallback();
    let audio = SongAudio::silent(src.chart.end_ms() + 2000.0);
    let mut st = PlayState::from_parts(src, None, &settings, scene, audio);
    let (mut frame, mut ms) = (PlayFrame::default(), 0.0);
    let mut to = |st: &mut PlayState, until: f64, press: Option<(usize, f64)>| {
        while ms < until {
            ms += 16.0;
            settings.offset_ms = (st.audio.position_ms() - ms) as _;
            let mut keys = KeyFrame::default();
            if let Some((lane, at)) = press {
                keys.lanes.pressed[lane] = (ms - at).abs() <= 8.0;
            }
            let pc = PlayCtx { skin: &skin, settings: &settings, story: None, fps: 60, show_debug: false };
            st.step(0.016, &keys, &pc, &mut frame);
            let mut out = RenderList::default();
            out.begin(LOGICAL_HD);
            st.render(&mut out, &Mono, &frame, &pc);
            // A outra thread anda no tempo de verdade.
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    let bar = |st: &PlayState| {
        let s = &st.scene.stage;
        s.data.layers.iter().position(|l| l.bar.is_some()).and_then(|i| s.states[i].fill)
    };
    let score = |st: &PlayState| st.scene.stage.data.layers.iter().filter_map(|l| l.text.as_ref()).map(|t| t.text.clone()).next_back();

    let home = st.scene.camera.target;
    to(&mut st, 900.0, None);
    let watched = st.scene.camera.target;
    assert!(watched != home || watched.y > 0.0);
    to(&mut st, 2400.0, None);
    let now = st.scene.camera.target;
    assert!((now - watched - macroquad::prelude::vec2(0.0, 100.0)).length() < 0.5, "a câmera desceu 100 do ponto em que estava: {watched} -> {now}");
    assert!((st.scene.camera.pos - now).length() < 1.0, "e chegou no fim da curva");
    let part = |st: &PlayState, p: HudPart| st.scene.hud_look.part(p);
    assert_eq!((part(&st, HudPart::Player).alpha, part(&st, HudPart::Opponent).alpha), (0.0, 1.0));
    assert_eq!(part(&st, HudPart::Bar), PartLook { alpha: 0.5, shift: [0.0; 2], size: [1.0; 2] });
    assert_eq!(part(&st, HudPart::Text).shift, [0.0, -40.0]);
    assert!(st.scene.hud_look.margin.is_some());

    // Ao vivo: a barra do mod segue a vida, e o placar os erros.
    assert!(bar(&st).is_some_and(|b| (b - 0.5).abs() < 0.02), "{:?}", bar(&st));
    st.gameplay.stats.add_health(0.6);
    to(&mut st, 2800.0, None);
    assert!(bar(&st).is_some_and(|b| (b - 0.8).abs() < 0.02), "{:?}", bar(&st));
    to(&mut st, 6400.0, Some((2, 6000.0)));
    assert!(!st.gameplay.stats.is_dead(), "100% de precisão");
    // Uma nota perdida em duas: a precisão cai a 50% e, meio segundo depois, o script encerra a música.
    to(&mut st, 7500.0, None);
    assert_eq!((st.gameplay.stats.misses, score(&st).as_deref()), (1, Some("001")));
    to(&mut st, 8800.0, None);
    assert!(st.gameplay.stats.is_dead(), "a precisão mínima");

    st.restart(&Settings::default());
    assert_eq!(store.0, loaded);
    assert!(!st.gameplay.stats.is_dead() && st.scene.hud_look.margin.is_none());
    st.release(&mut store);
    assert!(store.1.is_empty(), "sobrou {:?}", store.1);
    std::env::set_current_dir(std::env::temp_dir()).expect("cwd");
    let _ = std::fs::remove_dir_all(&root);
}
