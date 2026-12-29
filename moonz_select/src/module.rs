//! Fachada: junta fluxo (`state`), views, banco de assets e `DrawList`.
//! É o que a engine instancia; todo o resto continua acessível para quem quiser montar à mão.

use crate::assets::AssetBank;
use crate::engine::{AudioClock, AudioPreview, Vfs};
use crate::ids::{CharId, DiffId};
use crate::state::char_select::CsConfig;
use crate::state::data::{Catalog, Favorites, ScoreStore};
use crate::state::event::EventQueue;
use crate::state::freeplay::{FpCtx, FpTouch};
use crate::state::input::InputFrame;
use crate::state::machine::{CsTouch, FlowOutcome, Screen, SelectFlow};
use crate::tuning::layout::ScreenMetrics;
use crate::view::painter::{DrawList, Painter};
use crate::view::{CharSelectView, FreeplayView, UiAssets};

pub struct SelectModule {
    pub cat: Catalog,
    pub flow: SelectFlow,
    pub bank: AssetBank,
    pub ui: UiAssets,
    pub metrics: ScreenMetrics,
    cs_view: CharSelectView,
    fp_view: FreeplayView,
    draw: DrawList,
    last_screen: Screen,
}

impl SelectModule {
    pub fn new(bank: AssetBank, ui: UiAssets, cat: Catalog, remembered: CharId, pref_diff: DiffId, cs_cfg: CsConfig, seed: u32) -> Self {
        let mut flow = SelectFlow::new(&cat, remembered, pref_diff, cs_cfg, seed);
        let n = cat.songs.len() + 1;
        flow.fp.reserve(n);
        let mut fp_view = FreeplayView::new();
        fp_view.reserve(n);
        Self {
            cat,
            flow,
            bank,
            ui,
            metrics: ScreenMetrics::HD,
            cs_view: CharSelectView::new(),
            fp_view,
            draw: DrawList::default(),
            last_screen: Screen::CharSelect,
        }
    }

    /// Pula direto para o Freeplay.
    pub fn start_at_freeplay(&mut self, ch: CharId, skin: u8, scores: &dyn ScoreStore, favs: &mut Favorites, audio: &mut dyn AudioPreview, clock: &dyn AudioClock) {
        let mut cx = FpCtx { cat: &self.cat, scores, favs, audio, clock };
        self.flow.start_at_freeplay(&mut cx, ch, skin);
        self.last_screen = Screen::Freeplay;
        self.fp_view.reset();
    }

    /// [`start_at_freeplay`](Self::start_at_freeplay) na volta de uma música: sem a animação de entrada.
    pub fn resume_freeplay(&mut self, ch: CharId, skin: u8, scores: &dyn ScoreStore, favs: &mut Favorites, audio: &mut dyn AudioPreview, clock: &dyn AudioClock) {
        let mut cx = FpCtx { cat: &self.cat, scores, favs, audio, clock };
        self.flow.resume_freeplay(&mut cx, ch, skin);
        self.last_screen = Screen::Freeplay;
        self.fp_view.reset();
    }

    /// Eventos de UI (SFX, música, haptic) pendentes; o host consome e chama `clear_events`.
    pub fn events(&self) -> &EventQueue { &self.flow.events }
    pub fn clear_events(&mut self) { self.flow.events.clear(); }

    pub fn update(
        &mut self,
        dt: f32,
        inp: &InputFrame,
        scores: &dyn ScoreStore,
        favs: &mut Favorites,
        audio: &mut dyn AudioPreview,
        clock: &dyn AudioClock,
    ) -> Option<FlowOutcome> {
        let m = self.metrics;
        // Toque → intenções (a view conhece o layout).
        let (cs_touch, fp_touch): (CsTouch, FpTouch) = match self.flow.screen {
            Screen::CharSelect => (self.cs_view.touch(&inp.touch, &m), FpTouch::default()),
            Screen::Freeplay => (CsTouch::default(), self.fp_view.touch(&self.flow.fp, &inp.touch, &m)),
        };
        let mut cx = FpCtx { cat: &self.cat, scores, favs, audio, clock };
        let outcome = self.flow.update(dt, inp, &cs_touch, &fp_touch, &mut cx);

        if self.flow.screen != self.last_screen {
            self.last_screen = self.flow.screen;
            match self.flow.screen {
                Screen::CharSelect => self.cs_view.reset(),
                Screen::Freeplay => self.fp_view.reset(),
            }
        }
        match self.flow.screen {
            Screen::CharSelect => {
                self.cs_view.update(dt, &self.flow.cs, &m);
                self.cs_view.update_gf(dt, &self.flow.cs, &self.cat);
            }
            Screen::Freeplay => self.fp_view.update(dt, &self.flow.fp, &self.cat, &m),
        }
        outcome
    }

    /// Gera os comandos do frame e entrega ao backend.
    pub fn draw(&mut self, painter: &mut dyn Painter) {
        self.build_draw_list();
        painter.submit(&self.draw);
    }

    /// Só monta a `DrawList` (útil em testes e para backends que leem direto).
    pub fn build_draw_list(&mut self) -> &DrawList {
        self.draw.begin(self.metrics);
        match self.flow.screen {
            Screen::CharSelect => self.cs_view.draw(&self.flow.cs, &self.cat, &self.bank, &self.ui, &mut self.draw),
            Screen::Freeplay => self.fp_view.draw(&self.flow.fp, &self.cat, &self.bank, &self.ui, &mut self.draw),
        }
        // Wipe de revelação ao trocar de tela (a saída da anterior termina em preto).
        let w = self.flow.wipe_t / crate::state::machine::WIPE_DURATION;
        if w < 1.0 {
            let a = 1.0 - crate::view::anim::ease(crate::view::anim::Ease::QuartOut, w);
            self.draw.rect(
                crate::engine::Rect::new(0.0, 0.0, self.metrics.width, self.metrics.height),
                crate::view::painter::with_alpha(crate::tuning::layout::colors::BLACK, a),
            );
        }
        &self.draw
    }

    /// Sai das telas: para o preview e **devolve todos os assets temporários ao VFS**.
    pub fn unload(&mut self, vfs: &mut dyn Vfs, scores: &dyn ScoreStore, favs: &mut Favorites, audio: &mut dyn AudioPreview, clock: &dyn AudioClock) {
        let mut cx = FpCtx { cat: &self.cat, scores, favs, audio, clock };
        self.flow.shutdown(&mut cx);
        self.bank.release_all(vfs);
    }
}
