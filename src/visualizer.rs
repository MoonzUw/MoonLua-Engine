//! Barras de um visualizador de áudio preso ao apoio de um personagem ([`crate::support`]).
//!
//! No V-Slice o visualizador é uma classe do próprio jogo (`funkin.audio.visualize.ABotVis`), que o script de qualquer
//! personagem pode criar: `viz = new ABotVis(FlxG.sound.music, <pixel>)`. As folhas e a posição das barras só existem no
//! código dela, por isso estão na tabela [`Sheet`]. A folha é procurada como qualquer asset, então um mod pode trocá-la.
//! O script diz onde fica o conjunto. As alturas vêm de [`crate::spectrum`].

use crate::assets;
use crate::gfx::{Blend, RenderList, TextureStore};
use crate::sparrow::{frame_draw_xy, pixel_filter, try_load_sheet_2d, Sprite2D};
use crate::spectrum::{Levels, BARS};
use macroquad::math::{vec2, Vec2};

/// Uma versão do visualizador: folha com `viz1`..`viz7` (quadro 0 = cheia) e o canto de cada barra.
#[derive(Debug, PartialEq)]
pub struct Sheet {
    path: &'static str,
    at: [[f32; 2]; BARS],
    scale: f32,
    pixel: bool,
}

/// Somas de `positionX`/`positionY` do `ABotVis.hx`.
static SMOOTH: Sheet = Sheet {
    path: "characters/abot/aBotViz",
    at: [[0.0, 0.0], [59.0, -8.0], [115.0, -11.5], [181.0, -11.9], [235.0, -11.4], [287.0, -6.7], [338.0, 0.3]],
    scale: 1.0,
    pixel: false,
};
static PIXEL: Sheet = Sheet {
    path: "characters/abotPixel/aBotVizPixel",
    at: [[0.0, 0.0], [42.0, -12.0], [90.0, -18.0], [144.0, -18.0], [204.0, -18.0], [240.0, -12.0], [282.0, 0.0]],
    scale: 6.0,
    pixel: true,
};

/// Visualizador que um script cria e onde o põe, em relação ao personagem.
#[derive(Debug, Clone, PartialEq)]
pub struct BarsSpec {
    pub sheet: &'static Sheet,
    pub offset: [f32; 2],
    pub z: f32,
}

/// `new ABotVis(<som>, <pixel>)` -> a versão pedida.
pub fn native(value: &str) -> Option<&'static Sheet> {
    let args = value.strip_prefix("new ")?.trim_start().strip_prefix("ABotVis(")?;
    let pixel = args.trim_end().trim_end_matches(')').rsplit(',').next().is_some_and(|a| a.trim() == "true");
    Some(if pixel { &PIXEL } else { &SMOOTH })
}

/// Barras carregadas. Tudo é feito na carga; mudar as alturas e desenhar não aloca.
pub struct Bars {
    sprite: Sprite2D,
    /// Quadros de cada barra, da cheia à vazia.
    frames: [Vec<usize>; BARS],
    /// Quadro mostrado; `None` = barra apagada.
    shown: [Option<usize>; BARS],
    /// Canto de cada barra em relação ao personagem e escala, já com a do apoio.
    at: [Vec2; BARS],
    scale: f32,
}

impl Bars {
    /// `place` leva um ponto do script ao lugar dele no apoio, que pode ter encolhido `k` vezes. Sem a folha (ou sem barra
    /// nenhuma nela): `None`, com aviso, e o apoio segue sem visualizador.
    pub fn load(store: &mut dyn TextureStore, spec: &BarsSpec, k: f32, place: impl Fn(Vec2) -> Vec2) -> Option<Self> {
        let sheet = spec.sheet;
        let (png, xml) = assets::find_sparrow(sheet.path);
        let Some(sprite) = try_load_sheet_2d(store, png, xml, pixel_filter(sheet.pixel)) else {
            eprintln!("[support] visualizador sem `{}`: barras apagadas", sheet.path);
            return None;
        };
        let frames: [Vec<usize>; BARS] = std::array::from_fn(|i| sprite.atlas.frames_with_prefix(&format!("viz{}0", i + 1)));
        if frames.iter().all(Vec::is_empty) {
            eprintln!("[support] `{}` sem quadros `viz1`..`viz{BARS}`: barras apagadas", sheet.path);
            store.release(sprite.tex.id);
            return None;
        }
        let at = std::array::from_fn(|i| {
            let size = frames[i].first().and_then(|f| sprite.atlas.frame_clamped(*f)).map_or(Vec2::ZERO, |f| vec2(f.frame_width, f.frame_height));
            // `scale.set` do Flixel cresce em volta do meio do quadro.
            place(Vec2::from(spec.offset) + Vec2::from(sheet.at[i]) + size * (1.0 - sheet.scale) / 2.0)
        });
        Some(Self { sprite, frames, shown: [None; BARS], at, scale: sheet.scale * k })
    }

    /// Altura 0 apaga a barra; o resto se divide pelos quadros dela.
    pub fn set_levels(&mut self, levels: &Levels) {
        for ((shown, frames), level) in self.shown.iter_mut().zip(&self.frames).zip(levels) {
            let n = frames.len();
            let height = (level.clamp(0.0, 1.0) * n as f32).round() as usize; // NaN -> 0
            *shown = if height == 0 { None } else { frames.get(n - height.min(n)).copied() };
        }
    }

    pub fn draw(&self, out: &mut RenderList, pos: Vec2, extra_scale: f32, color: u32) {
        for (shown, at) in self.shown.iter().zip(&self.at) {
            let Some(f) = shown.and_then(|i| self.sprite.atlas.frame_clamped(i)) else { continue };
            let (p, params) = frame_draw_xy(f, pos + *at * extra_scale, Vec2::splat(self.scale * extra_scale), false);
            out.sprite(self.sprite.tex, p.x, p.y, color, &params, Blend::Alpha);
        }
    }

    pub fn release(&self, store: &mut dyn TextureStore) {
        store.release(self.sprite.tex.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_engine_class_is_a_visualizer() {
        assert_eq!(native("new ABotVis(FlxG.sound.music, false)"), Some(&SMOOTH));
        assert_eq!(native("new ABotVis(FlxG.sound.music, true)"), Some(&PIXEL));
        assert_eq!(native("new ABotVis()"), Some(&SMOOTH));
        for no in ["new ABotVisualizer()", "new AudioBars(FlxG.sound.music, false)", "ABotVis(a, true)", ""] {
            assert_eq!(native(no), None, "{no}");
        }
    }
}
