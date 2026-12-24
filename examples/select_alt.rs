//! Exercita o backend alternativo (`AltPainter`) do Character Select / Freeplay.
//!
//!   cargo run --release --features alt-backend --example select_alt
//!
//! Modos (`ALT_MODE`):
//!
//! * `real` (padrão): abre a janela, carrega o `SelectScreen` de verdade (VFS, catálogo,
//!   preview) e desenha cada frame pelo `AltPainter` via `SelectScreen::step_with`.
//!   `ALT_SCREEN=freeplay` (padrão) entra direto no Freeplay do 1º personagem;
//!   `ALT_SCREEN=charselect` fica no Character Select.
//! * `synthetic`: sem janela; monta um `DrawList` sintético parecido com o Freeplay
//!   (`ALT_CAPSULES=40` cápsulas por frame).
//!
//! Medidas por frame:
//!
//! * **frame**   = (real) update + montar a lista + `submit`; (sintético) montar + `submit`;
//! * **present** = `AltPainter::present()` (no stub só fecha as estatísticas);
//! * **allocs**  = alocações da thread principal dentro de frame+present (meta: 0).
//!
//! Variáveis comuns: `ALT_FRAMES=600` (frames medidos), `ALT_WARMUP=60` (descartados).
//! Nada aqui toca em áudio, VFS ou no `main` da engine.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::{Duration, Instant};

use macroquad::prelude::*;
use moonlua_engine::menu::MenuContext;
use moonlua_engine::select_adapter::alt_painter::{AltFrameStats, AltPainter};
use moonlua_engine::select_adapter::{Resume, SelectScreen, SelectStep};
use moonlua_engine::settings::{SaveData, Settings};
use moonz_select::ids::CharId;
use moonz_select::engine::Rect as SelRect;
use moonz_select::ids::{FontId, TextureId};
use moonz_select::tuning::layout::ScreenMetrics;
use moonz_select::view::painter::{Align, Blend, DrawList, Painter};

// ---------------------------------------------------------------------------
// Contador de alocações por thread (só o laço principal conta; áudio/preview ficam fora).
// ---------------------------------------------------------------------------

struct CountingAlloc;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

#[inline]
fn bump() {
    let _ = ALLOCS.try_with(|c| c.set(c.get().wrapping_add(1)));
}

fn allocs_now() -> u64 {
    ALLOCS.try_with(Cell::get).unwrap_or(0)
}

// SAFETY: só repassa ao `System` e incrementa um contador `const` thread-local (não aloca).
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        bump();
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        bump();
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        bump();
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn env_u32(name: &str, default: u32, min: u32, max: u32) -> u32 {
    std::env::var(name).ok().and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(default).clamp(min, max)
}

/// Uma "cena" de Freeplay: posições dependem de `t` para o culling variar entre frames.
fn build_frame(list: &mut DrawList, t: f32, capsules: u32) {
    let screen = ScreenMetrics::HD;
    list.begin(screen);
    let (bg, capsule, icons, glow, font) = (TextureId(0), TextureId(1), TextureId(2), TextureId(3), FontId(0));

    list.rect(SelRect::new(0.0, 0.0, screen.width, screen.height), 0x120C_1EFF);
    list.sprite_dst(bg, SelRect::new(0.0, 0.0, 1280.0, 720.0), SelRect::new(0.0, 0.0, 1280.0, 720.0), 0.0, 0xFFFF_FFFF, Blend::Alpha);

    let scroll = (t * 90.0) % 110.0;
    for i in 0..capsules {
        let y = 40.0 + i as f32 * 110.0 - scroll;
        let x = 640.0 + (i as f32 * 0.35 + t).sin() * 30.0;
        list.sprite_dst(capsule, SelRect::new(0.0, 0.0, 600.0, 100.0), SelRect::new(x, y, 600.0, 100.0), 0.0, 0xFFFF_FFFF, Blend::Alpha);
        list.sprite_dst_ex(icons, SelRect::new(0.0, 0.0, 150.0, 150.0), SelRect::new(x + 10.0, y + 10.0, 80.0, 80.0), 0.0, 0xFFFF_FFFF, Blend::Alpha, i % 3 == 0);
        list.text_fmt(font, 32.0, x + 100.0, y + 30.0, 0xFFFF_FFFF, 420.0, Align::Left, format_args!("Song {i:02}"));
        list.text_fmt(font, 20.0, x + 560.0, y + 60.0, 0xC0C0_C0FF, 0.0, Align::Right, format_args!("{}", 100_000 + i * 731));
    }

    // Brilho da cápsula selecionada (aditivo) + escurecimento (multiply).
    list.sprite_dst(glow, SelRect::new(0.0, 0.0, 256.0, 256.0), SelRect::new(600.0, 300.0, 700.0, 140.0), t.sin() * 0.05, 0xFFFF_FF80, Blend::Additive);
    list.sprite_dst(glow, SelRect::new(0.0, 0.0, 256.0, 256.0), SelRect::new(0.0, 0.0, 1280.0, 720.0), 0.0, 0x8080_A0FF, Blend::Multiply);
    list.text(font, 48.0, 40.0, 20.0, 0xFFFF_FFFF, 0.0, Align::Left, "FREEPLAY");
}

