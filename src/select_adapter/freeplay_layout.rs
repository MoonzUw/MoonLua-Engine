//! Ajustes de layout do Freeplay por cima da `DrawList` pronta do `moonz_select` (o crate não muda):
//!
//! - **cápsulas** numa coluna reta: a curva do V-Slice (`270 + 60·sin(i)`) vira um `x` só ([`COLUMN_X`]). As entradas e
//!   saídas pela direita continuam;
//! - **nome da semana** dentro do espaço livre antes do rótulo DIFFICULTY (letra menor e, no limite, corte);
//! - **painel lateral** com o recorte do V-Slice: `freeplay/pinkBack` (borda inclinada) por cima da arte de fundo, que
//!   começa em 74% da largura dele. Sem essa imagem, o fundo fica como o módulo o montou.
//!
//! Vale para os dois backends: [`LayoutPainter`] fica entre o módulo e o `Painter` de verdade. Sem alocação por frame
//! depois do primeiro (a lista é reaproveitada).

use moonz_select::engine::{Rect, SpriteFrame};
use moonz_select::ids::TextureId;
use moonz_select::state::data::StyleDef;
use moonz_select::tuning::layout::freeplay as L;
use moonz_select::view::painter::{Blend, DrawCmd, DrawList, Painter};

/// `x` de todas as cápsulas paradas (o meio da curva original).
pub const COLUMN_X: f32 = L::CURVE_BASE_X;
/// Fração da largura do painel em que a arte de fundo começa (`backingImage` do FreeplayState).
const BG_START: f32 = 0.74;
/// Letra do nome da semana no módulo, a menor aceita aqui, e quanto cada letra ocupa (VCR, monoespaçada).
const WEEK_FONT: f32 = 14.0;
const WEEK_FONT_MIN: f32 = 10.0;
const WEEK_ADVANCE: f32 = 0.6;
/// Folga entre o nome da semana e o rótulo DIFFICULTY.
const WEEK_GAP: f32 = 6.0;

/// `x` na coluna para uma cápsula que o módulo pôs em `x`: a faixa da curva inteira cai em [`COLUMN_X`]; fora dela
/// (entrando ou saindo da tela) mantém a distância até a faixa, sem salto. `cutout`: o que telas largas somam ao `x`.
fn column_x(x: f32, cutout: f32) -> f32 {
    let x = x - cutout;
    let (min, max) = (L::CURVE_BASE_X - L::CURVE_AMPL_X, L::CURVE_BASE_X + L::CURVE_AMPL_X);
    cutout + COLUMN_X + (x - max).max(0.0) + (x - min).min(0.0)
}

/// Cápsula cujo corpo é o quadro `f` desenhado em `dst`: `(x, y)` do grupo, desfazendo a escala em torno do centro.
fn capsule_origin(f: &SpriteFrame, dst: Rect, selected: bool) -> (f32, f32) {
    let [w, h] = f.display_size();
    let (sx, sy) = (dst.w / w.max(1.0), dst.h / h.max(1.0));
    let x = dst.x + (f.off[0] + f.full[0] * 0.5) * sx - f.full[0] * 0.5;
    let y = dst.y + (f.off[1] + f.full[1] * 0.5) * sy - f.full[1] * 0.5;
    (if selected { x } else { x + L::UNSELECTED_OFFSET_X }, y)
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Background,
    /// Dentro de uma cápsula: `(x, y)` dela no módulo e quanto ela anda.
    Capsule { x: f32, y: f32, dx: f32 },
    Panels,
}

pub struct FreeplayLayout {
    list: DrawList,
    /// `freeplay/pinkBack` (textura e tamanho), carregada por quem abre a tela.
    pub panel: Option<(TextureId, [f32; 2])>,
}

impl FreeplayLayout {
    pub fn new(panel: Option<(TextureId, [f32; 2])>) -> Self {
        Self { list: DrawList::default(), panel }
    }

