mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use moonz_select::engine::{AudioPreview, PreviewRequest};
use moonz_select::ids::*;
use moonz_select::state::input::Action;
use moonz_select::state::preview::{PreviewBackend, PreviewWorker};

#[test]
fn rapid_navigation_makes_a_single_request_after_settling() {
    let mut h = Harness::new(MockVfs::all_present(), 60);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    let base = h.audio.requests.len();
    assert_eq!(base, 1, "preview da seleção inicial");

    // 20 passos em ~1 s: nenhum pedido novo enquanto navega.
    for _ in 0..20 {
        h.tap(Action::Down);
        h.wait(0.02);
    }
    assert_eq!(h.audio.requests.len(), base, "durante a navegação não há I/O");
    assert!(!h.audio.stops.is_empty(), "o preview anterior foi parado");

    h.wait(0.4); // debounce 0.25 s
    assert_eq!(h.audio.requests.len(), base + 1);
    let r = *h.audio.requests.last().unwrap();
    assert_eq!(r.token, h.m.flow.fp.preview.token());
    assert!(r.looped && r.end_ms > r.start_ms);
    assert!((r.volume - 0.7).abs() < 1e-6);
}

#[test]
fn requests_respect_min_gap() {
    let mut h = Harness::new(MockVfs::all_present(), 60);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    // Passos espaçados ~0.26 s (logo após o debounce): cada um gera 1 pedido, mas nunca < min_gap.
    let mut times: Vec<f64> = Vec::new();
    for _ in 0..6 {
        h.tap(Action::Down);
        let before = h.audio.requests.len();
        for _ in 0..40 {
            h.frame();
            if h.audio.requests.len() > before {
                times.push(h.clock.0);
                break;
            }
        }
    }
    for w in times.windows(2) {
        assert!(w[1] - w[0] >= 0.12 - 1e-6, "gap {}", w[1] - w[0]);
    }
}

#[test]
fn confirm_and_leave_stop_preview() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    let stops = h.audio.stops.len();
    h.tap(Action::Accept);
    assert!(h.audio.stops.len() > stops, "confirmar para o preview");
    assert!(!h.m.flow.fp.preview.is_pending());
}

// ---------------------------------------------------------------------------
// Worker
// ---------------------------------------------------------------------------

struct SlowBackend {
    log: Arc<Mutex<Vec<(&'static str, u32)>>>,
    prep: Duration,
}
impl PreviewBackend for SlowBackend {
    fn prepare(&mut self, req: &PreviewRequest) -> bool {
        self.log.lock().unwrap().push(("prepare", req.token));
        std::thread::sleep(self.prep);
        true
    }
    fn commit(&mut self, req: &PreviewRequest) -> f64 {
        self.log.lock().unwrap().push(("commit", req.token));
        42.5
    }
    fn stop(&mut self, _: f32) {
        self.log.lock().unwrap().push(("stop", 0));
    }
}

fn req(token: u32) -> PreviewRequest {
    PreviewRequest { token, sound: SoundId(1), start_ms: 0, end_ms: 1000, volume: 0.7, fade_in: 2.0, fade_out: 2.0, looped: true }
}

fn wait_until(mut f: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(3), "timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn worker_coalesces_a_burst_and_never_blocks_the_caller() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut w = PreviewWorker::spawn(SlowBackend { log: log.clone(), prep: Duration::from_millis(40) });

    let t0 = Instant::now();
    for tok in 1..=40 {
        w.request(req(tok));
        std::thread::sleep(Duration::from_millis(1));
    }
    // 40 pedidos com backend de 40 ms/cada não podem custar ao chamador mais que alguns ms por pedido.
    assert!(t0.elapsed() < Duration::from_millis(400), "request() bloqueou: {:?}", t0.elapsed());

    wait_until(|| w.playing().is_some_and(|p| p.token == 40));
    let l = log.lock().unwrap().clone();
    let prepares = l.iter().filter(|e| e.0 == "prepare").count();
    let commits: Vec<u32> = l.iter().filter(|e| e.0 == "commit").map(|e| e.1).collect();
    assert!(prepares <= 4, "I/O deveria ser coalescido, houve {prepares} prepares");
    assert_eq!(*commits.last().unwrap(), 40, "só a geração mais nova toca");
    assert_eq!(w.playing().unwrap().started_at, 42.5);
}

#[test]
fn worker_discards_result_if_stopped_during_io() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut w = PreviewWorker::spawn(SlowBackend { log: log.clone(), prep: Duration::from_millis(80) });
    w.request(req(1));
    std::thread::sleep(Duration::from_millis(20)); // prepare em andamento
    w.stop(0.1);
    std::thread::sleep(Duration::from_millis(200));
    assert!(w.playing().is_none());
    assert!(!log.lock().unwrap().iter().any(|e| e.0 == "commit"), "resultado obsoleto não pode tocar");
}

#[test]
fn worker_shuts_down_on_drop() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let t0 = Instant::now();
    {
        let mut w = PreviewWorker::spawn(SlowBackend { log, prep: Duration::from_millis(10) });
        w.request(req(1));
    }
    assert!(t0.elapsed() < Duration::from_secs(1), "Drop deve juntar a thread");
}
