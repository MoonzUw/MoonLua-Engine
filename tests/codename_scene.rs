//! Um mod no formato da Codename, inteiro de mentira: cenário e personagem em XML, scripts sem classe, extras na strumline, modchart,
//! mecânicas do overlay, biblioteca nativa que não roda. Um teste só: a cwd e os mods são do processo.

use std::path::Path;

use moonlua_engine::audio::SongAudio;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderList, Tex, TexId, TextMetrics, TextureStore, LOGICAL_HD};
use moonlua_engine::gimmicks::Typed;
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{load_song_pick, KeyFrame, PlayCtx, PlayFrame, PlayState, SongPick};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;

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
import flixel.FlxSprite;
import modchart.Manager;
public var modchart:Manager;
public var sol:FlxSprite;
var ajudante;
function create() { modchart = new Manager(); modchart.addModifier('transform'); }
function postCreate() {
    sol = new FlxSprite(100, 50).loadGraphic(Paths.image('sol'));
    sol.scrollFactor.set(0.5, 0.5);
    sol.alpha = 0;
    insert(0, sol);
    var nada = new FlxSprite().makeGraphic(FlxG.width * 2, FlxG.height * 2, 0x0);
    nada.scrollFactor.set(0, 0);
    add(nada);
    ajudante = strumLines.members[0].characters[1];
    ajudante.alpha = 0;
    modchart.ease('x', 4, 4, 100, FlxEase.linear, 1);
    modchart.setPercent('alpha', 0.5, 0);
    modchart.setPercent('zigurate', 2);
}
function beatHit(beat) {
    switch (beat) {
        case 4:
            FlxTween.tween(sol, {alpha: 1, x: 300}, 1, {ease: FlxEase.quadOut});
            ajudante.alpha = 1;
        case 8 | 9: health -= 0.25;
        case 12: dad.visible = false;
    }
}
function onDadHit(e) { if (e.note.noteType == 'dupla') ajudante.playSingAnim(e.direction); }
function some(quem) { bf.alpha = quem == 'bf' ? 0.25 : 1; }
function digite(palavra) { sol.kill(); }
"#;

