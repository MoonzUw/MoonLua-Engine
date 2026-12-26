//! Atalho para o Select em wgpu: o mesmo host do `moonlua-engine --features wgpu-backend`.
//!
//!   cargo run --release --features wgpu-backend --example moonlua_wgpu
//!
//! A implementação vive em `moonlua_engine::wgpu_host` (veja a documentação do módulo: variáveis
//! `WGPU_BACKEND`, `WGPU_PRESENT`, `MOONLUA_FONT`, `MOONLUA_FPS_CAP`, ...). Este exemplo só acrescenta um
//! alocador que conta alocações (`MOONLUA_FRAME_STATS=1`: esperado 0 no laço) e, como não é o jogo,
//! roda a música com `cargo run --release --` (ou `MOONLUA_GAME_BIN`).
//! Para o fluxo completo num só executável use: `cargo run --release --features wgpu-backend`.

#[cfg(not(feature = "wgpu-backend"))]
fn main() {
    eprintln!("moonlua_wgpu precisa da feature wgpu-backend:\n  cargo run --release --features wgpu-backend --example moonlua_wgpu");
    std::process::exit(2);
}

#[cfg(feature = "wgpu-backend")]
fn main() {
    app::main();
}

#[cfg(feature = "wgpu-backend")]
mod app {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    use moonlua_engine::wgpu_host::{run, RunOptions};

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

    pub fn main() {
        let code = run(&RunOptions { allocs: Some(allocs_now), self_is_game: false, ..Default::default() });
        std::process::exit(code);
    }
}
