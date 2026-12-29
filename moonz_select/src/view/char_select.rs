//! Visual do Character Select: grade 3×3, cursor com rastros, retrato animado,
//! nametag e tweens de entrada/saída — posições e tempos em `tuning`.

use crate::assets::AssetBank;
use crate::engine::{Rect, Rig, RigAnim, SpriteFrame};
use crate::ids::{AnimId, CharId};
use crate::state::char_select::{CharSelectState, CsPhase, SlotStatus};
use crate::state::data::{Catalog, CharacterDef, GRID_SLOTS, GfAnims};
use crate::state::input::TouchFrame;
use crate::state::machine::CsTouch;
use crate::tuning::layout::{ScreenMetrics, char_select as L, colors};
use crate::tuning::timing::anim as A;
use crate::view::anim::{Ease, progress, smooth_lerp, snap};
use crate::view::painter::{Align, Blend, DrawList, Mark, lerp_color, stage_place, with_alpha};
use crate::view::ui_assets::UiAssets;

/// Deslocamentos do contorno de 2 px.
const OUTLINE: [(f32, f32); 8] = [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0), (-1.5, -1.5), (1.5, -1.5), (-1.5, 1.5), (1.5, 1.5)];

#[derive(Clone, Copy, PartialEq, Eq)]
enum PMode {
    Idle,
    /// Rótulo `slidein` do retrato (entrada e troca de personagem); sem ele = fade/deslize.
    SlideIn,
    Select,
    Deselect,
}

pub struct CharSelectView {
    t: f32,
    exit_t: f32,
    main: [f32; 2],
    light: [f32; 2],
    dark: [f32; 2],
    primed: bool,
    icon_scale: [f32; GRID_SLOTS],
    focus: usize,
    /// Quem saiu na última troca (`None` = célula trancada): a imagem dele sai enquanto a nova entra.
    outgoing: Option<CharId>,
    current: CharId,
    swap_t: f32,
    /// Tempo desde que o cursor chegou na célula.
    focus_t: f32,
    mode: PMode,
    mode_t: f32,
    pulse_t: f32,
    deny_t: f32,
    was_confirmed: bool,
    /// Personagem dono da GF desenhada (fica a última válida ao passar por slot trancado).
    gf_owner: CharId,
    gf_swap_t: f32,
    /// Na entrada o `slidein` espera os personagens aparecerem (`CS_CHARS_DELAY`).
    slide_delay: f32,
    /// Câmera do V-Slice: desce 150 px na entrada e depois segue o cursor.
    cam: [f32; 2],
}

impl Default for CharSelectView {
    fn default() -> Self { Self::new() }
}

impl CharSelectView {
    pub fn new() -> Self {
        Self {
            t: 0.0,
            exit_t: 0.0,
            main: [0.0; 2],
            light: [0.0; 2],
            dark: [0.0; 2],
            primed: false,
            icon_scale: [A::CS_ICON_SCALE; GRID_SLOTS],
            focus: usize::MAX,
            outgoing: None,
            current: CharId::NONE,
            swap_t: 1.0,
            focus_t: 0.0,
            mode: PMode::Idle,
            mode_t: 0.0,
            pulse_t: 0.0,
            deny_t: 0.0,
            was_confirmed: false,
            gf_owner: CharId::NONE,
            gf_swap_t: 0.0,
            slide_delay: 0.0,
            cam: [0.0, L::CAMERA_START],
        }
    }

    /// Reinicia as animações (ao entrar na tela).
    pub fn reset(&mut self) { *self = Self::new(); }

    /// Canto superior esquerdo do cursor (`cursorLocIntended`).
    fn cursor_target(st: &CharSelectState, m: &ScreenMetrics) -> [f32; 2] {
        [
            L::CURSOR_FACTOR * st.cx as f32 + (m.width - L::CURSOR_W) * 0.5 + L::CURSOR_OFFSET.0,
            L::CURSOR_FACTOR * st.cy as f32 + (m.height - L::CURSOR_H) * 0.5 + L::CURSOR_OFFSET.1,
        ]
    }

    /// Centro do ícone da célula `i`.
    #[inline]
    pub fn icon_center(i: usize, m: &ScreenMetrics) -> (f32, f32) {
        let (x, y) = Self::cell_xy(i, m);
        (x + L::ICON_CENTER, y + L::ICON_CENTER)
    }

    /// Opacidade de entrada das camadas que "acendem" depois de `delay` s.
    #[inline]
    fn fade_in(&self, delay: f32, dur: f32) -> f32 { progress(Ease::QuartOut, self.t - delay, dur) }

    /// Luz que liga: rampa de `CS_LIGHT_FADE` com duas piscadas (`CS_LIGHT_BLINKS`).
    fn light_alpha(&self, delay: f32) -> f32 {
        let lin = (self.t - delay) / A::CS_LIGHT_FADE;
        if lin <= 0.0 {
            return 0.0;
        }
        if lin >= 1.0 {
            return 1.0;
        }
        let k = self.fade_in(delay, A::CS_LIGHT_FADE);
        let on = A::CS_LIGHT_BLINKS.iter().any(|&(a, b)| lin >= a && lin < b);
        if on { k } else { k * A::CS_LIGHT_BLINK_DIM }
    }

