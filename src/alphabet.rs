//! Texto no estilo `Alphabet.hx` do FNF: letras em negrito animadas a partir
//! de `images/alphabet.{png,xml}` (Sparrow v2, quadros `"A bold0000"`...).
//!
//! Sem o atlas (ou para caracteres que ele não tem), desenha o caractere
//! com a fonte padrão em branco com contorno preto grosso.
//!
//! Desenha no contrato [`crate::gfx`] ([`RenderList`]): funciona no macroquad e no wgpu. As larguras do
//! fallback vêm das métricas do backend ([`TextMetrics`]).

use crate::assets;
use crate::gfx::{Align, FontId, RenderList, TextMetrics, TextureStore};
use crate::sparrow::{try_load_sparrow_2d, SparrowAtlas, Sprite2D};
use macroquad::prelude::*;
use std::collections::HashMap;

/// Altura de referência de uma letra bold no atlas do FNF.
pub const LETTER_HEIGHT: f32 = 70.0;
const SPACE: f32 = 40.0;
const GAP: f32 = 2.0;

/// Prefixos possíveis de um caractere no XML (bases e Psych).
pub fn glyph_candidates(c: char) -> Vec<String> {
    let up = c.to_ascii_uppercase();
    let mut v = vec![format!("{up} bold")];
    let named = match c {
        '-' => Some("-dash-"),
        '\'' => Some("-apostraphe-"),
        '!' => Some("-exclamation point-"),
        '?' => Some("-question mark-"),
        '.' => Some("-period-"),
        ',' => Some("-comma-"),
        '&' => Some("-andpersand-"),
        _ => None,
    };
    if let Some(n) = named {
        v.push(n.to_string());
        v.push(format!("{n} bold"));
    }
    if c.is_ascii_digit() {
        v.push(c.to_string());
    }
    v
}

/// Quadros de cada caractere (prefixo exato, ordenados).
pub fn glyph_table(atlas: &SparrowAtlas, chars: impl Iterator<Item = char>) -> HashMap<char, Vec<usize>> {
    let mut table = HashMap::new();
    for c in chars {
        for cand in glyph_candidates(c) {
            let frames: Vec<usize> = atlas
                .frames_with_prefix(&cand)
                .into_iter()
                .filter(|&i| {
                    // Resto do nome só com dígitos ("A bold0003", "10000").
                    let name = atlas.frames[i].name.strip_suffix(".png").unwrap_or(&atlas.frames[i].name);
                    name[cand.len()..].bytes().all(|b| b.is_ascii_digit())
                })
                .collect();
            if !frames.is_empty() {
                table.insert(c, frames);
                break;
            }
        }
    }
    table
}

pub struct Alphabet {
    sprite: Option<Sprite2D>,
    glyphs: HashMap<char, Vec<usize>>,
    time: f32,
}

/// Sinal por cima (ou por baixo) de uma letra: o atlas do FNF só tem as letras lisas.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mark {
    Acute,
    Grave,
    Circumflex,
    Tilde,
    Cedilla,
}

/// Letra lisa e o sinal dela.
fn split_mark(c: char) -> (char, Option<Mark>) {
    let c = c.to_uppercase().next().unwrap_or(c);
    let (base, mark) = match c {
        'Á' => ('A', Mark::Acute),
        'É' => ('E', Mark::Acute),
        'Í' => ('I', Mark::Acute),
        'Ó' => ('O', Mark::Acute),
        'Ú' => ('U', Mark::Acute),
        'À' => ('A', Mark::Grave),
        'Â' => ('A', Mark::Circumflex),
        'Ê' => ('E', Mark::Circumflex),
        'Ô' => ('O', Mark::Circumflex),
        'Ã' => ('A', Mark::Tilde),
        'Õ' => ('O', Mark::Tilde),
        'Ñ' => ('N', Mark::Tilde),
        'Ç' => ('C', Mark::Cedilla),
        _ => return (c, None),
    };
    (base, Some(mark))
}

/// Traço branco com contorno preto, como as letras.
fn stroke(out: &mut RenderList, points: &[Vec2], width: f32, color: Color) {
    let c32 = crate::gfx::mq::color_u32;
    for (w, c) in [(width * 2.3, Color::new(0.0, 0.0, 0.0, color.a)), (width, color)] {
        for p in points {
            out.circle([p.x, p.y], w / 2.0, c32(c));
        }
        for p in points.windows(2) {
            out.line([p[0].x, p[0].y], [p[1].x, p[1].y], w, c32(c));
        }
    }
}

