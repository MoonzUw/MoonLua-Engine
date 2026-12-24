//! Máquina de estados do Character Select (grade 3×3 do V-Slice).
//!
//! Fluxo real do V-Slice reproduzido:
//! * cursor em `(-1..=1, -1..=1)` com wrap nas bordas;
//! * segurar direção 0.5 s ativa auto-repeat a cada "step" até soltar;
//! * Accept em slot aberto → música desacelera (pitch 0.1/vol 0), anima "select",
//!   após 1.5 s vai ao Freeplay; Back durante a espera = "deselect" (cancela);
//! * Accept em slot trancado/vazio → som de bloqueado + cursor "deny".

use crate::ids::CharId;
use crate::state::data::{Catalog, GRID_SLOTS, Unlock};
use crate::state::event::{Event, EventQueue, Sfx};
use crate::state::input::{Action, InputFrame};
use crate::tuning::timing::logic as T;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SlotStatus {
    /// Sem personagem nesse slot (aparece como cadeado genérico, não selecionável).
    Empty,
    Locked,
    /// Cadeado quebrando; `f32` = segundos decorridos.
    Unlocking(f32),
    Open,
}

impl SlotStatus {
    #[inline] pub fn selectable(self) -> bool { matches!(self, SlotStatus::Open | SlotStatus::Unlocking(_)) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsExit { Freeplay, Back }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CsPhase {
    /// Tween de entrada; ainda sem input.
    Intro(f32),
    Browse,
    /// Personagem confirmado; esperando `CS_CONFIRM_DELAY`.
    Confirmed(f32),
    Exiting { t: f32, to: CsExit },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsOutcome {
    GoFreeplay { ch: CharId, skin: u8 },
    Back,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CsConfig {
    /// Extensão opcional: Filter Prev/Next trocam a skin do personagem focado.
    pub skin_cycle: bool,
}

pub struct CharSelectState {
    pub phase: CsPhase,
    /// Cursor em `-1..=1`.
    pub cx: i8,
    pub cy: i8,
    pub skin: u8,
    /// >0 enquanto o cursor mostra "deny" (tempo restante).
    pub deny: f32,
    pub cfg: CsConfig,
    grid: [CharId; GRID_SLOTS],
    slots: [SlotStatus; GRID_SLOTS],
    /// Segurar U, D, L, R.
    hold: [f32; 4],
    spam: [bool; 4],
    spam_acc: f32,
    finished: bool,
}

impl CharSelectState {
    /// `remembered`: último personagem escolhido (cursor começa nele; senão no centro).
    pub fn new(cat: &Catalog, remembered: CharId, cfg: CsConfig) -> Self {
        let mut slots = [SlotStatus::Empty; GRID_SLOTS];
        for (i, &c) in cat.grid.iter().enumerate() {
            if let Some(def) = cat.character(c) {
                slots[i] = match def.unlock {
                    Unlock::Open => SlotStatus::Open,
                    Unlock::Locked => SlotStatus::Locked,
                    Unlock::NewlyUnlocked => SlotStatus::Unlocking(0.0),
                };
            }
        }
        let mut s = Self {
            phase: CsPhase::Intro(0.0),
            cx: 0,
            cy: 0,
            skin: 0,
            deny: 0.0,
            cfg,
            grid: cat.grid,
            slots,
            hold: [0.0; 4],
            spam: [false; 4],
            spam_acc: 0.0,
            finished: false,
        };
        if let Some(i) = cat.grid.iter().position(|&c| c == remembered && !c.is_none()) {
            s.set_cursor_slot(i);
        }
        s
    }

    #[inline] pub fn slot_index(&self) -> usize { ((self.cx + 1) + (self.cy + 1) * 3) as usize }
    #[inline] pub fn slot_status(&self, i: usize) -> SlotStatus { self.slots[i.min(GRID_SLOTS - 1)] }
    #[inline] pub fn slot_char(&self, i: usize) -> CharId { self.grid[i.min(GRID_SLOTS - 1)] }
    /// Personagem sob o cursor, ou `NONE` se trancado/vazio.
    pub fn focused_char(&self) -> CharId {
        let i = self.slot_index();
        if self.slots[i].selectable() { self.grid[i] } else { CharId::NONE }
    }
    pub fn is_confirmed(&self) -> bool { matches!(self.phase, CsPhase::Confirmed(_)) }
    pub fn can_input(&self) -> bool { matches!(self.phase, CsPhase::Browse) }

    fn set_cursor_slot(&mut self, i: usize) {
        let i = i.min(GRID_SLOTS - 1) as i8;
        self.cx = i % 3 - 1;
        self.cy = i / 3 - 1;
    }

    fn step(&mut self, dx: i8, dy: i8, ev: &mut EventQueue) {
        if dx == 0 && dy == 0 {
            return;
        }
        // wrap em -1..=1, como `FlxMath.wrap(cursor, -1, 1)`.
        self.cx = (self.cx + dx + 1).rem_euclid(3) - 1;
        self.cy = (self.cy + dy + 1).rem_euclid(3) - 1;
        self.deny = 0.0;
        self.skin = 0;
        ev.push(Event::Sfx(Sfx::Scroll));
        ev.push(Event::Haptic(0.2));
    }

    /// Toque numa célula: foca; tocar de novo na célula já focada confirma.
    pub fn tap_cell(&mut self, cell: usize, ev: &mut EventQueue) {
        if !self.can_input() || cell >= GRID_SLOTS {
            return;
        }
        if cell == self.slot_index() {
            self.accept(ev);
        } else {
            self.set_cursor_slot(cell);
            self.deny = 0.0;
            self.skin = 0;
            ev.push(Event::Sfx(Sfx::Scroll));
            ev.push(Event::Haptic(0.2));
        }
    }

    pub fn accept(&mut self, ev: &mut EventQueue) {
        if !self.can_input() {
            return;
        }
        if self.slots[self.slot_index()].selectable() {
            self.phase = CsPhase::Confirmed(0.0);
            ev.push(Event::Sfx(Sfx::Confirm));
            ev.push(Event::MusicDuck {
                pitch: 0.1,
                volume: 0.0,
                pitch_secs: T::CS_MUSIC_PITCH_SECS,
                volume_secs: T::CS_MUSIC_VOLUME_SECS,
            });
            self.spam = [false; 4];
        } else {
            self.deny = crate::tuning::timing::anim::CS_DENY;
            ev.push(Event::Sfx(Sfx::Locked));
            ev.push(Event::Haptic(1.0));
        }
    }

    fn cancel_confirm(&mut self, ev: &mut EventQueue) {
        self.phase = CsPhase::Browse;
        ev.push(Event::Sfx(Sfx::Cancel));
        ev.push(Event::MusicRestore { secs: 1.0 });
    }

    pub fn update(&mut self, dt: f32, inp: &InputFrame, ev: &mut EventQueue) -> Option<CsOutcome> {
        self.deny = (self.deny - dt).max(0.0);
        for s in &mut self.slots {
            if let SlotStatus::Unlocking(t) = s {
                *t += dt;
                if *t >= T::CS_UNLOCK {
                    *s = SlotStatus::Open;
                }
            }
        }

        match self.phase {
            CsPhase::Intro(t) => {
                let t = t + dt;
                if t >= T::CS_INPUT_UNLOCK {
                    self.phase = CsPhase::Browse;
                    if self.slots.iter().any(|s| matches!(s, SlotStatus::Unlocking(_))) {
                        ev.push(Event::Sfx(Sfx::Unlock));
                    }
                } else {
                    self.phase = CsPhase::Intro(t);
                }
                None
            }
            CsPhase::Browse => {
                self.browse(dt, inp, ev);
                None
            }
            CsPhase::Confirmed(t) => {
                if inp.pressed(Action::Back) {
                    self.cancel_confirm(ev);
                    return None;
                }
                let t = t + dt;
                if t >= T::CS_CONFIRM_DELAY {
                    self.phase = CsPhase::Exiting { t: 0.0, to: CsExit::Freeplay };
                } else {
                    self.phase = CsPhase::Confirmed(t);
                }
                None
            }
            CsPhase::Exiting { t, to } => {
                let t = t + dt;
                self.phase = CsPhase::Exiting { t, to };
                if t >= T::CS_EXIT && !self.finished {
                    self.finished = true;
                    return Some(match to {
                        CsExit::Back => CsOutcome::Back,
                        CsExit::Freeplay => CsOutcome::GoFreeplay { ch: self.grid[self.slot_index()], skin: self.skin },
                    });
                }
                None
            }
        }
    }

    fn browse(&mut self, dt: f32, inp: &InputFrame, ev: &mut EventQueue) {
        const DIRS: [(Action, i8, i8); 4] = [
            (Action::Up, 0, -1),
            (Action::Down, 0, 1),
            (Action::Left, -1, 0),
            (Action::Right, 1, 0),
        ];
        let (mut dx, mut dy) = (0i8, 0i8);
        for (i, &(a, ax, ay)) in DIRS.iter().enumerate() {
            if inp.pressed(a) {
                dx += ax;
                dy += ay;
            }
            if inp.held(a) {
                self.hold[i] += dt;
                if self.hold[i] >= T::CS_HOLD_INIT {
                    self.spam[i] = true;
                }
            } else {
                self.hold[i] = 0.0;
                self.spam[i] = false;
            }
        }
        // Auto-repeat: um passo por `CS_SPAM_STEP` enquanto alguma direção em spam.
        if self.spam.iter().any(|&s| s) {
            self.spam_acc += dt;
            while self.spam_acc >= T::CS_SPAM_STEP {
                self.spam_acc -= T::CS_SPAM_STEP;
                for (i, &(_, ax, ay)) in DIRS.iter().enumerate() {
                    if self.spam[i] {
                        dx += ax;
                        dy += ay;
                    }
                }
            }
        } else {
            self.spam_acc = 0.0;
        }
        // Passos acumulados no frame são aplicados um a um (wrap correto em frames longos).
        let (sx, sy) = (dx.signum(), dy.signum());
        let n = dx.unsigned_abs().max(dy.unsigned_abs()).min(3);
        for _ in 0..n {
            self.step(if dx != 0 { sx } else { 0 }, if dy != 0 { sy } else { 0 }, ev);
        }

        if self.cfg.skin_cycle {
            // Extensão MoonzLua (não existe no V-Slice).
            if inp.pressed(Action::FilterNext) { self.skin = self.skin.wrapping_add(1); }
            if inp.pressed(Action::FilterPrev) { self.skin = self.skin.saturating_sub(1); }
        }
        if inp.pressed(Action::Accept) {
            self.accept(ev);
        } else if inp.pressed(Action::Back) {
            self.phase = CsPhase::Exiting { t: 0.0, to: CsExit::Back };
            ev.push(Event::Sfx(Sfx::Cancel));
        }
    }

    /// Limita `skin` ao número de skins do personagem focado (chamar após mexer em `skin`).
    pub fn clamp_skin(&mut self, cat: &Catalog) {
        if let Some(def) = cat.character(self.focused_char()) {
            self.skin = self.skin.min(def.skins.len().saturating_sub(1) as u8);
        } else {
            self.skin = 0;
        }
    }

    /// Voltar de um botão virtual (mobile).
    pub fn request_back(&mut self, ev: &mut EventQueue) {
        match self.phase {
            CsPhase::Browse => {
                self.phase = CsPhase::Exiting { t: 0.0, to: CsExit::Back };
                ev.push(Event::Sfx(Sfx::Cancel));
            }
            CsPhase::Confirmed(_) => self.cancel_confirm(ev),
            _ => {}
        }
    }
}
