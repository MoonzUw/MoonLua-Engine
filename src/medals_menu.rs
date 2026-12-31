//! Medalhas do Newgrounds em grade, aberta por cima do Options ([`crate::options`]). Os dados são uma cópia do que a
//! thread do [`crate::newgrounds`] sabe, refeita só quando algo muda.
//!
//! As texturas ([`MedalArt`]) ficam no Options, que tem acesso ao store: o cadeado e a medalha genérica são desenhados
//! aqui, em código, e os ícones vêm do cache em disco. O contrato de desenho não tem recorte de tela, então o que rola
//! para fora do painel é cortado na CPU ([`Clip`]).

use crate::audio::MenuSfx;
use crate::gfx::{Blend, Filter, RenderList, SpriteParams, Tex, TexId, TextMetrics, TextureStore};
use crate::menu::{c32, text_outlined, wrap_index, MenuContext, MenuInput};
use crate::mods_menu::fit;
use crate::newgrounds::{self, MedalRow, MedalState, MedalView};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::i18n::phrase;
use crate::settings::tr;
use macroquad::prelude::*;
use std::path::PathBuf;

/// Segundos entre dois pedidos de atualização.
const REFRESH_EVERY: f32 = 5.0;

const COLS: usize = 4;
/// Linhas visíveis.
const ROWS: usize = 3;
const CARD: f32 = 118.0;
const PITCH: f32 = CARD + 20.0;
const PANEL_W: f32 = COLS as f32 * PITCH - 20.0 + 64.0;
const PANEL_H: f32 = ROWS as f32 * PITCH - 20.0 + 32.0;
const PANEL_X: f32 = (VIRTUAL_W - PANEL_W) / 2.0;
const PANEL_Y: f32 = 92.0;
/// Faixa com o título e a descrição.
const INFO_Y: f32 = PANEL_Y + PANEL_H + 8.0;
const INFO_W: f32 = 1040.0;
const INFO_H: f32 = 102.0;
const FOOTER_H: f32 = 86.0;

fn rows_for(len: usize) -> usize {
    len.div_ceil(COLS)
}

/// Esq/Dir dão a volta na linha; Cima/Baixo, na coluna. Uma última linha incompleta leva ao último cartão.
fn step(selected: usize, len: usize, dx: i32, dy: i32) -> usize {
    if len == 0 {
        return 0;
    }
    let (row, col) = (selected / COLS, selected % COLS);
    if dx != 0 {
        row * COLS + wrap_index(col, dx, COLS.min(len - row * COLS))
    } else {
        (wrap_index(row, dy, rows_for(len)) * COLS + col).min(len - 1)
    }
}

#[derive(Default)]
pub struct MedalsScreen {
    selected: usize,
    /// Primeira linha visível, e a posição atual da rolagem até ela.
    top: usize,
    scroll: f32,
    view: MedalView,
    seen: u64,
    cooldown: f32,
    title: String,
    points: String,
}

impl MedalsScreen {
    pub fn open() -> Self {
        let mut s = Self::default();
        if !newgrounds::enabled() {
            s.view.status = "Newgrounds desligado: entre por LOGIN IN NG, no Options.".into();
        }
        s.refresh_texts();
        s
    }

    pub fn rows(&self) -> &[MedalRow] {
        &self.view.rows
    }

    fn set_view(&mut self, view: MedalView) {
        // A lista do site chega depois e muda a ordem: o destaque segue a medalha.
        let id = self.view.rows.get(self.selected).map(|r| r.id);
        self.view = view;
        let last = self.view.rows.len().saturating_sub(1);
        self.selected = self.view.rows.iter().position(|r| Some(r.id) == id).unwrap_or(self.selected.min(last));
        self.refresh_texts();
    }

    fn refresh_texts(&mut self) {
        let done = self.view.rows.iter().filter(|r| r.state == MedalState::Unlocked).count();
        self.title = format!("{done} {} {}", tr("de", "of"), self.view.rows.len());
        self.points.clear();
        if let Some(r) = self.view.rows.get(self.selected) {
            if r.points > 0 {
                self.points = format!("{} {}", r.points, tr("pontos", "points"));
            }
            if newgrounds::debug() {
                self.points = format!("ID {} {}", r.id, self.points);
            }
        }
        // Rola só o necessário para o cartão escolhido aparecer inteiro.
        let row = self.selected / COLS;
        self.top = self.top.clamp((row + 1).saturating_sub(ROWS), row).min(rows_for(self.view.rows.len()).saturating_sub(ROWS));
    }

