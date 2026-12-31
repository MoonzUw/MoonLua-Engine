//! O caminho de volta de uma música aberta pelos menus de um mod, no build macroquad.
//!
//! O laço de lá só conhece o Freeplay e o Story, e leva a música para um deles no fim. Em vez de lhe ensinar outra tela, quem recebe a
//! volta (o Results, o Select, o Story) pergunta aqui se ela veio de um mod e a passa adiante até o menu de mods, que retoma a tela de onde
//! ela saiu. No `wgpu-backend` o host já sabe voltar sozinho ([`crate::host_flow`]), e isto fica parado.

use super::{Page, PAGES};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Onde se estava nos menus de um mod.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// A pasta do mod.
    pub folder: String,
    pub page: Page,
    pub(super) at: [usize; PAGES],
    pub(super) tile: [i32; 2],
    pub(super) from_map: bool,
}

#[derive(Debug, Default)]
enum Trip {
    #[default]
    Home,
    /// A música está tocando.
    Away(Place),
    /// Acabou: a caminho do menu de mods.
    Back(Place),
    /// Nas opções da engine, abertas de dentro do mod.
    Visiting(Place),
}

static TRIP: Mutex<Trip> = Mutex::new(Trip::Home);

fn trip() -> MutexGuard<'static, Trip> {
    TRIP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Uma música vai começar a partir de `place`.
pub fn leave(place: Place) {
    *trip() = Trip::Away(place);
}

/// As opções da engine vão abrir a partir de `place`.
pub fn visit(place: Place) {
    *trip() = Trip::Visiting(place);
}

/// As opções fecharam. `true` = elas foram abertas de dentro de um mod, e a volta é para o menu de mods.
pub fn visit_over() -> bool {
    let mut t = trip();
    if let Trip::Visiting(p) = &*t {
        let p = p.clone();
        *t = Trip::Back(p);
        return true;
    }
    false
}

/// Uma música que não é de lá começou, ou a tela já cuida da volta.
pub fn forget() {
    *trip() = Trip::Home;
}

/// A música acabou. `true` = ela é de um mod, e a volta é para o menu de mods.
pub fn turn_back() -> bool {
    let mut t = trip();
    if let Trip::Away(p) = &*t {
        let p = p.clone();
        *t = Trip::Back(p);
    }
    matches!(*t, Trip::Back(_))
}

/// A volta para o menu de mods já começou?
pub fn coming() -> bool {
    matches!(*trip(), Trip::Back(_))
}

/// O menu de mods abriu: onde retomar, uma vez.
pub fn arrive() -> Option<Place> {
    match std::mem::take(&mut *trip()) {
        Trip::Back(p) => Some(p),
        _ => None,
    }
}
