//! Base para os shaders de tela dos mods. O jogo não roda GLSL de terceiros (nem no macroquad nem no wgpu): cada efeito conhecido é
//! refeito com geometria e com as misturas que os dois backends têm ([`BlendFn`]). Um nome que não está aqui é um `WARN`, e a música
//! segue sem ele; o que só se aproxima do original diz em quê ([`ScreenFx::gap`]).
//!
//! Nos scripts: `setSpriteShader('camGame', 'angel')`, `setShaderFloat('camGame', 'strength', 0.3)` e, extensão da engine,
//! `setShaderFloat('camGame', 'strength', 0, 0.5)` para chegar ao valor em meio segundo.

use crate::color_adjust::ColorAdjust;
use crate::gfx::{Blend, BlendFn, FxRows, RenderList, TexId, FX_ROWS};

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
    /// A imagem em quadrados grandes.
    Pixels,
}

/// Como um efeito anda: segundos dele por segundo da música, e a variante (cada um diz o que ela é em [`ScreenFx::render_at`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxPace {
    pub speed: f32,
    pub kind: u8,
    /// [`ScreenFx::Snow`]: a distância entre as camadas de flocos, e quantos segundos do shader passam por segundo do efeito (o foco
    /// vai e volta com ele). [`ScreenFx::Lines`]: a curva do tubo, 0 a 1. Nos outros, zero.
    pub extra: [f32; 2],
    /// [`ScreenFx::Snow`] e [`ScreenFx::Fireflies`]: o tempo do efeito quando a música está no zero. As partículas saem dele e do relógio da
    /// música, e por isso caem no mesmo ponto em toda partida, também depois de recomeçar.
    pub base: f32,
    /// O sorteio dos flocos do shader do mod. `None` = o daqui.
    pub seeds: Option<SnowSeeds>,
    /// [`ScreenFx::Fireflies`]: o pano em que eles voam, em pontos da tela: `[x, y, largura, altura]`. Com largura zero, é a tela.
    pub area: [f32; 4],
}

impl FxPace {
    pub const STILL: Self = Self { speed: 0.0, kind: 0, extra: [0.0; 2], base: 0.0, seeds: None, area: [0.0; 4] };

    /// O meio do caminho entre `self` e `to`: um tween da velocidade não faz os flocos saltarem.
    pub fn toward(self, to: Self, k: f32) -> Self {
        let mix = |a: f32, b: f32| if k >= 1.0 { b } else { a + (b - a) * k };
        Self { speed: mix(self.speed, to.speed), base: mix(self.base, to.base), ..to }
    }
}

/// Os números com que um shader de neve sorteia o lugar de cada floco: três colunas de uma matriz, a altura da primeira camada, o
/// numerador e o passo do balanço. São do mod e ficam no arquivo dele: aqui só se leem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnowSeeds {
    pub matrix: [[f32; 3]; 3],
    pub layer: f32,
    pub over: f32,
    pub sway: f32,
}

impl SnowSeeds {
    /// `None` = o texto não tem todos eles.
    fn read(code: &str) -> Option<Self> {
        let flat: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        // O número logo depois de `mark`.
        let after = |mark: &str| {
            let rest = &flat[flat.find(mark)? + mark.len()..];
            let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
            rest[..end].parse::<f32>().ok().filter(|v| v.is_finite())
        };
        let list = flat.split_once("=mat3(")?.1.split_once(')')?.0;
        let all: Vec<f32> = list.split(',').map_while(|n| n.parse().ok()).filter(|v: &f32| v.is_finite()).collect();
        let [a, b, c, d, e, f, g, h, i] = all[..] else { return None };
        // `(numerador + m) / fract(...)`: o número vem antes da marca.
        let head = &flat[..flat.find("+m)/fract(")?];
        let over = head.rsplit('(').next()?.parse::<f32>().ok().filter(|v| v.is_finite())?;
        Some(Self { matrix: [[a, b, c], [d, e, f], [g, h, i]], layer: after("vec3(floor(q),")?, over, sway: after("mod(fi*")? })
    }
}

