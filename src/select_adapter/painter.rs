//! `Painter` do `moonz_select` sobre o macroquad. Consome o `DrawList` sem alocar
//! (texto sai como `&str` da arena, sem `String`).
//!
//! * Texto com `clip_w`: corte real por scissor (a faixa vira pixels da janela pela câmera).
//! * Sprites: recortes Sparrow `rotated="true"` são girados de volta; `rot` extra em radianos.
//!
//! Sem shader pesado: o único material extra é um passthrough com blend aditivo.
//! Se ele não puder ser criado, o aditivo degrada para alpha com tint reduzido.

use macroquad::prelude::*;
use macroquad::miniquad::{BlendFactor, BlendState, BlendValue, Equation, PipelineParams};
use moonz_select::view::painter::{Align, Blend, DrawCmd, DrawList, Painter};

use super::vfs::Gfx;

const VERT: &str = "#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
varying lowp vec2 uv;
varying lowp vec4 color;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    gl_Position = Projection * Model * vec4(position, 1);
    color = color0 / 255.0;
    uv = texcoord;
}";

const FRAG: &str = "#version 100
varying lowp vec4 color;
varying lowp vec2 uv;
uniform sampler2D Texture;
void main() {
    gl_FragColor = color * texture2D(Texture, uv);
}";

/// Multiply com alpha: onde o sprite é transparente o destino fica igual
/// (`dst * mix(1, src, a)`), como o `BlendMode.MULTIPLY` do Flixel.
const FRAG_MULTIPLY: &str = "#version 100
varying lowp vec4 color;
varying lowp vec2 uv;
uniform sampler2D Texture;
void main() {
    lowp vec4 c = color * texture2D(Texture, uv);
    gl_FragColor = vec4(mix(vec3(1.0), c.rgb, c.a), 1.0);
}";

thread_local! {
    /// O material vive até o fim do processo: o macroquad apaga o pipeline quando o último
    /// `Material` é dropado, e draw calls ainda em lote (antes do `next_frame`) panicam se
    /// o pipeline sumir no meio do frame (ex.: ao fechar a tela de seleção).
    static ADDITIVE: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
    static MULTIPLY: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
}

/// Material multiply (mesmo cuidado de vida útil do aditivo). `None` se o driver recusar.
pub fn make_multiply_material() -> Option<Material> {
    MULTIPLY.with(|c| c.get_or_init(build_multiply_material).clone())
}

fn build_multiply_material() -> Option<Material> {
    let params = MaterialParams {
        pipeline_params: PipelineParams {
            color_blend: Some(BlendState::new(Equation::Add, BlendFactor::Value(BlendValue::DestinationColor), BlendFactor::Zero)),
            alpha_blend: Some(BlendState::new(Equation::Add, BlendFactor::Zero, BlendFactor::One)),
            ..Default::default()
        },
        ..Default::default()
    };
    match load_material(ShaderSource::Glsl { vertex: VERT, fragment: FRAG_MULTIPLY }, params) {
        Ok(m) => Some(m),
        Err(e) => {
            eprintln!("[select] blend multiply indisponível ({e}); usando alpha reduzido");
            None
        }
    }
}

/// Material aditivo (cópia barata do material único). `None` se o driver recusar.
pub fn make_additive_material() -> Option<Material> {
    ADDITIVE.with(|c| c.get_or_init(build_additive_material).clone())
}

/// Material aditivo (src*alpha + dst). `None` se o driver recusar.
fn build_additive_material() -> Option<Material> {
    let params = MaterialParams {
        pipeline_params: PipelineParams {
            color_blend: Some(BlendState::new(
                Equation::Add,
                BlendFactor::Value(BlendValue::SourceAlpha),
                BlendFactor::One,
            )),
            alpha_blend: Some(BlendState::new(Equation::Add, BlendFactor::Zero, BlendFactor::One)),
            ..Default::default()
        },
        ..Default::default()
    };
    match load_material(ShaderSource::Glsl { vertex: VERT, fragment: FRAG }, params) {
        Ok(m) => Some(m),
        Err(e) => {
            eprintln!("[select] blend aditivo indisponível ({e}); usando alpha com tint reduzido");
            None
        }
    }
}

