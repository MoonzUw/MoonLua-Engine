//! Visual do Freeplay: cápsulas na curva do V-Slice, scroll suave, culling, painel
//! de score/dificuldade, filtros por letra e DJ. Constantes em `tuning`.
//!
//! Cápsula (uma `CapAnim` por item): posição `x,y` com `smoothLerpPrecision`
//! (0.256 s / 0.192 s), squash&stretch do jump-in a 24 fps e escala 0.8.

use crate::assets::AssetBank;
use crate::engine::Rect;
use crate::ids::DiffId;
use crate::lang::tr;
use crate::state::data::{AlbumDef, CardConfirm, CardDef, CardKind, Catalog, CharacterDef, DjAnim, DjDef, FILTER_LABELS, NO_ALBUM, Rank, StyleDef};
use crate::state::freeplay::{FpExit, FpPhase, FpTouch, FreeplayState, NO_ENTRY};
use crate::state::input::TouchFrame;
use crate::tuning::layout::{ScreenMetrics, colors, freeplay as L};
use crate::tuning::timing::anim as A;
use crate::view::anim::{Ease, progress, smooth_lerp};
use crate::view::painter::{Align, Blend, DrawList, Mark, corner_place, lerp_color, stage_place, with_alpha};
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
    clear_shown: f32,
    bump: f32,
    /// Quanto dura a entrada do DJ: o resto da tela só aparece no fim dela.
    intro: f32,
    /// Disco mostrado agora e há quanto tempo.
    album: u16,
    album_t: f32,
    album_first: bool,
    /// Última troca de dificuldade: de qual, para que lado e há quanto tempo.
    diff_seq: u32,
    diff: DiffId,
    diff_from: DiffId,
    diff_dir: i8,
    diff_t: f32,
    /// Tempo com a cápsula atual escolhida (o título comprido corre).
    sel: usize,
    sel_t: f32,
    // touch
    press_in_list: bool,
    press_capsule: Option<usize>,
    dragging: bool,
}