/// O que o texto de um shader do mod diz sobre a conta que ele faz. Lido uma vez por shader: a montagem de uma música pergunta isto dezenas
/// de milhares de vezes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ShaderTraits {
    /// Puxa as cores para o meio com uma almofada.
    pincushion: bool,
    /// Escolhe em xadrez entre dois tons.
    dithers: bool,
    /// `mix(cinza, cor, x)`: em 1 a imagem fica como é.
    toward_color: bool,
    /// Entorta a imagem como o vidro de um tubo.
    bends: bool,
    seeds: Option<SnowSeeds>,
}

impl ShaderTraits {
    pub fn read(text: Option<&str>) -> Self {
        let Some(text) = text else { return Self::default() };
        // Sem os comentários de linha.
        let code = text.lines().map(|l| l.split("//").next().unwrap_or_default()).collect::<Vec<_>>().join("\n");
        let low = code.to_lowercase();
        let flat = low.replace(char::is_whitespace, "");
        Self {
            pincushion: low.contains("pincushion"),
            dithers: low.contains("bayer") || low.lines().any(|l| l.contains("dither(") && !l.trim_start().starts_with("bool")),
            toward_color: text.replace(' ', "").contains("mix(vec3(dot("),
            bends: ["curvature", "barrel", "eyefish", "fisheye", "crtcurve", "pow(abs(uv.y/", "pow(abs(uv.x/"].iter().any(|w| flat.contains(w)),
            seeds: SnowSeeds::read(&code),
        }
    }
}

/// O que `data/gimmicks.json` diz de um shader do mod (`shaders`), por cima do que se lê no texto dele.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ShaderRule {
    /// Mistura os dois tons mais perto em xadrez, em vez de escolher um.
    pub dither: Option<bool>,
    /// Um monitor antigo: quanto a imagem se curva como o vidro de um tubo, 0 a 1. Sem isto, vale o que o shader do mod faz.
    pub curve: Option<f32>,
    /// Vaga-lumes: na frente ou atrás dos personagens. Sem isto, vale o lugar do sprite que os tem.
    pub layer: Option<FxLayer>,
}

/// Em que altura da cena um efeito de luz fica.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FxLayer {
    Behind,
    Front,
}

/// Um shader do mod: o nome, o que o texto dele diz e a regra do mod.
#[derive(Clone, Copy)]
pub struct ShaderText<'a> {
    pub name: &'a str,
    pub traits: ShaderTraits,
    pub rule: Option<&'a ShaderRule>,
}

impl ShaderText<'_> {
    /// Escolhe em xadrez entre dois tons? A regra do mod vence; sem ela, só se o texto faz isso mesmo (fora de um comentário).
    fn dithers(&self) -> bool {
        self.rule.and_then(|r| r.dither).unwrap_or(self.traits.dithers)
    }

    /// A curva do tubo, 0 a 1.
    fn curve(&self) -> f32 {
        let own = if self.traits.bends { TUBE_CURVE } else { 0.0 };
        self.rule.and_then(|r| r.curve).filter(|c| c.is_finite()).unwrap_or(own).clamp(0.0, 1.0)
    }
}

impl Default for FxPace {
    fn default() -> Self {
        Self { speed: 1.0, ..Self::STILL }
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
    /// Só onde há peças do HUD (`camHUD` sozinha): o cenário entre elas fica como é.
    Hud,
    /// O cenário, por baixo dos personagens.
    Behind,
}

impl Cover {
    pub const COUNT: usize = 4;
    pub const ALL: [Self; Self::COUNT] = [Self::World, Self::All, Self::Hud, Self::Behind];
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
    pub const NONE: Self = Self { fx: ScreenFx::Gray, force: 0.0, pace: FxPace::STILL, cells: 0 };

