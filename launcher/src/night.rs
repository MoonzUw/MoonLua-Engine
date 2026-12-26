//! O céu do Início: a lua da logo sobre uma cidade que é um equalizador.
//!
//! Tudo é malha pintada na hora (nenhuma imagem). A silhueta da frente tem a cor do fundo da página, então a cena termina
//! nela sem moldura.

use crate::look::{LAMP, MOON, MOON_HI, NIGHT};
use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, pos2, vec2};
use std::f32::consts::{PI, TAU};

const SKY: [(f32, Color32); 4] = [
    (0.0, Color32::from_rgb(0x1a, 0x0b, 0x3a)),
    (0.45, Color32::from_rgb(0x3a, 0x17, 0x6b)),
    (0.8, Color32::from_rgb(0x74, 0x2f, 0x9e)),
    (1.0, Color32::from_rgb(0xa8, 0x4f, 0xb8)),
];
const FAR: Color32 = Color32::from_rgb(0x33, 0x16, 0x5e);

/// Número fixo em `0..1` para o item `i` (o céu é sempre o mesmo).
fn noise(i: u32, salt: u32) -> f32 {
    let mut h = i.wrapping_mul(0x9E37_79B1) ^ salt.wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0xC2B2_AE3D);
    h = (h ^ (h >> 13)).wrapping_mul(0x27D4_EB2F);
    (h ^ (h >> 16)) as f32 / u32::MAX as f32
}

/// Faixa entre linhas de pontos, cada linha com a sua cor.
fn strip(p: &Painter, rows: &[(Vec<Pos2>, Vec<Color32>)]) {
    let Some(n) = rows.first().map(|r| r.0.len() as u32) else { return };
    let mut m = Mesh::default();
    for (points, colors) in rows {
        for (at, c) in points.iter().zip(colors) {
            m.colored_vertex(*at, *c);
        }
    }
    for r in 0..rows.len() as u32 - 1 {
        for i in 0..n - 1 {
            let a = r * n + i;
            m.add_triangle(a, a + 1, a + n);
            m.add_triangle(a + 1, a + n + 1, a + n);
        }
    }
    p.add(Shape::mesh(m));
}

fn glow(p: &Painter, c: Pos2, r: f32, color: Color32) {
    const N: u32 = 48;
    let mut m = Mesh::default();
    m.colored_vertex(c, color);
    for ring in 1..=4 {
        let k = ring as f32 / 4.0;
        for i in 0..N {
            let a = i as f32 / N as f32 * TAU;
            m.colored_vertex(c + vec2(a.cos(), a.sin()) * r * k, color.gamma_multiply((1.0 - k).powi(2)));
        }
    }
    for i in 0..N {
        let j = (i + 1) % N;
        m.add_triangle(0, 1 + i, 1 + j);
        for ring in 0..3 {
            let (a, b) = (1 + ring * N, 1 + (ring + 1) * N);
            m.add_triangle(a + i, a + j, b + i);
            m.add_triangle(a + j, b + j, b + i);
        }
    }
    p.add(Shape::mesh(m));
}

/// O crescente da logo: a parte do disco que outro disco, acima e à direita, não cobre.
fn crescent(p: &Painter, c: Pos2, r: f32) {
    const N: usize = 72;
    // Disco que recorta: centro a 0,62 r na direção de -42°, raio 0,86 r.
    let (dir, dist, cut) = (-42f32.to_radians(), 0.62 * r, 0.86 * r);
    let c2 = c + vec2(dir.cos(), dir.sin()) * dist;
    // Onde os dois círculos se cruzam, medido de cada centro.
    let a1 = ((dist * dist + r * r - cut * cut) / (2.0 * dist * r)).clamp(-1.0, 1.0).acos();
    let a2 = ((dist * dist + cut * cut - r * r) / (2.0 * dist * cut)).clamp(-1.0, 1.0).acos();
    let shade = |at: Pos2| {
        let k = ((at.y - c.y) / r * 0.5 + 0.5).clamp(0.0, 1.0);
        Color32::from_rgb(0xf1, 0xd2, 0xff).lerp_to_gamma(Color32::from_rgb(0xa2, 0x3c, 0xf5), k)
    };
    // Quatro linhas: borda de fora esmaecida, borda, recorte, recorte esmaecido.
    let row = |center: Pos2, radius: f32, from: f32, to: f32, alpha: f32| -> (Vec<Pos2>, Vec<Color32>) {
        (0..=N)
            .map(|i| {
                let a = from + (to - from) * i as f32 / N as f32;
                let at = center + vec2(a.cos(), a.sin()) * radius;
                (at, shade(at).gamma_multiply(alpha))
            })
            .unzip()
    };
    let (o0, o1) = (dir + a1, dir + TAU - a1);
    let (n0, n1) = (dir + PI - a2, dir + PI + a2);
    strip(p, &[row(c, r + 0.9, o0, o1, 0.0), row(c, r - 0.4, o0, o1, 1.0), row(c2, cut + 0.4, n0, n1, 1.0), row(c2, cut - 0.9, n0, n1, 0.0)]);
}

