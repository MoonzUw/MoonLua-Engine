//! Visual do Freeplay: cápsulas na curva do V-Slice, scroll suave, culling, painel
//! de score/dificuldade, filtros por letra e DJ. Constantes em `tuning`.
//!
//! Cápsula (uma `CapAnim` por item): posição `x,y` com `smoothLerpPrecision`
//! (0.256 s / 0.192 s), squash&stretch do jump-in a 24 fps e escala 0.8.

use crate::assets::AssetBank;
use crate::engine::Rect;
use crate::state::data::{Catalog, FILTER_LABELS, Rank};
use crate::state::freeplay::{FpPhase, FpTouch, FreeplayState, NO_ENTRY};
use crate::state::input::TouchFrame;
use crate::tuning::layout::{ScreenMetrics, char_select::ICON_BASE, colors, freeplay as L};
use crate::tuning::timing::anim as A;
use crate::view::anim::{Ease, progress, smooth_lerp};
use crate::view::painter::{Align, Blend, DrawList, mul_color, with_alpha};
use crate::view::ui_assets::UiAssets;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum CapState {
    #[default]
    Idle,
    JumpIn,
    JumpOut,
}

#[derive(Clone, Copy, Default)]
struct CapAnim {
    x: f32,
    y: f32,
    sx: f32,
    sy: f32,
    t: f32,
    delay: f32,
    state: CapState,
    hidden: bool,
}

const ROW_PITCH: f32 = L::CAPSULE_H * L::CAPSULE_SCALE + L::ROW_GAP;

pub struct FreeplayView {
    caps: Vec<CapAnim>,
    list_gen: u32,
    t: f32,
    exit_t: f32,
    exiting: bool,
    score_shown: f32,
    bump: f32,
    // touch
    press_in_list: bool,
    press_capsule: Option<usize>,
    dragging: bool,
}

impl Default for FreeplayView {
    fn default() -> Self { Self::new() }
}

impl FreeplayView {
    pub fn new() -> Self { Self::blank(Vec::with_capacity(128)) }

    fn blank(caps: Vec<CapAnim>) -> Self {
        Self {
            caps,
            list_gen: u32::MAX,
            t: 0.0,
            exit_t: 0.0,
            exiting: false,
            score_shown: 0.0,
            bump: 0.0,
            press_in_list: false,
            press_capsule: None,
            dragging: false,
        }
    }

    /// Pré-aloca o estado de animação para `n` cápsulas.
    pub fn reserve(&mut self, n: usize) { self.caps.reserve(n.saturating_sub(self.caps.len())); }

    pub fn reset(&mut self) {
        let mut caps = std::mem::take(&mut self.caps);
        caps.clear(); // mantém a capacidade: trocar de tela não realoca
        *self = Self::blank(caps);
    }

    // ------------------------------------------------------------------
    // Geometria da curva (V-Slice `intendedX/Y` + ajustes das pontas)
    // ------------------------------------------------------------------

    /// `ci` = posição relativa ao foco (selecionada = 1.0). Fracionário durante o arrasto.
    #[inline]
    fn target(ci: f32, m: &ScreenMetrics) -> (f32, f32) {
        let x = L::CURVE_BASE_X + L::CURVE_AMPL_X * ci.sin() + m.fp_cutout() * L::SONGS_POS_MULTI;
        let mut y = ci * ROW_PITCH + L::LIST_TOP_Y;
        // Mesmos deslocamentos do V-Slice, contínuos para valores fracionários:
        //  ci<0  -> y -= 50 (e -100 extra); ci>4 -> y += 10.
        y -= L::Y_OFFSET_ABOVE * (-ci).clamp(0.0, 1.0);
        y += L::Y_EXTRA_ABOVE_SELECTED * (-ci).clamp(0.0, 1.0);
        y -= L::Y_OFFSET_BELOW * (ci - 4.0).clamp(0.0, 1.0);
        (x, y)
    }