struct Series {
    samples: Vec<Duration>,
}

impl Series {
    fn new(cap: usize) -> Self {
        Self { samples: Vec::with_capacity(cap) }
    }

    /// `(média, p50, p99, máx)` em microssegundos; zeros se vazio.
    fn summary(&mut self) -> (f64, f64, f64, f64) {
        if self.samples.is_empty() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        self.samples.sort_unstable();
        let us = |d: Duration| d.as_secs_f64() * 1e6;
        let n = self.samples.len();
        let at = |q: f64| self.samples.get(((n as f64 - 1.0) * q).round() as usize).copied().map_or(0.0, us);
        let mean = self.samples.iter().copied().map(us).sum::<f64>() / n as f64;
        let max = self.samples.last().copied().map_or(0.0, us);
        (mean, at(0.50), at(0.99), max)
    }
}

struct Bench {
    frames: u32,
    warmup: u32,
    frame_t: Series,
    present_t: Series,
    allocs: Vec<u64>,
    last: AltFrameStats,
}

impl Bench {
    fn new(frames: u32, warmup: u32) -> Self {
        let n = frames as usize;
        Self { frames, warmup, frame_t: Series::new(n), present_t: Series::new(n), allocs: Vec::with_capacity(n), last: AltFrameStats::default() }
    }

    /// Registra um frame (as `Vec` já têm capacidade: `push` não aloca até `frames`).
    fn record(&mut self, i: u32, frame: Duration, present: Duration, allocs: u64, stats: AltFrameStats) {
        self.last = stats;
        if i >= self.warmup && self.allocs.len() < self.allocs.capacity() {
            self.frame_t.samples.push(frame);
            self.present_t.samples.push(present);
            self.allocs.push(allocs);
        }
    }

    fn report(&mut self, label: &str, painter: &AltPainter, extra: &str, wall: Duration, caps: Option<(usize, usize)>) {
        let measured = self.frame_t.samples.len();
        let (fm, f50, f99, fmax) = self.frame_t.summary();
        let (pm, p50, p99, pmax) = self.present_t.summary();
        let (sw, sh) = painter.screen();
        let total_allocs: u64 = self.allocs.iter().sum();
        let frames_with_allocs = self.allocs.iter().filter(|&&a| a > 0).count();
        let max_allocs = self.allocs.iter().copied().max().unwrap_or(0);
        let last = self.last;
        let frame_label = if label.starts_with("real") { "frame (update+build+submit)" } else { "frame (build+submit)       " };

        println!("[select_alt] modo {label}: AltPainter (stub), {measured}/{} frames medidos (+{} de aquecimento){extra}", self.frames, self.warmup);
        println!("[select_alt] {frame_label} µs: média {fm:8.2}  p50 {f50:8.2}  p99 {f99:8.2}  máx {fmax:8.2}");
        println!("[select_alt] present                     µs: média {pm:8.2}  p50 {p50:8.2}  p99 {p99:8.2}  máx {pmax:8.2}");
        println!("[select_alt] alocações (thread principal, frame+present): total {total_allocs}, frames com alocação {frames_with_allocs}, máx/frame {max_allocs}");
        println!(
            "[select_alt] último frame: {} rect, {} sprite ({} girados, {} aditivo, {} multiply), {} texto ({} bytes), {} lote(s), {} culled, {} ignorado(s), overdraw {:.2}×",
            last.rects, last.sprites, last.sprites_rotated, last.additive, last.multiply, last.texts, last.text_bytes,
            last.batches, last.culled, last.skipped, last.overdraw(sw, sh)
        );
        let caps = caps.map_or(String::new(), |(c, t)| format!("; capacidades do DrawList: {c} cmds / {t} bytes"));
        println!(
            "[select_alt] {} frame(s) apresentados em {:.1} ms{caps}; submits extras: {}",
            painter.frames_presented(),
            wall.as_secs_f64() * 1e3,
            painter.extra_submits()
        );
    }
}