    /// A lista de `src` (tela de Freeplay com o estilo `style`) já com o layout ajustado.
    pub fn apply(&mut self, src: &DrawList, style: &StyleDef) -> &DrawList {
        let out = &mut self.list;
        out.begin(src.screen());
        let width = src.screen().width;
        let cutout = src.screen().fp_cutout() * L::SONGS_POS_MULTI;
        let mut part = Part::Background;
        // Retângulo do painel esperando a arte de fundo, que vai atrás dele.
        let mut card: Option<(Rect, u32)> = None;
        for cmd in src.cmds() {
            match *cmd {
                DrawCmd::Rect { r, color } => {
                    if r.w == width && r.h == L::OVERHANG_H {
                        part = Part::Panels;
                    }
                    if part == Part::Background && self.panel.is_some() && r.w == L::BACKING_W && r.x == L::BACKING_START_X {
                        card = Some((r, color));
                        continue;
                    }
                    out.rect(r, color);
                }
                DrawCmd::Sprite { tex, src: s, dst, rot, color, blend, rotated } => {
                    if let (Some((r, card_color)), Some((panel, [w, h]))) = (card.take(), self.panel) {
                        if tex == style.bg.tex {
                            out.sprite_dst_ex(tex, s, Rect { x: r.x + w * BG_START, ..dst }, rot, color, blend, rotated);
                            out.sprite_dst(panel, Rect::new(0.0, 0.0, w, h), Rect::new(r.x, r.y, w, h), 0.0, card_color, Blend::Alpha);
                            continue;
                        }
                        out.rect(r, card_color);
                    }
                    if part != Part::Panels && tex.0 != 0 {
                        let body = [(&style.capsule_selected, true), (&style.capsule_unselected, false)];
                        if let Some((f, selected)) = body.into_iter().find(|(f, _)| f.tex == tex && f.src == s) {
                            let (x, y) = capsule_origin(f, dst, selected);
                            part = Part::Capsule { x, y, dx: column_x(x, cutout) - x };
                        }
                    }
                    let dx = if let Part::Capsule { dx, .. } = part { dx } else { 0.0 };
                    out.sprite_dst_ex(tex, s, Rect { x: dst.x + dx, ..dst }, rot, color, blend, rotated);
                }
                DrawCmd::Text { font, size, x, y, color, clip_w, align, start, len } => {
                    let text = src.text_of(start, len);
                    let (mut size, mut clip_w, mut dx) = (size, clip_w, 0.0);
                    if let Part::Capsule { x: cx, y: cy, dx: d } = part {
                        dx = d;
                        let is_week = (x - cx - L::WEEK_LABEL.0).abs() < 0.5 && (y - cy - L::WEEK_LABEL.1).abs() < 0.5;
                        if is_week {
                            let room = L::DIFF_LABEL.0 - L::WEEK_LABEL.0 - WEEK_GAP;
                            let full = text.chars().count() as f32 * WEEK_ADVANCE;
                            if full * WEEK_FONT > room {
                                size = (room / full).max(WEEK_FONT_MIN);
                                clip_w = room;
                            }
                        }
                    }
                    out.text(font, size, x + dx, y, color, clip_w, align, text);
                }
            }
        }
        if let Some((r, color)) = card {
            out.rect(r, color);
        }
        &self.list
    }
}

/// `Painter` que ajusta a lista antes de entregá-la a `inner`. `style: None` (Character Select, ou Freeplay sem estilo)
/// entrega a lista como veio.
pub struct LayoutPainter<'a> {
    pub inner: &'a mut dyn Painter,
    pub layout: &'a mut FreeplayLayout,
    pub style: Option<StyleDef>,
}

impl Painter for LayoutPainter<'_> {
    fn submit(&mut self, list: &DrawList) {
        match &self.style {
            Some(style) => self.inner.submit(self.layout.apply(list, style)),
            None => self.inner.submit(list),
        }
    }
}
