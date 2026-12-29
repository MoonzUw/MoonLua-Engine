//! O rival na tela: mini-placar durante a música e quem venceu por cima dos resultados. Só lê a cópia que o
//! [`crate::online::rival::Match`] já tem (textos prontos): não aloca e não espera a rede.

use crate::i18n::t;
use crate::gfx::{Align, FontId, RenderList, TextMetrics};
use crate::mods_menu::fit;
use crate::online::protocol::{RivalStatus, NO_VERSUS};
use crate::online::rival::{Match, Verdict};
use crate::play::{PlayFrame, PlayState};
use crate::render::{VIRTUAL_H, VIRTUAL_W};

const X: f32 = 12.0;
const W: f32 = 306.0;
const H: f32 = 98.0;

const WHITE: u32 = 0xFFFF_FFFF;
const GRAY: u32 = 0xC4C8_D6FF;
const GREEN: u32 = 0x7CF0_8CFF;
const RED: u32 = 0xFF9C_9CFF;
const YELLOW: u32 = 0xFFD8_66FF;
const BLUE: u32 = 0x71C8_FDFF;

/// Placar do rival num canto livre do HUD, a espera pelo começo e o aviso do Esc.
pub fn render(out: &mut RenderList, m: &dyn TextMetrics, g: &Match, play: &PlayState, frame: &PlayFrame) {
    if frame.end_fade.is_some() {
        return;
    }
    // Longe da barra de vida e das setas nas duas direções de scroll.
    let y = if play.fx.layout.downscroll { 40.0 } else { VIRTUAL_H - H - 12.0 };
    out.rect(X, y, W, H, 0x0000_00A6);
    out.rect(X, y, 4.0, H, if g.is_stale() { GRAY } else { BLUE });
    let left = X + 14.0;
    let right = X + W - 10.0;
    out.text(FontId::Ui, &g.text.name, left, y + 22.0, fit(m, &g.text.name, 22.0, 176.0), BLUE, Align::Left);
    let lead = g.me.score - g.rival.progress.score;
    let color = if lead > 0 { GREEN } else if lead < 0 { RED } else { GRAY };
    out.text(FontId::Ui, &g.text.lead, right, y + 22.0, fit(m, &g.text.lead, 24.0, 104.0), color, Align::Right);
    let faded = if g.is_stale() { GRAY } else { WHITE };
    out.text(FontId::Ui, &g.text.score, left, y + 46.0, fit(m, &g.text.score, 26.0, W - 24.0), faded, Align::Left);
    out.text(FontId::Ui, &g.text.detail, left, y + 68.0, fit(m, &g.text.detail, 20.0, W - 24.0), GRAY, Align::Left);
    // Progresso na música: o dele em cima, o meu embaixo.
    let ratio = |ms: u32| if g.length_ms == 0 { 0.0 } else { (ms as f32 / g.length_ms as f32).clamp(0.0, 1.0) };
    let done = |status, ms| if status == RivalStatus::Done { 1.0 } else { ratio(ms) };
    for (k, part, color) in [(0.0, done(g.rival.status, g.rival.progress.ms), BLUE), (1.0, ratio(g.me.ms), GREEN)] {
        out.rect(left, y + 77.0 + k * 8.0, W - 24.0, 5.0, 0xFFFF_FF28);
        out.rect(left, y + 77.0 + k * 8.0, (W - 24.0) * part, 5.0, color);
    }

    let lead_in = play.conductor.crochet_at(0.0) * crate::play::COUNTDOWN_BEATS;
    if frame.song_ms < -lead_in {
        notice(out, m, "Esperando o rival...", "A contagem comeca junto nos dois jogos", WHITE);
    } else if play.is_quitting() {
        notice(out, m, "Esc de novo: desistir", "O rival fica com a vitoria", YELLOW);
    }
}

/// Faixa estreita no meio: não cobre as setas.
fn notice(out: &mut RenderList, m: &dyn TextMetrics, title: &str, detail: &str, color: u32) {
    let (title, detail) = (t(title), t(detail));
    let (w, y) = (560.0, VIRTUAL_H * 0.5 - 40.0);
    out.rect((VIRTUAL_W - w) / 2.0, y, w, 78.0, 0x0000_00B4);
    out.text(FontId::Ui, title, VIRTUAL_W / 2.0, y + 36.0, fit(m, title, 36.0, w - 40.0), color, Align::Center);
    out.text(FontId::Ui, detail, VIRTUAL_W / 2.0, y + 64.0, fit(m, detail, 22.0, w - 40.0), GRAY, Align::Center);
}

/// Quem venceu, por cima da tela de resultados. Muda sozinho quando o rival termina.
pub fn render_result(out: &mut RenderList, m: &dyn TextMetrics, g: &Match) {
    let color = match g.verdict() {
        Verdict::Win | Verdict::WalkOver => GREEN,
        Verdict::Lose => RED,
        Verdict::Draw => YELLOW,
        Verdict::Waiting | Verdict::Unknown => GRAY,
    };
    // À direita dos dígitos do SCORE.
    let (w, h) = (524.0, 112.0);
    let (x, y) = (VIRTUAL_W - w - 12.0, VIRTUAL_H - h - 12.0);
    let cx = x + w / 2.0;
    out.rect(x, y, w, h, 0x0000_00D8);
    out.rect(x, y, w, 4.0, color);
    let title = t(g.text.title);
    out.text(FontId::Ui, title, cx, y + 42.0, fit(m, title, 40.0, w - 30.0), color, Align::Center);
    out.text(FontId::Ui, &g.text.result, cx, y + 74.0, fit(m, &g.text.result, 26.0, w - 30.0), WHITE, Align::Center);
    out.text(FontId::Ui, t(NO_VERSUS), cx, y + 100.0, 18.0, GRAY, Align::Center);
}
