//! Base para os shaders de tela dos mods. O jogo não roda GLSL de terceiros (nem no macroquad nem no wgpu): cada efeito conhecido é
//! refeito com geometria e com as misturas que os dois backends têm ([`BlendFn`]). Um nome que não está aqui é um `WARN`, e a música
//! segue sem ele; o que só se aproxima do original diz em quê ([`ScreenFx::gap`]).
//!
//! Nos scripts: `setSpriteShader('camGame', 'angel')`, `setShaderFloat('camGame', 'strength', 0.3)` e, extensão da engine,
//! `setShaderFloat('camGame', 'strength', 0, 0.5)` para chegar ao valor em meio segundo.

use crate::color_adjust::ColorAdjust;
use crate::gfx::{Blend, BlendFn, RenderList, TexId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenFx {
    /// O vermelho e o azul se separam (aberração cromática).
    Split,
    /// Linhas de varredura de uma TV.
    Lines,
    /// Bordas escuras.
    Vignette,
    /// As cores somem.
    Gray,
    /// Os quatro verdes de um Game Boy.
    Green,
    /// Desfoque.
    Blur,
    /// Ar quente: a imagem ondula em anéis.
    Heat,
    /// As linhas balançam para os lados.
    Wave,
    /// Blocos fora do lugar.
    Blocks,
    Snow,
    Fireflies,
}

/// Como um efeito anda: segundos dele por segundo da música, e a variante (cada um diz o que ela é em [`ScreenFx::render_at`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxPace {
    pub speed: f32,
    pub kind: u8,
}

impl Default for FxPace {
    fn default() -> Self {
        Self { speed: 1.0, kind: 0 }
    }
}

/// O que um efeito de tela cobre.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cover {
    /// O mundo, por baixo do HUD (`camGame`).
    #[default]
    World,
    /// Tudo, HUD incluído (`FlxG.game`, ou `camGame` e `camHUD` com o mesmo shader).
    All,
}

impl Cover {
    pub const COUNT: usize = 2;
    pub const ALL: [Self; Self::COUNT] = [Self::World, Self::All];
}

/// O shader de um sprite, de um personagem ou de um tipo de nota: só os efeitos que releem a própria imagem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpriteFx {
    pub fx: ScreenFx,
    /// [`ScreenFx::Wave`]: a `intensity` do shader, 0 a 4. [`ScreenFx::Blocks`]: a chance de um bloco, 0 a 0,25. Nos outros, 0 a 1.
    pub force: f32,
    pub pace: FxPace,
    /// Blocos por lado ([`ScreenFx::Blocks`]).
    pub cells: u8,
}

impl SpriteFx {
    /// Sem efeito: o sprite como ele é.
    pub const NONE: Self = Self { fx: ScreenFx::Gray, force: 0.0, pace: FxPace { speed: 0.0, kind: 0 }, cells: 0 };

    /// O shader `name` com os valores que o script lhe deu. `None` = não há equivalente para um sprite só.
    pub fn of_shader(name: &str, read: &dyn Fn(&str) -> Option<f64>, source: &dyn Fn() -> Option<String>, rate: f64) -> Option<Self> {
        let fx = ScreenFx::of_shader(name)?;
        let force = match fx {
            ScreenFx::Wave => read("intensity").unwrap_or(0.0).abs().min(4.0) as f32,
            ScreenFx::Blocks => read("GLITCH_THR").unwrap_or(0.0).clamp(0.0, 0.25) as f32,
            ScreenFx::Gray | ScreenFx::Split => fx.strength_of(read, source),
            _ => return None,
        };
        let cells = read("GLITCH_RECT_DIVISION").unwrap_or(10.0).clamp(1.0, 63.0) as u8;
        Some(Self { fx, force: if force.is_finite() { force } else { 0.0 }, pace: fx.pace_of(name, read, rate), cells })
    }

    /// Pulsa ou troca de imagem aos saltos: fica de fora com as luzes piscando desligadas.
    pub fn flashes(self) -> bool {
        matches!(self.fx, ScreenFx::Split | ScreenFx::Blocks)
    }

