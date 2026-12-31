//! Cenas montadas pelo script da música (antes e depois dela) e a escolha de personagem do Story Mode, com um mod de mentira. Um teste
//! só: a cwd é do processo. Também o script que roda com a música, a tradução das falas e o lugar que o mod pede para a semana dele.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moonlua_engine::audio::{MenuAudio, SongAudio};
use moonlua_engine::chart::Chart;
use moonlua_engine::dialogue_lang::DialogueLanguage;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderCmd, RenderList, Tex, TexId, TextMetrics, TextureStore, LOGICAL_HD};
use moonlua_engine::menu::{MenuContext, MenuInput};
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{KeyFrame, PlayCtx, PlayExit, PlayFrame, PlayState, SongSource};
use moonlua_engine::save::SaveData;
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::story::{active_story_weeks, StoryMenuState};

#[derive(Default)]
struct Store {
    next: u32,
    live: HashSet<u32>,
}

impl Store {
    fn add(&mut self) -> Tex {
        self.next += 1;
        self.live.insert(self.next);
        Tex { id: TexId(self.next), w: 100.0, h: 100.0 }
    }
}

impl TextureStore for Store {
    fn load_image(&mut self, _: &Path, _: Filter) -> Result<Tex, GfxError> {
        Ok(self.add())
    }
    fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Ok(self.add())
    }
    fn release(&mut self, id: TexId) {
        assert!(self.live.remove(&id.0), "devolvida duas vezes");
    }
}

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.6
    }
}

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

struct Rig {
    state: PlayState,
    store: Store,
    settings: Settings,
    skin: NoteSkin2D,
    frame: PlayFrame,
}

const NONE: KeyFrame = KeyFrame {
    typed: moonlua_engine::gimmicks::Typed::NONE,
    script: moonlua_engine::script_keys::Taps::NONE,
    lanes: moonlua_engine::rhythm::LaneInput { held: [false; 4], pressed: [false; 4] },
    restart: false,
    toggle_debug: false,
    pause: false,
    back: false,
    taps: moonlua_engine::mechanics::Taps::NONE,
};
const ENTER: KeyFrame = KeyFrame { pause: true, ..NONE };
const ESC: KeyFrame = KeyFrame { back: true, ..NONE };

impl Rig {
    fn new(story: bool) -> Self {
        Self::lasting(story, 5.0)
    }

    fn lasting(story: bool, ms: f64) -> Self {
        let meta = r#"{"songName": "T", "timeChanges": [{"t": 0, "bpm": 6000}], "playData": {"characters": {"player": "bf", "opponent": "dad"}, "stage": "x"}}"#;
        let mut chart = Chart::from_vslice(r#"{"scrollSpeed": {"normal": 1}, "notes": {"normal": [{"t": 1, "d": 4}]}, "events": []}"#, meta, None).expect("chart");
        chart.files.song = Some("tune".into());
        let mut store = Store::default();
        let scene = PlayScene::load_with(&mut store, &chart);
        let settings = Settings::default();
        let src = SongSource { chart, audio_dir: PathBuf::from("tune"), label: "teste".into() };
        let state = PlayState::from_parts(src, None, &settings, scene, SongAudio::silent(ms));
        let state = if story { state.with_story_videos() } else { state.with_dialogues() };
        Self { state, store, settings, skin: NoteSkin2D::fallback(), frame: PlayFrame::default() }
    }

    fn tick(&mut self, keys: KeyFrame) -> PlayExit {
        let ctx = PlayCtx { skin: &self.skin, settings: &self.settings, story: None, fps: 60, show_debug: false };
        let exit = self.state.step(0.05, &keys, &ctx, &mut self.frame);
        self.state.sync_video(&mut self.store);
        exit
    }

    /// Anda até a condição, ou desiste.
    fn until(&mut self, what: &str, done: impl Fn(&mut Self, PlayExit) -> bool) {
        for _ in 0..600 {
            let exit = self.tick(NONE);
            if done(self, exit) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("nunca aconteceu: {what}");
    }

    fn shows(&mut self, text: &str) -> bool {
        let ctx = PlayCtx { skin: &self.skin, settings: &self.settings, story: None, fps: 60, show_debug: false };
        let mut list = RenderList::default();
        list.begin(LOGICAL_HD);
        self.state.render(&mut list, &Mono, &self.frame, &ctx);
        list.cmds().iter().any(|c| matches!(c, RenderCmd::Text { start, len, .. } if list.text_of(*start, *len).contains(text)))
    }

    fn leave(mut self) {
        self.state.release(&mut self.store);
        assert!(self.store.live.is_empty(), "sobraram {:?}", self.store.live);
    }
}

/// A classe de falas do mod: lê o JSON dele e passa uma fala a cada Enter.
const TALK: &str = r#"class Falador extends FlxSpriteGroup {
    var lines:Array<Dynamic>;
    var at:Int = 0;
    var box:FlxText;
    var over:Void->Void;
    function new(id:String, over) {
        super();
        this.over = over;
        lines = Json.parse(Assets.getText(Paths.json('dialogue/falas/' + id))).lines;
        box = new FlxText(100, 100, 600, '', 32);
        box.cameras = [PlayState.instance.camCutscene];
        PlayState.instance.add(box);
        next();
    }
    function next() {
        if (at >= lines.length) { box.visible = false; over(); return; }
        box.text = lines[at].text;
        at++;
    }
}"#;

const SONG: &str = r#"class T extends Song {
    var talk:Falador;
    var seen:Bool = false;
    function new() { super('tune'); }
    function onCreate(e) { super.onCreate(e); seen = !PlayStatePlaylist.isStoryMode; }
    function onCountdownStart(e) {
        super.onCountdownStart(e);
        if (seen) return;
        seen = true;
        e.cancel();
        new Sequence([
            {time: 0, callback: () -> PlayState.instance.tweenCameraZoom(1.2, 0.2, true, FlxEase.quadOut)},
            {time: 0.3, callback: () -> { talk = new Falador('oi', () -> { talk = null; PlayState.instance.startCountdown(); }); }}
        ]);
    }
    function onUpdate(e) {
        super.onUpdate(e);
        if (talk != null && PlayState.instance.controls.CUTSCENE_ADVANCE) talk.next();
    }
    function onSongEnd(e) {
        if (!PlayStatePlaylist.isStoryMode || ended) return;
        ended = true;
        e.cancel();
        new Sequence([{time: 0.2, callback: () -> { talk = new Falador('tchau', () -> PlayState.instance.endSong(true)); }}]);
    }
    var ended:Bool = false;
}"#;