fn run_synthetic(frames: u32, warmup: u32) {
    let capsules = env_u32("ALT_CAPSULES", 40, 0, 10_000);
    let mut list = DrawList::default();
    let mut painter = AltPainter::new();
    let mut bench = Bench::new(frames, warmup);
    let dt = 1.0 / 60.0;

    let wall = Instant::now();
    for i in 0..(warmup + frames) {
        let t = i as f32 * dt;
        let a0 = allocs_now();
        let f0 = Instant::now();
        build_frame(&mut list, t, capsules);
        painter.submit(&list);
        let f1 = Instant::now();
        let stats = painter.present();
        let f2 = Instant::now();
        let a1 = allocs_now();
        bench.record(i, f1 - f0, f2 - f1, a1.wrapping_sub(a0), stats);
    }
    let wall = wall.elapsed();
    bench.report("synthetic", &painter, &format!(", {capsules} cápsulas"), wall, Some(list.capacities()));
}

async fn run_real(frames: u32, warmup: u32) {
    let freeplay = !std::env::var("ALT_SCREEN").is_ok_and(|v| v.trim().eq_ignore_ascii_case("charselect"));
    let settings = Settings::load();
    let save = SaveData::load();
    let mut ctx = MenuContext::load();
    let vol = settings.volume_linear();
    let resume = freeplay.then_some(Resume { ch: CharId(0), skin: 0 });

    let t_open = Instant::now();
    let mut select = SelectScreen::open(&save, vol, resume);
    let open_ms = t_open.elapsed().as_secs_f64() * 1e3;
    let cat = select.catalog();
    if freeplay && cat.chars.is_empty() {
        eprintln!("[select_alt] catálogo sem personagens: Freeplay indisponível, medindo o Character Select");
    }
    let extra = format!(
        ", tela {}, {} personagem(ns), {} música(s), {} fallback(s), open {open_ms:.1} ms",
        if freeplay { "freeplay" } else { "charselect" },
        cat.chars.len(),
        cat.songs.len(),
        select.fallbacks
    );

    let mut painter = AltPainter::new();
    let mut bench = Bench::new(frames, warmup);
    let dt = 1.0 / 60.0; // dt fixo: medição reprodutível, independente do vsync

    let wall = Instant::now();
    let mut ran = 0u32;
    for i in 0..(warmup + frames) {
        ctx.tick(dt);
        let a0 = allocs_now();
        let f0 = Instant::now();
        let step = select.step_with(dt, &mut ctx, vol, Some(&mut painter));
        let f1 = Instant::now();
        let stats = painter.present();
        let f2 = Instant::now();
        let a1 = allocs_now();
        bench.record(i, f1 - f0, f2 - f1, a1.wrapping_sub(a0), stats);
        ran = i + 1;
        if step != SelectStep::Stay {
            eprintln!("[select_alt] a tela pediu {step:?} no frame {i}; encerrando a medição");
            break;
        }
        // Nada é desenhado pelo macroquad: só mantém a janela viva.
        clear_background(BLACK);
        next_frame().await;
    }
    let wall = wall.elapsed();
    if ran < warmup + frames {
        eprintln!("[select_alt] só {ran} frame(s) executados");
    }
    bench.report("real", &painter, &extra, wall, None);
    select.close(&mut ctx);
}

fn window_conf() -> Conf {
    Conf { window_title: "MoonLua Engine: select_alt".to_owned(), window_width: 1280, window_height: 720, high_dpi: false, ..Default::default() }
}

fn main() {
    let frames = env_u32("ALT_FRAMES", 600, 1, 1_000_000);
    let warmup = env_u32("ALT_WARMUP", 60, 0, 100_000);
    let synthetic = std::env::var("ALT_MODE").is_ok_and(|v| v.trim().eq_ignore_ascii_case("synthetic"));
    if synthetic {
        run_synthetic(frames, warmup);
    } else {
        macroquad::Window::from_config(window_conf(), run_real(frames, warmup));
    }
}