#[inline]
fn color_of(c: u32) -> Color {
    Color::from_rgba((c >> 24) as u8, (c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub struct MqPainter<'a> {
    pub gfx: &'a Gfx,
    pub additive: Option<&'a Material>,
    /// Material de `Blend::Multiply`; `None` = alpha reduzido.
    pub multiply: Option<&'a Material>,
    /// Câmera ativa durante o `submit` (para converter o clip de texto em pixels da janela).
    /// `None` = coordenadas do DrawList já são pixels da tela.
    pub camera: Option<&'a Camera2D>,
}

/// Faixa horizontal do clip (`[esquerda, direita]` em coordenadas do DrawList).
#[inline]
pub fn clip_span(x: f32, clip_w: f32, align: Align) -> (f32, f32) {
    let left = match align {
        Align::Left => x,
        Align::Center => x - clip_w * 0.5,
        Align::Right => x - clip_w,
    };
    (left, left + clip_w)
}

/// Retângulo de scissor em pixels do framebuffer (origem no topo) para a caixa
/// `[x0, x1] × [y0, y1]` do mundo. Aceita câmeras com eixo espelhado.
pub fn scissor_px(camera: Option<&Camera2D>, x0: f32, y0: f32, x1: f32, y1: f32, dpi: f32) -> (i32, i32, i32, i32) {
    let (a, b) = match camera {
        Some(c) => (c.world_to_screen(vec2(x0, y0)), c.world_to_screen(vec2(x1, y1))),
        None => (vec2(x0, y0), vec2(x1, y1)),
    };
    let (l, r) = (a.x.min(b.x) * dpi, a.x.max(b.x) * dpi);
    let (t, btm) = (a.y.min(b.y) * dpi, a.y.max(b.y) * dpi);
    let (l, t) = (l.floor(), t.floor());
    (l as i32, t as i32, (r.ceil() - l).max(0.0) as i32, (btm.ceil() - t).max(0.0) as i32)
}

/// A parte comum de dois scissors.
fn intersect_px(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (x, y) = (a.0.max(b.0), a.1.max(b.1));
    (x, y, ((a.0 + a.2).min(b.0 + b.2) - x).max(0), ((a.1 + a.3).min(b.1 + b.3) - y).max(0))
}

/// Maior prefixo de `s` (em fronteira de char) cuja largura `measure` cabe em `max_w`.
/// Busca binária: ~log2(n) medições, nenhuma alocação.
pub fn fit_prefix(s: &str, max_w: f32, measure: impl Fn(&str) -> f32) -> &str {
    let n = s.chars().count();
    let end_of = |k: usize| s.char_indices().nth(k).map_or(s.len(), |(b, _)| b);
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&s[..end_of(mid)]) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    // Sem espaço sobrando no fim (o corte parece intencional, não "comido").
    s[..end_of(lo)].trim_end()
}

impl MqPainter<'_> {
    /// `cmd` precisa ser `DrawCmd::Text`; `s` é o texto da arena.
    /// Com `clip_w > 0` e texto maior que a faixa, o texto começa na borda esquerda da
    /// faixa e o excesso é cortado de verdade (scissor da GPU), sem reticências.
    fn text(&self, cmd: &DrawCmd, s: &str, outer: Option<(i32, i32, i32, i32)>) {
        let DrawCmd::Text { font, size, x, y, color, clip_w, align, .. } = *cmd else { return };
        let fnt = self.gfx.font(font);
        let px = size.round().clamp(4.0, 200.0) as u16;
        let col = color_of(color);
        let w = measure_text(s, fnt, px, 1.0).width;
        let clipped = clip_w > 0.0 && w > clip_w;
        // Corte na última letra inteira que cabe (fronteira de char, sem alocar).
        let s = if clipped { fit_prefix(s, clip_w, |t| measure_text(t, fnt, px, 1.0).width) } else { s };
        let left = if clipped {
            clip_span(x, clip_w, align).0
        } else {
            match align {
                Align::Left => x,
                Align::Center => x - w * 0.5,
                Align::Right => x - w,
            }
        };
        // `y` do DrawList = topo da caixa; o macroquad usa a linha de base.
        let base = y + size * 0.8;
        let params = TextParams { font: fnt, font_size: px, font_scale: 1.0, color: col, ..Default::default() };
        if clipped {
            let (l, r) = clip_span(x, clip_w, align);
            // Folga no scissor só para o antialias da última letra; vertical folgado
            // (acentos/descendentes). O corte "de verdade" já foi feito na fronteira da letra.
            let pad = moonz_select::tuning::layout::text::CLIP_PAD;
            let rect = scissor_px(self.camera, l - pad, y - size, r + pad, y + size * 2.0, screen_dpi_scale());
            let rect = outer.map_or(rect, |o| intersect_px(rect, o));
            let gl = unsafe { get_internal_gl() };
            gl.quad_gl.scissor(Some(rect));
            draw_text_ex(s, left, base, params);
            let gl = unsafe { get_internal_gl() };
            gl.quad_gl.scissor(outer);
        } else {
            draw_text_ex(s, left, base, params);
        }
    }

    fn sprite(&self, tex: &Texture2D, src: macroquad::math::Rect, dst: moonz_select::engine::Rect, rot: f32, c: Color, rotated: bool) {
        // Escala negativa = espelhamento (flip_x/flip_y) no espaço da tela.
        let (flip_x, flip_y) = (dst.w < 0.0, dst.h < 0.0);
        let (dx, dw) = if flip_x { (dst.x + dst.w, -dst.w) } else { (dst.x, dst.w) };
        let (dy, dh) = if flip_y { (dst.y + dst.h, -dst.h) } else { (dst.y, dst.h) };
        if rotated {
            // Recorte guardado girado 90° horário: desenha com o tamanho "cru" (dh × dw)
            // centrado em `dst` e gira -90°. Espelhar depois de girar = espelhar o outro eixo antes.
            let (cx, cy) = (dx + dw * 0.5, dy + dh * 0.5);
            draw_texture_ex(
                tex,
                cx - dh * 0.5,
                cy - dw * 0.5,
                c,
                DrawTextureParams {
                    dest_size: Some(vec2(dh, dw)),
                    source: Some(src),
                    rotation: rot - std::f32::consts::FRAC_PI_2,
                    flip_x: flip_y,
                    flip_y: flip_x,
                    pivot: None,
                },
            );
        } else {
            draw_texture_ex(
                tex,
                dx,
                dy,
                c,
                DrawTextureParams { dest_size: Some(vec2(dw, dh)), source: Some(src), rotation: rot, flip_x, flip_y, pivot: None },
            );
        }
    }
}

