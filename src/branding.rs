//! A marca da engine: o logotipo da abertura ("made with") e o da tela de título, e qual tela de título o jogador escolheu.
//!
//! As duas imagens vêm dentro do executável, com fundo transparente. Um arquivo de mesmo nome em `images/` (de `assets/` ou de um mod)
//! vence a de dentro: é onde se troca a arte sem recompilar.
//!
//! - `images/moonlua_logo.png`: o logotipo inteiro, na abertura;
//! - `images/title_logo_nobf.png`: o mesmo sem o Boyfriend, na tela de título.

use crate::assets;
use crate::gfx::{Blend, Filter, RenderList, SpriteParams, Tex, TextureStore};
use serde::{Deserialize, Serialize};
use std::cell::Cell;

/// Nome em `images/` e a arte de dentro do executável.
const INTRO: (&str, &[u8]) = ("moonlua_logo", include_bytes!("branding/moonlua_logo.png"));
const TITLE: (&str, &[u8]) = ("title_logo_nobf", include_bytes!("branding/title_logo_nobf.png"));

/// A tela de título, em Options → Aparência.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TitleLook {
    /// A GF na caixa de som, com o logotipo da engine.
    #[default]
    MoonLua,
    /// A do jogo, com o logotipo "Friday Night Funkin'"; ou a tela de um mod que tenha a sua.
    Classic,
}

impl TitleLook {
    pub fn other(self) -> Self {
        match self {
            Self::MoonLua => Self::Classic,
            Self::Classic => Self::MoonLua,
        }
    }

    /// Passa a valer nesta thread, a da janela: os menus não recebem as opções.
    pub fn apply(self) {
        LOOK.set(self);
    }

    pub fn current() -> Self {
        LOOK.get()
    }
}

thread_local! {
    static LOOK: Cell<TitleLook> = const { Cell::new(TitleLook::MoonLua) };
}

/// Uma das duas imagens, na placa.
#[derive(Debug, Clone, Copy)]
pub struct Logo(Tex);

impl Logo {
    pub fn intro(store: &mut dyn TextureStore) -> Option<Self> {
        Self::load(store, INTRO)
    }

    pub fn title(store: &mut dyn TextureStore) -> Option<Self> {
        Self::load(store, TITLE)
    }

    fn load(store: &mut dyn TextureStore, (name, inside): (&str, &[u8])) -> Option<Self> {
        let own = assets::find_image(name).and_then(|p| store.load_image(&p, Filter::Linear).map_err(|e| eprintln!("[marca] {}: {e}; vale a imagem de dentro da engine", p.display())).ok());
        own.or_else(|| {
            let img = crate::preload::decode(inside).map_err(|e| eprintln!("[marca] {name}: {e}")).ok()?;
            store.upload_rgba(img.width.into(), img.height.into(), &img.bytes, Filter::Linear).map_err(|e| eprintln!("[marca] {name}: {e}")).ok()
        })
        .map(Self)
    }

    /// Centrado em `at`, no maior tamanho que cabe em `room`, vezes `scale`.
    pub fn draw(&self, out: &mut RenderList, at: [f32; 2], room: [f32; 2], scale: f32) {
        let size = fit([self.0.w, self.0.h], room).map(|v| v * scale);
        let p = SpriteParams { dest_size: Some(size), ..Default::default() };
        out.sprite(self.0, at[0] - size[0] / 2.0, at[1] - size[1] / 2.0, 0xFFFF_FFFF, &p, Blend::Alpha);
    }
}

/// O logotipo do Newgrounds na abertura, com o traço tremendo como o do desenho do FNF.
///
/// `images/newgrounds_logo_animated.png` é a tira do próprio jogo: quadros de 600 px de largura, um ao lado do outro. Sem ela, os
/// quadros saem de `images/newgrounds_logo.png`, redesenhado de leve em cada um.
#[derive(Debug, Clone)]
pub struct Newgrounds {
    /// `(textura, recorte)`.
    frames: Vec<(Tex, [f32; 4])>,
    fps: f32,
}

/// Largura de um quadro da tira do FNF, e quantos ela mostra por segundo.
const STRIP: (f32, f32) = (600.0, 4.0);
/// Quadros feitos aqui, por segundo, e quanto o traço anda neles, em pixels da imagem.
const SHAKY: (usize, f32, f32) = (3, 7.0, 1.6);
/// Quanto dura a entrada dele.
const POP_SECONDS: f32 = 0.4;

