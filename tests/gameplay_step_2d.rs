//! Gameplay inteiro na lib (Lote 4 do port para wgpu): `PlayState::step` + `PlayState::render` (mundo + HUD +
//! FPS + Story + painel F1) numa única `RenderList`, **zero alocação por frame** depois do aquecimento, sem
//! nenhum marcador `Legacy`. Sem assets, sem janela e sem GPU: cena placeholder e relógio de fallback
//! (`SongAudio::silent`, que segue o tempo real — por isso o laço dorme um pouco a cada frame).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use moonlua_engine::audio::SongAudio;
use moonlua_engine::chart::{Chart, Side};
use moonlua_engine::gfx::{FontId, RenderCmd, RenderList, TextMetrics, View, LOGICAL_HD};
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::rhythm::NoteState;
use moonlua_engine::play::{KeyFrame, PlayCtx, PlayExit, PlayFrame, PlayState, SongSource};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::song::Difficulty;
use moonlua_engine::story::StoryRun;

struct CountingAlloc;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

fn allocs_now() -> u64 {
    ALLOCS.try_with(Cell::get).unwrap_or(0)
}

// SAFETY: só repassa ao `System` e incrementa um contador `const` thread-local (não aloca).
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get().wrapping_add(1)));
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get().wrapping_add(1)));
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get().wrapping_add(1)));
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.5
    }
}

/// 600 BPM: contagem de 400 ms e notas dos dois lados a cada 50 ms por ~4 s (hits, misses, sustains,
/// oponente cantando e a câmera trocando de foco).
fn busy_chart() -> Chart {
    let mut sections = Vec::new();
    for s in 0..40 {
        let notes: Vec<String> = (0..8)
            .map(|i| {
                let t = s * 100 + i * 12;
                let lane = (i + s) % 8;
                let sus = if i == 3 { 60 } else { 0 };
                format!("[{t},{lane},{sus}]")
            })
            .collect();
        sections.push(format!(
            r#"{{"lengthInSteps":4,"mustHitSection":{},"sectionNotes":[{}]}}"#,
            s % 2 == 0,
            notes.join(",")
        ));
    }
    let json = format!(
        r#"{{"song":{{"song":"Cheia","bpm":600,"speed":1.3,"needsVoices":false,"notes":[{}]}}}}"#,
        sections.join(",")
    );
    Chart::from_json_str(&json).expect("chart")
}

fn headless(settings: &Settings) -> PlayState {
    let chart = busy_chart();
    let scene = PlayScene::placeholder(&chart);
    let audio = SongAudio::silent(chart.end_ms() + 2000.0);
    let src = SongSource { chart, audio_dir: PathBuf::from("cheia"), label: "teste".into() };
    PlayState::from_parts(src, Some(Difficulty::Hard), settings, scene, audio)
}

/// Teclas do frame `f`: aperta a faixa quando uma nota do jogador está a até 25 ms (acerto "Sick"), menos em
/// algumas janelas (as notas passam = misses); segura quase sempre (sustains, com alguns largados).
fn keys_at(f: u32, state: &PlayState, song_ms: f64) -> KeyFrame {
    let mut k = KeyFrame::default();
    let skip = f % 200 >= 140;
    for n in &state.gameplay.notes {
        if n.note.side == Side::Player && n.state == NoteState::Pending && (n.note.time_ms - song_ms).abs() <= 25.0 && !skip {
            k.lanes.pressed[n.note.direction.index()] = true;
        }
    }
    k.lanes.held = [f % 40 < 37; 4];
    k
}

#[test]
fn step_and_render_zero_alloc_per_frame_after_warmup() {
    let settings = Settings { show_fps: true, ..Settings::default() };
    let skin = NoteSkin2D::fallback();
    let run = StoryRun::new("w".into(), vec![PathBuf::from("a"), PathBuf::from("b")], Difficulty::Hard).expect("semana");
    let mut state = headless(&settings);
    let mut frame = PlayFrame::default();
    let mut out = RenderList::default();
    let mut show_debug = true;

    let tick = |f: u32, state: &mut PlayState, frame: &mut PlayFrame, out: &mut RenderList, show_debug: &mut bool| {
        std::thread::sleep(Duration::from_millis(4));
        let pc = PlayCtx { skin: &skin, settings: &settings, story: Some(&run), fps: 55 + (f % 10) as i32, show_debug: *show_debug };
        let keys = keys_at(f, state, frame.song_ms);
        let exit = state.step(1.0 / 60.0, &keys, &pc, frame);
        assert_ne!(exit, PlayExit::Back);
        if frame.toggle_debug {
            *show_debug = !*show_debug;
        }
        let pc = PlayCtx { show_debug: *show_debug, ..pc };
        out.begin(LOGICAL_HD);
        state.render(out, &Mono, frame, &pc);
    };

    // Aquecimento: contagem, primeiros acertos/misses, todos os textos e capacidades vistos uma vez.
    for f in 0..300 {
        tick(f, &mut state, &mut frame, &mut out, &mut show_debug);
    }
    assert!(frame.song_ms > 0.0, "a música precisa ter começado no aquecimento ({} ms)", frame.song_ms);
    let before = allocs_now();
    assert!(before > 0, "o contador de alocações precisa estar ativo");
    for f in 300..900 {
        tick(f, &mut state, &mut frame, &mut out, &mut show_debug);
    }
    let allocs = allocs_now() - before;
    let stats = &state.gameplay.stats;
    assert!(stats.misses > 0 && stats.score > 0, "o laço precisa ter tido acertos e misses ({} misses, {} pontos, {:.0} ms)", stats.misses, stats.score, frame.song_ms);
    assert!(!stats.is_dead(), "a medição tem que ser com a música rodando, não no Game Over");
    assert_eq!(allocs, 0, "step + render alocaram {allocs} vez(es) em 600 frames");

    // Forma do frame: câmera do mundo primeiro; nada de Legacy.
    let cmds = out.cmds();
    assert_eq!(cmds.first(), Some(&RenderCmd::SetView(state.scene.camera.view())));
    assert_eq!((out.legacy_count(), out.skipped()), (0, 0));
}

#[test]
fn render_is_world_then_hud_in_one_list() {
    let settings = Settings::default();
    let skin = NoteSkin2D::fallback();
    let mut state = headless(&settings);
    let mut frame = PlayFrame::default();
    let pc = PlayCtx { skin: &skin, settings: &settings, story: None, fps: 60, show_debug: false };
    state.step(1.0 / 60.0, &KeyFrame::default(), &pc, &mut frame);

    let mut world = RenderList::default();
    world.begin(LOGICAL_HD);
    state.scene.render_world(&mut world);
    let mut full = RenderList::default();
    full.begin(LOGICAL_HD);
    state.render(&mut full, &Mono, &frame, &pc);

    // O mundo abre a lista, igual ao `draw_world()` que o macroquad desenhava antes num `draw_now` separado
    // (que também terminava na câmera da tela); o HUD vem depois.
    let (w, f) = (world.cmds(), full.cmds());
    assert_eq!(w.last(), Some(&RenderCmd::SetView(View::screen(LOGICAL_HD))));
    assert_eq!(&f[..w.len()], w);
    assert!(f.len() > w.len() + 50, "HUD: {} comandos", f.len() - w.len());
    assert_eq!(full.legacy_count(), 0);
}