    /// Os valores de agora num número só, para [`crate::gfx::Blend::Shaded`]. `t`: o tempo do efeito. `None` = nada a fazer.
    pub fn pack(self, t: f32) -> Option<u32> {
        let force = if self.force.is_finite() { self.force.max(0.0) } else { 0.0 };
        let t = if t.is_finite() { t } else { 0.0 };
        let part = |v: f32, max: u32| (v.clamp(0.0, 1.0) * max as f32).round() as u32;
        match self.fx {
            ScreenFx::Gray => Some(part(force, 1023)).filter(|v| *v > 0),
            ScreenFx::Wave => {
                let phase = ((t.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU * 4096.0) as u32).min(4095);
                Some(part(force / 4.0, 1023)).filter(|v| *v > 0).map(|v| 1 << 30 | phase << 18 | v << 8 | u32::from(self.pace.kind))
            }
            // `strength` do AngelShader, como em [`ScreenFx::Split`].
            ScreenFx::Split => Some(part(force * 0.06 / 0.05, 65_535)).filter(|v| *v > 0).map(|v| 2 << 30 | v),
            ScreenFx::Blocks => {
                let look = if self.pace.kind >= 6 { t.rem_euclid(6.0) as u32 } else { u32::from(self.pace.kind) };
                // A raiz: os scripts usam chances de 0,00001 a 0,15.
                let root = part((force / 0.25).sqrt(), 1023);
                let seed = (t.rem_euclid(136.0) * 15.0) as u32 & 2047;
                (look > 0 && root > 0).then(|| 3 << 30 | seed << 19 | root << 9 | look << 6 | u32::from(self.cells.clamp(1, 63)))
            }
            _ => None,
        }
    }

    /// O efeito (0 = preto e branco, 1 = onda, 2 = cores separadas, 3 = blocos) e os valores, para um shader sem contas de bits.
    pub fn unpack(p: u32) -> (u32, [f32; 4]) {
        let kind = p >> 30;
        let part = |from: u32, max: u32| ((p >> from) & max) as f32;
        let values = match kind {
            0 => [part(0, 1023) / 1023.0, 0.0, 0.0, 0.0],
            1 => [part(8, 1023) / 1023.0 * 4.0, part(18, 4095) / 4096.0 * std::f32::consts::TAU, part(0, 255), 0.0],
            2 => [part(0, 65_535) / 65_535.0 * 0.05, 0.0, 0.0, 0.0],
            _ => [part(19, 2047) / 15.0, (part(9, 1023) / 1023.0).powi(2) * 0.25, part(6, 7), part(0, 63)],
        };
        (kind, values)
    }
}

/// O efeito de um sprite e o tempo dele, que anda com a música. Mudar os valores não faz o tempo saltar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxClock {
    fx: SpriteFx,
    t: f32,
    since_ms: f64,
}

impl Default for FxClock {
    fn default() -> Self {
        Self { fx: SpriteFx::NONE, t: 0.0, since_ms: 0.0 }
    }
}

impl FxClock {
    pub fn fx(&self) -> SpriteFx {
        self.fx
    }

    fn at(&self, now_ms: f64) -> f32 {
        self.t + ((now_ms - self.since_ms).max(0.0) / 1000.0) as f32 * self.fx.pace.speed
    }

    /// A força de onde um tween para `to` sai: outro efeito começa do nada.
    pub fn start(&self, to: &SpriteFx) -> f32 {
        if self.fx.fx == to.fx { self.fx.force } else { 0.0 }
    }

    pub fn set(&mut self, fx: SpriteFx, now_ms: f64) {
        *self = Self { t: self.at(now_ms), fx, since_ms: now_ms };
    }

    /// O que vai para [`crate::gfx::Blend::Shaded`] agora. `calm`: sem o que pisca.
    pub fn pack(&self, now_ms: f64, calm: bool) -> Option<u32> {
        if calm && self.fx.flashes() { None } else { self.fx.pack(self.at(now_ms)) }
    }
}