    /// Escala e destino da GF a partir do quadro `idle` (escala fixa por atlas: trocar de
    /// rótulo não "pula" de tamanho). Pública para os testes de layout.
    pub fn gf_rect(idle_full: [f32; 2], frame_full: [f32; 2], co: f32) -> (f32, Rect) {
        let (mw, mh) = L::GF_MAX;
        let s = (mw / idle_full[0].max(1.0)).min(mh / idle_full[1].max(1.0)).min(1.0);
        let (cx, cy) = L::GF_CENTER;
        let (w, h) = (frame_full[0] * s, frame_full[1] * s);
        (s, Rect::new(co + cx - w * 0.5, cy - h * 0.5, w, h))
    }

    /// Atualiza a GF a partir do catálogo (chamar junto com `update`). Separado porque o
    /// `update` não recebe o `Catalog`.
    pub fn update_gf(&mut self, dt: f32, st: &CharSelectState, cat: &Catalog) {
        self.gf_swap_t += dt;
        let focused = st.focused_char();
        if cat.character(focused).is_some_and(|d| d.gf.is_some()) && focused != self.gf_owner {
            // Primeira GF da tela entra junto com a coreografia; trocas fazem fade curto.
            self.gf_swap_t = if self.gf_owner == CharId::NONE { A::CS_GF_SWAP } else { 0.0 };
            self.gf_owner = focused;
        }
    }