impl Newgrounds {
    pub fn load(store: &mut dyn TextureStore) -> Option<Self> {
        if let Some(t) = assets::find_image("newgrounds_logo_animated").and_then(|p| store.load_image(&p, Filter::Linear).map_err(|e| eprintln!("[marca] {}: {e}", p.display())).ok()) {
            let count = (t.w / STRIP.0).round().clamp(1.0, 16.0);
            let wide = t.w / count;
            return Some(Self { frames: (0..count as usize).map(|i| (t, [i as f32 * wide, 0.0, wide, t.h])).collect(), fps: STRIP.1 });
        }
        let path = assets::find_image("newgrounds_logo")?;
        let img = crate::preload::decode_file(&path).map_err(|e| eprintln!("[marca] {}: {e}", path.display())).ok()?;
        let (w, h) = (usize::from(img.width), usize::from(img.height));
        let frames = (0..SHAKY.0).map_while(|i| {
            let (px, w, h) = redraw(&img.bytes, w, h, i);
            let t = store.upload_rgba(w as u32, h as u32, &px, Filter::Linear).map_err(|e| eprintln!("[marca] newgrounds_logo: {e}")).ok()?;
            Some((t, [0.0, 0.0, t.w, t.h]))
        });
        let frames: Vec<_> = frames.collect();
        (!frames.is_empty()).then_some(Self { frames, fps: SHAKY.1 })
    }

    /// `age`: segundos desde que ele apareceu; `bump`: a batida, 1 a 0.
    pub fn draw(&self, out: &mut RenderList, at: [f32; 2], room: [f32; 2], age: f32, bump: f32) {
        let age = age.max(0.0);
        let (tex, src) = self.frames[(age * self.fps) as usize % self.frames.len()];
        let size = fit([src[2], src[3]], room).map(|v| v * pop(age / POP_SECONDS) * (1.0 + 0.05 * bump));
        let p = SpriteParams { src: Some(src), dest_size: Some(size), rotation: 0.035 * (age * 3.2).sin(), ..Default::default() };
        out.sprite(tex, at[0] - size[0] / 2.0, at[1] - size[1] / 2.0, 0xFFFF_FFFF, &p, Blend::Alpha);
    }
}

/// De 0 a 1, passando um pouco do ponto antes de parar.
fn pop(t: f32) -> f32 {
    let u = t.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.7 * u * u * u + 1.7 * u * u
}

/// `rgba` com o traço fora do lugar por até [`SHAKY`] pixels, de um jeito em cada `frame`, com folga em volta para nada ser cortado.
fn redraw(rgba: &[u8], w: usize, h: usize, frame: usize) -> (Vec<u8>, usize, usize) {
    const EDGE: usize = 3;
    let (ow, oh) = (w + 2 * EDGE, h + 2 * EDGE);
    let at = |x: i64, y: i64| -> [f32; 4] {
        if !(0..w as i64).contains(&x) || !(0..h as i64).contains(&y) {
            return [0.0; 4];
        }
        let i = (y as usize * w + x as usize) * 4;
        let Some(p) = rgba.get(i..i + 4) else { return [0.0; 4] };
        // Com a cor já vezes a opacidade: a borda não puxa a cor de um ponto que não se vê.
        let a = f32::from(p[3]) / 255.0;
        [f32::from(p[0]) * a, f32::from(p[1]) * a, f32::from(p[2]) * a, f32::from(p[3])]
    };
    let turn = frame as f32 * 2.1;
    let mut out = Vec::with_capacity(ow * oh * 4);
    for oy in 0..oh {
        for ox in 0..ow {
            let (x, y) = (ox as f32 - EDGE as f32, oy as f32 - EDGE as f32);
            let sx = x + SHAKY.2 * 0.5 * ((y * 0.071 + turn).sin() + (y * 0.19 + x * 0.043 + turn * 1.7).sin());
            let sy = y + SHAKY.2 * 0.5 * ((x * 0.063 + turn * 1.3).sin() + (x * 0.17 - y * 0.051 + turn * 0.8).sin());
            let (fx, fy) = (sx - sx.floor(), sy - sy.floor());
            let (ix, iy) = (sx.floor() as i64, sy.floor() as i64);
            let near = [(at(ix, iy), (1.0 - fx) * (1.0 - fy)), (at(ix + 1, iy), fx * (1.0 - fy)), (at(ix, iy + 1), (1.0 - fx) * fy), (at(ix + 1, iy + 1), fx * fy)];
            let sum: [f32; 4] = std::array::from_fn(|c| near.iter().map(|n| n.0[c] * n.1).sum());
            let a = (sum[3] / 255.0).max(1e-4);
            out.extend([sum[0] / a, sum[1] / a, sum[2] / a, sum[3]].map(|v| if sum[3] < 0.5 { 0 } else { v.round().clamp(0.0, 255.0) as u8 }));
        }
    }
    (out, ow, oh)
}

