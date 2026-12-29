//! Fluxo entre Character Select e Freeplay (V-Slice):
//!
//! ```text
//!  CharSelect --(confirma + 1.5s + saída 0.8s)--> Freeplay
//!  Freeplay   --(Tab / toque no DJ)-------------> CharSelect
//!  qualquer   --(Back)--------------------------> Exit
//!  Freeplay   --(Accept + delay do estilo)------> Play{..}
//! ```
//! A troca de tela acontece **só depois** da animação de saída da tela de origem
//! (feita pela `view` a partir de `phase`), e a tela de destino revela com um wipe
//! (`wipe_t`). Nenhum asset é recarregado a cada troca: o `AssetBank` é único.

use crate::ids::{CharId, DiffId, SongId, VariationId};
use crate::state::char_select::{CharSelectState, CsConfig, CsOutcome};
use crate::state::data::Catalog;
use crate::state::event::{Event, EventQueue};
use crate::state::freeplay::{FpCtx, FpOutcome, FpTouch, FreeplayState};
use crate::state::input::InputFrame;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    CharSelect,
    Freeplay,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlowOutcome {
    /// Voltou ao menu anterior.
    Exit,
    Play { song: SongId, variation: VariationId, diff: DiffId, ch: CharId, skin: u8 },
}

/// Toque já interpretado pela view para o Character Select.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CsTouch {
    pub tapped_cell: Option<usize>,
    /// Toque no retrato do personagem (confirma).
    pub tapped_char: bool,
    pub tapped_back: bool,
}

/// Duração do wipe de revelação ao trocar de tela.
pub const WIPE_DURATION: f32 = 0.45;

pub struct SelectFlow {
    pub screen: Screen,
    pub cs: CharSelectState,
    pub fp: FreeplayState,
    pub events: EventQueue,
    /// Último personagem escolhido (persistir no save).
    pub remembered_char: CharId,
    /// Segundos desde a última troca de tela (`>= WIPE_DURATION` = sem wipe).
    pub wipe_t: f32,
    pub skin: u8,
    cs_cfg: CsConfig,
}

impl SelectFlow {
    pub fn new(cat: &Catalog, remembered: CharId, pref_diff: DiffId, cs_cfg: CsConfig, seed: u32) -> Self {
        let mut fp = FreeplayState::new(seed);
        fp.pref_diff = pref_diff;
        Self {
            screen: Screen::CharSelect,
            cs: CharSelectState::new(cat, remembered, cs_cfg),
            fp,
            events: EventQueue::default(),
            remembered_char: remembered,
            wipe_t: WIPE_DURATION,
            skin: 0,
            cs_cfg,
        }
    }

    /// Pula direto para o Freeplay (personagem já conhecido / só um jogável).
    pub fn start_at_freeplay(&mut self, cx: &mut FpCtx, ch: CharId, skin: u8) {
        self.enter_freeplay(cx, ch, skin, false);
    }

    /// Volta ao Freeplay depois de uma música: tudo no lugar desde o primeiro quadro.
    pub fn resume_freeplay(&mut self, cx: &mut FpCtx, ch: CharId, skin: u8) {
        self.enter_freeplay(cx, ch, skin, true);
        self.fp.resumed = true;
        self.wipe_t = WIPE_DURATION;
    }

    fn enter_freeplay(&mut self, cx: &mut FpCtx, ch: CharId, skin: u8, from_cs: bool) {
        self.screen = Screen::Freeplay;
        self.remembered_char = ch;
        self.skin = skin;
        self.wipe_t = 0.0;
        let pref = self.fp.pref_diff;
        self.fp.enter(cx, ch, skin, pref, from_cs);
        self.events.push(Event::PauseMenuMusic);
    }

    fn enter_char_select(&mut self, cx: &mut FpCtx) {
        self.fp.leave(cx.audio);
        self.screen = Screen::CharSelect;
        self.wipe_t = 0.0;
        self.cs = CharSelectState::new(cx.cat, self.remembered_char, self.cs_cfg);
        self.events.push(Event::ResumeMenuMusic);
        self.events.push(Event::MusicRestore { secs: 0.5 });
    }

    /// 1×/frame. Eventos (`self.events`) devem ser drenados pelo host depois.
    pub fn update(
        &mut self,
        dt: f32,
        inp: &InputFrame,
        cs_touch: &CsTouch,
        fp_touch: &FpTouch,
        cx: &mut FpCtx,
    ) -> Option<FlowOutcome> {
        self.wipe_t = (self.wipe_t + dt).min(WIPE_DURATION);
        match self.screen {
            Screen::CharSelect => {
                if let Some(cell) = cs_touch.tapped_cell {
                    self.cs.tap_cell(cell, &mut self.events);
                }
                if cs_touch.tapped_char && self.cs.can_input() {
                    self.cs.accept(&mut self.events);
                }
                if cs_touch.tapped_back {
                    self.cs.request_back(&mut self.events);
                }
                self.cs.clamp_skin(cx.cat);
                match self.cs.update(dt, inp, &mut self.events) {
                    Some(CsOutcome::GoFreeplay { ch, skin }) => {
                        self.enter_freeplay(cx, ch, skin, true);
                        None
                    }
                    Some(CsOutcome::Back) => Some(FlowOutcome::Exit),
                    None => None,
                }
            }
            Screen::Freeplay => match self.fp.update(dt, inp, fp_touch, cx, &mut self.events) {
                Some(FpOutcome::CharSelect) => {
                    self.enter_char_select(cx);
                    None
                }
                Some(FpOutcome::Back) => {
                    self.fp.leave(cx.audio);
                    Some(FlowOutcome::Exit)
                }
                Some(FpOutcome::Play { song, variation, diff, ch }) => {
                    self.fp.leave(cx.audio);
                    Some(FlowOutcome::Play { song, variation, diff, ch, skin: self.skin })
                }
                None => None,
            },
        }
    }

    /// Fecha tudo (ex.: o jogo foi minimizado/encerrado no meio).
    pub fn shutdown(&mut self, cx: &mut FpCtx) {
        self.fp.leave(cx.audio);
    }
}