fn scenes() {
    write("assets/scripts/songs/tune.hxc", SONG);
    write("assets/scripts/dialogue/Falador.hxc", TALK);
    write("assets/data/dialogue/falas/oi.json", r#"{"lines": [{"text": "Primeira"}, {"text": "Segunda"}]}"#);
    write("assets/data/dialogue/falas/tchau.json", r#"{"lines": [{"text": "Ultima"}]}"#);

    // Fora do Story a música começa logo.
    let mut r = Rig::new(false);
    r.tick(NONE);
    assert!(!r.frame.talking);
    r.leave();

    // Na semana: a cena segura a contagem, e as falas vêm na ordem do JSON, uma por Enter.
    let mut r = Rig::new(true);
    r.tick(NONE);
    assert!(r.frame.talking);
    r.until("a primeira fala", |r, _| r.shows("Primeira"));
    r.tick(ENTER);
    assert!(r.shows("Segunda") && !r.shows("Primeira"));
    r.tick(ENTER);
    r.until("a contagem", |r, _| !r.frame.talking);
    assert!(!r.shows("Segunda"));
    // Depois da última nota, a cena do fim; só ela termina a música.
    r.until("a fala do fim", |r, exit| {
        assert_eq!(exit, PlayExit::Stay, "saiu antes da cena do fim");
        r.shows("Ultima")
    });
    r.tick(ENTER);
    r.until("o fim", |_, exit| exit == PlayExit::Finished);
    r.leave();

    // O script não faz nada com Esc: a cena toda é pulada, e nada dela fica na tela.
    let mut r = Rig::new(true);
    r.until("a primeira fala", |r, _| r.shows("Primeira"));
    assert_eq!(r.tick(ESC), PlayExit::Stay, "Esc pula a cena, não sai da música");
    r.until("a contagem", |r, _| !r.frame.talking);
    assert!(!r.shows("Primeira"));
    r.leave();

    // Script preso, sem fim ou quebrado não prende o jogo.
    let bad = |body: &str| format!("class T extends Song {{ function new() {{ super('tune'); }} function onCountdownStart(e) {{ e.cancel(); new Sequence([]); {body} }} }}");
    for body in ["", "while (true) {}", "g();} function g() { g();", "var a = []; while (true) a.push(new FlxSprite());", "nada.existe.aqui().foi();", "throw 'x';"] {
        write("assets/scripts/songs/tune.hxc", &bad(body));
        let mut r = Rig::new(true);
        r.until(body, |r, _| !r.frame.talking);
        r.leave();
    }
}

fn weeks() {
    let level = |song: &str| format!(r##"{{"version": "1.0.0", "name": "S", "titleAsset": "t", "props": [], "background": "#112233", "songs": ["{song}"], "visible": true}}"##);
    write("mods/escolha/data/levels/com.json", &level("um"));
    write("mods/escolha/data/levels/sem.json", &level("dois"));
    for (song, mixes) in [("um", "\"ana\""), ("dois", "\"ana\", \"bia\"")] {
        let meta = format!(r#"{{"version": "2.2.0", "songName": "{song}", "artist": "x", "timeChanges": [{{"t": 0, "bpm": 100}}], "playData": {{"songVariations": [{mixes}], "difficulties": ["normal"], "characters": {{"player": "bf", "opponent": "dad"}}, "stage": "x"}}}}"#);
        for v in ["", "-ana"] {
            write(&format!("mods/escolha/data/songs/{song}/{song}-metadata{v}.json"), &meta);
            write(&format!("mods/escolha/data/songs/{song}/{song}-chart{v}.json"), r#"{"version": "2.0.0", "scrollSpeed": {"normal": 1}, "notes": {"normal": [{"t": 1, "d": 4}]}, "events": []}"#);
        }
    }
    let who = |level: &str| format!(r##"{{"songs": ["um"], "levelName": "{level}", "color": "#445566", "props": [{{"assetPath": "a", "animations": [{{"name": "idle", "prefix": "i"}}]}}]}}"##);

    let open = || StoryMenuState::new(active_story_weeks(), PathBuf::from("assets/data/songs"));
    // Um personagem só: nada a escolher.
    write("mods/escolha/data/ui/storymenu/elenco/ana.json", &who("DELA"));
    assert!(open().weeks.iter().all(|w| w.mixes.len() < 2));
    write("mods/escolha/data/ui/storymenu/elenco/bf.json", &who("DELE"));

    let mut s = open();
    let (mut ctx, save) = (MenuContext::new(MenuAudio::silent()), SaveData::default());
    let at = |s: &StoryMenuState, id: &str| s.weeks.iter().position(|w| w.week.id == id).expect("semana");
    let next = MenuInput { other: [false, true], ..Default::default() };

    // Músicas com mixes não bastam: eles são do Freeplay.
    s.selected = at(&s, "sem");
    assert!(!s.can_choose());
    s.update(&next, 0.016, &mut ctx, false, &save);
    assert_eq!(s.mix, 0);

    s.selected = at(&s, "com");
    assert!(s.can_choose());
    let now = |s: &StoryMenuState| s.current().map(|w| (w.variation.clone(), w.week.name.clone()));
    assert_eq!(now(&s), Some((None, "DELE".into())), "o da música comum vem primeiro");
    s.update(&next, 0.016, &mut ctx, false, &save);
    assert_eq!(now(&s), Some((Some("ana".into()), "DELA".into())));
    s.update(&next, 0.016, &mut ctx, false, &save);
    assert_eq!(now(&s), Some((None, "DELE".into())), "dá a volta");
}

/// As falas no idioma escolhido, sem tocar nos arquivos do mod.
fn translated() {
    write("assets/scripts/songs/tune.hxc", SONG);
    write("translations/pt-BR/teste.json", r#"{"lines": {"Primeira": "Traduzida"}}"#);
    DialogueLanguage::Portuguese.apply();
    let mut r = Rig::new(true);
    r.until("a fala do pacote", |r, _| r.shows("Traduzida"));
    r.tick(ENTER);
    assert!(r.shows("Segunda"), "sem tradução fica a do mod");
    r.leave();
    // Um arquivo do próprio mod vence o pacote; um pacote quebrado não apaga a fala.
    write("assets/data/dialogue/falas/pt-BR/oi.json", r#"{"lines": [{"text": "Do mod"}, {"text": "Dois"}]}"#);
    let mut r = Rig::new(true);
    r.until("a fala do mod", |r, _| r.shows("Do mod"));
    r.leave();
    std::fs::remove_dir_all("assets/data/dialogue/falas/pt-BR").expect("apagar");
    write("translations/pt-BR/teste.json", "{ quebrado");
    let mut r = Rig::new(true);
    r.until("a fala original", |r, _| r.shows("Primeira"));
    r.leave();
    DialogueLanguage::English.apply();
    write("translations/pt-BR/teste.json", r#"{"lines": {"Primeira": "Traduzida"}}"#);
    let mut r = Rig::new(true);
    r.until("em inglês, a do mod", |r, _| r.shows("Primeira"));
    r.leave();
}

/// O script da música rodando com ela, e o fim que a cena dele toma para si.
const LIVE: &str = r#"class T extends Song {
    var label:FlxText;
    var ended:Bool = false;
    var turn:Int = 0;
    function new() { super('tune'); }
    function onCountdownStart(e) {
        super.onCountdownStart(e);
        label = new FlxText(100, 100, 600, 'espera', 32);
        label.cameras = [PlayState.instance.camHUD];
        PlayState.instance.add(label);
        PlayState.instance.playerStrumline.alpha = 0;
    }
    function onBeatHit(e) {
        super.onBeatHit(e);
        if (e.beat == 8) { turn++; label.text = 'oito ' + turn; PlayState.instance.playerStrumline.alpha = 1; }
        if (e.beat == 16) PlayState.instance.health = 0.5;
    }
    function onSongEnd(e) {
        if (ended) return;
        ended = true;
        e.cancel();
        var last = new FlxText(100, 100, 600, 'cena final', 32);
        last.cameras = [PlayState.instance.camCutscene];
        PlayState.instance.add(last);
        new Sequence([{time: 1, callback: () -> PlayState.instance.endSong(true)}]);
    }
}"#;

fn live() {
    let path = "mods/escolha/scripts/songs/tune.hxc";
    write(path, LIVE);
    let mut r = Rig::lasting(true, 400.0);
    r.until("o texto do script", |r, _| r.shows("espera"));
    assert_eq!(r.state.fx.lanes[1][0].alpha, 0.0, "as setas do jogador começam escondidas");
    r.until("a batida 8", |r, _| r.shows("oito 1"));
    assert_eq!(r.state.fx.lanes[1][0].alpha, 1.0);
    r.until("a vida que o script pôs", |r, _| (r.state.gameplay.stats.health - 0.5).abs() < 0.2);
    r.until("a cena do fim", |r, _| r.shows("cena final"));
    assert!(!r.shows("oito"), "o que o script pôs durante a música sai com ela");
    r.until("o fim", |_, exit| exit == PlayExit::Finished);
    r.leave();

    // Recomeçar no meio: as batidas voltam do começo.
    let mut r = Rig::lasting(true, 400.0);
    r.until("a batida 8", |r, _| r.shows("oito 1"));
    r.tick(KeyFrame { restart: true, ..NONE });
    r.until("a batida 8 outra vez, depois do reinício", |r, _| r.shows("oito 2"));
    r.leave();

    // Preso, sem fim ou quebrado: a música segue sem ele.
    for body in ["while (true) {}", "f(e);", "var a = []; while (true) a.push(new FlxSprite());", "nada.existe.aqui().foi();", "throw 'x';"] {
        write(path, &format!("class T extends Song {{ function new() {{ super('tune'); }} function f(e) {{ {body} }} function onUpdate(e) {{ f(e); }} }}"));
        let mut r = Rig::new(true);
        r.until(body, |_, exit| exit == PlayExit::Finished);
        r.leave();
    }
    std::fs::remove_file(path).expect("apagar");
}

/// Uma semana vem depois da que o mod dela cita, no Story e no Freeplay.
fn order() {
    let level = |after: &str| format!(r##"{{"version": "1.0.0", "name": "S", "titleAsset": "t", "props": [], "background": "#112233", "songs": ["um"], {after} "visible": true}}"##);
    for id in ["week1", "week2", "week3"] {
        write(&format!("mods/escolha/data/levels/{id}.json"), &level(""));
    }
    write("mods/escolha/data/levels/zz.json", &level(r#""after": "week1","#));
    let ids = || active_story_weeks().iter().map(|w| w.id.clone()).collect::<Vec<_>>();
    // `com` pede pelo script; `zz`, pelo JSON.
    assert_eq!(ids(), ["week1", "zz", "week2", "com", "week3", "sem"]);
    assert_eq!(moonlua_engine::song::active_weeks().iter().map(|w| w.id.clone()).collect::<Vec<_>>(), ids());
}

#[test]
fn scenes_and_players_of_a_week() {
    let root = std::env::temp_dir().join(format!("moonlua-scene-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    // A lista de mods é lida uma vez por processo.
    write("mods/escolha/_polymod_meta.json", r#"{"title": "E", "api_version": "0.8.0", "mod_version": "1.0.0"}"#);
    // Os scripts dos menus também são lidos uma vez.
    write("mods/escolha/scripts/menu/Lugar.hxc", "class Lugar extends Module { var minhas = ['com']; function onStateChangeEnd(e) { insertAfterWeek('week2', minhas); } }");
    scenes();
    translated();
    live();
    weeks();
    order();
    let _ = std::fs::remove_dir_all(&root);
}