/// Prédios como barras de um equalizador; `t` em segundos.
fn skyline(p: &Painter, rect: Rect, t: f32, layer: u32, color: Color32, bar: f32, tall: f32, lamps: bool) {
    let n = (rect.width() / bar).ceil() as u32;
    let mut m = Mesh::default();
    let mut before = 0.0;
    for i in 0..n {
        let x = i as f32 / n as f32;
        // Baixo à esquerda, atrás do título e do botão.
        let rise = ((x - 0.3) / 0.5).clamp(0.0, 1.0);
        let rise = 0.3 + 0.7 * rise * rise * (3.0 - 2.0 * rise);
        let k = noise(i, layer);
        let beat = 0.5 + 0.5 * (t * (1.1 + 1.7 * noise(i, layer + 1)) + noise(i, layer + 2) * TAU).sin();
        let h = rect.height() * tall * rise * (0.35 + 0.45 * k + 0.2 * beat);
        let x0 = (rect.left() + i as f32 * bar).round();
        let b = Rect::from_min_max(pos2(x0, (rect.bottom() - h).round()), pos2((x0 + bar - 3.0).round(), rect.bottom()));
        m.add_colored_rect(b, color);
        // A fresta entre duas barras só aparece perto do topo.
        let seam = f32::min(before, h) - 14.0;
        m.add_colored_rect(Rect::from_min_max(pos2(x0 - 3.0, rect.bottom() - seam.max(0.0)), pos2(x0, rect.bottom())), color);
        before = h;
        if !lamps {
            continue;
        }
        for row in 0..((h - 10.0) / 13.0).max(0.0) as u32 {
            for col in 0..2 {
                // As janelas ficam presas ao chão: o prédio cresce por trás delas.
                let y = rect.bottom() - 8.0 - row as f32 * 13.0;
                if y - 12.0 > b.top() && noise(i * 97 + row * 7 + col, layer + 5) > 0.72 {
                    let w = (b.width() - 15.0) / 2.0;
                    let at = pos2(b.left() + 5.0 + col as f32 * (w + 5.0), y - 6.0);
                    m.add_colored_rect(Rect::from_min_size(at, vec2(w, 5.0)), LAMP.gamma_multiply(0.35 + 0.5 * noise(i + row * 31, layer + 6)));
                }
            }
        }
    }
    p.add(Shape::mesh(m));
}

pub fn paint(p: &Painter, rect: Rect, t: f32) {
    let p = &p.with_clip_rect(rect);
    let sky: Vec<_> = SKY.iter().map(|(k, c)| { let y = rect.top() + rect.height() * k; (vec![pos2(rect.left(), y), pos2(rect.right(), y)], vec![*c; 2]) }).collect();
    strip(p, &sky);
    for i in 0..90 {
        let at = pos2(rect.left() + noise(i, 1) * rect.width(), rect.top() + noise(i, 2).powf(1.3) * rect.height() * 0.75);
        let twinkle = 0.55 + 0.45 * (t * (0.4 + noise(i, 3)) + noise(i, 4) * TAU).sin();
        p.circle_filled(at, 0.6 + 1.3 * noise(i, 5).powi(4), MOON_HI.gamma_multiply(twinkle * (0.35 + 0.55 * noise(i, 6))));
    }
    let r = (rect.height() * 0.29).min(rect.width() * 0.16);
    let moon = pos2(rect.right() - rect.width() * 0.25, rect.top() + rect.height() * 0.37);
    glow(p, moon, r * 2.7, MOON.gamma_multiply(0.42));
    crescent(p, moon, r);
    // As três estrelas da logo.
    for (x, y, s) in [(0.62, -0.62, 4.6), (0.98, 0.04, 3.2), (0.46, 0.3, 2.8)] {
        let at = moon + vec2(x, y) * r;
        glow(p, at, s * 5.0, Color32::WHITE.gamma_multiply(0.3));
        p.circle_filled(at, s, Color32::WHITE);
    }
    skyline(p, rect, t * 0.8, 20, FAR, 34.0, 0.52, false);
    skyline(p, rect, t, 40, NIGHT, 27.0, 0.42, true);
}