    /// `false` = fechar.
    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext) -> bool {
        if let Some(v) = newgrounds::medals(&mut self.seen) {
            self.set_view(v);
        }
        self.cooldown = (self.cooldown - dt).max(0.0);
        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            return false;
        }
        let next = step(self.selected, self.view.rows.len(), input.horizontal(), input.vertical());
        if next != self.selected {
            self.selected = next;
            self.refresh_texts();
            ctx.audio.play(MenuSfx::Scroll);
        }
        let gap = self.top as f32 * PITCH - self.scroll;
        self.scroll += if gap.abs() < 0.5 { gap } else { gap * (dt * 12.0).min(1.0) };
        if input.tab && self.cooldown == 0.0 && newgrounds::refresh_medals() {
            self.cooldown = REFRESH_EVERY;
            ctx.audio.play(MenuSfx::Scroll);
        }
        if input.accept
            && let Some(row) = self.view.rows.get(self.selected)
        {
            let sent = row.state == MedalState::Locked && newgrounds::test_unlock(row.id);
            ctx.audio.play(if sent { MenuSfx::Confirm } else { MenuSfx::Cancel });
        }
        true
    }

    /// O fundo é do Options.
    pub fn render(&self, ctx: &MenuContext, art: &MedalArt, out: &mut RenderList, m: &dyn TextMetrics) {
        ctx.alphabet.draw(out, m, tr("MEDALHAS", "MEDALS"), 60.0, 18.0, 56.0, WHITE, 0.0);
        text_outlined(out, &self.title, VIRTUAL_W - 60.0, 62.0, 40.0, WHITE, 1.0);

        out.rect(PANEL_X, PANEL_Y, PANEL_W, PANEL_H, 0x0000_00A6);
        self.render_grid(ctx, art, out);
        self.render_scrollbar(out);
        if self.view.rows.is_empty() {
            let text = tr("Nenhuma medalha para mostrar", "No medals to show");
            text_outlined(out, text, VIRTUAL_W / 2.0, PANEL_Y + PANEL_H / 2.0, fit(m, text, 44.0, PANEL_W - 40.0), WHITE, 0.5);
        }
        self.render_info(out, m);

        out.rect(0.0, VIRTUAL_H - FOOTER_H, VIRTUAL_W, FOOTER_H, 0x0000_0099);
        let status = &*phrase(&self.view.status);
        text_outlined(out, status, VIRTUAL_W / 2.0, VIRTUAL_H - 50.0, fit(m, status, 28.0, VIRTUAL_W - 80.0), WHITE, 0.5);
        let keys = if newgrounds::debug() {
            tr("Setas: escolher | Enter: desbloquear agora (debug) | Tab: atualizar | Esc: voltar", "Arrows: choose | Enter: unlock now (debug) | Tab: refresh | Esc: back")
        } else {
            tr("Setas: escolher | Tab: atualizar | Esc: voltar", "Arrows: choose | Tab: refresh | Esc: back")
        };
        text_outlined(out, keys, VIRTUAL_W / 2.0, VIRTUAL_H - 14.0, 22.0, LIGHTGRAY, 0.5);
    }

    fn render_grid(&self, ctx: &MenuContext, art: &MedalArt, out: &mut RenderList) {
        let mut clip = Clip { out, top: PANEL_Y, bottom: PANEL_Y + PANEL_H };
        let place = |i: usize| {
            let (row, col) = (i / COLS, i % COLS);
            (PANEL_X + 32.0 + col as f32 * PITCH, PANEL_Y + 16.0 + row as f32 * PITCH - self.scroll)
        };
        for (i, row) in self.view.rows.iter().enumerate() {
            let (x, y) = place(i);
            if i != self.selected {
                draw_card(&mut clip, art, row, x, y, CARD, false);
            }
        }
        // Por último: o destaque passa por cima dos vizinhos.
        if let Some(row) = self.view.rows.get(self.selected) {
            let (x, y) = place(self.selected);
            let glow = 0.5 + 0.5 * (ctx.time * 4.0).sin();
            for (grow, alpha) in [(14.0, 0.10), (11.0, 0.16)] {
                let a = alpha + 0.10 * glow;
                clip.rect(x - grow, y - grow, CARD + 2.0 * grow, CARD + 2.0 * grow, c32(Color::new(1.0, 0.9, 0.35, a)));
            }
            clip.rect(x - 8.0, y - 8.0, CARD + 16.0, CARD + 16.0, 0x0000_00FF);
            clip.rect(x - 6.0, y - 6.0, CARD + 12.0, CARD + 12.0, 0xFFE0_4DFF);
            draw_card(&mut clip, art, row, x - 2.0, y - 2.0, CARD + 4.0, true);
        }
    }

    fn render_scrollbar(&self, out: &mut RenderList) {
        let rows = rows_for(self.view.rows.len());
        if rows <= ROWS {
            return;
        }
        let (x, y, h) = (PANEL_X + PANEL_W - 9.0, PANEL_Y + 8.0, PANEL_H - 16.0);
        let bar = (h * ROWS as f32 / rows as f32).max(24.0);
        let at = (self.scroll / ((rows - ROWS) as f32 * PITCH)).clamp(0.0, 1.0);
        out.rect(x, y, 4.0, h, 0xFFFF_FF26);
        out.rect(x, y + (h - bar) * at, 4.0, bar, 0xFFFF_FFCC);
    }

    fn render_info(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        let (x, cx) = ((VIRTUAL_W - INFO_W) / 2.0, VIRTUAL_W / 2.0);
        out.rect(x, INFO_Y, INFO_W, INFO_H, 0x0000_00A6);
        let Some(row) = self.view.rows.get(self.selected) else { return };
        let (label, color) = match row.state {
            MedalState::Unlocked => (tr("DESBLOQUEADA", "UNLOCKED"), Color::new(0.55, 1.0, 0.55, 1.0)),
            MedalState::Sending => (tr("ENVIANDO", "SENDING"), Color::new(1.0, 0.9, 0.45, 1.0)),
            MedalState::Locked => (tr("BLOQUEADA", "LOCKED"), Color::new(1.0, 0.55, 0.55, 1.0)),
        };
        let y = INFO_Y + 38.0;
        text_outlined(out, &self.points, x + 18.0, y, 24.0, LIGHTGRAY, 0.0);
        text_outlined(out, label, x + INFO_W - 18.0, y, 24.0, color, 1.0);
        let (name, about) = (phrase(&row.name), phrase(&row.description));
        text_outlined(out, &name, cx, y, fit(m, &name, 42.0, INFO_W - 400.0), WHITE, 0.5);
        let (a, b, size) = two_lines(m, &about, 26.0, INFO_W - 60.0);
        let gray = Color::new(0.85, 0.85, 0.9, 1.0);
        text_outlined(out, a, cx, INFO_Y + if b.is_empty() { 78.0 } else { 67.0 }, size, gray, 0.5);
        text_outlined(out, b, cx, INFO_Y + 92.0, size, gray, 0.5);
    }
}