/// Letra do filtro `f`: as duas que são palavras mudam com o idioma.
fn filter_label(f: usize) -> &'static str {
    match FILTER_LABELS[f] {
        "ALL" => tr("TUDO", "ALL"),
        l => l,
    }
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
            clear_shown: 0.0,
            intro: 0.0,
            album: NO_ALBUM,
            album_t: 0.0,
            album_first: true,
            diff_seq: 0,
            diff: DiffId::NONE,
            diff_from: DiffId::NONE,
            diff_dir: 0,
            diff_t: f32::MAX / 4.0,
            sel: usize::MAX,
            sel_t: 0.0,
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

    /// Onde a lista pode desenhar.
    fn list_clip(m: &ScreenMetrics) -> Rect {
        let x = m.fp_cutout() * L::SONGS_POS_MULTI + L::LIST_CLIP_X;
        Rect::new(x, L::LIST_CLIP_Y, m.width - x, m.height - L::LIST_CLIP_Y)
    }

    /// Linhas que podem estar na tela com a lista rolada em `scroll` (com folga para as que ainda deslizam).
    fn visible_rows(scroll: f32, n: usize) -> std::ops::Range<usize> {
        let first = (scroll - 5.0).max(0.0) as usize;
        let last = (scroll + 12.0).max(0.0) as usize;
        first.min(n)..last.min(n)
    }

    // ------------------------------------------------------------------
    // Update
    // ------------------------------------------------------------------

    pub fn update(&mut self, dt: f32, st: &FreeplayState, cat: &Catalog, m: &ScreenMetrics) {
        self.t += dt;
        self.intro = if st.resumed { 0.0 } else { cat.character(st.character).and_then(|c| c.dj.as_ref()).and_then(|d| Some(d.rig.anims.get(d.intro?.anim)?.duration(A::CS_PORTRAIT_FPS))).unwrap_or(0.0) };
        self.album_t += dt;
        let album = st.current_entry(cat).map_or(NO_ALBUM, |e| e.album);
        if album != self.album && self.t >= self.intro {
            self.album_first = self.album == NO_ALBUM && !st.from_char_select && self.t < self.intro + 1.0;
            self.album = album;
            self.album_t = 0.0;
        }
        self.diff_t += dt;
        if st.pref_diff != self.diff {
            let changed = st.diff_seq != self.diff_seq;
            self.diff_from = self.diff;
            self.diff = st.pref_diff;
            self.diff_dir = if changed { st.diff_dir } else { 0 };
            self.diff_t = if changed { 0.0 } else { f32::MAX / 4.0 };
        }
        self.diff_seq = st.diff_seq;
        self.sel_t += dt;
        if st.cur != self.sel {
            self.sel = st.cur;
            self.sel_t = 0.0;
        }
        let n = st.list.len();

        if st.list_gen != self.list_gen {
            self.list_gen = st.list_gen;
            self.caps.clear();
            self.caps.resize(n, CapAnim::default());
            let quick = st.from_char_select || st.no_jump;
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

        let target = st.current().map_or(0.0, |c| c.completion);
        self.clear_shown = smooth_lerp(self.clear_shown, target, dt, A::CLEAR_LERP_DURATION, 0.01);
        if (self.clear_shown - target).abs() < 0.01 {
            self.clear_shown = target;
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
            if Rect::new(lx + i as f32 * L::LETTER_W, ly, 50.0, 50.0).contains(t.x, t.y) {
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

    /// Segundos desde que o DJ terminou de entrar (negativo = ainda entrando).
    #[inline]
    fn on(&self) -> f32 { self.t - self.intro }

    /// Quanto uma peça anda para cima ao ir para a seleção de personagem (`exitMoversCharSel`).
    fn lift(&self, st: &FreeplayState, amount: f32) -> f32 {
        if matches!(st.phase, FpPhase::Exiting { to: FpExit::CharSelect, .. }) { amount * progress(Ease::BackIn, self.exit_t - 0.1, 0.8) } else { 0.0 }
    }

    /// Quanto uma peça anda para o lado ao voltar ao menu (`exitMovers`).
    fn leave(&self, st: &FreeplayState, amount: f32, secs: f32) -> f32 {
        if matches!(st.phase, FpPhase::Exiting { to: FpExit::Back, .. }) { amount * progress(Ease::ExpoIn, self.exit_t, secs) } else { 0.0 }
    }

    pub fn draw(&self, st: &FreeplayState, cat: &Catalog, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList) {
        let m = out.screen();
        let def = cat.character(st.character);
        let style = def.and_then(|c| cat.style(c.skin(st.skin).style));
        let confirm = if let FpPhase::Confirming(t) = st.phase { Some(t) } else { None };

        out.rect(Rect::new(0.0, 0.0, m.width, m.height), colors::BLACK);
        if let Some(def) = def {
            self.draw_card(st, cat, def, bank, ui, out, confirm);
            self.draw_dj(st, def, bank, out, confirm);
        }
        self.draw_difficulty(st, cat, bank, ui, out, &m);
        self.draw_backing(st, style, ui, out, &m, confirm);

        // Cápsulas: de trás para frente; a selecionada por último. Só as que podem aparecer são visitadas, e nenhuma sai da
        // coluna da lista: nem por cima do DJ, nem por trás dos filtros e do recorde.
        let n = st.list.len();
        out.clip(Some(Self::list_clip(&m)));
        for k in Self::visible_rows(st.scroll, n) {
            if k != st.cur {
                self.draw_capsule(k, st, cat, bank, ui, style, out, None);
            }
        }
        if st.cur < n {
            self.draw_capsule(st.cur, st, cat, bank, ui, style, out, confirm);
        }
        out.clip(None);

        if self.on() >= 0.0 {
            self.draw_album(st, cat, bank, ui, out, &m);
            self.draw_score(st, style, ui, out, &m);
            self.draw_letters(st, ui, out, &m);
            self.draw_arrows(st, style, bank, ui, out, &m);
        }
        self.draw_overhang(st, cat, ui, out, &m);

        if self.exiting {
            let a = progress(Ease::QuadInOut, self.exit_t, crate::tuning::timing::logic::FP_EXIT);
            out.rect(Rect::new(0.0, 0.0, m.width, m.height), with_alpha(colors::BLACK, a));
        }
    }

    /// Cartão atrás do DJ (`BackingCard`): fundo, camadas do personagem e o clarão da confirmação.
    #[allow(clippy::too_many_arguments)]
    fn draw_card(&self, st: &FreeplayState, cat: &Catalog, def: &CharacterDef, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList, confirm: Option<f32>) {
        let card: &CardDef = &def.card;
        let on = self.on();
        let width = ui.pink_back.map_or(L::BACKING_W, |f| f.full[0]);
        let enter = if st.from_char_select { 0.0 } else { 1.0 - progress(Ease::QuartOut, self.t, A::FP_PANEL_SLIDE) };
        let (x, y) = (-width * enter + self.leave(st, -width, 0.4), self.lift(st, -100.0));
        // Os scripts que trocam o efeito inteiro (o do Pico) não escurecem o cartão.
        let own_confirm = matches!(card.confirm, Some(CardConfirm::Rig { .. }));
        let color = match confirm {
            // O efeito próprio cobre o cartão inteiro; a sobra da borda fica preta.
            Some(_) if own_confirm => 0,
            Some(t) => lerp_color(0xFFD0D5FF, 0x171831FF, progress(Ease::QuadOut, t, 0.33)),
            _ if on < 0.0 => 0xFFD4E9FF,
            _ => card.color,
        };
        if color & 0xFF != 0 {
            match &ui.pink_back {
                Some(f) => out.frame(f, x, y, 1.0, 1.0, 0.0, color, Blend::Alpha),
                None => out.rect(Rect::new(x, y, L::BACKING_W, 760.0), color),
            }
        }
        if on < 0.0 {
            return;
        }
        if card.bar && confirm.is_none() {
            let y = L::CARD_BAR_Y + self.lift(st, -40.0);
            if let Some(f) = &ui.pink_back {
                let (w, h) = (f.full[0], L::CARD_BAR_H);
                out.sprite_dst(f.tex, Rect::new(0.0, 0.0, w, h), Rect::new(x + 84.0, y, w, h), 0.0, 0xFEDA00FF, Blend::Alpha);
            }
            out.rect(Rect::new(x, y, 100.0, L::CARD_BAR_H), 0xFFD400FF);
        }
        let dy = self.lift(st, -60.0);
        // As linhas de texto e a arte que corre ficam no cartão.
        out.clip(Some(Rect::new(0.0, 0.0, (x + width).max(0.0), out.screen().height)));
        for l in &card.layers {
            let (x, y) = (l.x + x, l.y + dy);
            match &l.kind {
                CardKind::Text { font, size, text, step, speed, width } if confirm.is_none() => {
                    let from = -(speed * 60.0 * self.t).rem_euclid(step.max(1.0));
                    let n = (width / step.max(1.0)).ceil() as i32 + 2;
                    for k in 0..n.min(64) {
                        out.text(*font, *size, x + from + k as f32 * step, pixel_font_y(ui, y, *size), l.color, 0.0, Align::Left, text);
                    }
                }
                CardKind::Image { frame, scale, velocity, gap, flip_x } if !own_confirm || confirm.is_none() => {
                    let sx = if *flip_x { -scale[0] } else { scale[0] };
                    let mut put = |x: f32, y: f32| out.frame(frame, x, y, sx, scale[1], 0.0, l.color, l.blend);
                    let Some(gap) = gap else {
                        put(x, y);
                        continue;
                    };
                    let vertical = velocity[0] == 0.0 && velocity[1] != 0.0;
                    let i = usize::from(vertical);
                    let period = (frame.full[i] * scale[i].abs() + gap[0]).max(8.0);
                    let (first, span) = if vertical { (y, 720.0) } else { (x, width) };
                    // Primeira repetição que ainda encosta na borda de cima/da esquerda.
                    let start = (first + velocity[i] * self.t).rem_euclid(period) - period;
                    for k in 0..((span / period) as i32 + 3).min(64) {
                        let at = start + k as f32 * period;
                        if vertical { put(x, at) } else { put(at, y) }
                    }
                }
                CardKind::Beat { frame, dark } if confirm.is_none() => {
                    let bpm = st.current_bpm(cat);
                    let every = [1u32, 2, 4, 8][((bpm / 140.0) as usize).min(3)];
                    let secs = ((st.beat.index % every) as f32 + st.beat.phase) * 60.0 / bpm;
                    let a = if *dark { 0.6 * progress(Ease::QuartOut, secs, 18.0 / 24.0) } else { 0.8 * (1.0 - progress(Ease::QuartOut, secs, 16.0 / 24.0)) };
                    out.frame(frame, x, y, 1.0, 1.0, 0.0, with_alpha(l.color, a), l.blend);
                }
                _ => {}
            }
        }
        out.clip(None);
        if let Some(t) = confirm {
            self.draw_confirm(card, bank, ui, out, t, own_confirm);
        }
        // Clarão ao terminar a entrada.
        if let Some(f) = ui.card_glow.as_ref().filter(|_| on < 0.45) {
            let k = progress(Ease::SineOut, on, 0.45);
            let s = 1.0 + 0.2 * k;
            out.frame(f, -30.0, -30.0, s, s, 0.0, with_alpha(colors::WHITE, 1.0 - k), Blend::Additive);
        }
    }

    fn draw_confirm(&self, card: &CardDef, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList, t: f32, own: bool) {
        if !own {
            let late = t - 0.33;
            if let Some(f) = &ui.confirm_glow2 {
                let a = if late < 0.0 { 0.5 * progress(Ease::QuadOut, t, 0.33) } else { 0.6 };
                out.frame(f, L::CONFIRM_GLOW.0, L::CONFIRM_GLOW.1, 1.0, 1.0, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
            }
            if late >= 0.0 {
                let k = (late / 0.5).min(1.0);
                if let Some(f) = &ui.confirm_glow {
                    out.frame(f, L::CONFIRM_GLOW.0, L::CONFIRM_GLOW.1, 1.0, 1.0, 0.0, with_alpha(colors::WHITE, 1.0 - k), Blend::Additive);
                }
                if let Some(f) = &ui.glowing_text {
                    out.frame(f, L::GLOWING_TEXT.0, L::GLOWING_TEXT.1, 1.0, 1.0, 0.0, with_alpha(colors::WHITE, 1.0 - 0.6 * k), Blend::Additive);
                }
            }
            if let Some((rig, a)) = ui.backing_text.as_ref().and_then(|r| Some((r, r.anims.first()?))) {
                let f = (t * A::CS_PORTRAIT_FPS) as u32;
                out.rig(rig, a, f, corner_place(a, L::BACKING_TEXT.0, L::BACKING_TEXT.1, 1.0), colors::WHITE, Blend::Alpha, Mark::Keep);
            }
        }
        match &card.confirm {
            Some(CardConfirm::Rig { rig, x, y }) => {
                if let Some(a) = rig.anims.first() {
                    out.rig(rig, a, (t * A::CS_PORTRAIT_FPS) as u32, corner_place(a, *x, *y, 1.0), colors::WHITE, Blend::Alpha, Mark::Keep);
                }
            }
            Some(CardConfirm::Frames { anim, x, y, scale, fps }) => {
                if let Some(f) = bank.frame_at(*anim, t, *fps, true) {
                    out.frame(&f, *x, *y, *scale, *scale, 0.0, colors::WHITE, Blend::Alpha);
                }
            }
            None => {}
        }
    }

    fn draw_dj(&self, st: &FreeplayState, def: &CharacterDef, bank: &AssetBank, out: &mut DrawList, confirm: Option<f32>) {
        let (dx, dy) = (self.leave(st, -700.0, 0.5), self.lift(st, -175.0));
        if let Some(dj) = &def.dj {
            let leaving = matches!(st.phase, FpPhase::Exiting { to: FpExit::CharSelect, .. });
            // `(animação, tempo, repete)`.
            let (a, t, looped) = match (confirm, leaving) {
                (Some(t), _) if dj.confirm.is_some() => (dj.confirm, t, false),
                (_, true) if dj.char_select.is_some() => (dj.char_select, self.exit_t, false),
                _ if self.on() < 0.0 => (dj.intro, self.t, false),
                _ => (Some(dj.idle), self.on(), true),
            };
            Self::put_dj(dj, a.unwrap_or(dj.idle), t, looped, dx, dy, out);
            return;
        }
        // DJ por quadros (Sparrow): ancorado no centro-base; pulsa no beat do preview.
        if let Some(f) = bank.frame_at(def.dj_idle, self.t, A::CS_PORTRAIT_FPS, true) {
            let s = (L::DJ_MAX_H / f.full[1].max(1.0)).min(1.0) * (1.0 + A::BEAT_BUMP * self.bump);
            let (bx, by) = L::DJ_BOTTOM_CENTER;
            out.frame(&f, bx - f.full[0] * 0.5 + dx, by - f.full[1] + dy, s, s, 0.0, colors::WHITE, Blend::Alpha);
        }
    }

    fn put_dj(dj: &DjDef, d: DjAnim, t: f32, looped: bool, dx: f32, dy: f32, out: &mut DrawList) {
        let Some(a) = dj.rig.anims.get(d.anim) else { return };
        let f = (t.max(0.0) * A::CS_PORTRAIT_FPS) as u32;
        let f = if looped { f % a.len.max(1) } else { f };
        let m = if dj.on_stage {
            stage_place(&dj.rig, a, dx - d.offset[0], dy - d.offset[1], 1.0, 1.0)
        } else {
            corner_place(a, dx + d.offset[0], dy + d.offset[1], 1.0)
        };
        out.rig(&dj.rig, a, f, m, colors::WHITE, Blend::Alpha, Mark::Keep);
    }

    /// Arte de fundo do estilo com a borda esquerda inclinada (`AngleMask`); antes dela, a mesma forma em preto.
    fn draw_backing(&self, st: &FreeplayState, style: Option<&StyleDef>, ui: &UiAssets, out: &mut DrawList, m: &ScreenMetrics, confirm: Option<f32>) {
        let Some(f) = style.map(|s| &s.bg) else { return };
        let on = self.on();
        let k = (m.height + 1.0) / f.full[1].max(1.0);
        let (w, h) = ((f.full[0] * k).max(m.width), f.full[1] * k);
        let rest = ui.pink_back.map_or(L::BACKING_W, |p| p.full[0]) * L::BACKING_START;
        let slide = if st.from_char_select { 0.0 } else { 1.0 - progress(Ease::QuintOut, self.t, 0.7) };
        let x = rest + (m.width - rest) * slide + self.leave(st, m.width * 1.5, 0.4);
        let y = self.lift(st, -100.0);
        let slant = L::BACKING_SLANT * k;
        let p = [[x, y], [x + w, y], [x + w, y + h], [x + slant, y + h]];
        let tint = match confirm {
            Some(t) if t < 0.33 => lerp_color(0xA8A8A8FF, 0x646464FF, t / 0.5),
            Some(t) => lerp_color(0xCDCDCDFF, 0x555555FF, progress(Ease::ExpoOut, t - 0.33, 2.0)),
            None if on < 0.0 => colors::BLACK,
            None if st.from_char_select => colors::WHITE,
            None => lerp_color(colors::BLACK, colors::WHITE, progress(Ease::ExpoOut, on, 0.6)),
        };
        // `src` da arte (atlas ou imagem inteira) nos mesmos pontos.
        let (sx, sy) = (f.src.w / f.full[0].max(1.0), f.src.h / f.full[1].max(1.0));
        let uv = p.map(|[px, py]| [f.src.x + ((px - x) / k * sx).min(f.src.w), f.src.y + (py - y) / k * sy]);
        out.quad(f.tex, p, uv, tint, Blend::Alpha);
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
        style: Option<&StyleDef>,
        out: &mut DrawList,
        confirm: Option<f32>,
    ) -> bool {
        let Some(c) = self.caps.get(k) else { return false };
        let slot = &st.list[k];
        let m = out.screen();
        // Culling grosso antes de gerar ~15 comandos por cápsula.
        if c.hidden || c.y + L::CAPSULE_H < L::LIST_CLIP_Y || c.y > m.height + L::CULL_MARGIN || c.x > m.width {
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
        let glow = style.map_or(colors::CAPSULE_TEXT, |s| s.text_color);

        // ---- Random ----
        if slot.is_random() {
            self.draw_title(out, ui, x, y, tr("Aleatória", "Random"), L::CLIP_BASE, glow, text_a, selected, confirm);
            return true;
        }
        let Some(song) = cat.song(slot.song) else { return true };

        // ---- ícone do oponente (`PixelatedIcon`, escala 2 em torno de x = 100: a borda direita fica em 160) ----
        if let Some(f) = bank.frame_at(song.icon, self.t, A::CS_ICON_FPS, true) {
            // Ícone de vida (150 px) no lugar do pixelado: no tamanho de um quadro pixelado de 50 px.
            let s = if f.full[0] > L::HEALTH_ICON_MIN { 100.0 / f.full[0] } else { L::PIXEL_ICON_SCALE };
            // Um quadro largo ou alto demais cobriria o DJ ou a cápsula de cima.
            let s = s.min(L::ICON_MAX.0 / f.full[0].max(1.0)).min(L::ICON_MAX.1 / f.full[1].max(1.0));
            let (w, h) = (f.full[0] * s, f.full[1] * s);
            let (ix, iy) = (x + L::PIXEL_ICON.0 - w, y + L::PIXEL_ICON.1 + h * (0.5 / L::PIXEL_ICON_SCALE) - h * 0.5);
            out.frame_tl(&f, ix, iy, s, colors::WHITE, Blend::Alpha);
        }

        // ---- título (recorte conforme os badges visíveis, como `checkClip`) ----
        let badges = slot.rank.is_some() as u8 + slot.fav as u8;
        let clip = match badges {
            2 => L::CLIP_TWO_BADGES,
            1 => L::CLIP_ONE_BADGE,
            _ => L::CLIP_BASE,
        };
        self.draw_title(out, ui, x, y, &song.title, clip, glow, text_a, selected, confirm);

        // ---- semana ----
        if !song.week_label.is_empty() {
            // `YoureGone-Regular` 20 em escala 0,9; na VCR (mais larga), menor e cortado antes do rótulo DIFFICULTY.
            let (wx, wy) = (x + L::WEEK_LABEL.0, y + L::WEEK_LABEL.1);
            let room = L::DIFF_LABEL.0 - L::WEEK_LABEL.0 - 6.0;
            if ui.week_real {
                out.text(ui.week, L::WEEK_FONT, wx, wy + 3.0 + 0.185 * L::WEEK_FONT, colors::WEEK_TEXT, room, Align::Left, &song.week_label);
            } else {
                out.text(ui.week, 12.0, wx, wy + 2.0, colors::WEEK_TEXT, room, Align::Left, &song.week_label);
            }
        }

        // ---- BPM + dificuldade (estrelas) da entrada atual ----
        if let Some(e) = song.entries.get(slot.entry as usize).filter(|_| slot.entry != NO_ENTRY) {
            self.draw_bpm(out, ui, x, y, e.bpm as u32, 1.0);
            self.draw_rating(out, ui, x, y, e.stars as u32, 1.0);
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
                out.frame(&ui.heart.frame, hx, hy, s, s, 0.0, with_alpha(colors::WHITE, if selected { 1.0 } else { 0.6 }), Blend::Additive);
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
                None => out.text(ui.font_bold, 16.0, nx, ny, 0xFFE066FF, 0.0, Align::Left, tr("NOVA", "NEW")),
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
            let tint = if alpha < 1.0 { 0xAAAAAAFF } else { colors::WHITE };
            out.frame_tl(&spr.frame, x, y, L::LABEL_SCALE, with_alpha(tint, alpha), Blend::Additive);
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
            let digits = three_digits(bpm, &mut buf);
            // O algarismo 1 é estreito: o V-Slice puxa os vizinhos 4 px.
            let mut pull = 0.0;
            for (i, &d) in digits.iter().enumerate() {
                let f = &ui.small_digits.frames[d as usize];
                let one = if d == 1 { 4.0 } else { 0.0 };
                if i > 0 {
                    pull -= one;
                }
                out.frame_tl(f, x + shift + i as f32 * L::BPM_DIGITS.2 + pull + one, y + L::BPM_DIGITS.1, L::LABEL_SCALE, with_alpha(colors::WHITE, a), Blend::Alpha);
            }
        } else {
            out.text_fmt(ui.font, 14.0, x + shift, y + L::BPM_DIGITS.1 - 2.0, with_alpha(colors::WHITE, a), 0.0, Align::Left, format_args!("{bpm}"));
        }
    }

    fn draw_rating(&self, out: &mut DrawList, ui: &UiAssets, x: f32, y: f32, stars: u32, a: f32) {
        let (lx, ly) = L::DIFF_LABEL;
        if ui.diff_label.missing {
            out.text(ui.font, 14.0, x + lx, y + ly, with_alpha(colors::WHITE, a), 0.0, Align::Left, tr("DIF", "DIFF"));
        } else {
            out.frame(&ui.diff_label.frame, x + lx, y + ly, L::LABEL_SCALE, L::LABEL_SCALE, 0.0, with_alpha(colors::WHITE, a), Blend::Alpha);
        }
        let (dx, dy, step) = L::RATING_DIGITS;
        let stars = stars.min(99);
        if ui.big_digits.ok {
            let (t, u) = ((stars / 10) as usize, (stars % 10) as usize);
            let one = |d: usize| if d == 1 { 4.0 } else { 0.0 };
            out.frame_tl(&ui.big_digits.frames[t], x + dx + one(t), y + dy, L::LABEL_SCALE, with_alpha(colors::WHITE, a), Blend::Alpha);
            out.frame_tl(&ui.big_digits.frames[u], x + dx + step + one(u), y + dy, L::LABEL_SCALE, with_alpha(colors::WHITE, a), Blend::Alpha);
        } else {
            out.text_fmt(ui.font_bold, 34.0, x + dx, y + dy - 4.0, with_alpha(colors::WHITE, a), 0.0, Align::Left, format_args!("{stars:02}"));
        }
    }

    /// Título com o contorno da cor do estilo (`CapsuleText`). O comprido corre de lado enquanto a cápsula está escolhida.
    #[allow(clippy::too_many_arguments)]
    fn draw_title(&self, out: &mut DrawList, ui: &UiAssets, x: f32, y: f32, title: &str, clip: f32, glow: u32, a: f32, selected: bool, confirm: Option<f32>) {
        let size = L::TITLE_FONT;
        let title = if selected { marquee(title, (clip / (size * L::TITLE_ADVANCE)) as usize, self.sel_t) } else { title };
        // Confirmada: pisca por 19 quadros.
        let blink = confirm.map(|t| (t * A::CAPSULE_FPS) as u32).filter(|f| *f < 19);
        let (glow, inner) = match blink {
            Some(f) if f % 2 == 0 => (colors::WHITE, colors::WHITE),
            Some(_) => (0xDDDDDDFF, 0xDDDDDDFF),
            None => (glow, colors::WHITE),
        };
        let (tx, ty) = (x + L::TITLE.0 + 2.0, pixel_font_y(ui, y + L::TITLE.1, size));
        // Sem a transparência acumular nas cópias do contorno.
        let halo = with_alpha(glow, if a < 1.0 { a * 0.45 } else { 1.0 });
        for (dx, dy) in [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0), (-1.5, -1.5), (1.5, -1.5), (-1.5, 1.5), (1.5, 1.5)] {
            out.text(ui.title, size, tx + dx, ty + dy, halo, clip, Align::Left, title);
        }
        out.text(ui.title, size, tx, ty, with_alpha(inner, a), clip, Align::Left, title);
    }

    /// Nome da dificuldade (atrás da arte de fundo) e as bolinhas.
    fn draw_difficulty(&self, st: &FreeplayState, cat: &Catalog, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList, m: &ScreenMetrics) {
        let on = self.on();
        if on < 0.0 {
            return;
        }
        let ax = m.fp_cutout() * L::DJ_POS_MULTI + self.leave(st, -390.0, 0.25);
        let lift = self.lift(st, -270.0);
        let rest = ax + L::DIFF_SPRITE_X;
        let enter = (1.0 - progress(Ease::QuartOut, on, A::FP_PANEL_SLIDE)) * -300.0;
        let label = |out: &mut DrawList, d: DiffId, x: f32, y: f32, a: f32| {
            let frame = cat.diff_sprites.get(d.idx()).and_then(|&s| bank.frame_at(s, self.t, 24.0, true)).filter(|f| f.tex != bank.placeholder());
            match frame {
                Some(f) => {
                    // Entre as setas, por maior que seja a arte do mod.
                    let s = (L::DIFF_ROOM / f.full[0].max(1.0)).min(1.0);
                    out.frame_tl(&f, x, y + f.full[1] * (1.0 - s) * 0.5, s, with_alpha(colors::WHITE, a), Blend::Alpha);
                }
                None => {
                    let size = fit_size(cat.diff_name(d), 40.0, L::DIFF_ROOM);
                    out.text(ui.font_bold, size, x + L::DIFF_ROOM * 0.5, y + 8.0 + (40.0 - size) * 0.5, with_alpha(colors::WHITE, a), L::DIFF_ROOM, Align::Center, cat.diff_name(d));
                }
            }
        };
        let k = progress(Ease::CircInOut, self.diff_t, A::DIFF_SWITCH);
        let y = L::DIFF_GROUP_Y + lift;
        if k < 1.0 && self.diff_dir != 0 {
            let side = if self.diff_dir > 0 { (L::DIFF_OUT_LEFT, L::DIFF_OUT_RIGHT) } else { (L::DIFF_OUT_RIGHT, L::DIFF_OUT_LEFT) };
            label(out, self.diff_from, rest + (ax + side.0 - rest) * k, y, 1.0);
            label(out, st.pref_diff, ax + side.1 + (rest - ax - side.1) * k, y, 1.0);
        } else {
            label(out, st.pref_diff, rest + enter, y, 1.0);
        }

        let Some(dot) = &ui.dot else { return };
        let (all, here) = (st.all_diffs(), st.available_diffs(cat));
        let n = all.count_ones();
        let first = L::DOTS.0 - L::DOTS_OFFSET * (n.min(L::DOTS_PER_ROW) as f32 - 1.0) - L::DOTS_STEP * 2.5;
        for (i, d) in (0..32u32).filter(|d| (all >> d) & 1 == 1).enumerate() {
            let (col, row) = (i as u32 % L::DOTS_PER_ROW, i as u32 / L::DOTS_PER_ROW);
            let night = matches!(cat.diff_name(DiffId(d)), "erect" | "nightmare");
            let (off, lit) = if night { (0x34296AFF, 0xC28AFFFF) } else { (0x484848FF, 0xFAFAFAFF) };
            let fade = progress(Ease::QuartOut, on, 0.5);
            let color = if (here >> d) & 1 == 0 {
                with_alpha(0x121212FF, 0.33 * fade)
            } else if d == st.pref_diff.0 {
                with_alpha(lit, fade)
            } else if d == self.diff_from.0 {
                with_alpha(lerp_color(lit, off, progress(Ease::QuartOut, self.diff_t, 0.5)), fade)
            } else {
                with_alpha(off, fade)
            };
            out.frame(dot, ax + first + col as f32 * L::DOTS_STEP, L::DOTS.1 + row as f32 * L::DOTS_STEP + lift, 1.0, 1.0, 0.0, color, Blend::Alpha);
        }
    }

    fn draw_arrows(&self, st: &FreeplayState, style: Option<&StyleDef>, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList, m: &ScreenMetrics) {
        let ax = m.fp_cutout() * L::DJ_POS_MULTI + self.leave(st, -400.0, 0.26);
        let ay = L::DIFF_GROUP_Y + L::DIFF_ARROW_DY + self.lift(st, -270.0);
        let own = style.and_then(|s| s.selector).and_then(|a| bank.frame_at(a, self.t, 24.0, true));
        let frame = own.or((!ui.arrow.missing).then_some(ui.arrow.frame));
        let Some(f) = frame else {
            out.text(ui.font_bold, 40.0, ax + L::DIFF_ARROW_LEFT_X, ay + 6.0, colors::WHITE, 0.0, Align::Left, "<");
            out.text(ui.font_bold, 40.0, ax + L::DIFF_ARROW_RIGHT_X, ay + 6.0, colors::WHITE, 0.0, Align::Left, ">");
            return;
        };
        for (x, dir) in [(L::DIFF_ARROW_LEFT_X, -1i8), (L::DIFF_ARROW_RIGHT_X, 1)] {
            // Apertada: metade do tamanho por 2 quadros.
            let pressed = self.diff_dir == dir && self.diff_t < 2.0 / 24.0;
            let s = if pressed { 0.5 } else { 1.0 };
            out.frame(&f, ax + x, ay + if pressed { 5.0 } else { 0.0 }, if dir > 0 { -s } else { s }, s, 0.0, colors::WHITE, Blend::Alpha);
        }
    }

    /// Disco, título dele e as estrelas da dificuldade (`AlbumRoll`).
    fn draw_album(&self, st: &FreeplayState, cat: &Catalog, bank: &AssetBank, ui: &UiAssets, out: &mut DrawList, m: &ScreenMetrics) {
        let Some(entry) = st.current_entry(cat) else { return };
        let right = m.width - m.notch_x;
        let (dx, dy) = (self.leave(st, m.width, 0.4), self.lift(st, -175.0));
        let album: Option<&AlbumDef> = cat.albums.get(self.album as usize);
        let intro = self.album_first;
        if let (Some(rig), Some(art)) = (&ui.album_rig, album.and_then(|a| a.art)) {
            let first = rig.anim(if intro { "intro" } else { "switch" });
            let f = (self.album_t * A::CS_PORTRAIT_FPS) as u32;
            let step = match first {
                Some(a) if f < a.len => Some((a, f)),
                _ => rig.anim("idle").map(|a| (a, f.saturating_sub(first.map_or(0, |a| a.len)) % a.len.max(1))),
            };
            if let Some((a, f)) = step {
                let place = corner_place(a, right - L::ALBUM.0 + dx, L::ALBUM.1 + dy, 1.0);
                out.rig(rig, a, f, place, colors::WHITE, Blend::Alpha, Mark::Swap(art.tex, art.full));
            }
        }
        // Na primeira vez, título e estrelas esperam o disco cair.
        let t = self.album_t - if intro { 0.75 } else { 0.0 };
        if t < 0.0 {
            return;
        }
        if let Some(a) = album {
            let enter = a.title_switch.filter(|s| t < bank.duration(*s, 24.0));
            let f = enter.and_then(|s| bank.frame_at(s, t, 24.0, false)).or_else(|| bank.frame_at(a.title_idle?, t, 24.0, true));
            if let Some(f) = f {
                let (x, y) = (right - L::ALBUM_TITLE.0 + a.title_offset[0], L::ALBUM_TITLE.1 + a.title_offset[1]);
                out.frame(&f, x + dx, y + self.lift(st, -190.0), 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
            }
        }
        let stars = u32::from(entry.stars.min(15));
        if let Some(fl) = ui.flame {
            let len = bank.frames(fl).len().max(3);
            for i in 0..stars.saturating_sub(10).min(5) {
                // Acendem uma a cada 0,25 s; a volta recomeça no 3º quadro. Cada uma num ritmo.
                let f = ((t - 0.25 * i as f32) * (23.0 + (i % 3) as f32)).floor();
                if f < 0.0 {
                    continue;
                }
                let f = f as usize;
                let f = if f < len { f } else { 2 + (f - len) % (len - 2) };
                if let Some(frame) = bank.frames(fl).get(f) {
                    let (x, y) = (right - L::FLAME.0 + L::FLAME_STEP.0 * i as f32, L::FLAME.1 + L::FLAME_STEP.1 * i as f32);
                    out.frame(frame, x + dx, y + dy, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
                }
            }
        }
        let (sx, sy) = (right - L::STARS.0 + dx, L::STARS.1 + dy);
        if let Some((rig, a)) = ui.stars_rig.as_ref().and_then(|r| Some((r, r.anims.first()?))) {
            // 100 quadros por quantidade; o último é a fileira vazia.
            let f = if stars == 0 { a.len.saturating_sub(1) } else { (stars - 1) * 100 + (self.t * A::CS_PORTRAIT_FPS) as u32 % 100 };
            out.rig(rig, a, f, corner_place(a, sx, sy, 1.0), colors::WHITE, Blend::Alpha, Mark::Keep);
        } else if !ui.star.missing {
            let s = L::DIFF_STAR_SIZE / ui.star.frame.full[0].max(1.0);
            for i in 0..L::DIFF_STARS_COUNT {
                let a = if (i as u32) < stars { 1.0 } else { 0.18 };
                out.frame_tl(&ui.star.frame, sx + i as f32 * (L::DIFF_STAR_SIZE - 2.0), sy, s, with_alpha(colors::WHITE, a), Blend::Alpha);
            }
        }
    }

    fn draw_score(&self, st: &FreeplayState, style: Option<&StyleDef>, ui: &UiAssets, out: &mut DrawList, m: &ScreenMetrics) {
        let right = m.width - m.notch_x + self.leave(st, m.width, 0.3);
        let dy = self.lift(st, -270.0);
        if !ui.highscore.missing {
            out.frame(&ui.highscore.frame, right - L::HIGHSCORE_LABEL.0, L::HIGHSCORE_LABEL.1 + dy, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        }
        let score = (self.score_shown as u32).min(9_999_999);
        let numbers = style.and_then(|s| s.numbers.as_ref()).unwrap_or(&ui.numbers);
        if numbers.ok {
            let mut n = score;
            for i in (0..L::SCORE_DIGITS).rev() {
                let d = (n % 10) as usize;
                n /= 10;
                let x = right - L::SCORE_POS.0 + L::SCORE_STEP * i as f32 + if d == 1 { 15.0 } else { 0.0 };
                out.frame_tl(&numbers.frames[d], x, L::SCORE_POS.1 + dy, L::SCORE_SCALE, colors::WHITE, Blend::Alpha);
            }
        } else {
            let args = format_args!("{score:0width$}", width = L::SCORE_DIGITS);
            out.text_fmt(ui.font_bold, L::SCORE_FONT, right - L::HIGHSCORE_LABEL.0 + 8.0, L::SCORE_POS.1 + dy, colors::SCORE, 0.0, Align::Left, args);
        }
        if !ui.clear_box.missing {
            out.frame(&ui.clear_box.frame, right - L::CLEAR_BOX.0, L::CLEAR_BOX.1 + dy, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        }
        let clear = ((self.clear_shown * 100.0 + 0.001) as u32).min(100);
        let (cx, cy) = (right - L::CLEAR_TEXT.0, L::CLEAR_TEXT.1 + dy);
        match &ui.clear_digits {
            Some(digits) => {
                let mut buf = [0u8; 3];
                let used = split_digits(clear, &mut buf);
                let mut x = cx + [24.0, 0.0, -10.0][used.len().clamp(1, 3) - 1];
                for &d in used {
                    let f = &digits[d as usize];
                    out.frame(f, x, cy, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
                    x += f.full[0];
                }
            }
            None => out.text_fmt(ui.font_bold, L::CLEAR_FONT, cx, cy - 6.0, colors::WHITE, 0.0, Align::Left, format_args!("{clear}")),
        }
    }

    /// Filtro por letra: 5 visíveis, a do meio vale.
    fn draw_letters(&self, st: &FreeplayState, ui: &UiAssets, out: &mut DrawList, m: &ScreenMetrics) {
        let (lx, ly) = (m.fp_cutout() * L::SONGS_POS_MULTI + L::LETTER_SORT.0, L::LETTER_SORT.1 + self.lift(st, -270.0) + self.leave(st, -100.0, 0.3));
        let n = FILTER_LABELS.len() as i32;
        let dark = |k: f32| lerp_color(colors::WHITE, colors::BLACK, k);
        for i in 0..5i32 {
            let f = (st.filter as i32 + i - 2).rem_euclid(n) as usize;
            let far = ((i - 2).abs() as f32 / 6.0).max(0.01);
            let center = i == 2;
            let x = lx + i as f32 * L::LETTER_W;
            match ui.letters.as_ref().and_then(|r| Some((r, r.anims.get(f)?))) {
                Some((rig, a)) => {
                    let frame = if center { (self.t * A::CS_PORTRAIT_FPS) as u32 % a.len.max(1) } else { 0 };
                    out.rig(rig, a, frame, corner_place(a, x, ly - 10.0, if center { 1.0 } else { 0.8 }), dark(far), Blend::Alpha, Mark::Keep);
                }
                None => {
                    let size = if center { L::LETTER_FONT } else { L::LETTER_FONT * 0.8 };
                    out.text(ui.font_bold, size, x + 25.0, ly + 10.0, dark(far), 0.0, Align::Center, filter_label(f));
                }
            }
            if let Some(sep) = ui.dot.as_ref().filter(|_| i < 4) {
                out.frame(sep, x + 60.0, ly + 20.0, 1.0, 1.0, 0.0, dark((far * 2.0).min(1.0)), Blend::Alpha);
            }
        }
        if let Some(f) = &ui.mini_arrow {
            out.frame(f, lx - 20.0, ly + 15.0, -1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
            out.frame(f, lx + 380.0, ly + 15.0, 1.0, 1.0, 0.0, colors::WHITE, Blend::Alpha);
        }
    }

    /// Faixa preta de cima (esconde as cápsulas que sobem) com os três textos.
    fn draw_overhang(&self, st: &FreeplayState, cat: &Catalog, ui: &UiAssets, out: &mut DrawList, m: &ScreenMetrics) {
        let intro = if st.from_char_select { 0.0 } else { 1.0 - progress(Ease::QuartOut, self.t, A::FP_OVERHANG_SLIDE) };
        let dy = self.lift(st, -300.0) + self.leave(st, -L::OVERHANG_H, 0.2);
        out.rect(Rect::new(0.0, L::OVERHANG_Y - intro * (L::OVERHANG_H + L::OVERHANG_Y) + dy, m.width, L::OVERHANG_H), colors::BLACK);
        // A linha de base da VCR no Flixel fica um pouco abaixo da nossa.
        let y = L::TOP_LEFT_TEXT.1 + 5.0 + dy;
        if self.on() >= 0.0 {
            out.text(ui.font_bold, L::TOP_LEFT_FONT, L::TOP_LEFT_TEXT.0.max(m.notch_x), y, colors::WHITE, 0.0, Align::Left, "FREEPLAY");
            let ost = cat.albums.get(self.album as usize).map_or("OFFICIAL OST", |a| &a.ost);
            // Um nome comprido encolhe, e só então é cortado, antes de encostar na dica do meio.
            let hint = if cat.chars.len() > 1 { L::HINT.0 + (m.width - 1280.0) * 0.5 + tr(L::HINT_TEXT_PT, L::HINT_TEXT).len() as f32 * L::HINT_FONT * L::TITLE_ADVANCE * 0.5 } else { m.width * 0.5 };
            let right = m.width - 8.0 - m.notch_x;
            let room = (right - hint - 16.0).max(80.0);
            let size = fit_size(ost, L::TOP_LEFT_FONT, room);
            out.text(ui.font_bold, size, right, y + (L::TOP_LEFT_FONT - size) * 0.5, colors::WHITE, room, Align::Right, ost);
        }
        if cat.chars.len() > 1 {
            let drop = if st.from_char_select { 0.0 } else { (1.0 - progress(Ease::QuartOut, self.t, 0.8)) * -100.0 };
            let y = pixel_font_y(ui, L::HINT.1, L::HINT_FONT) + drop + dy;
            out.text(ui.title, L::HINT_FONT, L::HINT.0 + (m.width - 1280.0) * 0.5, y, 0x5F5F5FFF, 0.0, Align::Center, tr(L::HINT_TEXT_PT, L::HINT_TEXT));
        }
    }
}

/// Tamanho de fonte para `s` caber em `room` (as fontes do Select têm letras de 0,6 do tamanho). Nunca menos que a metade: o que
/// ainda sobrar é cortado.
fn fit_size(s: &str, size: f32, room: f32) -> f32 {
    let w = s.chars().count() as f32 * size * L::TITLE_ADVANCE;
    if w <= room { size } else { (size * room / w).max(size * 0.5) }
}

/// `y` do Flixel (topo do campo de texto) para o nosso (a linha de base fica a 80% do tamanho) na `5by7`.
#[inline]
fn pixel_font_y(ui: &UiAssets, y: f32, size: f32) -> f32 { if ui.title_real { y + 2.0 - 0.1 * size } else { y + 2.0 } }

/// Parte visível de um título com mais de `room` letras: parado 0,6 s, vai até o fim em 2 s, espera 0,3 s e volta.
fn marquee(s: &str, room: usize, t: f32) -> &str {
    let n = s.chars().count();
    if room == 0 || n <= room {
        return s;
    }
    let t = t - 0.6;
    let k = match t.rem_euclid(4.6) {
        _ if t <= 0.0 => 0.0,
        p if p < 2.0 => crate::view::anim::ease(Ease::QuadInOut, p / 2.0),
        p if p < 2.3 => 1.0,
        p if p < 4.3 => 1.0 - crate::view::anim::ease(Ease::QuadInOut, (p - 2.3) / 2.0),
        _ => 0.0,
    };
    let skip = (k * (n - room) as f32).round() as usize;
    s.char_indices().nth(skip).map_or(s, |(i, _)| &s[i..])
}

/// Sempre três algarismos (BPM).
fn three_digits(n: u32, buf: &mut [u8; 3]) -> &[u8] {
    *buf = [(n / 100 % 10) as u8, (n / 10 % 10) as u8, (n % 10) as u8];
    buf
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_titles_travel_and_come_back() {
        assert_eq!(marquee("curto", 8, 9.0), "curto");
        assert_eq!(marquee("um título comprido", 8, 0.0), "um título comprido");
        assert_eq!(marquee("um título comprido", 8, 2.7), "comprido", "no fim aparecem as últimas letras");
        assert_eq!(marquee("um título comprido", 8, 0.6 + 4.4), "um título comprido");
    }

    #[test]
    fn the_song_column_clears_the_arrow_the_desk_and_the_score() {
        let m = ScreenMetrics::HD;
        for i in 0..=50 {
            let (x, _) = FreeplayView::target(i as f32 / 10.0, &m);
            // Ícone de até 100 px terminando em x + 160.
            assert!(x + L::PIXEL_ICON.0 - 100.0 > 385.0, "seta de dificuldade e mesa do DJ");
            // A escala encolhe a cápsula em volta do meio: a borda direita fica em x + 612 * 0,9.
            assert!(x - L::UNSELECTED_OFFSET_X + L::CAPSULE_W * (1.0 + L::CAPSULE_SCALE) / 2.0 < m.width - L::ALBUM.0, "capa e recorde");
        }
        // A arte começa em y + 132 * 0,1.
        assert!(FreeplayView::target(0.0, &m).1 + L::CAPSULE_H * (1.0 - L::CAPSULE_SCALE) / 2.0 >= L::LIST_CLIP_Y, "a de cima, parada, aparece inteira");
        let clip = FreeplayView::list_clip(&m);
        assert!(clip.x <= 340.0 + L::PIXEL_ICON.0 - L::ICON_MAX.0 && clip.x > L::DIFF_ARROW_LEFT_X + L::DIFF_ROOM, "cabe o maior ícone, sem o DJ");
        assert_eq!((clip.x + clip.w, clip.y + clip.h), (m.width, m.height));
    }

    #[test]
    fn only_rows_near_the_screen_are_visited() {
        assert_eq!(FreeplayView::visible_rows(0.0, 5), 0..5);
        let r = FreeplayView::visible_rows(1000.0, 5000);
        assert!(r.contains(&1000) && r.len() < 20, "{r:?}");
        assert_eq!(FreeplayView::visible_rows(99.0, 10), 10..10, "rolagem velha de uma lista maior");
        for k in FreeplayView::visible_rows(40.0, 5000).start.saturating_sub(4)..60 {
            let y = FreeplayView::target(k as f32 + 1.0 - 40.0, &ScreenMetrics::HD).1;
            let seen = y + L::CAPSULE_H > L::LIST_CLIP_Y && y < 720.0;
            assert!(!seen || FreeplayView::visible_rows(40.0, 5000).contains(&k), "{k} aparece e ficou de fora");
        }
    }

    #[test]
    fn long_names_shrink_before_being_cut() {
        assert_eq!(fit_size("OFFICIAL OST", 48.0, 400.0), 48.0);
        let s = fit_size("UM NOME MUITO MAIS COMPRIDO", 48.0, 400.0);
        assert!(s < 48.0 && s >= 24.0);
        assert_eq!(fit_size(&"x".repeat(500), 48.0, 400.0), 24.0);
    }

    #[test]
    fn digits() {
        let mut b = [0; 3];
        assert_eq!(split_digits(7, &mut b), [7]);
        assert_eq!(three_digits(95, &mut b), [0, 9, 5]);
    }
}
