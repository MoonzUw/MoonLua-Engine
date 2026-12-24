//! Protótipo winit + wgpu do Character Select / Freeplay.
//!
//!   cargo run --release --features wgpu-backend --example select_wgpu
//!
//! Variáveis:
//!
//! * `WGPU_PRESENT=fifo|mailbox|immediate` (padrão `fifo`; se o driver não suportar, cai em fifo e avisa);
//! * `WGPU_MODE=real|synthetic` (padrão `real`):
//!   * `real`: abre o `SelectScreen` de verdade **sem macroquad**: texturas decodificadas na CPU
//!     (`SelectScreen::open_cpu` / `CpuVfs`), teclado e mouse direto do winit (`WinitInput`),
//!     desenho via `SelectScreen::step_frame(.., &mut WgpuPainter)`. Uma janela só.
//!   * `synthetic`: sem macroquad; `DrawList` sintético de Freeplay (`WGPU_CAPSULES=40`).
//! * `WGPU_SCREEN=freeplay|charselect` (modo real; padrão `freeplay`);
//! * `WGPU_FRAMES=600`, `WGPU_WARMUP=60`;
//! * backend: Vulkan primeiro e, se falhar, Metal / DX12 / GL automaticamente (avisa no log);
//!   `WGPU_BACKEND=vulkan|gl|dx12|metal` (ou lista `vulkan,gl`) força só esses, como num launcher;
//! * `MOONLUA_FONT=<arquivo .ttf/.otf>` (opcional; senão `fonts/vcr.ttf` nas raízes do VFS, e sem ela a
//!   ProggyClean embutida).
//!
//! Medidas por frame (µs):
//!
//! * **frame**   = (real) update + montar `DrawList` + `submit` (vértices na CPU); (sintético) montar + `submit`;
//! * **sync**    = uploads de textura pendentes (≈0 depois do aquecimento);
//! * **present** = acquire + (upload de vértices + render pass + `queue.submit`) + `surface.present()`,
//!   com as três partes também em separado;
//! * **intervalo** = tempo entre o início de dois frames (o ritmo real, inclui o present mode).
//!
//! Fechar a janela encerra a medição; no modo real o Esc é o "voltar" da própria tela (sair do
//! Character Select encerra), no sintético o Esc fecha. Nada aqui toca em áudio, VFS ou no `main`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use moonlua_engine::select_adapter::vfs::Roots;
use moonlua_engine::select_adapter::input::WinitInput;
use moonlua_engine::select_adapter::wgpu_painter::{find_select_font, PresentChoice, PresentTimes, WgpuPainter};
use moonz_select::engine::Rect as SelRect;
use moonz_select::ids::{FontId, TextureId};
use moonz_select::tuning::layout::ScreenMetrics;
use moonz_select::view::painter::{Align, Blend, DrawList, Painter};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::window::{Window, WindowId};

// ---------------------------------------------------------------------------
// Contador de alocações por thread (igual ao select_alt).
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

// ---------------------------------------------------------------------------
// Janela winit bombeada de dentro do laço de medição.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct App {
    window: Option<Arc<Window>>,
    closed: bool,
    resized: Option<PhysicalSize<u32>>,
    error: Option<String>,
    /// `true` (sintético): Esc fecha. `false` (real): Esc vai para a tela como "voltar".
    esc_closes: bool,
    input: WinitInput,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("MoonLua Engine: select_wgpu")
            .with_inner_size(PhysicalSize::new(1280u32, 720u32));
        match el.create_window(attrs) {
            Ok(w) => self.window = Some(Arc::new(w)),
            Err(e) => self.error = Some(format!("create_window: {e}")),
        }
    }

    fn window_event(&mut self, _el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        self.input.on_event(&event);
        match event {
            WindowEvent::CloseRequested => self.closed = true,
            WindowEvent::Resized(s) => self.resized = Some(s),
            WindowEvent::KeyboardInput { event: KeyEvent { logical_key: Key::Named(NamedKey::Escape), state: ElementState::Pressed, .. }, .. }
                if self.esc_closes =>
            {
                self.closed = true
            }
            _ => {}
        }
    }
}

struct Host {
    el: EventLoop<()>,
    app: App,
}