    // ------------------------------------------------------------------
    // Update
    // ------------------------------------------------------------------

    pub fn update(&mut self, dt: f32, st: &FreeplayState, m: &ScreenMetrics) {
        self.t += dt;
        let n = st.list.len();

        if st.list_gen != self.list_gen {
            self.list_gen = st.list_gen;
            self.caps.clear();
            self.caps.resize(n, CapAnim::default());
            let quick = st.from_char_select;
            for (k, c) in self.caps.iter_mut().enumerate() {
                let (tx, ty) = Self::target(k as f32 + 1.0 - st.scroll, m);
                *c = CapAnim { x: tx, y: ty, sx: 1.0, sy: 1.0, ..CapAnim::default() };
                let visible_row = (k as f32 + 1.0 - st.scroll) < 6.0;
                if !quick && visible_row {
                    c.state = CapState::JumpIn;
                    c.x = m.width;
                    c.delay = k as f32 * A::JUMP_IN_STAGGER;
                    c.hidden = true;
                }
            }
        }
        if self.caps.len() != n {
            self.caps.resize(n, CapAnim { sx: 1.0, sy: 1.0, ..CapAnim::default() });
        }

        let now_exiting = matches!(st.phase, FpPhase::Exiting { .. });
        if now_exiting && !self.exiting {
            self.exiting = true;
            self.exit_t = 0.0;
            for (k, c) in self.caps.iter_mut().enumerate() {
                let ci = k as f32 + 1.0 - st.scroll;
                if (-1.0..7.0).contains(&ci) {
                    c.state = CapState::JumpOut;
                    c.t = 0.0;
                    c.delay = (ci.max(0.0)) * 0.03;
                }
            }
        }
        if self.exiting {
            self.exit_t += dt;
        }

        for (k, c) in self.caps.iter_mut().enumerate() {
            let ci = k as f32 + 1.0 - st.scroll;
            let (tx, ty) = Self::target(ci, m);
            // Longe da viewport: sem animação (só segue o alvo) — barato para listas longas.
            if !(-3.0..10.0).contains(&ci) && c.state == CapState::Idle {
                c.x = tx;
                c.y = ty;
                c.sx = 1.0;
                c.sy = 1.0;
                continue;
            }
            c.t += dt;
            match c.state {
                CapState::Idle => {
                    c.x = smooth_lerp(c.x, tx, dt, A::CAPSULE_X_DURATION, A::SMOOTH_PRECISION);
                    c.y = smooth_lerp(c.y, ty, dt, A::CAPSULE_Y_DURATION, A::SMOOTH_PRECISION);
                }
                CapState::JumpIn => {
                    if c.t >= c.delay {
                        c.hidden = false;
                        let f = ((c.t - c.delay) * A::CAPSULE_FPS) as usize;
                        if f < A::JUMP_IN_SQUASH.len() {
                            let v = A::JUMP_IN_SQUASH[f];
                            c.sx = v;
                            c.sy = 1.0 / v;
                        } else {
                            c.sx = 1.0;
                            c.sy = 1.0;
                            c.state = CapState::Idle;
                        }
                        c.x = smooth_lerp(c.x, tx, dt, A::CAPSULE_X_DURATION, A::SMOOTH_PRECISION);
                        c.y = smooth_lerp(c.y, ty, dt, A::CAPSULE_Y_DURATION, A::SMOOTH_PRECISION);
                    }
                }
                CapState::JumpOut => {
                    if c.t >= c.delay {
                        let f = ((c.t - c.delay) * A::CAPSULE_FPS) as usize;
                        if f < A::JUMP_OUT_X.len() {
                            let v = A::JUMP_IN_SQUASH[f];
                            c.sx = v;
                            c.sy = 1.0 / v;
                            c.x = m.width * A::JUMP_OUT_X[f];
                        } else {
                            c.hidden = true;
                        }
                    }
                }
            }
        }

        // Score com contagem suave.
        let target = st.current().map_or(0.0, |c| c.score as f32);
        self.score_shown = smooth_lerp(self.score_shown, target, dt, A::SCORE_LERP_DURATION, 0.01);
        if (self.score_shown - target).abs() < 1.0 {
            self.score_shown = target;
        }

        // Beat do preview (sincronizado ao relógio de áudio no `state`).
        self.bump = (-st.beat.phase * A::BEAT_DECAY).exp();
    }