    fn gf<'a>(&self, cat: &'a Catalog) -> Option<&'a GfAnims> {
        cat.character(self.gf_owner).and_then(|d| d.gf.as_ref())
    }

    pub fn update(&mut self, dt: f32, st: &CharSelectState, m: &ScreenMetrics) {
        self.t += dt;
        self.pulse_t += dt;
        self.exit_t = if let CsPhase::Exiting { t, .. } = st.phase { t } else { 0.0 };
        self.swap_t += dt;
        self.focus_t += dt;
        self.mode_t += dt;
        self.deny_t = if st.deny > 0.0 { (self.deny_t + dt).min(A::CS_DENY) } else { 0.0 };

        let tgt = Self::cursor_target(st, m);
        if !self.primed {
            self.main = tgt;
            self.light = tgt;
            self.dark = tgt;
            self.primed = true;
        } else {
            for (i, &t) in tgt.iter().enumerate() {
                self.main[i] = snap(smooth_lerp(self.main[i], t, dt, A::CS_CURSOR_DURATION, 0.01), t, 1.0);
                self.light[i] = smooth_lerp(self.light[i], self.main[i], dt, A::CS_CURSOR_LIGHT_DURATION, 0.01);
                self.dark[i] = smooth_lerp(self.dark[i], t, dt, A::CS_CURSOR_DARK_DURATION, 0.01);
            }
        }

        // `camFollow`: 1,5 s em `expoOut`; depois persegue o cursor a 1% por quadro de 1/60 s.
        if self.t < A::CS_CAMERA_IN {
            self.cam = [0.0, L::CAMERA_START * (1.0 - progress(Ease::ExpoOut, self.t, A::CS_CAMERA_IN))];
        } else if self.exit_t > 0.0 {
            self.cam[1] = L::CAMERA_START * progress(Ease::BackIn, self.exit_t, A::CS_OUT);
        } else {
            let k = 1.0 - 0.99f32.powf(dt * 60.0);
            self.cam[0] += (st.cx as f32 * L::CAMERA_STEP - self.cam[0]) * k;
            self.cam[1] += (st.cy as f32 * L::CAMERA_STEP - self.cam[1]) * k;
        }

        let idx = st.slot_index();
        for (i, s) in self.icon_scale.iter_mut().enumerate() {
            let want = if i == idx && st.slot_status(i).selectable() { A::CS_ICON_SCALE_SELECTED } else { A::CS_ICON_SCALE };
            *s = snap(smooth_lerp(*s, want, dt, A::CS_ICON_SCALE_DURATION, 0.01), want, 0.005);
        }

        if idx != self.focus {
            let ch = st.focused_char();
            // Entre duas células trancadas o vulto é o mesmo e não troca (`set_curChar`).
            let first = self.focus == usize::MAX;
            let same = !first && ch == self.current;
            self.outgoing = (!first && !same).then_some(self.current);
            self.current = ch;
            self.focus = idx;
            self.focus_t = 0.0;
            if !same {
                self.swap_t = if first { f32::MAX / 4.0 } else { 0.0 };
            }
            self.set_mode(PMode::SlideIn);
        }
        // Na saída para o Freeplay a pose da confirmação fica.
        let confirmed = st.is_confirmed() || self.was_confirmed && matches!(st.phase, CsPhase::Exiting { .. });
        if confirmed && !self.was_confirmed {
            self.set_mode(PMode::Select);
        } else if !confirmed && self.was_confirmed {
            self.set_mode(PMode::Deselect);
        }
        self.was_confirmed = confirmed;
    }

    fn set_mode(&mut self, m: PMode) {
        self.mode = m;
        self.mode_t = 0.0;
        self.slide_delay = if m == PMode::SlideIn { (A::CS_CHARS_DELAY - self.t).max(0.0) } else { 0.0 };
    }

    /// Posição (x, y) do canto superior esquerdo da célula `i`, sem tween.
    #[inline]
    fn cell_xy(i: usize, m: &ScreenMetrics) -> (f32, f32) {
        let (col, row) = ((i % 3) as f32, (i / 3) as f32);
        (m.cs_cutout() + L::GRID_X + col * L::SPREAD_X, L::GRID_Y + row * L::SPREAD_Y)
    }

    /// Converte toque (já em coordenadas lógicas) em ações do Character Select.
    pub fn touch(&self, t: &TouchFrame, m: &ScreenMetrics) -> CsTouch {
        let mut out = CsTouch::default();
        if !t.is_tap() {
            return out;
        }
        for i in 0..GRID_SLOTS {
            let (cx, cy) = Self::icon_center(i, m);
            let r = Rect::new(cx - L::HITBOX_W * 0.5, cy - L::HITBOX_H * 0.5, L::HITBOX_W, L::HITBOX_H);
            if r.contains(t.x, t.y) {
                out.tapped_cell = Some(i);
                return out;
            }
        }
        let (fx, fy, fw, fh) = L::CHAR_HITBOX;
        if Rect::new(m.width * fx, m.height * fy, fw, fh).contains(t.x, t.y) {
            out.tapped_char = true;
        }
        let (bx, by, bw, bh) = L::BACK_BTN;
        if Rect::new(m.width + bx, m.height + by, bw, bh).contains(t.x, t.y) {
            out.tapped_back = true;
        }
        out
    }

    // ------------------------------------------------------------------
    // Desenho
    // ------------------------------------------------------------------

    pub fn draw(&self, st: &CharSelectState, cat: &Catalog, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList) {
        let m = out.screen();
        let co = m.cs_cutout();
        let t = self.t;
        let xo = self.exit_t;
        // y_final + delta * (restante da entrada + progresso da saída)
        let dy = |delta: f32, dur: f32| delta * ((1.0 - progress(Ease::ExpoOut, t, dur)) + progress(Ease::BackIn, xo, A::CS_OUT));

        // Fundo ---------------------------------------------------------
        // Com o palco do pacote, a ordem e as posições são as do `CharSelectSubState`. Sem ele, as camadas que existirem
        // entram numa coreografia curta: fundo fixo → cortinas descem → luzes acendem → personagens.
        let staged = ui.cs_stage.is_some();
        let cam = if staged { self.cam } else { [0.0; 2] };
        let at = |x: f32, y: f32, k: f32| (co + x - cam[0] * k, y - cam[1] * k);
        let prop = |out: &mut DrawList, rig: &Option<Rig>, (x, y): (f32, f32), (sx, sy): (f32, f32), blend: Blend| {
            if let Some((rig, a)) = rig.as_ref().and_then(|r| Some((r, r.anims.first()?))) {
                let f = (t * A::CS_PORTRAIT_FPS) as u32 % a.len.max(1);
                out.rig(rig, a, f, stage_place(rig, a, x, y, sx, sy), colors::WHITE, blend, Mark::Keep);
            }
        };
        out.rect(Rect::new(0.0, 0.0, m.width, m.height), if staged { colors::BLACK } else { 0x120A24FF });
        if !ui.cs_bg.missing {
            let (x, y) = at(L::BG.0, L::BG.1, L::SCROLL_BG);
            out.frame(&ui.cs_bg.frame, x, y, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        }
        prop(out, &ui.cs_crowd, at(0.0, 0.0, L::SCROLL_CROWD), (1.0, 1.0), Blend::Alpha);
        prop(out, &ui.cs_stage, at(L::STAGE_POS.0, L::STAGE_POS.1, 1.0), (1.0, 1.0), Blend::Alpha);
        if !ui.cs_curtains.missing {
            let (x, y) = at(L::CURTAINS.0, L::CURTAINS.1, L::SCROLL_CURTAINS);
            let y = if staged { y } else { y + dy(L::START_DY_CURTAINS, A::CS_CURTAINS_IN) };
            out.frame(&ui.cs_curtains.frame, x, y, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        }
        prop(out, &ui.cs_bar_rig, (co, dy(L::START_DY_BAR, A::CS_BAR_IN)), (L::BAR_SCALE_X, 1.0), Blend::Multiply);
        if !ui.cs_light.missing {
            for ((x, y), delay) in [(L::CHAR_LIGHT_PLAYER, A::CS_LIGHT_PLAYER_DELAY), (L::CHAR_LIGHT_GF, A::CS_LIGHT_GF_DELAY)] {
                let (x, y) = at(x, y, 1.0);
                let (a, blend) = if staged { (1.0, Blend::Alpha) } else { (self.light_alpha(delay), Blend::Additive) };
                out.frame(&ui.cs_light.frame, x, y, 1.0, 1.0, 0.0, with_alpha(colors::WHITE, a), blend);
            }
        }

        // GF (só se o pacote tiver o atlas) e retrato do personagem focado --
        let chars_a = if staged { 1.0 } else { self.fade_in(A::CS_CHARS_DELAY, A::CS_CHARS_FADE) };
        let (px, py) = at(0.0, 0.0, 1.0);
        let gf_rig = cat.character(st.focused_char()).and_then(|d| d.gf_rig.as_ref());
        match gf_rig {
            Some(rig) if self.swap_t >= A::CS_SWAP_FRAME => self.draw_gf_rig(rig, out, px, py),
            Some(_) => {}
            None => self.draw_gf(cat, bank, out, co, chars_a),
        }
        self.draw_portrait(st, cat, bank, ui, out, [px, py], chars_a);
        prop(out, &ui.cs_speakers, at(L::SPEAKERS_X, 0.0, L::SCROLL_SPEAKERS), (L::SPEAKERS_SCALE, L::SPEAKERS_SCALE), Blend::Alpha);

        if !ui.cs_fg_blur.missing {
            let (x, y) = at(L::FG_BLUR.0, L::FG_BLUR.1, 1.0);
            out.frame(&ui.cs_fg_blur.frame, x, y, 1.0, 1.0, 0.0, colors::WHITE, if staged { Blend::Multiply } else { Blend::Alpha });
        }

        // Barra inferior + nametag --------------------------------------
        let bar_y = m.height - L::BAR_H + dy(L::START_DY_BAR, A::CS_BAR_IN);
        if ui.cs_bar_rig.is_some() {
            // Já desenhada atrás das luzes.
        } else if ui.cs_bar.missing {
            out.rect(Rect::new(0.0, bar_y, m.width, L::BAR_H + 8.0), with_alpha(colors::BLACK, 0.7));
        } else {
            let f = &ui.cs_bar.frame;
            let sx = L::BAR_SCALE_X * (m.width / (f.full[0] * L::BAR_SCALE_X)).max(1.0);
            // Altura do quadro assado (com folga) esticada para exatamente BAR_H.
            let sy = L::BAR_H / f.full[1].max(1.0);
            out.frame(f, 0.0, bar_y + (L::BAR_H - f.full[1]) * 0.5, sx, sy, 0.0, colors::WHITE, Blend::Multiply);
        }
        // Título "Choose your player" + blur/backing --------------------
        let blur_y = L::DIPSHIT_BLUR.1 + dy(L::START_DY_BLUR, A::CS_BLUR_IN);
        let back_y = L::DIPSHIT_BACKING.1 + dy(L::START_DY_BACKING, A::CS_BACKING_IN);
        let title_y = L::CHOOSE_TITLE.1 + dy(L::START_DY_TITLE, A::CS_TITLE_IN);
        let looped = |a: Option<AnimId>| a.and_then(|id| bank.frame_at(id, t, A::CS_BACKING_FPS, true));
        if let Some(f) = looped(ui.cs_blur_anim) {
            out.frame(&f, co + L::DIPSHIT_BLUR.0, blur_y, 1.0, 1.0, 0.0, colors::WHITE, Blend::Additive);
        } else if !ui.cs_blur.missing {
            out.frame(&ui.cs_blur.frame, co + L::DIPSHIT_BLUR.0, blur_y, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        }
        if let Some(f) = looped(ui.cs_backing_anim) {
            out.frame(&f, co + L::DIPSHIT_BACKING.0, back_y, 1.0, 1.0, 0.0, colors::WHITE, Blend::Additive);
        } else if !ui.cs_backing.missing {
            out.frame(&ui.cs_backing.frame, co + L::DIPSHIT_BACKING.0, back_y, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        } else {
            out.rect(Rect::new(co + L::DIPSHIT_BACKING.0, back_y + 24.0, 440.0, 70.0), with_alpha(colors::BLACK, 0.6));
        }
        if !ui.cs_title.missing {
            out.frame(&ui.cs_title.frame, co + L::CHOOSE_TITLE.0, title_y, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        } else {
            out.text(ui.font_bold, 34.0, co + L::CHOOSE_TITLE.0 + 20.0, title_y + 40.0, colors::WHITE, 0.0, Align::Left, crate::lang::tr("ESCOLHA O JOGADOR", "CHOOSE YOUR PLAYER"));
        }

        // Nametag -------------------------------------------------------
        let (mx, my) = L::NAMETAG_MID;
        let y = my + L::START_DY_NAMETAG * (1.0 - progress(Ease::ExpoOut, t, A::CS_NAMETAG_IN)) + L::EXIT_DY_NAMETAG * progress(Ease::BackIn, xo, A::CS_OUT);
        let def = cat.character(st.focused_char());
        let tag = def.map(|d| d.nametag).or(ui.cs_locked_tag);
        if let Some(f) = tag {
            if f.tex == bank.placeholder() {
                // Sem `charSelect/<nome>Nametag.png`: nome em texto no lugar da arte.
                let name = def.map_or("", |d| &d.name);
                out.text(ui.font_bold, L::NAMETAG_FONT, co + mx, y - L::NAMETAG_FONT * 0.5, colors::WHITE, 0.0, Align::Center, name);
            } else {
                let k = L::NAMETAG_SCALE;
                out.frame(&f, co + mx - f.full[0] * 0.5, y - f.full[1] * 0.5, k, k, 0.0, colors::WHITE, Blend::Alpha);
            }
        }

        // Cursor (atrás dos ícones, como no V-Slice) e grade ---------------------------------------------------------
        self.draw_cursor(st, bank, ui, out);
        let grid_dy = dy(L::START_DY_GRID, A::CS_GRID_IN);
        let confirmed = st.is_confirmed() || matches!(st.phase, CsPhase::Exiting { .. }) && self.was_confirmed;
        for i in 0..GRID_SLOTS {
            let (x, y) = Self::cell_xy(i, &m);
            self.draw_cell(st, cat, bank, ui, out, i, x, y + grid_dy, confirmed);
        }

        // Saída: gradiente/fade ----------------------------------------
        if xo > 0.0 {
            let a = progress(Ease::QuadInOut, xo, A::CS_OUT);
            out.rect(Rect::new(0.0, 0.0, m.width, m.height), with_alpha(colors::BLACK, a));
        }
        // Entrada: revela
        let enter = 1.0 - progress(Ease::QuartOut, t, 0.5);
        if enter > 0.001 {
            out.rect(Rect::new(0.0, 0.0, m.width, m.height), with_alpha(colors::BLACK, enter));
        }
    }

    /// Frame de um modo não-loop; quando acaba volta ao `idle` (select segura o último quadro).
    fn mode_frame(&self, bank: &AssetBank, anim: AnimId, idle: AnimId, mode: PMode) -> Option<SpriteFrame> {
        let fps = A::CS_PORTRAIT_FPS;
        let mt = (self.mode_t - self.slide_delay).max(0.0);
        let done = mt >= bank.duration(anim, fps);
        match mode {
            PMode::Idle => bank.frame_at(idle, self.t, fps, true),
            PMode::Select if bank.is_placeholder(anim) => bank.frame_at(idle, self.t, fps, true),
            PMode::Select => bank.frame_at(anim, mt, fps, false).or_else(|| bank.frame_at(idle, self.t, fps, true)),
            PMode::SlideIn | PMode::Deselect if done || bank.is_placeholder(anim) => bank.frame_at(idle, self.t, fps, true),
            PMode::SlideIn | PMode::Deselect => bank.frame_at(anim, mt, fps, false),
        }
    }

    /// Quadro do `idle`: recomeça na batida (`beats` por volta) e segura o último quadro até ela.
    fn idle_frame(&self, a: &RigAnim, beats: f32) -> u32 {
        let beat = 60.0 / A::CS_MUSIC_BPM;
        // Mais longa que a volta: a próxima batida que servir.
        let period = (beats * beat).max((a.duration(A::CS_PORTRAIT_FPS) / beat - 0.01).ceil() * beat);
        (((self.t % period) * A::CS_PORTRAIT_FPS) as u32).min(a.len.saturating_sub(1))
    }

    /// Animação e quadro do retrato agora (`CharSelectPlayer`): entrada → parado; confirmar segura o fim; desistir volta.
    fn portrait_frame<'a>(&self, rig: &'a Rig) -> Option<(&'a RigAnim, u32)> {
        let idle = rig.anim("idle")?;
        // Encadeia as animações que existirem; depois da última, `idle`.
        let chain = |names: &[&str], t: f32, hold: bool| {
            let mut left = t.max(0.0);
            for a in names.iter().filter_map(|n| rig.anim(n)) {
                let d = a.duration(A::CS_PORTRAIT_FPS);
                if left < d || hold {
                    return Some((a, (left * A::CS_PORTRAIT_FPS) as u32));
                }
                left -= d;
            }
            None
        };
        let step = match self.mode {
            PMode::Select => chain(&["select"], self.mode_t, true),
            PMode::Deselect => chain(&["deselect", "deselect loop start"], self.mode_t, false).filter(|_| self.mode_t < A::CS_DESELECT),
            PMode::SlideIn | PMode::Idle => chain(&["slidein", "slidein idle point"], self.swap_t - A::CS_SWAP_FRAME, false),
        };
        Some(step.unwrap_or_else(|| (idle, self.idle_frame(idle, 1.0))))
    }

    fn draw_gf_rig(&self, rig: &Rig, out: &mut DrawList, x: f32, y: f32) {
        let Some(idle) = rig.anim("idle") else { return };
        let play = |name: &str| rig.anim(name).map(|a| (a, (self.mode_t * A::CS_PORTRAIT_FPS) as u32));
        let step = match self.mode {
            PMode::Select => play("confirm").map(|(a, f)| (a, f % a.len.max(1))),
            PMode::Deselect => play("deselect").filter(|(a, f)| *f < a.len && self.mode_t < A::CS_DESELECT),
            _ => None,
        };
        let (a, f) = step.unwrap_or_else(|| (idle, self.idle_frame(idle, 2.0)));
        out.rig(rig, a, f, stage_place(rig, a, x, y, 1.0, 1.0), colors::WHITE, Blend::Alpha, Mark::Keep);
    }

    fn draw_gf(&self, cat: &Catalog, bank: &AssetBank, out: &mut DrawList, co: f32, enter_a: f32) {
        let Some(gf) = self.gf(cat) else { return };
        let mode = match self.mode {
            PMode::Select => PMode::Select,
            PMode::Deselect => PMode::Deselect,
            PMode::Idle | PMode::SlideIn => PMode::Idle,
        };
        let anim = match mode {
            PMode::Select => gf.confirm,
            PMode::Deselect => gf.deselect,
            _ => gf.idle,
        };
        let Some(f) = self.mode_frame(bank, anim, gf.idle, mode) else { return };
        let a = enter_a * progress(Ease::QuartOut, self.gf_swap_t, A::CS_GF_SWAP);
        let idle_full = bank.frames(gf.idle).first().map_or(f.full, |i| i.full);
        let (s, _) = Self::gf_rect(idle_full, f.full, co);
        let (cx, cy) = L::GF_CENTER;
        // `frame` escala em torno do centro do quadro: canto = centro − meio quadro sem escala.
        out.frame(&f, co + cx - f.full[0] * 0.5, cy - f.full[1] * 0.5, s, s, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_portrait(&self, st: &CharSelectState, cat: &Catalog, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList, [co, py]: [f32; 2], enter_a: f32) {
        let rig_of = |ch: CharId| match cat.character(ch) {
            Some(d) => d.portrait_rig.as_ref(),
            None => ui.cs_locked_rig.as_ref(),
        };
        let put = |out: &mut DrawList, rig: &Rig, a: &RigAnim, f: u32| {
            out.rig(rig, a, f, stage_place(rig, a, co, py, 1.0, 1.0), with_alpha(colors::WHITE, enter_a), Blend::Alpha, Mark::Keep);
        };
        // Quem sai desliza por 2 quadros; quem entra começa um quadro depois.
        if let Some(rig) = self.outgoing.filter(|_| self.swap_t < A::CS_SWAP_FRAME * 2.0).and_then(rig_of) {
            if let Some(a) = rig.anim("slideout") {
                put(out, rig, a, (self.swap_t * A::CS_PORTRAIT_FPS) as u32);
            }
        }
        if let Some(rig) = rig_of(st.focused_char()) {
            if self.swap_t >= A::CS_SWAP_FRAME {
                let denied = (st.focused_char().is_none() && st.deny > 0.0).then(|| rig.anim("cannot select Label")).flatten();
                if let Some(a) = denied {
                    put(out, rig, a, (self.deny_t * A::CS_PORTRAIT_FPS) as u32);
                } else if let Some((a, f)) = self.portrait_frame(rig) {
                    put(out, rig, a, f);
                }
            }
            return;
        }
        let (cx, cy) = L::PORTRAIT_CENTER;
        let def = cat.character(st.focused_char());
        // Com atlas `slidein` o próprio retrato entra; senão, deslize + fade (troca e entrada).
        let has_slide = def.is_some_and(|d| d.portrait_slidein.is_some());
        let (slide, swap_a) = if has_slide {
            (0.0, 1.0)
        } else {
            let enter = 1.0 - enter_a;
            (
                (1.0 - progress(Ease::QuartOut, self.swap_t, 0.25)) * 40.0 + enter * 60.0,
                progress(Ease::QuartOut, self.swap_t, 0.2),
            )
        };
        let alpha = swap_a * enter_a;
        match def {
            Some(def) => {
                let (anim, mode) = match self.mode {
                    PMode::Idle => (def.portrait_idle, PMode::Idle),
                    PMode::SlideIn => match def.portrait_slidein {
                        Some(a) => (a, PMode::SlideIn),
                        None => (def.portrait_idle, PMode::Idle),
                    },
                    PMode::Select => (def.portrait_select, PMode::Select),
                    PMode::Deselect => (def.portrait_deselect, PMode::Deselect),
                };
                if let Some(f) = self.mode_frame(bank, anim, def.portrait_idle, mode) {
                    let s = (L::PORTRAIT_H / f.full[1].max(1.0)).clamp(0.25, 1.0);
                    out.frame(
                        &f,
                        co + cx - f.full[0] * 0.5 + slide,
                        cy - f.full[1] * 0.5,
                        s,
                        s,
                        0.0,
                        with_alpha(colors::WHITE, alpha),
                        Blend::Alpha,
                    );
                }
            }
            None if ui.cs_locked_portrait.is_some() => {
                // Slot trancado/vazio: `charSelect/lockedChill` (silhueta gigante do V-Slice).
                // Ao negar (`deny`), toca `cannot select Label` uma vez se o atlas tiver.
                let deny = (st.deny > 0.0).then_some(ui.cs_locked_deny).flatten();
                let fr = match deny {
                    Some(d) => bank.frame_at(d, self.deny_t, A::CS_PORTRAIT_FPS, false),
                    None => ui.cs_locked_portrait.and_then(|a| bank.frame_at(a, self.t, A::CS_PORTRAIT_FPS, true)),
                };
                if let Some(f) = fr {
                    let s = (L::LOCKED_H / f.full[1].max(1.0)).min(1.0);
                    out.frame(&f, co + cx - f.full[0] * 0.5, cy - f.full[1] * 0.5, s, s, 0.0, with_alpha(colors::WHITE, alpha), Blend::Alpha);
                }
            }
            None => {
                // Sem `lockedChill` no pacote: cadeado da grade ampliado.
                if let Some(f) = bank.frame_at(ui.cs_lock, self.t, 1.0, true) {
                    // Placeholder 32 px × 6; arte real limitada à altura do retrato.
                    let (k, tint) = if f.tex == bank.placeholder() {
                        (6.0, colors::LOCK_GRAY)
                    } else {
                        ((L::PORTRAIT_H * 0.5 / f.full[1].max(1.0)).min(6.0), colors::WHITE)
                    };
                    out.frame(&f, co + cx - f.full[0] * 0.5, cy - f.full[1] * 0.5, k, k, 0.0, with_alpha(tint, alpha), Blend::Alpha);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cell(
        &self,
        st: &CharSelectState,
        cat: &Catalog,
        bank: &AssetBank,
        ui: &UiAssets,
        out: &mut DrawList,
        i: usize,
        x: f32,
        y: f32,
        confirmed: bool,
    ) {
        let selected = i == st.slot_index();
        let status = st.slot_status(i);
        let s = self.icon_scale[i];
        let lock_frame = bank.frame_at(ui.cs_lock, self.t, 1.0, true);

        let placeholder = bank.placeholder();
        let draw_lock = |out: &mut DrawList, a: f32| {
            if let Some(rig) = &ui.cs_lock_rig {
                // Parado, escolhido (cresce por 2 quadros) ou apertado.
                let (name, t) = match (selected, st.deny > 0.0) {
                    (false, _) => ("idle", self.t),
                    (true, true) => ("clicked", self.deny_t),
                    (true, false) => ("selected", self.focus_t),
                };
                if let Some(anim) = rig.anim(name).or(rig.anims.first()) {
                    let (lx, ly) = (x - L::LOCK_OFFSET.0 - anim.bounds[0], y - L::LOCK_OFFSET.1 - anim.bounds[1]);
                    let f = (t * A::CS_PORTRAIT_FPS) as u32;
                    let tint = Mark::Tint(L::LOCK_COLORS[i.min(L::LOCK_COLORS.len() - 1)]);
                    out.rig(rig, anim, f, [1.0, 0.0, 0.0, 1.0, lx, ly], with_alpha(colors::WHITE, a), Blend::Alpha, tint);
                }
            } else if let Some(f) = lock_frame {
                if f.tex == placeholder {
                    out.frame(&f, x, y, A::CS_ICON_SCALE, A::CS_ICON_SCALE, 0.0, with_alpha(colors::LOCK_GRAY, a), Blend::Alpha);
                } else {
                    // Arte real (`charSelect/lock/`): cabe na mesma caixa do ícone, centrada, sem tint.
                    // Mesmo centro do ícone (x + 25, y + 25), lado = ícone escalado.
                    let side = L::ICON_BASE * A::CS_ICON_SCALE;
                    let k = (side / f.full[0].max(f.full[1]).max(1.0)).min(A::CS_ICON_SCALE);
                    let (ox, oy) = ((L::ICON_BASE - f.full[0]) * 0.5, (L::ICON_BASE - f.full[1]) * 0.5);
                    out.frame(&f, x + ox, y + oy, k, k, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
                }
            } else {
                out.rect(Rect::new(x, y, 64.0, 64.0), with_alpha(colors::LOCK_GRAY, a));
            }
        };

        let char_id = st.slot_char(i);
        let def = cat.character(char_id);
        match (status, def) {
            (SlotStatus::Empty, _) | (SlotStatus::Locked, None) | (SlotStatus::Open, None) | (SlotStatus::Unlocking(_), None) => {
                draw_lock(out, 1.0)
            }
            (SlotStatus::Locked, Some(_)) => draw_lock(out, 1.0),
            (SlotStatus::Unlocking(t), Some(d)) => {
                let k = (t / crate::tuning::timing::logic::CS_UNLOCK).clamp(0.0, 1.0);
                draw_lock(out, 1.0 - k);
                self.draw_icon(bank, out, d, d.icon_idle, [x, y], s, k, selected, false);
            }
            (SlotStatus::Open, Some(d)) => {
                let anim = if selected && confirmed { d.icon_confirm } else { d.icon_idle };
                self.draw_icon(bank, out, d, anim, [x, y], s, 1.0, selected, selected && confirmed);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_icon(
        &self,
        bank: &AssetBank,
        out: &mut DrawList,
        def: &CharacterDef,
        anim: AnimId,
        [x, y]: [f32; 2],
        s: f32,
        alpha: f32,
        selected: bool,
        confirm: bool,
    ) {
        // O "confirm" toca uma vez; o resto em loop, a 10 quadros por segundo (`PixelatedIcon`).
        let fr = if confirm { bank.frame_at(anim, self.mode_t, A::CS_ICON_FPS, false) } else { bank.frame_at(anim, self.t, A::CS_ICON_FPS, true) };
        let Some(f) = fr else { return };
        let (cx, cy) = (x + L::ICON_CENTER - f.full[0] * 0.5, y + L::ICON_CENTER - f.full[1] * 0.5);
        // Contorno branco de 2 px e sombra (`selectedBizz`): silhuetas em volta, sem shader.
        if let Some(white) = def.icon_white.filter(|_| selected) {
            let w = SpriteFrame { tex: white, ..f };
            for (dx, dy) in OUTLINE {
                out.frame(&w, cx + dx + 3.5, cy + dy + 3.5, s, s, 0.0, with_alpha(colors::BLACK, 0.5 * alpha), Blend::Alpha);
            }
            for (dx, dy) in OUTLINE {
                out.frame(&w, cx + dx, cy + dy, s, s, 0.0, with_alpha(colors::WHITE, alpha), Blend::Alpha);
            }
        }
        out.frame(&f, cx, cy, s, s, 0.0, with_alpha(colors::WHITE, alpha), Blend::Alpha);
    }

    fn draw_cursor(&self, st: &CharSelectState, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList) {
        let pulse = ((self.pulse_t / A::CS_CURSOR_PULSE) * std::f32::consts::PI).sin().abs();
        let main_col = lerp_color(colors::CURSOR_MAIN_A, colors::CURSOR_MAIN_B, pulse);
        let layers: [([f32; 2], u32, Blend); 3] = [
            (self.dark, colors::CURSOR_DARK, Blend::Additive),
            (self.light, colors::CURSOR_LIGHT, Blend::Additive),
            (self.main, main_col, Blend::Alpha),
        ];
        let hide = progress(Ease::ExpoOut, self.exit_t, A::CS_OUT);
        for (p, col, blend) in layers {
            // Confirmado: só a moldura da confirmação aparece.
            if st.is_confirmed() || self.exit_t > 0.0 && self.was_confirmed {
                break;
            }
            let col = with_alpha(col, 1.0 - hide);
            if ui.cs_cursor.missing {
                let (x, y, w, h, th) = (p[0], p[1], L::CURSOR_W, L::CURSOR_H, 3.0);
                out.rect(Rect::new(x, y, w, th), col);
                out.rect(Rect::new(x, y + h - th, w, th), col);
                out.rect(Rect::new(x, y, th, h), col);
                out.rect(Rect::new(x + w - th, y, th, h), col);
            } else {
                out.frame(&ui.cs_cursor.frame, p[0], p[1], 1.0, 1.0, 0.0, col, blend);
            }
        }
        // Confirmado / negado: animações próprias, no cursor principal.
        if st.is_confirmed() || self.exit_t > 0.0 && self.was_confirmed {
            if let Some(f) = bank.frame_at(ui.cs_cursor_confirm, self.mode_t, 24.0, true) {
                let (ox, oy) = L::CURSOR_OVERLAY;
                out.frame(&f, self.main[0] + ox, self.main[1] + oy, 1.0, 1.0, 0.0, with_alpha(colors::WHITE, 1.0 - hide), Blend::Alpha);
            }
        } else if st.deny > 0.0 {
            if let Some(f) = bank.frame_at(ui.cs_cursor_denied, self.deny_t, 24.0, false) {
                let (ox, oy) = L::CURSOR_OVERLAY;
                out.frame(&f, self.main[0] + ox, self.main[1] + oy, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
            } else {
                // Fallback: pisca em vermelho e treme.
                let k = (self.deny_t / A::CS_DENY).clamp(0.0, 1.0);
                let sh = (k * 40.0).sin() * 6.0 * (1.0 - k);
                out.rect(Rect::new(self.main[0] + sh, self.main[1], L::CURSOR_W, 4.0), 0xFF3030FF);
            }
        }
    }
}