impl Painter for MqPainter<'_> {
    fn submit(&mut self, list: &DrawList) {
        // Material ativo: None = padrão. Troca só quando muda (preserva o batching).
        let mut active: Option<Blend> = None;
        let mut clip: Option<(i32, i32, i32, i32)> = None;
        for cmd in list.cmds() {
            let want = match cmd {
                DrawCmd::Sprite { blend: Blend::Additive, .. } | DrawCmd::Quad { blend: Blend::Additive, .. } if self.additive.is_some() => Some(Blend::Additive),
                DrawCmd::Sprite { blend: Blend::Multiply, .. } | DrawCmd::Quad { blend: Blend::Multiply, .. } if self.multiply.is_some() => Some(Blend::Multiply),
                _ => None,
            };
            if want != active {
                match (want, self.additive, self.multiply) {
                    (Some(Blend::Additive), Some(m), _) | (Some(Blend::Multiply), _, Some(m)) => gl_use_material(m),
                    _ => gl_use_default_material(),
                }
                active = want;
            }
            match *cmd {
                DrawCmd::Rect { r, color } => {
                    draw_rectangle(r.x, r.y, r.w, r.h, color_of(color));
                }
                DrawCmd::Sprite { tex, src, dst, rot, color, blend, rotated } => {
                    let mut c = color_of(color);
                    match blend {
                        // Degradação simples sem o material: alpha reduzido.
                        Blend::Additive if self.additive.is_none() => c.a *= 0.5,
                        Blend::Multiply if self.multiply.is_none() => c.a *= 0.35,
                        _ => {}
                    }
                    // Placeholder (asset ausente): área translúcida + contorno magenta, no tamanho do
                    // asset esperado. Dá para ver onde falta arte sem poluir a tela com xadrez gigante.
                    if tex.0 == 0 {
                        let (x, y, w, h) = (dst.x.min(dst.x + dst.w), dst.y.min(dst.y + dst.h), dst.w.abs(), dst.h.abs());
                        let mut fill = Color::new(1.0, 0.0, 1.0, 0.10 * c.a);
                        fill.a = fill.a.min(0.25);
                        draw_rectangle(x, y, w, h, fill);
                        if w >= 12.0 && h >= 12.0 {
                            draw_rectangle_lines(x, y, w, h, 2.0, Color::new(1.0, 0.0, 1.0, 0.55 * c.a));
                        }
                        continue;
                    }
                    match self.gfx.texture(tex) {
                        Some(t) => self.sprite(t, macroquad::math::Rect::new(src.x, src.y, src.w, src.h), dst, rot, c, rotated),
                        // Textura sumiu (ex.: descarregada): quad sólido com o tint, nunca panic.
                        None => draw_rectangle(dst.x.min(dst.x + dst.w), dst.y.min(dst.y + dst.h), dst.w.abs(), dst.h.abs(), c),
                    }
                }
                DrawCmd::Quad { tex, p, uv, color, blend } => {
                    let Some(t) = self.gfx.texture(tex).filter(|_| tex.0 != 0) else { continue };
                    let mut c = color_of(color);
                    match blend {
                        Blend::Additive if self.additive.is_none() => c.a *= 0.5,
                        Blend::Multiply if self.multiply.is_none() => c.a *= 0.35,
                        _ => {}
                    }
                    let (w, h) = (t.width().max(1.0), t.height().max(1.0));
                    let v = std::array::from_fn::<_, 4, _>(|i| macroquad::models::Vertex::new(p[i][0], p[i][1], 0.0, uv[i][0] / w, uv[i][1] / h, c));
                    // Direto na fila do macroquad: um `Mesh` alocaria a cada pedaço.
                    let gl = unsafe { get_internal_gl() };
                    gl.quad_gl.texture(Some(t));
                    gl.quad_gl.draw_mode(DrawMode::Triangles);
                    gl.quad_gl.geometry(&v, &[0, 1, 2, 0, 2, 3]);
                }
                DrawCmd::Text { start, len, .. } => {
                    let s = list.text_of(start, len);
                    self.text(cmd, s, clip);
                }
                DrawCmd::Clip(r) => {
                    clip = r.map(|r| scissor_px(self.camera, r.x, r.y, r.x + r.w, r.y + r.h, screen_dpi_scale()));
                    let gl = unsafe { get_internal_gl() };
                    gl.quad_gl.scissor(clip);
                }
            }
        }
        if active.is_some() {
            gl_use_default_material();
        }
        if clip.is_some() {
            let gl = unsafe { get_internal_gl() };
            gl.quad_gl.scissor(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_span_follows_align() {
        assert_eq!(clip_span(100.0, 50.0, Align::Left), (100.0, 150.0));
        assert_eq!(clip_span(100.0, 50.0, Align::Center), (75.0, 125.0));
        assert_eq!(clip_span(100.0, 50.0, Align::Right), (50.0, 100.0));
    }

    #[test]
    fn fit_prefix_cuts_on_whole_chars() {
        let w = |t: &str| t.chars().count() as f32 * 10.0; // 10 px por letra
        assert_eq!(fit_prefix("Bopeebo Extremely", 75.0, w), "Bopeebo");
        assert_eq!(fit_prefix("Bopeebo Extremely", 89.0, w), "Bopeebo");
        assert_eq!(fit_prefix("ação longa", 35.0, w), "açã");
        assert_eq!(fit_prefix("abc", 5.0, w), "");
        assert_eq!(fit_prefix("abc", 100.0, w), "abc");
    }

    #[test]
    fn a_text_clip_never_leaves_the_outer_clip() {
        assert_eq!(intersect_px((0, 0, 100, 50), (20, 10, 200, 20)), (20, 10, 80, 20));
        assert_eq!(intersect_px((0, 0, 10, 10), (50, 50, 5, 5)), (50, 50, 0, 0));
    }

    #[test]
    fn scissor_without_camera_is_pixels() {
        assert_eq!(scissor_px(None, 10.2, 20.0, 60.0, 50.5, 1.0), (10, 20, 50, 31));
        assert_eq!(scissor_px(None, 10.0, 20.0, 60.0, 50.0, 2.0), (20, 40, 100, 60));
    }
}