    // ------------------------------------------------------------------
    // Touch
    // ------------------------------------------------------------------

    fn list_rect(m: &ScreenMetrics) -> Rect {
        let (x, y, w, h) = L::CAPSULE_HITBOX;
        Rect::new(m.fp_cutout() * L::SONGS_POS_MULTI + x, y, m.fp_cutout() + w, h)
    }

    fn capsule_at(&self, st: &FreeplayState, px: f32, py: f32) -> Option<usize> {
        let k0 = (st.cur.saturating_sub(2)).min(self.caps.len());
        let k1 = (st.cur + 8).min(self.caps.len());
        for k in k0..k1 {
            let c = &self.caps[k];
            if c.hidden {
                continue;
            }
            // `theActualHitbox` do V-Slice: (x+100, y+20, capsule.w/1.4, capsule.h/1.4)
            let r = Rect::new(c.x + 100.0, c.y + 20.0, L::CAPSULE_W / 1.4, L::CAPSULE_H / 1.4);
            if r.contains(px, py) {
                return Some(k);
            }
        }
        None
    }

    /// Traduz o toque (px) em intenções para o `state` (slots). Chamar 1×/frame, antes do `update` do state.
    pub fn touch(&mut self, st: &FreeplayState, t: &TouchFrame, m: &ScreenMetrics) -> FpTouch {
        let mut out = FpTouch::default();
        if t.just_pressed {
            self.press_in_list = Self::list_rect(m).contains(t.x, t.y);
            self.press_capsule = if self.press_in_list { self.capsule_at(st, t.x, t.y) } else { None };
            self.dragging = false;
        }
        if t.down && self.press_in_list {
            if !self.dragging && t.travelled > 14.0 {
                self.dragging = true;
            }
            if self.dragging {
                out.dragging = true;
                out.drag_slots = -t.dy / ROW_PITCH;
            }
        }
        if t.just_released {
            if self.dragging {
                out.release_velocity = Some(-t.vy / ROW_PITCH);
            } else if t.is_tap() {
                if self.press_in_list {
                    out.tapped_capsule = self.press_capsule;
                }
                self.tap_ui(st, t, m, &mut out);
            }
            self.dragging = false;
            self.press_in_list = false;
        }
        out
    }

    fn tap_ui(&self, st: &FreeplayState, t: &TouchFrame, m: &ScreenMetrics, out: &mut FpTouch) {
        let dj = L::DJ_HITBOX;
        if Rect::new(dj.0, dj.1, dj.2, dj.3).contains(t.x, t.y) {
            out.tapped_dj = true;
        }
        let ax = m.fp_cutout() * L::DJ_POS_MULTI;
        let ay = L::DIFF_GROUP_Y + L::DIFF_ARROW_DY;
        if Rect::new(ax + L::DIFF_ARROW_LEFT_X, ay, 70.0, 70.0).contains(t.x, t.y) {
            out.diff_delta = -1;
        }
        if Rect::new(ax + L::DIFF_ARROW_RIGHT_X, ay, 70.0, 70.0).contains(t.x, t.y) {
            out.diff_delta = 1;
        }
        let (lx, ly) = (m.fp_cutout() * L::SONGS_POS_MULTI + L::LETTER_SORT.0, L::LETTER_SORT.1);
        for i in 0..5usize {
            if Rect::new(lx + i as f32 * L::LETTER_W - 20.0, ly - 20.0, L::LETTER_W, 50.0).contains(t.x, t.y) {
                // As 5 letras visíveis centradas no filtro atual (como `LetterSort`).
                out.tapped_filter = Some(Self::resolve_filter(st, i as u8));
            }
        }
        let b = L::BACK_BTN;
        if Rect::new(m.width + b.0, m.height + b.1, b.2, b.3).contains(t.x, t.y) {
            out.tapped_back = true;
        }
    }

