//! Tradução de uma [`RenderList`] em quads prontos para a GPU, **sem GPU** (testável nos dois builds).
//!
//! Usado pelo `WgpuPainter` (`--features wgpu-backend`): ele implementa [`QuadSink`] e empilha os quads nos
//! vértices/lotes dele. Aqui ficam as regras do contrato que não dependem de API gráfica:
//!
//! * a câmera ([`View`]) é aplicada na CPU, nos 4 cantos (texto também, como a `Camera2D` do macroquad);
//! * `Clear` antes de qualquer desenho vira a cor de limpeza do frame; depois disso vira um retângulo cheio;
//! * `Tri` vira quad degenerado (4º canto = 3º), no índice fixo de quads;
//! * `Fade` cobre a área lógica ignorando a câmera;
//! * `Legacy` não desenha nada: só é contado (o elemento não tem paridade fora do macroquad);
//! * texto: glifos de uma [`GlyphTable`] rasterizada em `base_px`, escalados para `size`; `y` = linha de base.
//!
//! Nada aqui aloca: o `sink` reaproveita os vetores dele.

use super::{Align, Blend, BlendFn, FontId, RenderCmd, RenderList, TexId, View};

/// Pipeline de um quad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeKind {
    Alpha,
    Additive,
    Multiply,
    /// Atlas de fonte R8 (cobertura no canal vermelho).
    Text,
    Masked,
    Silhouette,
    /// Lê uma cópia do que já foi desenhado: um lote por quad.
    Backdrop(BlendFn),
    /// Efeito de um sprite só, com os valores dele.
    Shaded(u32),
}

impl PipeKind {
    pub fn of(b: Blend) -> Self {
        match b {
            Blend::Alpha => Self::Alpha,
            Blend::Additive => Self::Additive,
            Blend::Multiply => Self::Multiply,
            Blend::Masked => Self::Masked,
            Blend::Silhouette => Self::Silhouette,
            Blend::Backdrop(f) => Self::Backdrop(f),
            Blend::Shaded(p) => Self::Shaded(p),
        }
    }
}

/// Textura de um quad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexKey {
    White,
    /// Atlas da fonte [`FontId::Ui`] (ProggyClean).
    FontUi,
    /// Atlas da fonte [`FontId::Vcr`] (só se o backend tiver o `vcr.ttf`).
    FontVcr,
    /// Atlas de uma fonte do mod ([`FontId::Mod`]).
    FontMod(u8),
    /// Textura do [`super::TextureStore`].
    Tex(u32),
}

/// Métricas de um glifo no atlas (px em `base_px`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlyphMetrics {
    /// Recorte no atlas (px).
    pub u: f32,
    pub v: f32,
    pub w: f32,
    pub h: f32,
    /// Métricas do fontdue em `base_px`.
    pub xmin: f32,
    pub ymin: f32,
    pub adv: f32,
    /// Tamanho exibido em `base_px` (= `w`/`h`, exceto nos glifos-bloco sem fonte).
    pub dw: f32,
    pub dh: f32,
}

/// Tabela ASCII + Latin-1 (fora disso: o glifo de `'?'`).
pub struct GlyphTable {
    pub glyphs: Box<[GlyphMetrics; 256]>,
    /// Tamanho em que o atlas foi rasterizado.
    pub base_px: f32,
}

impl GlyphTable {
    #[inline]
    pub fn glyph(&self, c: char) -> GlyphMetrics {
        let i = c as u32;
        if i < 256 { self.glyphs[i as usize] } else { self.glyphs[b'?' as usize] }
    }

    /// Largura com escala `scale` (= tamanho / `base_px`).
    pub fn measure(&self, s: &str, scale: f32) -> f32 {
        s.chars().map(|c| self.glyph(c).adv).sum::<f32>() * scale
    }

    /// Largura no tamanho `size` (px lógicos), como o `measure_text` do macroquad.
    pub fn measure_px(&self, s: &str, size: f32) -> f32 {
        if s.is_empty() || size.is_nan() || size <= 0.0 {
            return 0.0;
        }
        self.measure(s, size / self.base_px.max(1e-3))
    }
}

/// Fontes disponíveis no backend.
#[derive(Clone, Copy)]
pub struct Fonts<'a> {
    pub ui: &'a GlyphTable,
    pub vcr: Option<&'a GlyphTable>,
    pub mods: [Option<&'a GlyphTable>; super::MOD_FONTS],
}

impl<'a> Fonts<'a> {
    /// Tabela e textura para `font` (sem `vcr`: cai na Ui).
    pub fn pick(&self, font: FontId) -> (&'a GlyphTable, TexKey) {
        if let FontId::Mod(i) = font
            && let Some(Some(t)) = self.mods.get(i as usize)
        {
            return (t, TexKey::FontMod(i));
        }
        match (font, self.vcr) {
            (FontId::Vcr | FontId::Mod(_), Some(v)) => (v, TexKey::FontVcr),
            _ => (self.ui, TexKey::FontUi),
        }
    }
}

