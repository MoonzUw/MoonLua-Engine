//! `SelectScreen::<CpuVfs>` (backend wgpu sem macroquad): abre e roda sem janela nem contexto
//! do macroquad, com input do `WinitInput`, e o hot path não aloca depois do aquecimento.
//!
//! Um teste só neste binário: ele muda o diretório atual (o VFS resolve a partir de `.`).
#![cfg(feature = "wgpu-backend")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use moonlua_engine::audio::MenuAudio;
use moonlua_engine::menu::MenuContext;
use moonlua_engine::select_adapter::input::WinitInput;
use moonlua_engine::select_adapter::{Resume, SelectScreen, SelectStep};
use moonlua_engine::settings::SaveData;
use moonz_select::ids::CharId;
use moonz_select::view::painter::{DrawList, Painter};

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
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

/// Painter que só conta comandos (o `WgpuPainter` precisa de GPU; a montagem dele já tem teste
/// de alocação no exemplo).
#[derive(Default)]
struct Counter {
    frames: u32,
    cmds: usize,
}

impl Painter for Counter {
    fn submit(&mut self, list: &DrawList) {
        self.frames += 1;
        self.cmds = list.cmds().len();
    }
}

#[test]
fn cpu_screen_runs_without_macroquad_and_without_frame_allocs() {
    let dir = std::env::temp_dir().join(format!("moonlua-select-cpu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("assets")).expect("pasta temporária");
    std::env::set_current_dir(&dir).expect("cd");

    // Nada aqui cria janela: se algo tocasse o contexto do macroquad, o teste entraria em pânico.
    let mut ctx = MenuContext::new(MenuAudio::load([None, None, None], None));
    let save = SaveData::default();
    for resume in [None, Some(Resume { ch: CharId(0), skin: 0 })] {
        let mut select = SelectScreen::open_cpu(&save, 0.0, resume);
        let mut input = WinitInput::new();
        let mut painter = Counter::default();
        let dt = 1.0 / 60.0;
        let mut frame_allocs = 0u64;
        for i in 0..240 {
            let a0 = allocs_now();
            let inp = input.poll(dt, (1280.0, 720.0));
            let step = select.step_frame(dt, &mut ctx, 0.0, &inp, &mut painter);
            let a1 = allocs_now();
            assert_eq!(step, SelectStep::Stay, "frame {i}");
            if i >= 60 {
                frame_allocs += a1 - a0;
            }
        }
        assert_eq!(painter.frames, 240);
        assert!(painter.cmds > 0, "a tela desenhou algo");
        assert_eq!(frame_allocs, 0, "alocações no hot path depois do aquecimento ({resume:?})");
        select.close(&mut ctx);
    }
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(&dir);
}
