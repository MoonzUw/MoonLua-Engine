//! Conversas do V-Slice, do `.hxc` da música até a última textura devolvida: antes da música, pulada, e depois dela. Um teste
//! só: a cwd é do processo.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moonlua_engine::audio::SongAudio;
use moonlua_engine::chart::Chart;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderCmd, RenderList, Tex, TexId, TextMetrics, TextureStore, LOGICAL_HD};
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{KeyFrame, PlayCtx, PlayExit, PlayFrame, PlayState, SongSource};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;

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

impl Rig {
    fn new(story: bool) -> Self {
        let meta = r#"{"songName": "T", "timeChanges": [{"t": 0, "bpm": 6000}], "playData": {"characters": {"player": "bf", "opponent": "dad"}, "stage": "x"}}"#;
        let mut chart = Chart::from_vslice(r#"{"scrollSpeed": {"normal": 1}, "notes": {"normal": [{"t": 1, "d": 4}]}, "events": []}"#, meta, None).expect("chart");
        chart.files.song = Some("tune".into());
        let mut store = Store::default();
        let scene = PlayScene::load_with(&mut store, &chart);
        let settings = Settings::default();
        let src = SongSource { chart, audio_dir: PathBuf::from("tune"), label: "teste".into() };
        let state = PlayState::from_parts(src, None, &settings, scene, SongAudio::silent(5.0));
        let state = if story { state.with_story_videos() } else { state.with_dialogues() };
        Self { state, store, settings, skin: NoteSkin2D::fallback(), frame: PlayFrame::default() }
    }

    fn tick(&mut self, keys: KeyFrame) -> PlayExit {
        let ctx = PlayCtx { skin: &self.skin, settings: &self.settings, story: None, fps: 60, show_debug: false };
        let exit = self.state.step(0.05, &keys, &ctx, &mut self.frame);
        self.state.sync_video(&mut self.store);
        exit
    }

    fn texts(&mut self) -> Vec<String> {
        let ctx = PlayCtx { skin: &self.skin, settings: &self.settings, story: None, fps: 60, show_debug: false };
        let mut list = RenderList::default();
        list.begin(LOGICAL_HD);
        self.state.render(&mut list, &Mono, &self.frame, &ctx);
        list.cmds()
            .iter()
            .filter_map(|c| match c {
                RenderCmd::Text { font: FontId::Vcr, start, len, .. } => Some(list.text_of(*start, *len).to_owned()),
                _ => None,
            })
            .collect()
    }
}

const ENTER: KeyFrame = KeyFrame { pause: true, ..NONE };
const SKIP: KeyFrame = KeyFrame { restart: true, ..NONE };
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

#[test]
fn conversations_around_a_song() {
    let root = std::env::temp_dir().join(format!("moonlua-talk-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    let script = |guard: &str| {
        format!(
            "class T extends Song {{ function new() {{ super('tune'); }}\n function onCountdownStart(e) {{ {guard} talk(); }}\n\
             function talk() {{ PlayState.instance.startConversation('hello'); }}\n\
             function onSongEnd(e) {{ PlayState.instance.startConversation('bye'); }} }}"
        )
    };
    write("assets/scripts/songs/tune.hxc", &script("if (!PlayStatePlaylist.isStoryMode) return;"));
    for (id, first) in [("hello", "Oi, tudo bem?"), ("bye", "Tchau")] {
        write(
            &format!("assets/data/dialogue/conversations/{id}.json"),
            &format!(
                r##"{{"backdrop": {{"type": "solid", "fadeTime": 0, "color": "#80FFFFFF"}}, "music": {{"asset": ""}}, "outro": {{"type": "fade", "fadeTime": 0.2}},
                "dialogue": [{{"speaker": "a", "speakerAnimation": "talk-x", "box": "b", "boxAnimation": "idle", "text": ["{first}", " E mais."]}},
                             {{"speaker": "sumiu", "speakerAnimation": "talk", "box": "b", "boxAnimation": "idle", "text": ["Fim"]}}]}}"##
            ),
        );
    }
    write("assets/data/dialogue/speakers/a.json", r#"{"name": "A", "assetPath": "shared:talk/sheet", "offsets": [-10, 5], "animations": [{"name": "talk", "prefix": "f"}]}"#);
    write(
        "assets/data/dialogue/boxes/b.json",
        r##"{"name": "B", "assetPath": "talk/sheet", "offsets": [0, 0], "text": {"offsets": [10, 10], "width": 120, "color": "#000000", "size": 20, "shadowWidth": 0},
            "animations": [{"name": "idle", "prefix": "f", "looped": true}]}"##,
    );
    write("assets/images/talk/sheet.png", "x");
    write("assets/images/talk/sheet.xml", r#"<TextureAtlas><SubTexture name="f0000" x="0" y="0" width="10" height="20"/></TextureAtlas>"#);

    // Fora do Story o script não abre conversa: a contagem começa logo.
    let mut r = Rig::new(false);
    r.tick(NONE);
    assert!(!r.frame.talking);

    let mut r = Rig::new(true);
    let scene = r.store.live.len();
    r.tick(NONE);
    assert_eq!(r.store.live.len(), scene + 1, "a folha dividida abre uma vez");
    for _ in 0..4 {
        r.tick(NONE);
    }
    assert!(r.frame.talking);
    let partial = r.texts().concat();
    assert!("Oi, tudo bem?".starts_with(&partial) && !partial.is_empty() && partial.len() < 13, "{partial:?}");
    // Enter completa, continua na mesma caixa e quebra na largura dela (10 letras).
    r.tick(ENTER);
    assert_eq!(r.texts(), ["Oi, tudo ", "bem?"]);
    r.tick(ENTER);
    r.tick(ENTER);
    assert_eq!(r.texts().concat(), "Oi, tudo bem? E mais.");
    r.tick(ENTER);
    r.tick(ENTER);
    assert_eq!(r.texts(), ["Fim"], "sem quem fala, a caixa segue");
    r.tick(ENTER);
    let mut frames = 0;
    while r.frame.talking {
        r.tick(NONE);
        frames += 1;
        assert!(frames < 50, "não saiu da conversa");
    }
    assert_eq!(r.store.live.len(), scene, "as imagens da conversa voltaram");

    // A música acaba e vem a outra conversa, que R pula; só então sai.
    let mut exit = PlayExit::Stay;
    for i in 0..400 {
        if exit == PlayExit::Finished {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        let talking = r.store.live.len() > scene;
        exit = r.tick(if talking && i % 2 == 0 { SKIP } else { NONE });
    }
    assert_eq!(exit, PlayExit::Finished);
    r.state.release(&mut r.store);
    assert!(r.store.live.is_empty(), "sobraram {:?}", r.store.live);

    // Script que não pergunta pelo Story: vale sempre. Esc sai da música.
    write("assets/scripts/songs/tune.hxc", &script(""));
    let mut r = Rig::new(false);
    r.tick(NONE);
    assert!(r.frame.talking);
    assert_eq!(r.tick(KeyFrame { back: true, ..NONE }), PlayExit::Back);
    r.state.release(&mut r.store);
    assert!(r.store.live.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}