/// Destino dos quads (o painter).
pub trait QuadSink {
    /// Cantos TL, TR, BR, BL em coordenadas lógicas; `uv` em pixels da textura; uma cor por canto.
    fn quad(&mut self, pipe: PipeKind, tex: TexKey, pos: [[f32; 2]; 4], uv: [[f32; 2]; 4], color: [u32; 4]);
    /// Cor de limpeza do frame (`0xRRGGBBAA`).
    fn clear(&mut self, color: u32);
    /// Recorta os quads seguintes em `[x0, y0, x1, y1]` (coordenadas lógicas). `None` = tudo.
    fn clip(&mut self, _rect: Option<[f32; 4]>) {}
}

/// Contagem de um [`run`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchStats {
    pub quads: u32,
    pub texts: u32,
    /// Marcadores `Legacy` pulados (elementos sem paridade fora do macroquad).
    pub legacy: u32,
}

/// [`View::apply`].
#[inline]
pub fn apply_view(v: View, logical: [f32; 2], p: [f32; 2]) -> [f32; 2] {
    v.apply(p, logical)
}

/// Percorre a lista e manda os quads para `sink`.
pub fn run(list: &RenderList, fonts: Fonts<'_>, sink: &mut dyn QuadSink) -> BatchStats {
    let logical = list.logical();
    let mut view = View::screen(logical);
    let mut st = BatchStats::default();
    let full = [[0.0, 0.0], [logical[0], 0.0], [logical[0], logical[1]], [0.0, logical[1]]];
    let zero = [[0.0; 2]; 4];
    for cmd in list.cmds() {
        match *cmd {
            RenderCmd::Clear { color } => {
                if st.quads == 0 {
                    sink.clear(color);
                } else {
                    sink.quad(PipeKind::Alpha, TexKey::White, full, zero, [color; 4]);
                    st.quads += 1;
                }
            }
            RenderCmd::SetView(v) => view = v,
            RenderCmd::Quad { tex, pos, uv, color, blend } => {
                let key = if tex == TexId::WHITE { TexKey::White } else { TexKey::Tex(tex.0) };
                sink.quad(PipeKind::of(blend), key, pos.map(|p| apply_view(view, logical, p)), uv, color);
                st.quads += 1;
            }
            RenderCmd::Tri { pos, color, blend } => {
                let [a, b, c] = pos.map(|p| apply_view(view, logical, p));
                sink.quad(PipeKind::of(blend), TexKey::White, [a, b, c, c], zero, [color; 4]);
                st.quads += 1;
            }
            RenderCmd::Text { font, size, x, y, color, align, angle, start, len } => {
                let s = list.text_of(start, len);
                let (table, key) = fonts.pick(font);
                let scale = size / table.base_px.max(1e-3);
                let w = table.measure(s, scale);
                let left = match align {
                    Align::Left => x,
                    Align::Center => x - w * 0.5,
                    Align::Right => x - w,
                };
                let mut pen = left;
                let (sin, cos) = angle.sin_cos();
                let turn = |[px, py]: [f32; 2]| if angle == 0.0 { [px, py] } else { [x + (px - x) * cos - (py - y) * sin, y + (px - x) * sin + (py - y) * cos] };
                for c in s.chars() {
                    let g = table.glyph(c);
                    if g.dw > 0.0 && g.dh > 0.0 {
                        let gx = pen + g.xmin * scale;
                        let gy = y - (g.ymin + g.dh) * scale;
                        let (gw, gh) = (g.dw * scale, g.dh * scale);
                        let p = [[gx, gy], [gx + gw, gy], [gx + gw, gy + gh], [gx, gy + gh]];
                        let uv = [[g.u, g.v], [g.u + g.w, g.v], [g.u + g.w, g.v + g.h], [g.u, g.v + g.h]];
                        sink.quad(PipeKind::Text, key, p.map(|q| apply_view(view, logical, turn(q))), uv, [color; 4]);
                        st.quads += 1;
                    }
                    pen += g.adv * scale;
                }
                st.texts += 1;
            }
            RenderCmd::Fade { color } => {
                sink.quad(PipeKind::Alpha, TexKey::White, full, zero, [color; 4]);
                st.quads += 1;
            }
            RenderCmd::Clip(r) => sink.clip(r),
            RenderCmd::Legacy { .. } => st.legacy += 1,
        }
    }
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::{SpriteParams, Tex, LOGICAL_HD};

    type RecQuad = (PipeKind, TexKey, [[f32; 2]; 4], [u32; 4]);

    #[derive(Default)]
    struct Rec {
        quads: Vec<RecQuad>,
        clear: Option<u32>,
    }
    impl QuadSink for Rec {
        fn quad(&mut self, pipe: PipeKind, tex: TexKey, pos: [[f32; 2]; 4], _: [[f32; 2]; 4], color: [u32; 4]) {
            self.quads.push((pipe, tex, pos, color));
        }
        fn clear(&mut self, color: u32) {
            self.clear = Some(color);
        }
    }

    /// Fonte monoespaçada falsa: cada glifo 10×10 px em base 10, avanço 10.
    fn table() -> GlyphTable {
        let g = GlyphMetrics { w: 10.0, h: 10.0, adv: 10.0, dw: 10.0, dh: 10.0, ..Default::default() };
        let mut glyphs = Box::new([g; 256]);
        glyphs[b' ' as usize] = GlyphMetrics { adv: 10.0, ..Default::default() };
        GlyphTable { glyphs, base_px: 10.0 }
    }

    #[test]
    fn clear_first_is_frame_color_later_is_full_rect() {
        let t = table();
        let mut l = RenderList::default();
        l.clear(0x1122_33FF);
        l.rect(0.0, 0.0, 10.0, 10.0, 0xFFFF_FFFF);
        l.clear(0x0000_00FF);
        let mut r = Rec::default();
        let st = run(&l, Fonts { ui: &t, vcr: None, mods: Default::default() }, &mut r);
        assert_eq!(r.clear, Some(0x1122_33FF));
        assert_eq!(st.quads, 2);
        assert_eq!(r.quads[1].2[2], LOGICAL_HD);
    }

    #[test]
    fn view_zoom_applies_to_quads_but_not_to_fade_and_legacy_is_counted() {
        let t = table();
        let mut l = RenderList::default();
        l.view(View::hud(LOGICAL_HD, 2.0));
        l.rect(640.0, 360.0, 10.0, 10.0, 0xFFFF_FFFF);
        l.legacy(1, [0.0; 3]);
        l.fade(0x0000_0080);
        let mut r = Rec::default();
        let st = run(&l, Fonts { ui: &t, vcr: None, mods: Default::default() }, &mut r);
        assert_eq!(r.quads[0].2[0], [640.0, 360.0]);
        assert_eq!(r.quads[0].2[2], [660.0, 380.0], "zoom 2 em torno do centro");
        assert_eq!(r.quads[1].2[2], LOGICAL_HD, "fade ignora a câmera");
        assert_eq!(st.legacy, 1);
        assert_eq!(st.quads, 2);
    }

    #[test]
    fn text_uses_baseline_alignment_and_skips_spaces() {
        let t = table();
        let mut l = RenderList::default();
        l.text(FontId::Ui, "A B", 100.0, 50.0, 20.0, 0xFFFF_FFFF, Align::Center);
        let mut r = Rec::default();
        let st = run(&l, Fonts { ui: &t, vcr: None, mods: Default::default() }, &mut r);
        assert_eq!((st.texts, st.quads), (1, 2), "espaço não gera quad");
        // Largura 3 × 20 = 60, centrado em 100 -> começa em 70; topo = base − 20.
        assert_eq!(r.quads[0].2[0], [70.0, 30.0]);
        assert_eq!(r.quads[1].2[0], [110.0, 30.0]);
        assert_eq!(r.quads[0].1, TexKey::FontUi);
        // Sem vcr, `FontId::Vcr` cai na Ui.
        let mut l2 = RenderList::default();
        l2.text(FontId::Vcr, "A", 0.0, 0.0, 10.0, 0xFFFF_FFFF, Align::Left);
        let mut r2 = Rec::default();
        run(&l2, Fonts { ui: &t, vcr: None, mods: Default::default() }, &mut r2);
        assert_eq!(r2.quads[0].1, TexKey::FontUi);
        assert!((t.measure_px("AB", 20.0) - 40.0).abs() < 1e-4);
    }

    #[test]
    fn blends_tris_and_textures_map_to_pipes() {
        let t = table();
        let tex = Tex { id: TexId(7), w: 8.0, h: 8.0 };
        let mut l = RenderList::default();
        l.sprite(tex, 0.0, 0.0, 0xFFFF_FFFF, &SpriteParams::default(), Blend::Masked);
        l.sprite(tex, 0.0, 0.0, 0xFFFF_FFFF, &SpriteParams::default(), Blend::Silhouette);
        l.tri([0.0, 0.0], [10.0, 0.0], [0.0, 10.0], 0xFF00_00FF);
        let mut r = Rec::default();
        run(&l, Fonts { ui: &t, vcr: None, mods: Default::default() }, &mut r);
        assert_eq!((r.quads[0].0, r.quads[0].1), (PipeKind::Masked, TexKey::Tex(7)));
        assert_eq!(r.quads[1].0, PipeKind::Silhouette);
        assert_eq!(r.quads[2].1, TexKey::White);
        assert_eq!(r.quads[2].2[3], r.quads[2].2[2], "triângulo = quad degenerado");
    }
}