impl ScreenFx {
    pub const COUNT: usize = 11;
    pub const ALL: [Self; Self::COUNT] = [Self::Split, Self::Lines, Self::Vignette, Self::Gray, Self::Green, Self::Blur, Self::Heat, Self::Wave, Self::Blocks, Self::Snow, Self::Fireflies];

    /// O efeito que faz as vezes do shader `name`, pelo nome que os mods costumam dar.
    pub fn of_shader(name: &str) -> Option<Self> {
        let low: String = name.rsplit('/').next().unwrap_or_default().to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
        let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
        if has(&["angel", "chromatic", "chroma", "aberration", "rgbsplit", "glitchsplit"]) {
            Some(Self::Split)
        } else if has(&["scanline", "vcr", "vhs", "crt", "oldtv"]) {
            Some(Self::Lines)
        } else if has(&["vignette", "vignet"]) {
            Some(Self::Vignette)
        } else if has(&["desat", "grayscale", "greyscale", "blackandwhite"]) {
            Some(Self::Gray)
        } else if has(&["gameboy"]) {
            Some(Self::Green)
        } else if low.starts_with("heatwave1") || has(&["wavy", "wiggle"]) {
            Some(Self::Wave)
        } else if has(&["heat"]) {
            Some(Self::Heat)
        } else if has(&["blur"]) {
            Some(Self::Blur)
        } else if has(&["snow"]) {
            Some(Self::Snow)
        } else if has(&["fireflies"]) {
            Some(Self::Fireflies)
        } else if low == "glitch" {
            // O brilho que separa as cores aos trancos: sem `intensity`, não faz nada.
            Some(Self::Split)
        } else if low == "missingno" || low.starts_with("glitch") {
            Some(Self::Blocks)
        } else if matches!(low.as_str(), "old" | "monitor" | "tv") {
            Some(Self::Lines)
        } else {
            None
        }
    }

    /// Com que força ele começa. Os que só pulsam começam parados.
    pub fn at_rest(self) -> f32 {
        match self {
            Self::Split => 0.0,
            Self::Lines => 0.35,
            Self::Vignette => 0.6,
            Self::Gray | Self::Green | Self::Fireflies => 1.0,
            Self::Blur | Self::Wave | Self::Blocks => 0.1,
            Self::Heat => 0.06,
            Self::Snow => 0.3,
        }
    }