    /// O shader `name` com os valores que o script lhe deu. `None` = não há equivalente para um sprite só.
    pub fn of_shader(text: &ShaderText, read: &dyn Fn(&str) -> Option<f64>, rate: f64) -> Option<Self> {
        let fx = ScreenFx::of_shader(text.name)?;
        let force = match fx {
            ScreenFx::Wave => read("intensity").unwrap_or(0.0).abs().min(4.0) as f32,
            ScreenFx::Blocks => read("GLITCH_THR").unwrap_or(0.0).clamp(0.0, 0.25) as f32,
            ScreenFx::Gray | ScreenFx::Split => fx.strength_of(read, &text.traits),
            _ => return None,
        };
        let cells = read("GLITCH_RECT_DIVISION").unwrap_or(10.0).clamp(1.0, 63.0) as u8;
        Some(Self { fx, force: if force.is_finite() { force } else { 0.0 }, pace: fx.pace_of(text, read, rate), cells })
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
            // Com almofada, a força inteira; o bit 16 diz qual é.
            ScreenFx::Split if self.pace.kind == PINCUSHION => Some(part(force, 65_535)).filter(|v| *v > 0).map(|v| 2 << 30 | 1 << 16 | v),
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
            2 if part(16, 1) > 0.0 => [part(0, 65_535) / 65_535.0, 1.0, 0.0, 0.0],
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

/// Variante de [`ScreenFx::Split`]: cada cor é puxada para o meio por uma almofada de força diferente.
pub const PINCUSHION: u8 = 1;
/// Variante de [`ScreenFx::Blur`]: sem escurecer, como o filtro do OpenFL.
pub const CLEAR: u8 = 1;
/// Variante de [`ScreenFx::Green`]: com pontilhado.
pub const DITHER: u8 = 1;
/// A curva de um shader que entorta a imagem sem dizer quanto.
const TUBE_CURVE: f32 = 0.5;

/// O `pixelSize` de [`ScreenFx::Pixels`] em força 1: quadrados de uns 20 pontos da tela.
const PIXELS_MAX: f64 = 8.0;
/// O modo de [`BlendFn::Blocks`] que faz os quadrados.
const PIXELS_MODE: u32 = 200;

/// Um efeito na tela inteira, com os números dele na cor.
fn over_all(out: &mut RenderList, f: BlendFn, color: u32) {
    let [w, h] = out.logical();
    out.quad(TexId::WHITE, [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]], [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], [color; 4], Blend::Backdrop(f));
}

/// O mesmo, para quem precisa de mais números do que cabem na cor: ela só diz em que lugar da lista eles estão.
fn with_rows(out: &mut RenderList, f: BlendFn, rows: FxRows) {
    if let Some(i) = out.fx_rows(rows) {
        over_all(out, f, u32::from(i) << 24 | 0xFF);
    }
}

impl ScreenFx {
    pub const COUNT: usize = 12;
    pub const ALL: [Self; Self::COUNT] = [Self::Split, Self::Lines, Self::Vignette, Self::Gray, Self::Green, Self::Blur, Self::Heat, Self::Wave, Self::Blocks, Self::Snow, Self::Fireflies, Self::Pixels];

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
        } else if low == "pixel" || has(&["pixelate", "mosaic"]) {
            Some(Self::Pixels)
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
            Self::Pixels => 0.0,
            Self::Snow => 0.3,
        }
    }