impl Host {
    /// Cria o event loop e bombeia até a janela existir.
    fn new(esc_closes: bool) -> Result<Self, String> {
        let mut b = EventLoop::builder();
        #[cfg(target_os = "linux")]
        {
            winit::platform::x11::EventLoopBuilderExtX11::with_any_thread(&mut b, true);
            winit::platform::wayland::EventLoopBuilderExtWayland::with_any_thread(&mut b, true);
        }
        let el = b.build().map_err(|e| format!("event loop: {e}"))?;
        let mut h = Self { el, app: App { esc_closes, ..App::default() } };
        for _ in 0..200 {
            h.pump();
            if h.app.window.is_some() {
                return Ok(h);
            }
            if let Some(e) = h.app.error.take() {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err("a janela winit não abriu".to_owned())
    }

    /// `false` = janela fechada.
    fn pump(&mut self) -> bool {
        match self.el.pump_app_events(Some(Duration::ZERO), &mut self.app) {
            PumpStatus::Exit(_) => false,
            PumpStatus::Continue => !self.app.closed,
        }
    }

    fn painter(&self, choice: PresentChoice, backends: wgpu::Backends, font: Option<std::path::PathBuf>) -> Result<WgpuPainter, String> {
        let window = self.app.window.clone().ok_or("sem janela")?;
        let font = font.or_else(|| find_select_font(&Roots::from_cwd()));
        match &font {
            Some(p) => eprintln!("[select_wgpu] fonte: {}", p.display()),
            None => eprintln!(
                "[select_wgpu] fonts/vcr.ttf ausente em todas as raízes: usando a ProggyClean embutida \
                 (copie fonts/vcr.ttf do funkin.assets para assets/fonts/ ou use MOONLUA_FONT=<arquivo>)"
            ),
        }
        WgpuPainter::new(window, self.el.owned_display_handle(), choice, font.as_deref(), backends)
    }
}

// ---------------------------------------------------------------------------
// Estatísticas
// ---------------------------------------------------------------------------

struct Series(Vec<Duration>);

impl Series {
    fn new(cap: usize) -> Self {
        Self(Vec::with_capacity(cap))
    }

    /// `(média, p50, p99, máx)` em µs.
    fn summary(&mut self) -> (f64, f64, f64, f64) {
        if self.0.is_empty() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        self.0.sort_unstable();
        let us = |d: Duration| d.as_secs_f64() * 1e6;
        let n = self.0.len();
        let at = |q: f64| self.0.get(((n as f64 - 1.0) * q).round() as usize).copied().map_or(0.0, us);
        let mean = self.0.iter().copied().map(us).sum::<f64>() / n as f64;
        (mean, at(0.50), at(0.99), self.0.last().copied().map_or(0.0, us))
    }
}

struct Bench {
    frames: u32,
    warmup: u32,
    frame: Series,
    sync: Series,
    acquire: Series,
    encode: Series,
    present_call: Series,
    present: Series,
    interval: Series,
    allocs: Vec<u64>,
    skipped: u32,
}

impl Bench {
    fn new(frames: u32, warmup: u32) -> Self {
        let n = frames as usize;
        Self {
            frames,
            warmup,
            frame: Series::new(n),
            sync: Series::new(n),
            acquire: Series::new(n),
            encode: Series::new(n),
            present_call: Series::new(n),
            present: Series::new(n),
            interval: Series::new(n),
            allocs: Vec::with_capacity(n),
            skipped: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record(&mut self, i: u32, frame: Duration, sync: Duration, p: PresentTimes, interval: Option<Duration>, allocs: u64) {
        if i < self.warmup || self.allocs.len() >= self.allocs.capacity() {
            return;
        }
        if !p.presented {
            self.skipped += 1;
        }
        self.frame.0.push(frame);
        self.sync.0.push(sync);
        self.acquire.0.push(p.acquire);
        self.encode.0.push(p.encode_submit);
        self.present_call.0.push(p.present);
        self.present.0.push(p.total());
        if let Some(d) = interval {
            self.interval.0.push(d);
        }
        self.allocs.push(allocs);
    }

    fn report(&mut self, label: &str, painter: &WgpuPainter, extra: &str, wall: Duration) {
        let n = self.frame.0.len();
        let line = |name: &str, s: &mut Series| {
            let (m, p50, p99, max) = s.summary();
            println!("[select_wgpu] {name:<28} µs: média {m:9.2}  p50 {p50:9.2}  p99 {p99:9.2}  máx {max:9.2}");
        };
        println!(
            "[select_wgpu] modo {label}: {} [{}] | {:?} | {:?} | fonte {} | {n}/{} frames medidos (+{} de aquecimento){extra}",
            painter.adapter_info,
            painter.backend_note,
            painter.present_mode,
            painter.format,
            painter.font_origin.label(),
            self.frames,
            self.warmup
        );
        line(if label == "real" { "frame (update+build+submit)" } else { "frame (build+submit)" }, &mut self.frame);
        line("sync de texturas", &mut self.sync);
        line("present total", &mut self.present);
        line("  acquire", &mut self.acquire);
        line("  upload+encode+submit", &mut self.encode);
        line("  surface.present()", &mut self.present_call);
        line("intervalo entre frames", &mut self.interval);
        let (mean_iv, ..) = Series(self.interval.0.clone()).summary();
        let fps = if mean_iv > 0.0 { 1e6 / mean_iv } else { 0.0 };
        let total: u64 = self.allocs.iter().sum();
        let with = self.allocs.iter().filter(|&&a| a > 0).count();
        let s = painter.last_stats();
        println!("[select_wgpu] ≈{fps:.1} FPS; alocações no frame (sem present): total {total}, frames com alocação {with}");
        println!(
            "[select_wgpu] último frame: {} quads, {} lote(s), {} texto(s), {} ignorado(s), {} textura(s) sem upload; {} upload(s) em {:.1} ms; {} frame(s) pulados; {:.1} ms no total",
            s.quads,
            s.batches,
            s.texts,
            s.skipped,
            s.missing_tex,
            painter.uploads,
            painter.upload_time.as_secs_f64() * 1e3,
            self.skipped,
            wall.as_secs_f64() * 1e3
        );
    }
}

// ---------------------------------------------------------------------------
// Modo sintético (sem macroquad)
// ---------------------------------------------------------------------------

/// Mesma cena do `select_alt` sintético (texturas 1..3 não existem: viram quads brancos com tint).
fn build_frame(list: &mut DrawList, t: f32, capsules: u32) {
    let screen = ScreenMetrics::HD;
    list.begin(screen);
    let (bg, capsule, icons, glow, font) = (TextureId(1), TextureId(2), TextureId(3), TextureId(4), FontId(0));
    list.rect(SelRect::new(0.0, 0.0, screen.width, screen.height), 0x120C_1EFF);
    list.sprite_dst(bg, SelRect::new(0.0, 0.0, 1280.0, 720.0), SelRect::new(0.0, 0.0, 1280.0, 720.0), 0.0, 0x3030_50FF, Blend::Alpha);
    let scroll = (t * 90.0) % 110.0;
    for i in 0..capsules {
        let y = 40.0 + i as f32 * 110.0 - scroll;
        let x = 640.0 + (i as f32 * 0.35 + t).sin() * 30.0;
        list.sprite_dst(capsule, SelRect::new(0.0, 0.0, 600.0, 100.0), SelRect::new(x, y, 600.0, 100.0), 0.0, 0x6040_A0FF, Blend::Alpha);
        list.sprite_dst_ex(icons, SelRect::new(0.0, 0.0, 150.0, 150.0), SelRect::new(x + 10.0, y + 10.0, 80.0, 80.0), 0.0, 0xFFC0_40FF, Blend::Alpha, i % 3 == 0);
        list.text_fmt(font, 32.0, x + 100.0, y + 30.0, 0xFFFF_FFFF, 420.0, Align::Left, format_args!("Song {i:02}"));
        list.text_fmt(font, 20.0, x + 560.0, y + 60.0, 0xC0C0_C0FF, 0.0, Align::Right, format_args!("{}", 100_000 + i * 731));
    }
    list.sprite_dst(glow, SelRect::new(0.0, 0.0, 256.0, 256.0), SelRect::new(600.0, 300.0, 700.0, 140.0), t.sin() * 0.05, 0xFFFF_FF80, Blend::Additive);
    list.sprite_dst(glow, SelRect::new(0.0, 0.0, 256.0, 256.0), SelRect::new(0.0, 0.0, 1280.0, 720.0), 0.0, 0xE0E0_F0FF, Blend::Multiply);
    list.text(font, 48.0, 40.0, 20.0, 0xFFFF_FFFF, 0.0, Align::Left, "FREEPLAY");
}

fn run_synthetic(choice: PresentChoice, frames: u32, warmup: u32) -> Result<(), String> {
    let capsules = env_u32("WGPU_CAPSULES", 40, 0, 10_000);
    let mut host = Host::new(true)?;
    let mut painter = host.painter(choice, wgpu::Backends::all(), None)?;
    let mut list = DrawList::default();
    let mut bench = Bench::new(frames, warmup);
    let dt = 1.0 / 60.0;
    let wall = Instant::now();
    let mut prev: Option<Instant> = None;
    for i in 0..(warmup + frames) {
        if !host.pump() {
            eprintln!("[select_wgpu] janela fechada no frame {i}");
            break;
        }
        if let Some(s) = host.app.resized.take() {
            painter.resize(s.width, s.height);
        }
        let f0 = Instant::now();
        let interval = prev.map(|p| f0 - p);
        prev = Some(f0);
        let a0 = allocs_now();
        build_frame(&mut list, i as f32 * dt, capsules);
        painter.submit(&list);
        let a1 = allocs_now();
        let f1 = Instant::now();
        let p = painter.present();
        bench.record(i, f1 - f0, Duration::ZERO, p, interval, a1.wrapping_sub(a0));
    }
    bench.report("synthetic", &painter, &format!(", {capsules} cápsulas"), wall.elapsed());
    Ok(())
}

// ---------------------------------------------------------------------------
// Modo real (SelectScreen sem macroquad: CpuVfs + WinitInput)
// ---------------------------------------------------------------------------

/// `MenuContext` sem janela: sons/música do menu (kira) e BPM; GF e alfabeto ficam nos
/// placeholders (o Select não desenha nenhum dos dois).
fn menu_context() -> moonlua_engine::menu::MenuContext {
    use moonlua_engine::assets;
    use moonlua_engine::audio::{MenuAudio, MenuSfx};
    use moonlua_engine::menu::{BeatClock, MenuContext};
    let sfx = MenuSfx::ALL.map(|s| assets::find_sound(s.file_stem()));
    let audio = MenuAudio::load(sfx, assets::find_music("freakyMenu"));
    for w in audio.warnings() {
        eprintln!("[menu audio] {w}");
    }
    let mut ctx = MenuContext::new(audio);
    if let Some(bpm) = assets::music_bpm("freakyMenu") {
        ctx.beat = BeatClock::new(bpm);
    }
    ctx
}

fn run_real(choice: PresentChoice, frames: u32, warmup: u32) -> Result<(), String> {
    use moonlua_engine::select_adapter::{Resume, SelectScreen, SelectStep};
    use moonlua_engine::settings::{SaveData, Settings};
    use moonz_select::ids::CharId;

    let freeplay = !std::env::var("WGPU_SCREEN").is_ok_and(|v| v.trim().eq_ignore_ascii_case("charselect"));
    let settings = Settings::load();
    let save = SaveData::load();
    let mut ctx = menu_context();
    let vol = settings.volume_linear();
    let resume = freeplay.then_some(Resume { ch: CharId(0), skin: 0 });

    let t_open = Instant::now();
    let mut select = SelectScreen::open_cpu(&save, vol, resume);
    let open_ms = t_open.elapsed().as_secs_f64() * 1e3;
    let cat = select.catalog();
    let extra = format!(
        ", tela {}, {} personagem(ns), {} música(s), {} fallback(s), open (CPU) {open_ms:.1} ms",
        if freeplay { "freeplay" } else { "charselect" },
        cat.chars.len(),
        cat.songs.len(),
        select.fallbacks
    );

    // Sem contexto GL do macroquad no processo: qualquer backend do wgpu serve.
    let setup = Host::new(false).and_then(|h| h.painter(choice, wgpu::Backends::all(), select.font_path().map(Into::into)).map(|p| (h, p)));
    let (mut host, mut painter) = match setup {
        Ok(v) => v,
        Err(e) => {
            select.close(&mut ctx);
            return Err(format!("sem wgpu: {e}"));
        }
    };

    let mut bench = Bench::new(frames, warmup);
    let dt = 1.0 / 60.0; // dt fixo: medição reprodutível
    let wall = Instant::now();
    let mut prev: Option<Instant> = None;
    for i in 0..(warmup + frames) {
        if !host.pump() {
            eprintln!("[select_wgpu] janela fechada no frame {i}");
            break;
        }
        if let Some(s) = host.app.resized.take() {
            painter.resize(s.width, s.height);
        }
        ctx.tick(dt);
        let size = painter.window().inner_size();
        let f0 = Instant::now();
        let interval = prev.map(|p| f0 - p);
        prev = Some(f0);
        let a0 = allocs_now();
        let inp = host.app.input.poll(dt, (size.width as f32, size.height as f32));
        let step = select.step_frame(dt, &mut ctx, vol, &inp, &mut painter);
        let a1 = allocs_now();
        let f1 = Instant::now();
        painter.sync_cpu_textures(select.cpu_gfx_mut());
        let f2 = Instant::now();
        let p = painter.present();
        bench.record(i, f1 - f0, f2 - f1, p, interval, a1.wrapping_sub(a0));
        if step != SelectStep::Stay {
            eprintln!("[select_wgpu] a tela pediu {step:?} no frame {i}; encerrando");
            break;
        }
    }
    bench.report("real", &painter, &extra, wall.elapsed());
    drop(painter);
    drop(host);
    select.close(&mut ctx);
    Ok(())
}

fn main() {
    let choice = PresentChoice::from_env("WGPU_PRESENT");
    let frames = env_u32("WGPU_FRAMES", 600, 1, 1_000_000);
    let warmup = env_u32("WGPU_WARMUP", 60, 0, 100_000);
    let synthetic = std::env::var("WGPU_MODE").is_ok_and(|v| v.trim().eq_ignore_ascii_case("synthetic"));
    let r = if synthetic { run_synthetic(choice, frames, warmup) } else { run_real(choice, frames, warmup) };
    if let Err(e) = r {
        eprintln!("[select_wgpu] {e}");
        std::process::exit(1);
    }
}