    /// Converte o índice visível (0..5) tocado em índice absoluto de filtro.
    pub fn resolve_filter(st: &FreeplayState, visible_idx: u8) -> u8 {
        let n = FILTER_LABELS.len() as i32;
        ((st.filter as i32 + visible_idx as i32 - 2).rem_euclid(n)) as u8
    }

    // ------------------------------------------------------------------
    // Draw
    // ------------------------------------------------------------------

    pub fn draw(&self, st: &FreeplayState, cat: &Catalog, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList) {
        let m = out.screen();
        let style = cat
            .character(st.character)
            .and_then(|c| cat.style(c.skin(st.skin).style));

        self.draw_background(st, cat, bank, style, out, &m);

        // Cápsulas: de trás para frente; a selecionada por último.
        let n = st.list.len();
        for k in 0..n {
            if k != st.cur {
                self.draw_capsule(k, st, cat, bank, ui, style, out);
            }
        }
        if st.cur < n {
            self.draw_capsule(st.cur, st, cat, bank, ui, style, out);
        }

        self.draw_overhang_and_panels(st, cat, bank, ui, out, &m);

        if self.exiting {
            let a = progress(Ease::QuadInOut, self.exit_t, crate::tuning::timing::logic::FP_EXIT);
            out.rect(Rect::new(0.0, 0.0, m.width, m.height), with_alpha(colors::BLACK, a));
        }
        let enter = 1.0 - progress(Ease::QuartOut, self.t, 0.5);
        if enter > 0.001 {
            out.rect(Rect::new(0.0, 0.0, m.width, m.height), with_alpha(colors::BLACK, enter));
        }
    }

    fn draw_background(&self, st: &FreeplayState, cat: &Catalog, bank: &AssetBank, style: Option<&crate::state::data::StyleDef>, out: &mut DrawList, m: &ScreenMetrics) {
        out.rect(Rect::new(0.0, 0.0, m.width, m.height), colors::PANEL_DARK);
        out.rect(Rect::new(L::BACKING_START_X, 0.0, L::BACKING_W, m.height), colors::PINK_BACK);
        if let Some(s) = style {
            let f = &s.bg;
            let h = m.height + 1.0;
            let w = h * (f.full[0] / f.full[1].max(1.0));
            out.frame_fit(f, Rect::new(L::BACKING_W * 0.74, 0.0, w, h), colors::WHITE);
        }
        // DJ (idle em loop), ancorado no centro-base; pulsa no beat do preview.
        let dj = cat.character(st.character).and_then(|d| bank.frame_at(d.dj_idle, self.t, A::CS_PORTRAIT_FPS, true));
        if let Some(f) = dj {
            let s = (L::DJ_MAX_H / f.full[1].max(1.0)).min(1.0);
            let pulse = 1.0 + A::BEAT_BUMP * self.bump;
            let (bx, by) = L::DJ_BOTTOM_CENTER;
            out.frame(&f, bx - f.full[0] * 0.5, by - f.full[1], s * pulse, s * pulse, 0.0, colors::WHITE, Blend::Alpha);
        }
    }