fn draw_mark(out: &mut RenderList, mark: Mark, center: f32, y: f32, h: f32, color: Color) {
    let at = |x: f32, dy: f32| vec2(center + x * h, y + dy * h);
    let w = h * 0.085;
    match mark {
        Mark::Acute => stroke(out, &[at(-0.06, -0.05), at(0.09, -0.2)], w, color),
        Mark::Grave => stroke(out, &[at(0.06, -0.05), at(-0.09, -0.2)], w, color),
        Mark::Circumflex => stroke(out, &[at(-0.15, -0.05), at(0.0, -0.19), at(0.15, -0.05)], w, color),
        Mark::Tilde => stroke(out, &[at(-0.18, -0.06), at(-0.09, -0.15), at(0.06, -0.07), at(0.16, -0.16)], w, color),
        Mark::Cedilla => stroke(out, &[at(0.01, 1.02), at(0.07, 1.1), at(-0.06, 1.17)], w, color),
    }
}

fn fallback_size(height: f32) -> f32 {
    height * 1.3
}

impl Alphabet {
    pub fn none() -> Self {
        Self { sprite: None, glyphs: HashMap::new(), time: 0.0 }
    }

    /// Carrega `images/alphabet` no painter macroquad da thread. Precisa da janela.
    pub fn load() -> Self {
        crate::gfx::mq::with_global(|p| Self::load_with(p)).unwrap_or_else(Self::none)
    }

    /// Carrega `images/alphabet` no `store` do contrato (macroquad ou wgpu).
    pub fn load_with(store: &mut dyn TextureStore) -> Self {
        let (png, xml) = assets::find_sparrow("alphabet");
        let Some(sprite) = try_load_sparrow_2d(store, png, xml) else { return Self::none() };
        let chars = ('A'..='Z').chain('0'..='9').chain("-'!?.,&".chars());
        let glyphs = glyph_table(&sprite.atlas, chars);
        if glyphs.is_empty() {
            eprintln!("[alphabet] alphabet.xml sem letras bold reconhecidas");
            return Self::none();
        }
        Self { sprite: Some(sprite), glyphs, time: 0.0 }
    }

    pub fn has_sprite(&self) -> bool {
        self.sprite.is_some()
    }

    /// `text` fica inteiro nas letras bold: só letras com desenho e pontuação leve (que, sem desenho, sai na fonte de
    /// fallback sem destoar). Algarismos ficam de fora: os do FNF não têm versão bold (são pretos).
    pub fn covers(&self, text: &str) -> bool {
        let has = |c: char| {
            // A letra com acento é a letra e o traço dele.
            let c = split_mark(c).0;
            c.is_ascii_alphabetic() && self.glyphs.contains_key(&c.to_ascii_uppercase())
        };
        self.sprite.is_some() && text.chars().all(|c| has(c) || " .,'-!?&".contains(c))
    }

    pub fn update(&mut self, dt: f32) {
        self.time += dt;
    }

    fn glyph_frame(&self, c: char) -> Option<usize> {
        let frames = self.glyphs.get(&c.to_ascii_uppercase())?;
        Some(frames[(self.time * 24.0) as usize % frames.len()])
    }

    fn char_width(&self, m: &dyn TextMetrics, c: char, height: f32) -> f32 {
        let scale = height / LETTER_HEIGHT;
        if c == ' ' {
            return SPACE * scale;
        }
        if c == '>' && self.sprite.is_some() {
            return height * 0.6;
        }
        let c = if self.sprite.is_some() { split_mark(c).0 } else { c };
        match (self.glyph_frame(c), &self.sprite) {
            (Some(i), Some(sp)) => sp.atlas.frames[i].logical_size().x * scale + GAP * scale,
            _ => {
                let mut buf = [0u8; 4];
                let text: &str = c.to_ascii_uppercase().encode_utf8(&mut buf);
                m.measure(FontId::Ui, fallback_size(height), text) + height * 0.08
            }
        }
    }

    pub fn width(&self, m: &dyn TextMetrics, text: &str, height: f32) -> f32 {
        text.chars().map(|c| self.char_width(m, c, height)).sum()
    }

    /// Desenha com o topo em `y`; `align` 0 = esquerda, 0.5 = centro, 1 = direita.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, out: &mut RenderList, m: &dyn TextMetrics, text: &str, x: f32, y: f32, height: f32, color: Color, align: f32) {
        let scale = height / LETTER_HEIGHT;
        let mut cx = x - self.width(m, text, height) * align;
        let c32 = crate::gfx::mq::color_u32(color);
        for c in text.chars() {
            let (letter, mark) = if self.sprite.is_some() { split_mark(c) } else { (c, None) };
            if c == '>' && self.sprite.is_some() {
                let at = |px: f32, py: f32| vec2(cx + px * height, y + py * height);
                stroke(out, &[at(0.12, 0.22), at(0.44, 0.55), at(0.12, 0.88)], height * 0.15, color);
            } else if c != ' ' {
                match (self.glyph_frame(letter), &self.sprite) {
                    (Some(i), Some(sp)) => {
                        let size = sp.atlas.frames[i].logical_size() * scale;
                        // Letras alinhadas pela base, como no Alphabet.hx.
                        sp.draw_frame(out, i, vec2(cx, y + height - size.y), scale, c32, false);
                    }
                    _ => draw_fallback_glyph(out, c, cx, y, height, color),
                }
                if let Some(mark) = mark.filter(|_| self.glyph_frame(letter).is_some()) {
                    draw_mark(out, mark, cx + self.char_width(m, letter, height) / 2.0, y, height, color);
                }
            }
            cx += self.char_width(m, c, height);
        }
    }
}