/// Uma linha se couber; senão duas, partidas no espaço mais perto do meio.
fn two_lines<'a>(m: &dyn TextMetrics, text: &'a str, size: f32, max_w: f32) -> (&'a str, &'a str, f32) {
    if fit(m, text, size, max_w) >= size {
        return (text, "", size);
    }
    let cut = text.match_indices(' ').map(|(i, _)| i).min_by_key(|i| i.abs_diff(text.len() / 2));
    let Some((a, b)) = cut.map(|i| (text[..i].trim_end(), text[i..].trim_start())) else {
        return (text, "", fit(m, text, size, max_w));
    };
    (a, b, fit(m, a, size, max_w).min(fit(m, b, size, max_w)))
}

fn draw_card(c: &mut Clip, art: &MedalArt, row: &MedalRow, x: f32, y: f32, side: f32, active: bool) {
    if y >= c.bottom || y + side <= c.top {
        return;
    }
    let unlocked = row.state == MedalState::Unlocked;
    let (edge, fill) = match row.state {
        MedalState::Unlocked => (0x8FE3_8FFF, 0x3B3F_5CFF),
        MedalState::Sending => (0xE6CC_66FF, 0x2B2A_2EFF),
        MedalState::Locked => (0x5A5A_68FF, 0x2222_2AFF),
    };
    c.rect(x, y, side, side, edge);
    c.rect(x + 3.0, y + 3.0, side - 6.0, side - 6.0, fill);
    c.rect(x + 3.0, y + 3.0, side - 6.0, (side - 6.0) * 0.45, 0xFFFF_FF12);
    let tint = if active || unlocked { 0xFFFF_FFFF } else { 0xFFFF_FFB3 };
    let pad = if unlocked { 10.0 } else { 20.0 };
    let (x, y, side) = (x + pad, y + pad, side - 2.0 * pad);
    let tex = if unlocked { row.icon.as_ref().and_then(|p| art.icon(p)).or(art.badge) } else { art.lock };
    match tex {
        Some(t) => {
            let k = side / t.w.max(t.h).max(1.0);
            let (w, h) = (t.w * k, t.h * k);
            c.tex(t, x + (side - w) / 2.0, y + (side - h) / 2.0, w, h, tint);
        }
        // Sem textura: a mesma ideia só com retângulos.
        None if unlocked => c.rect(x + side * 0.2, y + side * 0.2, side * 0.6, side * 0.6, 0xFFC8_3DFF),
        None => {
            c.rect(x + side * 0.25, y + side * 0.1, side * 0.5, side * 0.1, 0xC8CC_DAFF);
            c.rect(x + side * 0.25, y + side * 0.1, side * 0.1, side * 0.4, 0xC8CC_DAFF);
            c.rect(x + side * 0.65, y + side * 0.1, side * 0.1, side * 0.4, 0xC8CC_DAFF);
            c.rect(x + side * 0.12, y + side * 0.45, side * 0.76, side * 0.5, 0xC8CC_DAFF);
        }
    }
}

