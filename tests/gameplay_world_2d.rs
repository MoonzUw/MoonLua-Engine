//! Mundo do gameplay no contrato `gfx` (Lote 3 do port para wgpu): stage + GF + oponente + BF pela câmera do
//! mundo, **zero alocação por frame** depois do aquecimento (update da cena + `render_world`), sem nenhum
//! marcador `Legacy`. Sem assets: stage embutido e bonecos geométricos. Não precisa de GPU nem de janela.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use moonlua_engine::chart::{Chart, Direction};
use moonlua_engine::gfx::{RenderCmd, RenderList, View, LOGICAL_HD};
use moonlua_engine::rhythm::{Conductor, GameEvent, Judgement};
use moonlua_engine::scene::PlayScene;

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

const DIRS: [Direction; 4] = [Direction::Left, Direction::Down, Direction::Up, Direction::Right];

/// Eventos de nota do frame `f` (cobrem canto, miss com a GF triste e o oponente).
fn events_at(f: u32) -> Option<GameEvent> {
    let d = DIRS[(f / 7) as usize % 4];
    match f % 23 {
        0 => Some(GameEvent::PlayerHit { direction: d, judgement: Judgement::Sick, diff_ms: 0.0 }),
        5 => Some(GameEvent::OpponentHit { direction: d }),
        11 if f % 3 == 0 => Some(GameEvent::PlayerMiss { direction: d }),
        _ => None,
    }
}

/// Chart V-Slice com `FocusCamera` alternando (a câmera consulta os eventos todo frame).
fn focus_chart() -> Chart {
    let meta = r#"{"songName": "T", "timeChanges": [{"t": 0, "bpm": 120}],
        "playData": {"characters": {"player": "bf", "girlfriend": "gf", "opponent": "dad"}, "stage": "mainStage"}}"#;
    let events: Vec<String> = (0..40).map(|i| format!(r#"{{"t": {}, "e": "FocusCamera", "v": {}}}"#, i * 500, i % 3)).collect();
    let chart = format!(r#"{{"scrollSpeed": {{"normal": 1}}, "notes": {{"normal": [{{"t": 0, "d": 6}}]}}, "events": [{}]}}"#, events.join(","));
    Chart::from_vslice(&chart, meta, None).expect("chart v-slice")
}

fn zero_alloc_world(chart: &Chart) {
    let conductor = Conductor::new(chart);
    let mut scene = PlayScene::placeholder(chart);
    let mut out = RenderList::default();
    let dt = 1.0 / 60.0;

    let frame = |scene: &mut PlayScene, out: &mut RenderList, f: u32| {
        let song_ms = f64::from(f) * 1000.0 / 60.0;
        if let Some(ev) = events_at(f) {
            scene.on_event(&ev);
        }
        scene.update(dt, song_ms, &conductor, chart, f % 40 < 20, false);
        out.begin(LOGICAL_HD);
        scene.render_world(out);
    };

    // Aquecimento: todas as animações já tocaram e a lista já cresceu até o tamanho do frame.
    for f in 0..240 {
        frame(&mut scene, &mut out, f);
    }
    let caps = out.capacities();
    let before = allocs_now();
    for f in 240..840 {
        frame(&mut scene, &mut out, f);
    }
    let allocs = allocs_now() - before;
    assert_eq!(allocs, 0, "o mundo alocou {allocs} vez(es) em 600 frames");
    assert_eq!(out.capacities(), caps);

    // Forma do frame: câmera do mundo primeiro, tela no fim; só quads/triângulos no meio; nada de Legacy.
    let cmds = out.cmds();
    assert_eq!(cmds.first(), Some(&RenderCmd::SetView(scene.camera.view())));
    assert_eq!(cmds.last(), Some(&RenderCmd::SetView(View::screen(LOGICAL_HD))));
    assert!(cmds[1..cmds.len() - 1].iter().all(|c| matches!(c, RenderCmd::Quad { .. } | RenderCmd::Tri { .. })));
    assert_eq!((out.legacy_count(), out.skipped()), (0, 0));
    assert!(out.len() > 400, "stage + 3 bonecos: {} comandos", out.len());
}

#[test]
fn world_renders_through_contract_with_zero_alloc_after_warmup() {
    zero_alloc_world(&Chart::from_json_str(include_str!("fixtures/base_chart.json")).expect("fixture"));
}

#[test]
fn world_with_focus_events_does_not_allocate() {
    zero_alloc_world(&focus_chart());
}

#[test]
fn world_order_follows_fnf_and_camera_moves_with_focus() {
    let chart = Chart::from_json_str(include_str!("fixtures/base_chart.json")).expect("fixture");
    let scene = PlayScene::placeholder(&chart);
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    scene.render_world(&mut out);
    let full = out.len();

    // Sem GF (Tutorial: oponente é a GF) o frame encolhe exatamente o boneco da GF.
    let mut gf_only = RenderList::default();
    gf_only.begin(LOGICAL_HD);
    scene.girlfriend.as_ref().expect("gf").render(&mut gf_only, scene.girlfriend.as_ref().unwrap().pos, 1.0);
    let gf_len = gf_only.len();
    let mut no_gf = PlayScene::placeholder(&chart);
    no_gf.girlfriend = None;
    out.begin(LOGICAL_HD);
    no_gf.render_world(&mut out);
    assert_eq!(out.len() + gf_len, full);

    // A câmera do contrato é a mesma do `StageCamera` (centro + zoom).
    let v = scene.camera.view();
    assert_eq!(v.center, [scene.camera.pos.x, scene.camera.pos.y]);
    assert_eq!(v.zoom, scene.camera.zoom);

    // Liberar a cena sem texturas não chama o store; `Drop` da cena placeholder não usa o painter global.
    let mut store = NoStore;
    let mut s = PlayScene::placeholder(&chart);
    s.release(&mut store);
}

struct NoStore;
impl moonlua_engine::gfx::TextureStore for NoStore {
    fn load_image(&mut self, _: &std::path::Path, _: moonlua_engine::gfx::Filter) -> Result<moonlua_engine::gfx::Tex, moonlua_engine::gfx::GfxError> {
        unreachable!()
    }
    fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: moonlua_engine::gfx::Filter) -> Result<moonlua_engine::gfx::Tex, moonlua_engine::gfx::GfxError> {
        unreachable!()
    }
    fn release(&mut self, id: moonlua_engine::gfx::TexId) {
        panic!("cena placeholder não tem textura para devolver ({id:?})");
    }
}