fn draw_fallback_glyph(out: &mut RenderList, c: char, x: f32, y: f32, height: f32, color: Color) {
    let s = fallback_size(height);
    // Buffer na pilha: sem `String` por letra a cada quadro.
    let mut buf = [0u8; 4];
    let text: &str = c.to_ascii_uppercase().encode_utf8(&mut buf);
    let base = y + height;
    let o = (height / 11.0).max(2.0);
    let c32 = crate::gfx::mq::color_u32;
    let black = c32(Color::new(0.0, 0.0, 0.0, color.a));
    // Sombra + contorno grosso, imitando as letras bold do FNF.
    out.text(FontId::Ui, text, x + o * 0.8, base + o * 1.2, s, c32(Color::new(0.0, 0.0, 0.0, color.a * 0.5)), Align::Left);
    for (dx, dy) in [(-o, 0.0), (o, 0.0), (0.0, -o), (0.0, o), (-o, -o), (o, o), (-o, o), (o, -o)] {
        out.text(FontId::Ui, text, x + dx, base + dy, s, black, Align::Left);
    }
    out.text(FontId::Ui, text, x, base, s, c32(color), Align::Left);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_bold_glyphs_by_exact_prefix() {
        let xml = r#"<TextureAtlas>
            <SubTexture name="A bold0001" x="10" y="0" width="10" height="10"/>
            <SubTexture name="A bold0000" x="0" y="0" width="10" height="10"/>
            <SubTexture name="a lowercase0000" x="20" y="0" width="10" height="10"/>
            <SubTexture name="-dash-0000" x="30" y="0" width="10" height="10"/>
            <SubTexture name="10000" x="40" y="0" width="10" height="10"/>
        </TextureAtlas>"#;
        let atlas = SparrowAtlas::parse(xml).unwrap();
        let t = glyph_table(&atlas, "AB-1".chars());
        assert_eq!(t[&'A'], vec![1, 0]);
        assert!(!t.contains_key(&'B'));
        assert_eq!(t[&'-'], vec![3]);
        assert_eq!(t[&'1'], vec![4]);
        assert_eq!(glyph_candidates('a')[0], "A bold");
    }

    #[test]
    fn covers_letters_and_light_punctuation_only() {
        let atlas = SparrowAtlas::parse(
            r#"<TextureAtlas><SubTexture name="V bold0000" x="0" y="0" width="10" height="10"/>
            <SubTexture name="S bold0000" x="0" y="0" width="10" height="10"/>
            <SubTexture name="20000" x="0" y="0" width="10" height="10"/></TextureAtlas>"#,
        )
        .unwrap();
        let glyphs = glyph_table(&atlas, "VS2".chars());
        let tex = crate::gfx::Tex { id: crate::gfx::TexId(1), w: 10.0, h: 10.0 };
        let a = Alphabet { sprite: Some(Sprite2D::new(atlas, tex)), glyphs, time: 0.0 };
        assert!(a.covers("Vs. V-S!"));
        assert!(!a.covers("Vés") && !a.covers("V/S"));
        for no in ["VS 2", "VSX", "V (S)", "VÇ"] {
            assert!(!a.covers(no), "{no}");
        }
        assert!(!Alphabet::none().covers("VS"));
    }

    /// Métricas fixas (8 px por caractere a cada 10 px de fonte) para testar sem janela.
    pub(crate) struct FixedMetrics;
    impl TextMetrics for FixedMetrics {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.8
        }
    }

    #[test]
    fn fallback_glyphs_go_to_the_render_list_with_outline() {
        let a = Alphabet::none();
        let mut out = RenderList::default();
        // "AB" sem atlas: 2 letras x (sombra + 8 contornos + letra) = 20 textos.
        a.draw(&mut out, &FixedMetrics, "A B", 0.0, 0.0, 70.0, WHITE, 0.0);
        assert_eq!(out.len(), 20);
        assert!(out.cmds().iter().all(|c| matches!(c, crate::gfx::RenderCmd::Text { font: FontId::Ui, .. })));
        // Largura: 2 letras (91 px de fonte * 0.8 + 70 * 0.08) + espaço (40).
        let w = a.width(&FixedMetrics, "A B", 70.0);
        assert!((w - (2.0 * (91.0 * 0.8 + 5.6) + 40.0)).abs() < 1e-3, "{w}");
    }
}