/// Desenha só a parte entre `top` e `bottom`.
struct Clip<'a> {
    out: &'a mut RenderList,
    top: f32,
    bottom: f32,
}

impl Clip<'_> {
    fn span(&self, y: f32, h: f32) -> Option<(f32, f32)> {
        let (a, b) = (y.max(self.top), (y + h).min(self.bottom));
        (b > a).then_some((a, b - a))
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        if let Some((y, h)) = self.span(y, h) {
            self.out.rect(x, y, w, h, color);
        }
    }

    fn tex(&mut self, t: Tex, x: f32, y: f32, w: f32, h: f32, color: u32) {
        if let Some((cy, ch)) = self.span(y, h) {
            let k = t.h / h;
            let p = SpriteParams { src: Some([0.0, (cy - y) * k, t.w, ch * k]), dest_size: Some([w, ch]), ..Default::default() };
            self.out.sprite(t, x, cy, color, &p, Blend::Alpha);
        }
    }
}

/// Texturas da tela. Existem só com a lista aberta.
#[derive(Default)]
pub struct MedalArt {
    /// Cadeado e medalha genérica já feitos (ou recusados pelo store).
    baked: bool,
    lock: Option<Tex>,
    badge: Option<Tex>,
    /// `None` = o arquivo não abriu.
    icons: Vec<(PathBuf, Option<Tex>)>,
}

impl MedalArt {
    fn icon(&self, path: &PathBuf) -> Option<Tex> {
        self.icons.iter().find(|(p, _)| p == path)?.1
    }

    /// Uma vez por frame. `rows` = lista aberta: carrega no máximo um ícone. `None` = devolve tudo ao `store`.
    pub fn sync(&mut self, store: &mut dyn TextureStore, rows: Option<&[MedalRow]>) {
        let Some(rows) = rows else {
            if self.baked {
                let old = std::mem::take(self);
                let ids: [Option<TexId>; 2] = [old.lock, old.badge].map(|t| t.map(|t| t.id));
                ids.into_iter().flatten().chain(old.icons.iter().filter_map(|(_, t)| t.map(|t| t.id))).for_each(|id| store.release(id));
            }
            return;
        };
        if !self.baked {
            self.baked = true;
            let mut up = |paint: fn(f32, f32) -> [f32; 4]| {
                let px = bake(paint);
                store.upload_rgba(ART, ART, &px, Filter::Linear).map_err(|e| eprintln!("[medalhas] {e}")).ok()
            };
            (self.lock, self.badge) = (up(lock_pixel), up(badge_pixel));
        }
        let new = rows.iter().filter_map(|r| r.icon.as_ref()).find(|p| self.icons.iter().all(|(have, _)| have != *p));
        if let Some(p) = new {
            self.icons.push((p.clone(), crate::mod_thumb::load_file(store, p)));
        }
    }
}

/// Lado das texturas feitas em código (o dobro do tamanho na tela a 720p).
const ART: u32 = 160;