    /// Retorna `true` se algo foi enviado (cápsula visível).
    #[allow(clippy::too_many_arguments)]
    fn draw_capsule(
        &self,
        k: usize,
        st: &FreeplayState,
        cat: &Catalog,
        bank: &AssetBank,
        ui: &UiAssets,
        style: Option<&crate::state::data::StyleDef>,
        out: &mut DrawList,
    ) -> bool {
        let Some(c) = self.caps.get(k) else { return false };
        let slot = &st.list[k];
        let m = out.screen();
        // Culling grosso antes de gerar ~15 comandos por cápsula.
        if c.hidden || c.y > m.height + L::CULL_MARGIN || c.y + L::CAPSULE_H < -L::CULL_MARGIN || c.x > m.width {
            return false;
        }
        let selected = k == st.cur;
        let (x, y) = (c.x, c.y);

        // ---- corpo da cápsula (sprite do estilo; tint no lugar do shader de grayscale) ----
        let (frame, tint, dx) = match (style, selected) {
            (Some(s), true) => (Some(&s.capsule_selected), L::SELECTED_TINT, 0.0),
            (Some(s), false) => (Some(&s.capsule_unselected), L::UNSELECTED_TINT, -L::UNSELECTED_OFFSET_X),
            (None, _) => (None, L::SELECTED_TINT, 0.0),
        };
        let (sx, sy) = (c.sx * L::CAPSULE_SCALE, c.sy * L::CAPSULE_SCALE);
        match frame {
            Some(f) => out.frame(f, x + dx, y, sx, sy, 0.0, tint, Blend::Alpha),
            None => out.rect(Rect::new(x + dx + 60.0, y + 13.0, 490.0 * c.sx, 105.0 * c.sy), with_alpha(0x2A2A44FF, if selected { 1.0 } else { 0.7 })),
        }

        let text_a = if selected { 1.0 } else { L::TEXT_ALPHA_UNSELECTED };
        let rank_a = if selected { 1.0 } else { L::RANK_ALPHA_UNSELECTED };
        let text_col = with_alpha(style.map_or(colors::CAPSULE_TEXT, |s| s.text_color), text_a);

        // ---- Random ----
        if slot.is_random() {
            out.text(ui.font_bold, L::TITLE_FONT, x + L::TITLE.0, y + L::TITLE.1, text_col, L::CLIP_BASE, Align::Left, "Random");
            return true;
        }
        let Some(song) = cat.song(slot.song) else { return true };

        // ---- ícone do oponente ----
        if let Some(f) = bank.frame_at(song.icon, self.t, A::CS_PORTRAIT_FPS, true) {
            let s = L::PIXEL_ICON_SIZE / f.full[0].max(1.0);
            // Ícone de vida (150 px) no lugar do pixelado: mesmo centro de um quadro pixelado de 50 px.
            let center = |full: f32| (if full > L::HEALTH_ICON_MIN { ICON_BASE } else { full } - full * s) * 0.5;
            let (ox, oy) = (center(f.full[0]), center(f.full[1]));
            let tint = if selected { colors::WHITE } else { mul_color(colors::WHITE, 0xC8C8C8FF) };
            out.frame(&f, x + L::PIXEL_ICON.0 + ox, y + L::PIXEL_ICON.1 + oy, s, s, 0.0, tint, Blend::Alpha);
        }

        // ---- título (recorte conforme os badges visíveis, como `checkClip`) ----
        let badges = slot.rank.is_some() as u8 + slot.fav as u8;
        let clip = match badges {
            2 => L::CLIP_TWO_BADGES,
            1 => L::CLIP_ONE_BADGE,
            _ => L::CLIP_BASE,
        };
        let (tx, ty) = (x + L::TITLE.0, y + L::TITLE.1);
        out.text(ui.font_bold, L::TITLE_FONT, tx, ty, text_col, clip, Align::Left, &song.title);
        if selected {
            // "glow" barato (sem blur shader): cópia aditiva translúcida.
            out.text(ui.font_bold, L::TITLE_FONT, tx, ty, with_alpha(text_col, 0.35), clip, Align::Left, &song.title);
        }

        // ---- semana ----
        if !song.week_label.is_empty() {
            out.text(ui.font, 14.0, x + L::WEEK_LABEL.0, y + L::WEEK_LABEL.1, with_alpha(colors::WHITE, text_a), 0.0, Align::Left, &song.week_label);
        }

        // ---- BPM + dificuldade (estrelas) da entrada atual ----
        if let Some(e) = song.entries.get(slot.entry as usize).filter(|_| slot.entry != NO_ENTRY) {
            self.draw_bpm(out, ui, x, y, e.bpm.round() as u32, text_a);
            self.draw_rating(out, ui, x, y, e.stars as u32, text_a);
        }

        // ---- badges por cima (z-order): rank → favorito → NEW ----
        // Ficam acima dos rótulos/dígitos (o NEW em (454,9) encosta nos dígitos grandes em y=32).
        if let Some(r) = slot.rank {
            self.draw_rank(out, ui, r, x + L::RANK_POS.0, y + L::RANK_POS.1, rank_a);
        }
        if slot.fav {
            let hx = x + if slot.rank.is_some() { L::FAV_X_WITH_RANK } else { L::FAV_X_NO_RANK };
            let hy = y + L::FAV_POS_Y;
            if ui.heart.missing {
                out.text(ui.font_bold, 28.0, hx, hy, with_alpha(0xFF4D7AFF, rank_a), 0.0, Align::Left, "<3");
            } else {
                let s = L::FAV_SIZE / ui.heart.frame.full[0].max(1.0);
                out.frame(&ui.heart.frame, hx, hy, s, s, 0.0, with_alpha(colors::WHITE, rank_a), Blend::Alpha);
            }
        }
        if song.is_new {
            // Posição [src] (454, 9): encosta 7 px no topo dos dígitos grandes (y = 32), por isso
            // vem depois deles. Fica à direita do recorte do título (borda 449 + `CLIP_PAD`).
            let (nx, ny) = (x + L::NEW_BADGE.0, y + L::NEW_BADGE.1);
            let anim = ui.new_badge_anim.and_then(|a| bank.frame_at(a, self.t, A::CAPSULE_FPS, true));
            match anim {
                Some(f) => out.frame(&f, nx, ny, L::LABEL_SCALE, L::LABEL_SCALE, 0.0, colors::WHITE, Blend::Alpha),
                None if !ui.new_badge.missing => {
                    out.frame(&ui.new_badge.frame, nx, ny, L::LABEL_SCALE, L::LABEL_SCALE, 0.0, colors::WHITE, Blend::Alpha)
                }
                None => out.text(ui.font_bold, 16.0, nx, ny, 0xFFE066FF, 0.0, Align::Left, "NEW"),
            }
        }
        true
    }