#[test]
fn a_codename_song_plays_with_its_own_stage_scripts_and_mechanics() {
    let root = std::env::temp_dir().join(format!("moonlua-cne-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    // SAFETY: antes de qualquer outra thread deste processo.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("config")) };
    ["heroi", "vilao", "ajuda"].iter().for_each(|p| person(p));
    image("stages/sala/fundo", &[]);
    image("sol", &[]);
    write("cne/data/config/modpack.ini", "[Common]\nNAME=\"Cne\"\nAPI_VERSION=1\n");
    write("cne/data/stages/sala.xml", r#"<stage zoom="0.8" folder="stages/sala/"><sprite name="fundo" x="-50" y="-20" sprite="fundo" scroll="0.7"/><dad x="700" y="100"/><boyfriend x="100" y="120"/></stage>"#);
    write("cne/data/global.hx", r#"function setJanela() { NdllUtil.getFunction("janela", "janela_transparente", 1)(true); }"#);
    write("cne/songs/musica/scripts/a.hx", SCRIPT);
    // Um script que não se lê não leva os outros.
    write("cne/songs/musica/scripts/b.hx", "function create() { class ??? }}}} ((");
    write("cne/songs/musica/meta.json", r#"{"displayName": "Música", "bpm": 120}"#);
    write(
        "cne/songs/musica/charts/hard.json",
        r#"{"codenameChart": true, "stage": "sala", "scrollSpeed": 2, "noteTypes": ["dupla"], "strumLines": [
            {"type": 0, "position": "dad", "characters": ["vilao", "ajuda"], "notes": [{"time": 3000, "id": 0, "sLen": 0, "type": 1}]},
            {"type": 1, "position": "boyfriend", "keyCount": 5, "characters": ["heroi"], "notes": [{"time": 9500, "id": 2, "sLen": 0}, {"time": 7500, "id": 4, "sLen": 0}, {"time": 60000, "id": 1, "sLen": 0}]}],
          "events": [{"name": "HScript Call", "time": 1500, "params": ["some", "bf"]}, {"name": "HScript Call", "time": 10000, "params": ["digite", "OI"]}, {"name": "Evento de Outro Mundo", "time": 100, "params": []}]}"#,
    );
    write(
        ".overlay/cne/data/gimmicks.json",
        r#"{"replaces": ["digite"], "songs": {"Musica": {"typing": {"call": "digite", "seconds": 2, "loss": 0.2}, "extraKey": {"harm": 0.5}}}}"#,
    );

    let src = load_song_pick(Path::new("mods/cne/songs/musica"), Some("hard"), &SongPick::default());
    let mut store = Store::default();
    let scene = PlayScene::load_with(&mut store, &src.chart);
    let loaded = store.0;
    let mut settings = Settings::default();
    let skin = NoteSkin2D::fallback();
    let audio = SongAudio::silent(src.chart.end_ms() + 2000.0);
    let mut st = PlayState::from_parts(src, None, &settings, scene, audio);
    assert_eq!((st.scene.stage.name.as_str(), st.scene.stage.data.default_zoom), ("sala", 0.8));
    assert_eq!((st.scene.boyfriend.name.as_str(), st.scene.opponent.name.as_str()), ("heroi", "vilao"));
    assert!(st.scene.boyfriend.has_sprite() && st.scene.girlfriend.is_none(), "sem linha da GF, não há GF");
    assert!(st.scene.modchart.is_some() && st.scene.gimmicks.is_some());

    let (mut frame, mut ms) = (PlayFrame::default(), 0.0);
    let mut to = |st: &mut PlayState, until: f64, keys: &dyn Fn(f64) -> KeyFrame| {
        while ms < until {
            ms += 20.0;
            settings.offset_ms = (st.audio.position_ms() - ms) as _;
            let pc = PlayCtx { skin: &skin, settings: &settings, story: None, fps: 60, show_debug: false };
            st.step(0.02, &keys(ms), &pc, &mut frame);
            let mut out = RenderList::default();
            out.begin(LOGICAL_HD);
            st.render(&mut out, &Mono, &frame, &pc);
        }
        ms
    };
    let still = |_: f64| KeyFrame::default();
    let layer = |st: &PlayState, name: &str| {
        let s = &st.scene.stage;
        s.data.layers.iter().position(|l| l.image.ends_with(name)).map(|i| s.layer_now(i))
    };

    to(&mut st, 1000.0, &still);
    assert_eq!(layer(&st, "sol").map_or(0.0, |l| l.1), 0.0, "o sol nasce apagado");
    assert!(layer(&st, "fundo").is_some_and(|l| l.1 == 1.0));
    assert_eq!(st.scene.boyfriend.alpha, 1.0);
    to(&mut st, 1700.0, &still);
    assert_eq!(st.scene.boyfriend.alpha, 0.25, "o evento do chart chamou a função do script");
    to(&mut st, 3500.0, &still);
    assert!(layer(&st, "sol").is_some_and(|l| l.1 > 0.99), "acendeu no beat 4");
    assert!(layer(&st, "ajuda").is_some_and(|l| l.1 > 0.99), "o segundo da strumline é um sprite");
    let before = st.gameplay.stats.health;
    to(&mut st, 4800.0, &still);
    assert!((before - st.gameplay.stats.health - 0.5).abs() < 0.01, "os drenos do script: {before} -> {}", st.gameplay.stats.health);
    to(&mut st, 6500.0, &still);
    assert_eq!(st.scene.opponent.alpha, 0.0, "sumiu no beat 12");

    // A quinta tecla: quem não aperta perde vida.
    let before = st.gameplay.stats.health;
    to(&mut st, 7400.0, &still);
    assert!(before - st.gameplay.stats.health < 0.01, "ainda não");
    st.gameplay.stats.add_health(0.5);
    let before = st.gameplay.stats.health;
    to(&mut st, 8200.0, &still);
    assert!((before - st.gameplay.stats.health - 0.5).abs() < 0.01, "{before} -> {}", st.gameplay.stats.health);

    // A palavra: uma letra certa, uma que falta. R não reinicia enquanto se escreve.
    st.gameplay.stats.add_health(1.0);
    to(&mut st, 10_100.0, &still);
    let before = st.gameplay.stats.health;
    to(&mut st, 10_120.0, &|_| {
        let mut typed = Typed::NONE;
        typed.push('o');
        KeyFrame { typed, restart: true, ..Default::default() }
    });
    assert!(!frame_restarted(&st), "R é uma letra");
    to(&mut st, 12_100.0, &still);
    assert!((before - st.gameplay.stats.health - 0.2).abs() < 0.01, "{before} -> {}", st.gameplay.stats.health);
    assert!(layer(&st, "sol").is_some_and(|l| l.1 > 0.99), "a função que a mecânica substitui não roda");

    // Volta ao começo sem ler nada de novo, e devolve tudo.
    st.restart(&Settings::default());
    assert_eq!((st.scene.boyfriend.alpha, st.scene.opponent.alpha, st.gameplay.stats.health), (1.0, 1.0, 1.0));
    assert_eq!(store.0, loaded);
    st.release(&mut store);
    assert!(store.1.is_empty(), "sobrou {:?}", store.1);
    std::env::set_current_dir(std::env::temp_dir()).expect("cwd");
    let _ = std::fs::remove_dir_all(&root);
}

/// Um reinício zera a pontuação e devolve o elenco ao começo.
fn frame_restarted(st: &PlayState) -> bool {
    st.scene.opponent.alpha > 0.0
}