/// `paint` recebe pontos de -1 a 1 (`y` para baixo).
fn bake(paint: fn(f32, f32) -> [f32; 4]) -> Vec<u8> {
    let at = |i: u32| (i as f32 + 0.5) / ART as f32 * 2.0 - 1.0;
    let mut px = Vec::with_capacity((ART * ART * 4) as usize);
    for y in 0..ART {
        for x in 0..ART {
            px.extend(paint(at(x), at(y)).map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8));
        }
    }
    px
}

/// Cobertura de uma forma com distância `d` (negativa = dentro), com a borda suavizada em um pixel.
fn cover(d: f32) -> f32 {
    (0.5 - d * ART as f32 / 2.0).clamp(0.0, 1.0)
}

/// Distância até um retângulo de cantos redondos com centro em `(cx, cy)`.
fn rounded(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let (qx, qy) = ((x - cx).abs() - hw + r, (y - cy).abs() - hh + r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// `top` por cima de `under`, com o alfa `a`.
fn over(under: [f32; 4], top: [f32; 3], a: f32) -> [f32; 4] {
    let alpha = a + under[3] * (1.0 - a);
    if alpha <= 0.0 {
        return [0.0; 4];
    }
    let mix = |i: usize| (top[i] * a + under[i] * under[3] * (1.0 - a)) / alpha;
    [mix(0), mix(1), mix(2), alpha]
}

const INK: [f32; 3] = [0.03, 0.03, 0.06];

/// Cadeado de contorno grosso, como os ícones do FNF.
fn lock_pixel(x: f32, y: f32) -> [f32; 4] {
    const LINE: f32 = 0.09;
    let body = rounded(x, y, 0.0, 0.36, 0.62, 0.48, 0.14);
    // Alça: arco em cima e duas pernas até o corpo.
    let shackle = if y < -0.35 { (x.hypot(y + 0.35) - 0.36).abs() - 0.1 } else { ((x.abs() - 0.36).abs() - 0.1).max(y - 0.1) };
    let mut c = over([0.0; 4], INK, cover(shackle.min(body) - LINE));
    let shine = if x < -0.1 { 0.92 } else { 0.72 };
    c = over(c, [shine * 0.88, shine * 0.92, shine], cover(shackle));
    c = over(c, INK, cover(body - LINE));
    let k = (0.84 - y) / 0.96;
    c = over(c, [0.52 + 0.30 * k, 0.55 + 0.31 * k, 0.68 + 0.30 * k], cover(body));
    c = over(c, [1.0, 1.0, 1.0], 0.35 * cover(rounded(x, y, 0.0, 0.0, 0.5, 0.035, 0.035)));
    let hole = (x.hypot(y - 0.27) - 0.14).min(rounded(x, y, 0.0, 0.46, 0.06, 0.18, 0.05));
    over(c, INK, cover(hole))
}

/// Medalha dourada com fita: desbloqueada, mas sem o ícone do site.
fn badge_pixel(x: f32, y: f32) -> [f32; 4] {
    const LINE: f32 = 0.08;
    // Duas pontas da fita, inclinadas.
    let u = x.abs() * 0.9 + (y - 0.2) * -0.42;
    let ribbon = ((u - 0.08).abs() - 0.2).max((y - 0.88 + x.abs() * 0.25).max(0.1 - y));
    let disc = x.hypot(y + 0.22) - 0.6;
    let mut c = over([0.0; 4], INK, cover(ribbon.min(disc) - LINE));
    c = over(c, if x < 0.0 { [0.90, 0.25, 0.38] } else { [0.72, 0.16, 0.30] }, cover(ribbon));
    c = over(c, INK, cover(disc - LINE));
    c = over(c, [1.0, 0.78, 0.24], cover(disc));
    c = over(c, [0.86, 0.56, 0.12], cover(disc + 0.13));
    c = over(c, [1.0, 0.84, 0.36], cover(disc + 0.17));
    over(c, [1.0, 0.98, 0.86], cover(star(x, y + 0.22, 0.36)))
}

/// Estrela de cinco pontas com uma ponta para cima.
fn star(x: f32, y: f32, r: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let a = (x.atan2(-y).rem_euclid(TAU / 5.0) - PI / 5.0).abs();
    let (px, py) = (x.hypot(y) * a.sin(), x.hypot(y) * a.cos());
    // Reta da ponta externa (ângulo pi/5) até a reentrância (ângulo 0).
    let (ox, oy, ix, iy) = (r * (PI / 5.0).sin(), r * (PI / 5.0).cos(), 0.0, r * 0.5);
    let (dx, dy) = (ox - ix, oy - iy);
    ((py - iy) * dx - (px - ix) * dy) / dx.hypot(dy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MenuAudio;
    use crate::gfx::{FontId, GfxError, RenderCmd, LOGICAL_HD};

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    #[derive(Default)]
    struct Store {
        next: u32,
        live: Vec<TexId>,
        bad: u32,
    }
    impl TextureStore for Store {
        fn load_image(&mut self, _: &std::path::Path, f: Filter) -> Result<Tex, GfxError> {
            self.upload_rgba(8, 8, &[], f)
        }
        fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
            self.next += 1;
            self.live.push(TexId(self.next));
            Ok(Tex { id: TexId(self.next), w: w as f32, h: h as f32 })
        }
        fn release(&mut self, id: TexId) {
            let before = self.live.len();
            self.live.retain(|t| *t != id);
            self.bad += u32::from(self.live.len() == before);
        }
    }

    fn row(id: u64, state: MedalState) -> MedalRow {
        MedalRow { id, name: format!("Medalha {id}"), description: "palavra ".repeat(40), points: 5, state, icon: None }
    }

    fn screen(n: u64) -> MedalsScreen {
        let mut s = MedalsScreen::open();
        s.set_view(MedalView { rows: (0..n).map(|i| row(i, MedalState::Locked)).collect(), status: "Conectado".into() });
        s
    }

    fn frame(s: &MedalsScreen, ctx: &MenuContext, art: &MedalArt, out: &mut RenderList) {
        out.begin(LOGICAL_HD);
        s.render(ctx, art, out, &Mono);
        assert_eq!(out.skipped(), 0);
    }

    fn has_text(out: &RenderList, text: &str) -> bool {
        out.cmds().iter().any(|c| matches!(c, RenderCmd::Text { start, len, .. } if out.text_of(*start, *len) == text))
    }

    #[test]
    fn arrows_walk_the_grid_and_wrap() {
        // 10 medalhas: linhas de 4, 4 e 2.
        for (from, dx, dy, to) in [
            (0, 1, 0, 1), (3, 1, 0, 0), (0, -1, 0, 3), (9, 1, 0, 8), (8, -1, 0, 9),
            (1, 0, 1, 5), (5, 0, 1, 9), (7, 0, 1, 9), (9, 0, 1, 1), (3, 0, -1, 9), (4, 0, -1, 0), (4, 0, 0, 4),
        ] {
            assert_eq!(step(from, 10, dx, dy), to, "{from} {dx} {dy}");
        }
        assert_eq!((step(0, 0, 1, 1), step(0, 1, 1, 0), step(0, 1, 0, 1)), (0, 0, 0));
    }

    #[test]
    fn scroll_is_smooth_and_stays_inside_the_panel() {
        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut s = screen(30);
        let (art, mut out) = (MedalArt::default(), RenderList::default());
        let down = MenuInput { down: true, ..Default::default() };
        s.update(&down, 0.016, &mut ctx);
        s.update(&down, 0.016, &mut ctx);
        assert_eq!((s.selected, s.top, s.scroll), (8, 0, 0.0), "ainda cabe");
        s.update(&down, 0.016, &mut ctx);
        assert!(s.top == 1 && s.scroll > 0.0 && s.scroll < PITCH);
        let mut last = s.scroll;
        for _ in 0..120 {
            frame(&s, &ctx, &art, &mut out);
            let grid = out.cmds().iter().filter_map(|c| match c {
                RenderCmd::Quad { pos, .. } if pos[0][0] > PANEL_X && pos[1][0] < PANEL_X + PANEL_W && pos[2][1] < INFO_Y => Some(pos),
                _ => None,
            });
            for p in grid.flatten() {
                assert!((PANEL_Y..=PANEL_Y + PANEL_H).contains(&p[1]), "{p:?}");
            }
            s.update(&MenuInput::default(), 0.016, &mut ctx);
            assert!(s.scroll >= last);
            last = s.scroll;
        }
        assert_eq!(s.scroll, PITCH);
        // Do topo para o fim, dando a volta.
        s.selected = 0;
        s.update(&MenuInput { up: true, ..Default::default() }, 0.016, &mut ctx);
        assert_eq!((s.selected, s.top), (28, 5));
    }

    #[test]
    fn shows_counts_details_and_secrets_without_growing_buffers() {
        let mut ctx = MenuContext::new(MenuAudio::silent());
        let (art, mut out) = (MedalArt::default(), RenderList::default());
        let mut s = MedalsScreen::open();
        assert!(s.view.status.contains("desligado"));
        frame(&s, &ctx, &art, &mut out);
        assert!(has_text(&out, "0 de 0"));
        let secret = MedalRow { name: "???".into(), description: "???".into(), points: 0, ..row(3, MedalState::Locked) };
        let rows = vec![row(1, MedalState::Unlocked), row(2, MedalState::Sending), secret];
        s.set_view(MedalView { rows, status: "Conectado como @moonz".into() });
        frame(&s, &ctx, &art, &mut out);
        for t in ["1 de 3", "Medalha 1", "5 pontos", "DESBLOQUEADA", "Conectado como @moonz"] {
            assert!(has_text(&out, t), "{t}");
        }
        assert!(s.update(&MenuInput { left: true, accept: true, tab: true, ..Default::default() }, 0.016, &mut ctx));
        frame(&s, &ctx, &art, &mut out);
        assert!(s.selected == 2 && s.points.is_empty() && has_text(&out, "???") && !has_text(&out, "Medalha 1"));
        let caps = out.capacities();
        for _ in 0..3 {
            frame(&s, &ctx, &art, &mut out);
        }
        assert_eq!(out.capacities(), caps);
        assert!(!s.update(&MenuInput { back: true, ..Default::default() }, 0.016, &mut ctx));
    }

    #[test]
    fn the_highlight_follows_the_medal_when_the_list_changes() {
        let mut s = screen(6);
        s.selected = 5;
        s.set_view(MedalView { rows: vec![row(9, MedalState::Locked), row(5, MedalState::Unlocked)], ..Default::default() });
        assert_eq!(s.selected, 1);
        s.set_view(MedalView::default());
        assert_eq!(s.selected, 0);
    }

    #[test]
    fn textures_load_one_per_frame_and_are_given_back() {
        let ctx = MenuContext::new(MenuAudio::silent());
        let png = std::env::temp_dir().join(format!("moonlua-medal-{}.png", std::process::id()));
        let img = Image { bytes: vec![255; 16], width: 2, height: 2 };
        img.export_png(&png.to_string_lossy());
        let broken = png.with_extension("quebrado");
        std::fs::write(&broken, "x").expect("arquivo");
        let mut s = screen(4);
        s.view.rows[0] = MedalRow { icon: Some(png.clone()), ..row(0, MedalState::Unlocked) };
        s.view.rows[1] = MedalRow { icon: Some(broken.clone()), ..row(1, MedalState::Unlocked) };
        let (mut store, mut art, mut out) = (Store::default(), MedalArt::default(), RenderList::default());
        art.sync(&mut store, None);
        assert_eq!(store.next, 0);
        for live in [3, 3, 3] {
            art.sync(&mut store, Some(s.rows()));
            assert_eq!(store.live.len(), live);
        }
        frame(&s, &ctx, &art, &mut out);
        let used = |t: Option<Tex>| out.cmds().iter().filter(|c| matches!(c, RenderCmd::Quad { tex, .. } if Some(*tex) == t.map(|t| t.id))).count();
        // Ícone do site, medalha genérica no arquivo quebrado e dois cadeados.
        assert_eq!([used(art.icon(&png)), used(art.badge), used(art.lock)], [1, 1, 2]);
        art.sync(&mut store, None);
        art.sync(&mut store, None);
        assert_eq!((store.live.len(), store.bad), (0, 0));
        let _ = (std::fs::remove_file(png), std::fs::remove_file(broken));
    }

    #[test]
    fn descriptions_use_up_to_two_lines() {
        let text = "Beat Week 4 on Hard with no Misses.";
        assert_eq!(two_lines(&Mono, text, 26.0, 980.0), (text, "", 26.0));
        assert_eq!(two_lines(&Mono, "aaaa bbbb", 20.0, 50.0), ("aaaa", "bbbb", 20.0));
        assert_eq!(two_lines(&Mono, "éééééééééé", 20.0, 50.0), ("éééééééééé", "", 10.0));
    }
}