    fn draw_rank(&self, out: &mut DrawList, ui: &UiAssets, r: Rank, x: f32, y: f32, alpha: f32) {
        let spr = &ui.ranks[r.idx()];
        if spr.missing {
            let col = if r == Rank::PerfectGold { 0xFFD700FF } else { colors::WHITE };
            out.text(ui.font_bold, 18.0, x, y + 8.0, with_alpha(col, alpha), 0.0, Align::Left, r.label());
        } else {
            out.frame(&spr.frame, x, y, 1.0, 1.0, 0.0, with_alpha(colors::WHITE, alpha), Blend::Alpha);
        }
    }

    fn draw_bpm(&self, out: &mut DrawList, ui: &UiAssets, x: f32, y: f32, bpm: u32, a: f32) {
        let (lx, ly) = L::BPM_LABEL;
        if ui.bpm_label.missing {
            out.text(ui.font, 14.0, x + lx, y + ly, with_alpha(colors::WHITE, a), 0.0, Align::Left, "BPM");
        } else {
            out.frame(&ui.bpm_label.frame, x + lx, y + ly, L::LABEL_SCALE, L::LABEL_SCALE, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
        }
        let bpm = bpm.min(999);
        let shift = if (100..200).contains(&bpm) { L::BPM_DIGIT_SHIFT_1XX } else { L::BPM_DIGIT_SHIFT_DEFAULT };
        if ui.small_digits.ok {
            let mut buf = [0u8; 3];
            let digits = split_digits(bpm, &mut buf);
            for (i, &d) in digits.iter().enumerate() {
                let f = &ui.small_digits.frames[d as usize];
                out.frame(f, x + shift + i as f32 * L::BPM_DIGITS.2, y + L::BPM_DIGITS.1, 1.0, 1.0, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
            }
        } else {
            out.text_fmt(ui.font, 14.0, x + shift, y + L::BPM_DIGITS.1 - 2.0, with_alpha(colors::WHITE, a), 0.0, Align::Left, format_args!("{bpm}"));
        }
    }

    fn draw_rating(&self, out: &mut DrawList, ui: &UiAssets, x: f32, y: f32, stars: u32, a: f32) {
        let (lx, ly) = L::DIFF_LABEL;
        if ui.diff_label.missing {
            out.text(ui.font, 14.0, x + lx, y + ly, with_alpha(colors::WHITE, a), 0.0, Align::Left, "DIFF");
        } else {
            out.frame(&ui.diff_label.frame, x + lx, y + ly, L::LABEL_SCALE, L::LABEL_SCALE, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
        }
        let (dx, dy, step) = L::RATING_DIGITS;
        let stars = stars.min(99);
        if ui.big_digits.ok {
            let (t, u) = ((stars / 10) as usize, (stars % 10) as usize);
            out.frame(&ui.big_digits.frames[t], x + dx, y + dy, 1.0, 1.0, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
            out.frame(&ui.big_digits.frames[u], x + dx + step, y + dy, 1.0, 1.0, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
        } else {
            out.text_fmt(ui.font_bold, 34.0, x + dx, y + dy - 4.0, with_alpha(colors::WHITE, a), 0.0, Align::Left, format_args!("{stars:02}"));
        }
    }

    fn draw_overhang_and_panels(&self, st: &FreeplayState, cat: &Catalog, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList, m: &ScreenMetrics) {
        // Barra preta superior (esconde cápsulas que sobem).
        let intro = 1.0 - progress(Ease::QuartOut, self.t, A::FP_OVERHANG_SLIDE);
        out.rect(Rect::new(0.0, L::OVERHANG_Y - intro * L::OVERHANG_H, m.width, L::OVERHANG_H), colors::BLACK);
        out.text(ui.font_bold, L::TOP_LEFT_FONT, L::TOP_LEFT_TEXT.0.max(m.notch_x), L::TOP_LEFT_TEXT.1 - intro * 80.0, colors::WHITE, 0.0, Align::Left, "FREEPLAY");

        // ---- filtros por letra (5 visíveis, centro = ativo) ----
        let (lx, ly) = (m.fp_cutout() * L::SONGS_POS_MULTI + L::LETTER_SORT.0, L::LETTER_SORT.1);
        let n = FILTER_LABELS.len() as i32;
        for i in 0..5i32 {
            let f = (st.filter as i32 + i - 2).rem_euclid(n) as usize;
            let center = i == 2;
            let a = if center { 1.0 } else { 0.5 };
            out.text(
                ui.font_bold,
                if center { L::LETTER_FONT } else { L::LETTER_FONT * 0.8 },
                lx + 50.0 + i as f32 * L::LETTER_W,
                ly - 10.0,
                with_alpha(colors::WHITE, a),
                0.0,
                Align::Center,
                FILTER_LABELS[f],
            );
        }

        // ---- score / clear% ----
        let sx = m.width - (m.notch_x + L::SCORE_POS.0);
        if !ui.highscore.missing {
            out.frame(&ui.highscore.frame, m.width - (m.notch_x + L::HIGHSCORE_LABEL.0), L::HIGHSCORE_LABEL.1, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        }
        out.text_fmt(
            ui.font_bold,
            L::SCORE_FONT,
            sx,
            L::SCORE_POS.1,
            colors::SCORE,
            0.0,
            Align::Left,
            format_args!("{:0width$}", self.score_shown as u32, width = L::SCORE_DIGITS),
        );
        let comp = st.current().map_or(0.0, |c| c.completion);
        let bx = m.width - (m.notch_x + L::CLEAR_BOX.0);
        if !ui.clear_box.missing {
            out.frame(&ui.clear_box.frame, bx, L::CLEAR_BOX.1, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        }
        out.text_fmt(
            ui.font_bold,
            L::CLEAR_FONT,
            m.width - (m.notch_x + L::CLEAR_TEXT.0),
            L::CLEAR_TEXT.1,
            colors::WHITE,
            0.0,
            Align::Left,
            format_args!("{}", (comp * 100.0).round() as u32),
        );

        // ---- seletor de dificuldade ----
        let slide = 1.0 - progress(Ease::QuartOut, self.t, A::FP_PANEL_SLIDE);
        let ax = m.fp_cutout() * L::DJ_POS_MULTI - slide * 300.0;
        let ay = L::DIFF_GROUP_Y + L::DIFF_ARROW_DY;
        let pulse = 1.0 + 0.04 * self.bump;
        if ui.arrow.missing {
            out.text(ui.font_bold, 40.0, ax + L::DIFF_ARROW_LEFT_X, ay + 6.0, colors::WHITE, 0.0, Align::Left, "<");
            out.text(ui.font_bold, 40.0, ax + L::DIFF_ARROW_RIGHT_X, ay + 6.0, colors::WHITE, 0.0, Align::Left, ">");
        } else {
            let f = &ui.arrow.frame;
            out.frame(f, ax + L::DIFF_ARROW_LEFT_X, ay, -pulse, pulse, 0.0, colors::WHITE, Blend::Alpha);
            out.frame(f, ax + L::DIFF_ARROW_RIGHT_X, ay, pulse, pulse, 0.0, colors::WHITE, Blend::Alpha);
        }
        let diff = st.pref_diff;
        let mut shown_stars = 0u8;
        if let Some(e) = st.current_entry(cat) {
            shown_stars = e.stars;
        }
        let label_x = ax + L::DIFF_SPRITE_X;
        let drawn_sprite = cat
            .diff_sprites
            .get(diff.idx())
            .and_then(|&a| bank.frame_at(a, self.t, 24.0, true))
            .filter(|f| f.tex != bank.placeholder());
        match drawn_sprite {
            Some(f) => out.frame(&f, label_x, L::DIFF_GROUP_Y, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha),
            None => out.text(ui.font_bold, 40.0, label_x + 60.0, L::DIFF_GROUP_Y + 8.0, colors::WHITE, 0.0, Align::Left, cat.diff_name(diff)),
        }
        // Estrelas (0..15): preenchidas até `shown_stars`.
        let (sx0, sy0) = (ax + L::DIFF_STARS.0, L::DIFF_STARS.1);
        for i in 0..L::DIFF_STARS_COUNT {
            let on = (i as u8) < shown_stars;
            let a = if on { 1.0 } else { 0.18 };
            let px = sx0 + (i % 8) as f32 * (L::DIFF_STAR_SIZE + 4.0);
            let py = sy0 + (i / 8) as f32 * (L::DIFF_STAR_SIZE + 4.0);
            if ui.star.missing {
                out.rect(Rect::new(px, py, L::DIFF_STAR_SIZE, L::DIFF_STAR_SIZE), with_alpha(0xFFD54FFF, a));
            } else {
                let s = L::DIFF_STAR_SIZE / ui.star.frame.full[0].max(1.0);
                out.frame(&ui.star.frame, px, py, s, s, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
            }
        }
    }
}

/// Dígitos decimais sem alocar: preenche `buf` de trás pra frente e devolve o trecho útil.
fn split_digits(mut n: u32, buf: &mut [u8; 3]) -> &[u8] {
    let mut i = 3;
    loop {
        i -= 1;
        buf[i] = (n % 10) as u8;
        n /= 10;
        if n == 0 || i == 0 {
            break;
        }
    }
    &buf[i..]
}