    /// Em que a versão daqui difere do shader. `None` = a mesma conta.
    pub fn gap(self) -> Option<&'static str> {
        match self {
            Self::Split => Some("separação só na horizontal, sem a distorção de almofada"),
            Self::Lines => Some("só as linhas de varredura, sem a curva do tubo"),
            Self::Vignette => Some("bordas em degradê reto"),
            Self::Green => Some("tons de verde sem o pontilhado"),
            Self::Snow => Some("flocos em outros lugares, foco fixo"),
            Self::Fireflies => Some("na frente dos personagens, em outras rotas"),
            Self::Gray | Self::Blur | Self::Heat | Self::Wave | Self::Blocks => None,
        }
    }

    /// Quanto o tempo dele anda e que variante ele é, pelas variáveis do shader. `rate`: segundos de `iTime` por segundo.
    pub fn pace_of(self, name: &str, read: &dyn Fn(&str) -> Option<f64>, rate: f64) -> FxPace {
        let (speed, kind) = match self {
            Self::Heat => (rate * 2.75 * read("vel").unwrap_or(1.0), 0.0),
            Self::Wave => (rate * 2.5, read("v_comp").unwrap_or(30.0)),
            // `ENABLE_MODE` 0: um modo por segundo, em roda.
            Self::Blocks => (rate, if read("ENABLE_MODE").unwrap_or(0.0) == 0.0 { 6.0 } else { read("MODE").unwrap_or(1.0) }),
            Self::Snow => (rate.abs() * read("SPEED").unwrap_or(1.5), read("WIDTH").unwrap_or(0.8) * 50.0),
            Self::Fireflies => (rate, if name.ends_with('1') { 2.0 } else { 1.0 }),
            _ => (1.0, 0.0),
        };
        FxPace { speed: if speed.is_finite() { speed.clamp(-60.0, 60.0) as f32 } else { 0.0 }, kind: kind.clamp(0.0, 255.0) as u8 }
    }

    /// A força que as variáveis de um shader do mod lhe dão. `read(nome)`: o valor que o script pôs; `source`: o texto dele, que só
    /// é pedido quando o sentido do número depende da conta que ele faz.
    pub fn strength_of(self, read: &dyn Fn(&str) -> Option<f64>, source: &dyn Fn() -> Option<String>) -> f32 {
        let first = |names: &[&str]| names.iter().find_map(|n| read(n));
        let k = match self {
            // `(sin(iTime * 0.8) + 1) / 2 * amount`: a separação que o `aberration` dos mods calcula.
            Self::Split => match (read("iTime"), first(&["amount", "strength", "intensity"])) {
                (Some(t), Some(a)) => ((t * 0.8).sin() + 1.0) / 2.0 * a * 0.3,
                (None, Some(a)) => a * 0.3,
                _ => 0.0,
            },
            Self::Gray => match first(&["desaturationAmount", "amount", "strength", "intensity"]) {
                // `mix(cinza, cor, x)`: em 1 a imagem fica como é.
                Some(v) if source().is_some_and(|s| s.replace(' ', "").contains("mix(vec3(dot(")) => 1.0 - v,
                Some(v) => v,
                None => 0.0,
            },
            Self::Green => first(&["interpolation", "amount", "strength"]).unwrap_or(1.0),
            // O shader ligado escurece a tela mesmo com o raio em zero.
            Self::Blur => (read("Size").or_else(|| read("Strength")).unwrap_or(0.0) / 64.0).max(0.005),
            Self::Heat => (read("intensity").unwrap_or(0.0) / 16.0).max(0.005),
            Self::Wave => read("intensity").unwrap_or(0.0).abs(),
            Self::Blocks => read("GLITCH_THR").unwrap_or(0.06) / 0.25,
            Self::Snow => read("LAYERS").unwrap_or(0.0) / 64.0,
            Self::Fireflies => 1.0,
            Self::Lines | Self::Vignette => first(&["strength", "intensity", "amount"]).unwrap_or_else(|| f64::from(self.at_rest())),
        };
        if k.is_finite() { k.clamp(0.0, 1.0) as f32 } else { 0.0 }
    }

    /// [`render_at`](Self::render_at), parado no começo.
    pub fn render(self, out: &mut RenderList, strength: f32) {
        self.render_at(out, strength, 0.0, 0);
    }

    /// Desenha por cima do que já está na lista, com a câmera da tela. `strength`: 0 (nada) a 1. `t`: o tempo do efeito, em segundos
    /// (radianos nos que ondulam). `kind`: em [`Self::Wave`], quantas ondas cabem na tela; em [`Self::Blocks`], o modo do shader (6 =
    /// todos, um por segundo); em [`Self::Snow`], a largura do balanço; em [`Self::Fireflies`], os pequenos (1), os grandes (2) ou
    /// ambos (3).
    pub fn render_at(self, out: &mut RenderList, strength: f32, t: f32, kind: u8) {
        let k = if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 0.0 };
        if k < 0.004 {
            return;
        }
        let [w, h] = out.logical();
        let t = if t.is_finite() { t } else { 0.0 };
        // Os números vão na cor, um byte cada, e o tempo em dois.
        let mut effect = |f: BlendFn, wide: u32, b: u32, a: u32| {
            let color = (wide & 0xFFFF) << 16 | b.min(255) << 8 | a.min(255);
            out.quad(TexId::WHITE, [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]], [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], [color; 4], Blend::Backdrop(f));
        };
        let turn = (t.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU * 65536.0) as u32;
        let cents = (t.rem_euclid(655.0) * 100.0) as u32;
        let byte = (k * 255.0).round() as u32;
        match self {
            Self::Blur => effect(BlendFn::Blur, byte << 8, 0, 255),
            Self::Heat => effect(BlendFn::Heat, turn, byte, 255),
            Self::Wave => effect(BlendFn::Wave, turn, byte, u32::from(kind.max(1))),
            Self::Blocks => {
                let mode = if kind >= 6 { (t.rem_euclid(6.0)) as u32 } else { u32::from(kind) };
                if mode > 0 {
                    effect(BlendFn::Blocks, (t.rem_euclid(4000.0) * 15.0) as u32, byte, mode);
                }
            }
            Self::Snow => effect(BlendFn::Snow, cents, (k * 64.0).round() as u32, u32::from(kind.max(1))),
            Self::Fireflies => effect(BlendFn::Fireflies, cents, byte, u32::from(if kind == 0 { 1 } else { kind })),
            // `strength` do AngelShader: 0,325 separa uns 2% da tela.
            Self::Split => crate::color_adjust::draw_split(out, k * 0.06),
            Self::Gray => ColorAdjust { saturation: -100.0 * k, ..Default::default() }.draw_filter(out),
            Self::Green => {
                ColorAdjust { saturation: -100.0 * k, ..Default::default() }.draw_filter(out);
                // Multiplica pelo verde claro da tela dele, que clareia aos poucos até o branco.
                let tint = [224.0, 248.0, 208.0].map(|c: f32| (255.0 + (c * [0.62, 0.8, 0.55][usize::from(c < 230.0) + usize::from(c < 210.0)] - 255.0) * k) as u8);
                let color = u32::from_be_bytes([tint[0], tint[1], tint[2], 255]);
                out.quad(TexId::WHITE, [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]], [[0.0; 2]; 4], [color; 4], Blend::Multiply);
            }
            Self::Lines => {
                const STEP: usize = 4;
                let color = (k * 90.0) as u32;
                for y in (0..h as usize).step_by(STEP) {
                    out.rect(0.0, y as f32, w, STEP as f32 / 2.0, color);
                }
            }
            Self::Vignette => {
                let (dark, reach) = ((k * 200.0) as u32, [w * 0.22, h * 0.3]);
                let mut side = |pos: [[f32; 2]; 4], color: [u32; 4]| out.quad(TexId::WHITE, pos, [[0.0; 2]; 4], color, Blend::Alpha);
                side([[0.0, 0.0], [reach[0], 0.0], [reach[0], h], [0.0, h]], [dark, 0, 0, dark]);
                side([[w - reach[0], 0.0], [w, 0.0], [w, h], [w - reach[0], h]], [0, dark, dark, 0]);
                side([[0.0, 0.0], [w, 0.0], [w, reach[1]], [0.0, reach[1]]], [dark, dark, 0, 0]);
                side([[0.0, h - reach[1]], [w, h - reach[1]], [w, h], [0.0, h]], [0, 0, dark, dark]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_shaders_lead_to_an_effect_or_to_nothing() {
        for (name, want) in [
            ("AngelShader", Some(ScreenFx::Split)),
            ("shaders/ChromaticAberration", Some(ScreenFx::Split)),
            ("VCRDistortionShader", Some(ScreenFx::Lines)),
            ("Old TV", Some(ScreenFx::Lines)),
            ("Vignette", Some(ScreenFx::Vignette)),
            ("YCBUEndingShader", None),
            ("heatwave", Some(ScreenFx::Heat)),
            ("heatwave1", Some(ScreenFx::Wave)),
            ("glitch", Some(ScreenFx::Split)),
            ("glitch1", Some(ScreenFx::Blocks)),
            ("missingno", Some(ScreenFx::Blocks)),
            ("lightBlur", Some(ScreenFx::Blur)),
            ("snow", Some(ScreenFx::Snow)),
            ("fireflies1", Some(ScreenFx::Fireflies)),
            ("", None),
        ] {
            assert_eq!(ScreenFx::of_shader(name), want, "{name}");
        }
    }

    #[test]
    fn a_sprite_effect_survives_the_trip_to_the_shader() {
        let read = |values: &'static [(&'static str, f64)]| move |k: &str| values.iter().find(|v| v.0 == k).map(|v| v.1);
        let of = |name: &str, values, rate| SpriteFx::of_shader(name, &read(values), &|| None, rate);
        // `glitch1`: a chance, os blocos e o modo do script; o tempo anda em quinze avos.
        let blocks = of("glitch1", &[("ENABLE_MODE", 1.0), ("MODE", 1.0), ("GLITCH_THR", 0.08), ("GLITCH_RECT_DIVISION", 20.0)], 1.0).expect("blocos");
        let (kind, [seed, thr, look, cells]) = SpriteFx::unpack(blocks.pack(2.0).expect("ligado"));
        assert_eq!((kind, seed, look, cells), (3, 2.0, 1.0, 20.0));
        assert!((thr - 0.08).abs() < 0.001);
        // Uma chance minúscula ainda é uma chance; zero é o sprite como ele é.
        let rare = SpriteFx { force: 0.00001, ..blocks }.pack(0.0).expect("raro");
        assert!((SpriteFx::unpack(rare).1[1] - 0.00001).abs() < 0.000_005);
        assert_eq!(SpriteFx { force: 0.0, ..blocks }.pack(1.0), None);
        // Todos os modos em roda: o primeiro segundo não faz nada.
        let wheel = SpriteFx { pace: FxPace { speed: 1.0, kind: 6 }, ..blocks };
        assert_eq!((wheel.pack(0.5), SpriteFx::unpack(wheel.pack(3.5).unwrap()).1[2]), (None, 3.0));
        let wave = of("heatwave1", &[("intensity", 3.0), ("v_comp", 5.0)], 0.15).expect("onda");
        assert!((wave.pace.speed - 0.375).abs() < 1e-6);
        let (kind, [force, phase, waves, _]) = SpriteFx::unpack(wave.pack(1.0).unwrap());
        assert!(kind == 1 && (force - 3.0).abs() < 0.01 && (phase - 1.0).abs() < 0.01 && waves == 5.0);
        // `mix(cinza, cor, x)`: em 1, a imagem fica como é.
        let gray = |v: &'static [(&'static str, f64)]| SpriteFx::of_shader("desaturation", &read(v), &|| Some("mix(vec3(dot(a, b)), c, x)".into()), 0.0).unwrap();
        assert_eq!((gray(&[("desaturationAmount", 1.0)]).pack(0.0), gray(&[("desaturationAmount", 0.0)]).pack(0.0)), (None, Some(1023)));
        // O que só existe na tela inteira, e o desconhecido, não servem para um sprite.
        assert!(of("snow", &[], 0.0).is_none() && of("naoexiste", &[], 0.0).is_none());
        for fx in ScreenFx::ALL {
            let odd = SpriteFx { fx, force: f32::NAN, pace: FxPace { speed: f32::NAN, kind: 255 }, cells: 255 };
            assert!(odd.pack(f32::INFINITY).is_none_or(|p| p < u32::MAX));
            assert!(SpriteFx { force: 9e9, ..odd }.pack(-1.0).is_none_or(|p| p < u32::MAX));
        }
    }

    #[test]
    fn no_strength_draws_nothing_and_the_rest_stays_on_the_screen() {
        for fx in ScreenFx::ALL {
            let mut out = RenderList::default();
            for nothing in [0.0, -1.0, f32::NAN] {
                fx.render(&mut out, nothing);
            }
            assert!(out.is_empty());
            fx.render_at(&mut out, 9.0, 1.3, 2);
            assert!(!out.is_empty() && out.len() <= 180);
            for c in out.cmds() {
                let crate::gfx::RenderCmd::Quad { pos, .. } = c else { panic!("só quads") };
                assert!(pos.iter().all(|p| (0.0..=1280.0).contains(&p[0]) && (0.0..=720.0).contains(&p[1])), "{fx:?}");
            }
        }
    }
}