    /// Em que a versão daqui difere do shader, na variante `kind`. `None` = a mesma conta.
    pub fn gap(self, pace: &FxPace) -> Option<&'static str> {
        let kind = pace.kind;
        match self {
            Self::Split if kind == PINCUSHION => None,
            Self::Split => Some("separação só na horizontal"),
            Self::Lines => Some(if pace.extra[0] > 0.0 { "linhas de varredura e a curva do tubo" } else { "só as linhas de varredura" }),
            Self::Vignette => Some("bordas em degradê reto"),
            Self::Snow if pace.seeds.is_none() => Some("flocos em outros lugares, nas mesmas rotas"),
            Self::Snow | Self::Fireflies | Self::Green | Self::Gray | Self::Blur | Self::Heat | Self::Wave | Self::Blocks | Self::Pixels => None,
        }
    }

    /// Quanto o tempo dele anda e que variante ele é, pelo texto e pelas variáveis do shader. `rate`: segundos de `iTime` por segundo.
    pub fn pace_of(self, text: &ShaderText, read: &dyn Fn(&str) -> Option<f64>, rate: f64) -> FxPace {
        let mut extra = [0.0; 2];
        let (speed, kind) = match self {
            Self::Split => (1.0, if text.traits.pincushion { f64::from(PINCUSHION) } else { 0.0 }),
            Self::Green => (1.0, if text.dithers() { f64::from(DITHER) } else { 0.0 }),
            Self::Blur => (1.0, if read("blurX").is_some() { f64::from(CLEAR) } else { 0.0 }),
            Self::Heat => (rate * 2.75 * read("vel").unwrap_or(1.0), 0.0),
            Self::Wave => (rate * 2.5, read("v_comp").unwrap_or(30.0)),
            // `ENABLE_MODE` 0: um modo por segundo, em roda.
            Self::Blocks => (rate, if read("ENABLE_MODE").unwrap_or(0.0) == 0.0 { 6.0 } else { read("MODE").unwrap_or(1.0) }),
            Self::Snow => {
                let fall = read("SPEED").unwrap_or(1.5);
                let depth = read("DEPTH").filter(|d| d.is_finite()).unwrap_or(0.6).clamp(0.0, 2.5) as f32;
                extra = [depth, if fall.is_finite() && fall.abs() > 0.01 { (-1.0 / fall) as f32 } else { 0.0 }];
                (-rate * fall, read("WIDTH").unwrap_or(0.8) * 50.0)
            }
            Self::Lines => {
                extra[0] = text.curve();
                (1.0, 0.0)
            }
            Self::Fireflies => (rate, if text.name.ends_with('1') { 2.0 } else { 1.0 }),
            _ => (1.0, 0.0),
        };
        FxPace { speed: if speed.is_finite() { speed.clamp(-60.0, 60.0) as f32 } else { 0.0 }, kind: kind.clamp(0.0, 255.0) as u8, extra, seeds: text.traits.seeds.filter(|_| self == Self::Snow), ..FxPace::STILL }
    }

    /// A posição sai do relógio da música, e não de quantos quadros já passaram?
    pub fn on_the_clock(self) -> bool {
        matches!(self, Self::Snow | Self::Fireflies)
    }

    /// A força que as variáveis de um shader do mod lhe dão. `read(nome)`: o valor que o script pôs; `traits`: o que o texto dele faz com o
    /// número.
    pub fn strength_of(self, read: &dyn Fn(&str) -> Option<f64>, traits: &ShaderTraits) -> f32 {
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
                Some(v) if traits.toward_color => 1.0 - v,
                Some(v) => v,
                None => 0.0,
            },
            Self::Green => first(&["interpolation", "amount", "strength"]).unwrap_or(1.0),
            // O filtro do OpenFL: em zero a imagem fica como é.
            Self::Blur if read("blurX").is_some() => read("blurX").unwrap_or(0.0).max(read("blurY").unwrap_or(0.0)) / 64.0,
            // O shader ligado escurece a tela mesmo com o raio em zero.
            Self::Blur => (read("Size").or_else(|| read("Strength")).unwrap_or(0.0) / 64.0).max(0.005),
            Self::Heat => (read("intensity").unwrap_or(0.0) / 16.0).max(0.005),
            Self::Wave => read("intensity").unwrap_or(0.0).abs(),
            Self::Blocks => read("GLITCH_THR").unwrap_or(0.06) / 0.25,
            Self::Snow => read("LAYERS").unwrap_or(0.0) / 64.0,
            Self::Fireflies => 1.0,
            Self::Pixels => first(&["pixelSize", "size", "amount"]).unwrap_or(0.0) / PIXELS_MAX,
            Self::Lines | Self::Vignette => first(&["strength", "intensity", "amount"]).unwrap_or_else(|| f64::from(self.at_rest())),
        };
        if k.is_finite() { k.clamp(0.0, 1.0) as f32 } else { 0.0 }
    }

    /// [`render_at`](Self::render_at), parado no começo.
    pub fn render(self, out: &mut RenderList, strength: f32) {
        self.render_at(out, strength, 0.0, FxPace::STILL);
    }

    /// Desenha por cima do que já está na lista, com a câmera da tela. `strength`: 0 (nada) a 1. `t`: o tempo do efeito, em segundos
    /// (radianos nos que ondulam). `pace.kind`: em [`Self::Wave`], quantas ondas cabem na tela; em [`Self::Blocks`], o modo do shader (6 =
    /// todos, um por segundo); em [`Self::Snow`], a largura do balanço (cinquenta avos); em [`Self::Fireflies`], os pequenos (1), os grandes (2) ou
    /// ambos (3).
    ///
    /// Se a placa recusou os shaders destes efeitos ([`crate::gfx::screen_fx_ok`]), a separação de cores e o Game Boy caem numa conta
    /// mais simples, e os outros não aparecem.
    pub fn render_at(self, out: &mut RenderList, strength: f32, t: f32, pace: FxPace) {
        let kind = pace.kind;
        let k = if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 0.0 };
        if k < 0.004 {
            return;
        }
        let [w, h] = out.logical();
        let t = if t.is_finite() { t } else { 0.0 };
        // Os números vão na cor, um byte cada, e o tempo em dois.
        let full = crate::gfx::screen_fx_ok();
        let mut effect = |f: BlendFn, wide: u32, b: u32, a: u32| {
            if full {
                over_all(out, f, (wide & 0xFFFF) << 16 | b.min(255) << 8 | a.min(255));
            }
        };
        let turn = (t.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU * 65536.0) as u32;
        let byte = (k * 255.0).round() as u32;
        match self {
            Self::Blur => effect(BlendFn::Blur, byte << 8, u32::from(kind == CLEAR), 255),
            Self::Heat => effect(BlendFn::Heat, turn, byte, 255),
            Self::Wave => effect(BlendFn::Wave, turn, byte, u32::from(kind.max(1))),
            Self::Blocks => {
                let mode = if kind >= 6 { (t.rem_euclid(6.0)) as u32 } else { u32::from(kind) };
                if mode > 0 {
                    effect(BlendFn::Blocks, (t.rem_euclid(4000.0) * 15.0) as u32, byte, mode);
                }
            }
            // Menos de um ponto por quadrado não muda nada.
            Self::Pixels if f64::from(k) * PIXELS_MAX * 2.56 > 1.0 => effect(BlendFn::Blocks, (k * 65535.0).round() as u32, 0, PIXELS_MODE),
            Self::Pixels => {}
            Self::Snow if full => {
                // O foco passeia pelas camadas, como no shader.
                let focus = 5.0 * (t * pace.extra[1] * 0.1).sin();
                let mut rows = [[0.0; 4]; FX_ROWS];
                rows[0] = [t, focus, pace.extra[0].clamp(0.0, 2.5), f32::from(kind.max(1)) / 50.0];
                rows[1] = [(k * 64.0).round(), 0.0, 0.0, 0.0];
                if let Some(s) = pace.seeds {
                    rows[1][1] = 1.0;
                    for (row, (m, last)) in rows[2..].iter_mut().zip(s.matrix.into_iter().zip([s.layer, s.over, s.sway])) {
                        *row = [m[0], m[1], m[2], last];
                    }
                }
                with_rows(out, BlendFn::Snow, rows);
            }
            Self::Fireflies if full => {
                let mut rows = [[0.0; 4]; FX_ROWS];
                rows[0] = [t, k, f32::from(if kind == 0 { 1 } else { kind }), 0.0];
                let [x, y, aw, ah] = pace.area;
                let area = if aw > 1.0 && ah > 1.0 && pace.area.iter().all(|v| v.is_finite()) { [x / w, y / h, aw / w, ah / h] } else { [0.0, 0.0, 1.0, 1.0] };
                rows[1] = area;
                rows[2][0] = area[2] * w / (area[3] * h);
                with_rows(out, BlendFn::Fireflies, rows);
            }
            Self::Snow | Self::Fireflies => {}
            Self::Split if kind == PINCUSHION && full => effect(BlendFn::Pincushion, (k * 65535.0).round() as u32, 0, 255),
            // `strength` do AngelShader: 0,325 separa uns 2% da tela.
            Self::Split => crate::color_adjust::draw_split(out, k * 0.06),
            Self::Gray => ColorAdjust { saturation: -100.0 * k, ..Default::default() }.draw_filter(out),
            Self::Green if full => effect(BlendFn::GameBoy, (k * 65535.0).round() as u32, u32::from(kind == DITHER), 255),
            Self::Green => {
                ColorAdjust { saturation: -100.0 * k, ..Default::default() }.draw_filter(out);
                // Multiplica pelo verde claro da tela dele, que clareia aos poucos até o branco.
                let tint = [224.0, 248.0, 208.0].map(|c: f32| (255.0 + (c * [0.62, 0.8, 0.55][usize::from(c < 230.0) + usize::from(c < 210.0)] - 255.0) * k) as u8);
                let color = u32::from_be_bytes([tint[0], tint[1], tint[2], 255]);
                out.quad(TexId::WHITE, [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]], [[0.0; 2]; 4], [color; 4], Blend::Multiply);
            }
            // A curva leva as linhas junto: elas são do vidro.
            Self::Lines if full && pace.extra[0] > 0.0 => {
                let mut rows = [[0.0; 4]; FX_ROWS];
                rows[0] = [pace.extra[0].min(1.0) * 0.06, k * 90.0 / 255.0, 0.0, 0.0];
                with_rows(out, BlendFn::Tube, rows);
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
            ("pixel", Some(ScreenFx::Pixels)),
            ("pixelStageShader", None),
            ("", None),
        ] {
            assert_eq!(ScreenFx::of_shader(name), want, "{name}");
        }
    }

    #[test]
    fn a_sprite_effect_survives_the_trip_to_the_shader() {
        let read = |values: &'static [(&'static str, f64)]| move |k: &str| values.iter().find(|v| v.0 == k).map(|v| v.1);
        let text = |name: &'static str, source: Option<&str>| ShaderText { name, traits: ShaderTraits::read(source), rule: None };
        let of = |name: &'static str, values, rate| SpriteFx::of_shader(&text(name, None), &read(values), rate);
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
        let wheel = SpriteFx { pace: FxPace { speed: 1.0, kind: 6, ..FxPace::STILL }, ..blocks };
        assert_eq!((wheel.pack(0.5), SpriteFx::unpack(wheel.pack(3.5).unwrap()).1[2]), (None, 3.0));
        let wave = of("heatwave1", &[("intensity", 3.0), ("v_comp", 5.0)], 0.15).expect("onda");
        assert!((wave.pace.speed - 0.375).abs() < 1e-6);
        let (kind, [force, phase, waves, _]) = SpriteFx::unpack(wave.pack(1.0).unwrap());
        assert!(kind == 1 && (force - 3.0).abs() < 0.01 && (phase - 1.0).abs() < 0.01 && waves == 5.0);
        // `mix(cinza, cor, x)`: em 1, a imagem fica como é.
        let gray = |v: &'static [(&'static str, f64)]| SpriteFx::of_shader(&text("desaturation", Some("mix(vec3(dot(a, b)), c, x)")), &read(v), 0.0).unwrap();
        assert_eq!((gray(&[("desaturationAmount", 1.0)]).pack(0.0), gray(&[("desaturationAmount", 0.0)]).pack(0.0)), (None, Some(1023)));
        // A almofada leva a força inteira, e não se confunde com a separação reta.
        let split = |source| SpriteFx::of_shader(&text("aberration", source), &read(&[("amount", 2.0)]), 0.0).unwrap();
        let (flat, bent) = (split(None), split(Some("vec2 PincushionDistortion(vec2 uv)")));
        assert_eq!((flat.pace.kind, bent.pace.kind), (0, PINCUSHION));
        let [k, on, ..] = SpriteFx::unpack(bent.pack(0.0).unwrap()).1;
        assert!((k - 0.6).abs() < 0.001 && on == 1.0);
        assert_eq!(SpriteFx::unpack(flat.pack(0.0).unwrap()).1[1], 0.0);
        // O que só existe na tela inteira, e o desconhecido, não servem para um sprite.
        assert!(of("snow", &[], 0.0).is_none() && of("naoexiste", &[], 0.0).is_none());
        for fx in ScreenFx::ALL {
            let odd = SpriteFx { fx, force: f32::NAN, pace: FxPace { speed: f32::NAN, kind: 255, extra: [f32::NAN; 2], ..FxPace::STILL }, cells: 255 };
            assert!(odd.pack(f32::INFINITY).is_none_or(|p| p < u32::MAX));
            assert!(SpriteFx { force: 9e9, ..odd }.pack(-1.0).is_none_or(|p| p < u32::MAX));
        }
    }

    #[test]
    fn the_dots_of_a_game_boy_come_from_the_shader_or_from_the_mod_rule() {
        let green = |source: Option<&str>, rule: Option<&ShaderRule>| ScreenFx::Green.pace_of(&ShaderText { name: "gameboy", traits: ShaderTraits::read(source), rule }, &|_| None, 0.0).kind;
        // A função existe, mas a chamada está comentada: aquele shader só escolhe o tom mais perto.
        let off = Some("bool needs_dither(vec3 c) { return true; }\n//if (needs_dither(c)) {}\n");
        let on = Some("bool needs_dither(vec3 c) { return true; }\nif (needs_dither(c)) {}\n");
        assert_eq!((green(off, None), green(on, None), green(None, None)), (0, DITHER, 0));
        let rule = |d| ShaderRule { dither: Some(d), ..ShaderRule::default() };
        assert_eq!((green(off, Some(&rule(true))), green(on, Some(&rule(false)))), (DITHER, 0));
        assert_eq!(green(on, Some(&ShaderRule::default())), DITHER);
    }

    /// Um sorteio inventado, no formato de um shader de neve.
    const SNOW: &str = "const mat3 p = mat3(1.5,2.5,3.5,4.5,5.5,6.5,\n7.5,8.5,9.5); // mat3(0,0)\nq += vec2(q.y*(WIDTH*mod(fi*2.25,1.)-WIDTH*.5), 0.);\nvec3 n = vec3(floor(q),12.25+fi);\nvec3 mp = (77.5+m)/fract(p*m);";

    #[test]
    fn snow_falls_by_the_numbers_of_the_mod_shader() {
        let read = |k: &str| [("SPEED", 1.4), ("WIDTH", 0.8), ("DEPTH", 0.6)].iter().find(|v| v.0 == k).map(|v| v.1);
        let of = |source: Option<&str>| ScreenFx::Snow.pace_of(&ShaderText { name: "snow", traits: ShaderTraits::read(source), rule: None }, &read, -1.0);
        let pace = of(Some(SNOW));
        assert!((pace.speed - 1.4).abs() < 1e-6 && pace.kind == 40 && pace.extra[0] == 0.6 && (pace.extra[1] + 1.0 / 1.4).abs() < 1e-6);
        let seeds = SnowSeeds { matrix: [[1.5, 2.5, 3.5], [4.5, 5.5, 6.5], [7.5, 8.5, 9.5]], layer: 12.25, over: 77.5, sway: 2.25 };
        assert_eq!((pace.seeds, ScreenFx::Snow.gap(&pace)), (Some(seeds), None));
        // Falta um número: vale o sorteio daqui, e o log diz.
        let own = of(Some(&SNOW.replace("9.5", "")));
        assert!(own.seeds.is_none() && of(None).seeds.is_none() && ScreenFx::Snow.gap(&own).is_some());
        // Um quarto da volta do foco: o mais longe que ele vai.
        let mut out = RenderList::default();
        ScreenFx::Snow.render_at(&mut out, 10.0 / 64.0, 1.4 * 15.708, pace);
        let [rows] = out.fx_sets() else { panic!("um efeito") };
        assert!((rows[0][1] + 5.0).abs() < 1e-3, "{rows:?}");
        assert_eq!((rows[0][2], rows[0][3], rows[1], rows[2], rows[3], rows[4]), (0.6, 0.8, [10.0, 1.0, 0.0, 0.0], [1.5, 2.5, 3.5, 12.25], [4.5, 5.5, 6.5, 77.5], [7.5, 8.5, 9.5, 2.25]));
        // Sem velocidade, o foco fica parado no meio.
        let still = ScreenFx::Snow.pace_of(&ShaderText { name: "snow", traits: ShaderTraits::default(), rule: None }, &|_| Some(0.0), 1.0);
        assert_eq!(still.extra[1], 0.0);
    }

    #[test]
    fn a_tube_bends_only_when_the_shader_or_the_mod_says_so() {
        let curve = |source: Option<&str>, rule: Option<f32>| {
            let rule = ShaderRule { curve: rule, ..ShaderRule::default() };
            ScreenFx::Lines.pace_of(&ShaderText { name: "old", traits: ShaderTraits::read(source), rule: Some(&rule) }, &|_| None, 0.0)
        };
        let bent = "uv.x *= 1. + pow(abs(uv.y / 2.), 3.3);";
        assert_eq!([curve(Some("vec2 v = uv;"), None), curve(Some(bent), None), curve(None, Some(0.8)), curve(Some(bent), Some(0.0)), curve(None, Some(f32::NAN))].map(|p| p.extra[0]), [0.0, TUBE_CURVE, 0.8, 0.0, 0.0]);
        let draw = |p: FxPace| {
            let mut out = RenderList::default();
            ScreenFx::Lines.render_at(&mut out, 0.35, 0.0, p);
            (out.len(), out.fx_sets().len())
        };
        assert_eq!((draw(curve(None, Some(0.8))), draw(curve(None, None))), ((1, 1), (180, 0)), "com curva, as linhas vão no vidro");
    }

    #[test]
    fn fireflies_fly_over_their_cloth() {
        let mut out = RenderList::default();
        let area = [0.0, 0.0, 2560.0, 1440.0];
        ScreenFx::Fireflies.render_at(&mut out, 1.0, 2.0, FxPace { kind: 2, area, ..FxPace::default() });
        ScreenFx::Fireflies.render_at(&mut out, 1.0, 2.0, FxPace { kind: 1, ..FxPace::default() });
        ScreenFx::Fireflies.render_at(&mut out, 1.0, 2.0, FxPace { kind: 1, area: [0.0, 0.0, f32::NAN, 9.0], ..FxPace::default() });
        let sets = out.fx_sets();
        assert_eq!((sets.len(), sets[0][1], sets[1][1]), (2, [0.0, 0.0, 2.0, 2.0], [0.0, 0.0, 1.0, 1.0]));
        assert!((sets[0][2][0] - 16.0 / 9.0).abs() < 1e-5);
        // Nunca mais do que cabe: o que sobra não é desenhado com os números de outro.
        for i in 0..20 {
            ScreenFx::Fireflies.render_at(&mut out, 1.0, (i + 10) as f32, FxPace::default());
        }
        assert_eq!((out.fx_sets().len(), out.len()), (crate::gfx::FX_SETS, 3 + crate::gfx::FX_SETS - 2));
        out.begin([1280.0, 720.0]);
        assert!(out.fx_sets().is_empty());
    }

    #[test]
    fn no_strength_draws_nothing_and_the_rest_stays_on_the_screen() {
        for fx in ScreenFx::ALL {
            let mut out = RenderList::default();
            for nothing in [0.0, -1.0, f32::NAN] {
                fx.render(&mut out, nothing);
            }
            assert!(out.is_empty());
            fx.render_at(&mut out, 9.0, 1.3, FxPace { kind: 2, ..FxPace::default() });
            assert!(!out.is_empty() && out.len() <= 180);
            for c in out.cmds() {
                let crate::gfx::RenderCmd::Quad { pos, .. } = c else { panic!("só quads") };
                assert!(pos.iter().all(|p| (0.0..=1280.0).contains(&p[0]) && (0.0..=720.0).contains(&p[1])), "{fx:?}");
            }
        }
    }
}