/// O maior tamanho de proporção `size` que cabe em `room`.
pub(crate) fn fit([w, h]: [f32; 2], room: [f32; 2]) -> [f32; 2] {
    let k = (room[0] / w.max(1.0)).min(room[1] / h.max(1.0));
    [w * k, h * k]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fundo recortado de verdade: cantos vazios, sem cor escondida que o filtro puxasse para a borda, e arte por dentro.
    #[test]
    fn the_logos_have_a_clean_transparent_background() {
        for (name, bytes) in [INTRO, TITLE] {
            let img = crate::preload::decode(bytes).expect(name);
            let (w, h) = (usize::from(img.width), usize::from(img.height));
            let at = |x: usize, y: usize| <[u8; 4]>::try_from(&img.bytes[(y * w + x) * 4..][..4]).expect("ponto");
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                assert_eq!(at(x, y), [0; 4], "{name} {x},{y}");
            }
            let clear = img.bytes.chunks_exact(4).filter(|p| p[3] == 0).count() as f32 / (w * h) as f32;
            assert!((0.15..0.6).contains(&clear), "{name}: {clear}");
            assert!(w > h && w <= 1280);
        }
    }

    #[test]
    fn the_newgrounds_logo_trembles_and_pops_in() {
        let (w, h) = (40, 30);
        let art: Vec<u8> = (0..w * h).flat_map(|i| if (i / 4) % 2 == 0 { [250, 180, 0, 255] } else { [0, 0, 0, 255] }).collect();
        let all: Vec<_> = (0..SHAKY.0).map(|i| redraw(&art, w, h, i)).collect();
        assert!(all.iter().all(|a| (a.1, a.2) == (w + 6, h + 6) && a.0.len() == a.1 * a.2 * 4 && a.0[..4] == [0; 4]));
        assert!(all[0].0 != all[1].0 && all[1].0 != all[2].0);
        assert!(pop(0.0).abs() < 0.001 && pop(0.7) > 1.0 && pop(1.0) == 1.0 && pop(9.0) == 1.0);
        let tex = |i| Tex { id: crate::gfx::TexId(i), w: 100.0, h: 100.0 };
        let ng = Newgrounds { frames: vec![(tex(1), [0.0, 0.0, 50.0, 100.0]), (tex(2), [50.0, 0.0, 50.0, 100.0])], fps: 2.0 };
        let shown = |age: f32| {
            let mut out = RenderList::default();
            ng.draw(&mut out, [640.0, 500.0], [200.0, 200.0], age, 0.0);
            let crate::gfx::RenderCmd::Quad { tex, .. } = out.cmds()[0] else { panic!("quad") };
            tex.0
        };
        assert_eq!([shown(0.4), shown(0.6), shown(1.1)], [1, 2, 1]);
    }

    #[test]
    fn the_look_goes_and_comes_back_and_the_logo_keeps_its_shape() {
        assert_eq!(TitleLook::default(), TitleLook::MoonLua);
        assert_eq!(TitleLook::MoonLua.other().other(), TitleLook::MoonLua);
        TitleLook::Classic.apply();
        assert_eq!(TitleLook::current(), TitleLook::Classic);
        TitleLook::MoonLua.apply();
        assert_eq!(fit([200.0, 100.0], [400.0, 400.0]), [400.0, 200.0]);
        assert_eq!(fit([100.0, 200.0], [400.0, 400.0]), [200.0, 400.0]);
    }
}
