//! Prova empírica de "zero alocação no hot path": um alocador global conta as
//! alocações **da thread do teste** durante `update` + montagem do `DrawList`,
//! depois do aquecimento, com navegação, troca de dificuldade/filtro e favoritos.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::*;
use moonz_select::ids::*;
use moonz_select::state::input::Action;

struct Counting;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static N: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if ON.with(|o| o.get()) {
            N.with(|n| n.set(n.get() + 1));
            BYTES.with(|b| b.set(b.get() + l.size()));
        }
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { unsafe { System.dealloc(p, l) } }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        if ON.with(|o| o.get()) {
            N.with(|n| n.set(n.get() + 1));
            BYTES.with(|b| b.set(b.get() + new));
        }
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn counted<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    N.with(|n| n.set(0));
    BYTES.with(|b| b.set(0));
    ON.with(|o| o.set(true));
    let r = f();
    ON.with(|o| o.set(false));
    (r, N.with(|n| n.get()), BYTES.with(|b| b.get()))
}

#[test]
fn counter_detects_allocations_control() {
    let (_, n, bytes) = counted(|| std::hint::black_box(vec![1u8; 1000]));
    assert!(n >= 1 && bytes >= 1000, "o contador não está funcionando: {n} / {bytes}");
}

#[test]
fn freeplay_and_char_select_hot_path_does_not_allocate() {
    let mut h = Harness::new(MockVfs::all_present(), 300);

    // ---------- Character Select ----------
    h.wait(1.0); // aquecimento (entrada)
    let (_, n, bytes) = counted(|| {
        for i in 0..300 {
            h.held.set(Action::Right, i % 40 < 8);
            h.held.set(Action::Down, i % 90 < 5);
            h.held.set(Action::Left, i % 50 > 45);
            h.frame();
        }
    });
    assert_eq!((n, bytes), (0, 0), "Character Select alocou {n}× ({bytes} B) no loop");
    h.held = Default::default();

    // ---------- Freeplay ----------
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.audio.requests.reserve(4096); // o mock registra pedidos; isso é do teste, não do módulo
    h.audio.stops.reserve(4096);
    h.wait(2.0); // aquecimento: jump-in, 1ª passada de texto/arena

    let (_, n, bytes) = counted(|| {
        for i in 0..1200 {
            // rola, troca dificuldade, filtro e favorito em momentos diferentes
            h.held.set(Action::Down, (i / 60) % 3 == 0);
            h.held.set(Action::Up, (i / 60) % 3 == 1 && i % 7 == 0);
            h.held.set(Action::Right, i % 200 == 10);
            h.held.set(Action::Left, i % 200 == 110);
            h.held.set(Action::FilterNext, i % 400 == 50);
            h.held.set(Action::FilterPrev, i % 400 == 250);
            h.held.set(Action::Favorite, i % 150 == 20);
            h.frame();
        }
    });
    assert_eq!((n, bytes), (0, 0), "Freeplay alocou {n}× ({bytes} B) no loop");
    assert!(h.audio.requests.len() > 1, "o cenário realmente exercitou o preview");
    assert!(h.m.flow.fp.list_gen > 3, "o cenário trocou de filtro (reconstruiu a lista)");
    assert!(h.m.flow.fp.cur > 0 || h.m.flow.fp.list.len() > 1);
}
