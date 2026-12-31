//! Cenário (stage): camadas com parallax, posições dos personagens e câmera.
//!
//! Formato: JSON de stage da **Psych Engine** (`stages/<nome>.json`) com um
//! campo extra `layers` (ou `objects`) para as imagens do cenário:
//!
//! ```json
//! { "defaultZoom": 0.9,
//!   "boyfriend": [770, 100], "girlfriend": [400, 130], "opponent": [100, 100],
//!   "hide_girlfriend": false,
//!   "camera_boyfriend": [0, 0], "camera_opponent": [0, 0], "camera_girlfriend": [0, 0],
//!   "camera_speed": 1,
//!   "layers": [
//!     { "image": "stageback", "x": -600, "y": -200, "scroll": [0.9, 0.9] },
//!     { "image": "stagefront", "x": -650, "y": 600, "scroll": [0.9, 0.9], "scale": [1.1, 1.1] },
//!     { "image": "stagecurtains", "x": -500, "y": -300, "scroll": [1.3, 1.3], "scale": [0.9, 0.9] }
//!   ] }
//! ```
//!
//! Também lê o formato do **FNF v0.8** (`data/stages/<nome>.json`): `props`
//! (imagens com `position`/`scale`/`scroll`/`zIndex`; props com
//! `animType: "animateatlas"` ou `"sparrow"` + `animations` são animados),
//! `characters`
//! (`bf`/`dad`/`gf` com a posição dos **pés**, `cameraOffsets`, `scroll`) e
//! `cameraZoom`. Props e personagens são desenhados juntos por `zIndex` ([`CharSlots`]): um prop pode ficar entre o
//! oponente e o jogador (o Papai Noel do `mallXmas`) ou entre a GF e os dois (a limusine). `scale`, `alpha`, `angle` e
//! `scroll` dos personagens também valem. Props com `danceEvery` dançam no ritmo; `isPixel` = sem suavização;
//! `animType: "packer"` lê o `.txt` do Flixel.
//!
//! `blend` (nomes do OpenFL: `add`, `multiply`, `overlay`, `hue`...) vale nos dois formatos. A posição é o canto
//! superior esquerdo da imagem **já escalada**: FNF e Psych chamam `updateHitbox()` depois do `scale`.
//! `scale` vale por eixo (`[x, y]`) e `angle` gira, em graus, em torno do centro dessa caixa.
//!
//! `front: true` desenha a camada na frente dos personagens. O stage
//! embutido `stage` reproduz a semana 1 do FNF; imagens ausentes viram
//! parede/palco/cortinas geométricos.
//!
//! Desenho pelo contrato [`crate::gfx`]: [`Stage::render_layers`] empilha as camadas numa [`RenderList`]
//! (câmera do mundo = [`StageCamera::view`]); texturas vêm de um [`TextureStore`] ([`Stage::load_with`]) e
//! voltam com [`Stage::release`]. A caixa dos props do Animate é calculada na carga (desenhar não aloca).

use crate::animate::{Affine, AnimateSprite2D};
use crate::assets;
use crate::character::fill_ellipse;
use crate::color_adjust::{AdjustStore, ColorAdjust};
use crate::gfx::mq::color_u32;
use crate::gfx::{Align, Blend, FontId, Filter, GfxError, RenderList, SpriteParams, Tex, TexId, TextureStore, View};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::sparrow::{load_tex_filter, pixel_filter, try_load_sheet_2d, Sprite2D};
use crate::stage_motion::{Formula, Motion, ScriptProp};
use crate::stage_setup::{mix, Cast, Change, Cue, SetupAnim, SetupProp, SetupText, StageSetup, Target};
use crate::video::SongClip;
use crate::stage_look::{SongContext, StageLook};
use macroquad::prelude::*;
use serde::Deserialize;

fn one2() -> [f32; 2] {
    [1.0, 1.0]
}
fn one() -> f32 {
    1.0
}
fn default_zoom() -> f32 {
    0.9
}
fn default_bf() -> [f32; 2] {
    [770.0, 100.0]
}
fn default_gf() -> [f32; 2] {
    [400.0, 130.0]
}
fn default_dad() -> [f32; 2] {
    [100.0, 100.0]
}

/// Desenho geométrico de uma camada sem imagem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LayerFallback {
    /// Parede do palco com holofotes (stageback).
    Wall { w: f32, h: f32 },
    /// Chão de madeira (stagefront).
    Floor { w: f32, h: f32 },
    /// Cortinas vermelhas (stagecurtains).
    Curtains { w: f32, h: f32 },
    Solid { w: f32, h: f32, color: [u8; 3] },
}

impl LayerFallback {
    /// Tamanho antes da escala da camada.
    fn size(&self) -> Vec2 {
        match *self {
            Self::Wall { w, h } | Self::Floor { w, h } | Self::Curtains { w, h } | Self::Solid { w, h, .. } => vec2(w, h),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct StageLayer {
    /// Caminho em `images/` sem extensão. Vazio = ignorado.
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default = "one2")]
    pub scroll: [f32; 2],
    #[serde(default = "one2")]
    pub scale: [f32; 2],
    #[serde(default = "one")]
    pub alpha: f32,
    /// Rotação em graus (sentido horário), em torno do centro da imagem já escalada (`angle` do Flixel).
    #[serde(default, deserialize_with = "de_angle")]
    pub angle: f32,
    #[serde(default, alias = "flipX")]
    pub flip_x: bool,
    #[serde(default, alias = "flipY")]
    pub flip_y: bool,
    #[serde(default, deserialize_with = "de_blend")]
    pub blend: Blend,
    /// Na frente dos personagens.
    #[serde(default)]
    pub front: bool,
    #[serde(skip)]
    pub fallback: Option<LayerFallback>,
    /// Nome do prop (usado pelos scripts de stage: `halloweenBG`, `train`...).
    #[serde(default)]
    pub name: String,
    /// `"sparrow"` ou `"animateatlas"` (v0.8).
    #[serde(default)]
    pub anim_type: Option<String>,
    #[serde(default)]
    pub animations: Vec<LayerAnim>,
    #[serde(default)]
    pub starting_animation: Option<String>,
    /// `zIndex` do v0.8 (só vale com [`StageData::slots`]).
    #[serde(skip)]
    pub z: i32,
    /// Pixel art: sem suavização.
    #[serde(default, alias = "isPixel")]
    pub pixel: bool,
    /// Dança a cada N beats (`danceEvery`); 0 = não dança.
    #[serde(default, alias = "danceEvery")]
    pub dance_every: f32,
    /// `atlasSettings.applyStageMatrix`: o atlas do Animate fica onde estava no palco do Animate.
    #[serde(skip)]
    pub stage_matrix: bool,
    /// Repete a imagem para a direita até cobrir esta largura (céu do weekend 1); 0 = uma vez só.
    #[serde(skip)]
    pub tile_w: f32,
    /// Ajuste de cor que o script do cenário põe no prop, aplicado à textura na carga.
    #[serde(skip)]
    pub adjust: Option<ColorAdjust>,
    /// Cor que multiplica a imagem (`color` do Flixel).
    #[serde(skip, default = "white_rgb")]
    pub color: [u8; 3],
    /// Repetição e movimento, nos props que o script do cenário cria.
    #[serde(skip)]
    pub motion: Motion,
    /// Na câmera da tela, por cima do mundo pronto (cortina de uma troca de fundo).
    #[serde(skip)]
    pub screen: bool,
    #[serde(skip)]
    pub over_notes: bool,
    /// Por cima também do HUD.
    #[serde(skip)]
    pub over_hud: bool,
    #[serde(skip)]
    pub mirror: Option<crate::stage_setup::Mirror>,
    /// Parte de um personagem ([`Host`]).
    #[serde(skip)]
    pub owner: Option<Box<crate::stage_setup::BodyPart>>,
    /// Quadro de uma imagem em grade, sem XML.
    #[serde(skip)]
    pub grid: Option<[f32; 2]>,
    /// Texto no lugar de uma imagem (telas de derrota dos mods).
    #[serde(skip)]
    pub text: Option<SetupText>,
    /// Tamanho do vídeo que passa nele.
    #[serde(skip)]
    pub video_size: Option<[f32; 2]>,
    /// Barra que enche, no lugar do retângulo.
    #[serde(skip)]
    pub bar: Option<crate::stage_setup::Bar>,
    /// Aparece só até esta coluna da imagem ([`crate::stage_setup::SetupProp::cut`]).
    pub cut: Option<f32>,
}

/// Palco do V-Slice para músicas cujo cenário é de um pacote que não está instalado, do melhor para o mais simples.
const DEFAULT_STAGES: [&str; 2] = ["mainStageErect", "mainStage"];

const WHITE_RGB: [u8; 3] = [255; 3];
fn white_rgb() -> [u8; 3] {
    WHITE_RGB
}

/// Como o cenário do v0.8 trata um personagem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharSlot {
    pub z: i32,
    pub scroll: [f32; 2],
    pub scale: f32,
    pub alpha: f32,
    /// Graus, em torno do centro.
    pub angle: f32,
}

impl Default for CharSlot {
    fn default() -> Self {
        Self { z: 0, scroll: [1.0, 1.0], scale: 1.0, alpha: 1.0, angle: 0.0 }
    }
}

/// Os três lugares do cenário (espectador, jogador e oponente), cada um com o seu ajuste.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CharSlots {
    pub girlfriend: CharSlot,
    pub boyfriend: CharSlot,
    pub opponent: CharSlot,
}

/// Animação de um prop (v0.8).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerAnim {
    pub name: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub looped: bool,
    #[serde(default)]
    pub frame_indices: Vec<u32>,
    #[serde(default)]
    pub frame_rate: Option<f32>,
    /// Deslocamento desta animação, multiplicado pela escala do prop.
    #[serde(default)]
    pub offsets: Option<[f32; 2]>,
}

impl StageLayer {
    /// Uma imagem no canto do mundo, sem substituto se ela faltar.
    pub(crate) fn blank(image: &str) -> Self {
        let mut l = Self::builtin(image, 0.0, 0.0, 1.0, 1.0, LayerFallback::Solid { w: 0.0, h: 0.0, color: [0; 3] });
        l.fallback = None;
        l
    }

    fn builtin(image: &str, x: f32, y: f32, scroll: f32, scale: f32, fallback: LayerFallback) -> Self {
        Self {
            image: image.into(),
            x,
            y,
            scroll: [scroll, scroll],
            scale: [scale, scale],
            alpha: 1.0,
            angle: 0.0,
            flip_x: false,
            flip_y: false,
            blend: Blend::Alpha,
            front: false,
            fallback: Some(fallback),
            name: image.into(),
            anim_type: None,
            animations: Vec::new(),
            starting_animation: None,
            z: 0,
            pixel: false,
            dance_every: 0.0,
            stage_matrix: false,
            tile_w: 0.0,
            adjust: None,
            color: WHITE_RGB,
            motion: Motion::default(),
            screen: false,
            over_notes: false,
            over_hud: false,
            mirror: None, owner: None, grid: None,
            text: None,
            video_size: None,
            bar: None,
            cut: None,
        }
    }

    /// Céu repetido na horizontal até `width`, atrás de tudo que tem `zIndex` acima de 10.
    fn tiled_sky(image: &str, [x, y]: [f32; 2], scroll: f32, width: f32) -> Self {
        let mut l = Self::builtin(image, x, y, scroll, 1.0, LayerFallback::Solid { w: 0.0, h: 0.0, color: [0; 3] });
        l.fallback = None;
        l.z = 10;
        l.tile_w = width;
        l
    }

    /// Prop criado pelo script do cenário.
    fn scripted(p: &ScriptProp) -> Self {
        let mut l = Self::builtin(&p.image, p.pos[0], p.pos[1], 1.0, 1.0, LayerFallback::Solid { w: 0.0, h: 0.0, color: [0; 3] });
        l.fallback = None;
        l.name.clone_from(&p.name);
        (l.scroll, l.scale, l.z, l.alpha, l.blend, l.pixel) = (p.scroll, p.scale, p.z, p.alpha, p.blend, p.pixel);
        l.color = p.color.unwrap_or(WHITE_RGB);
        l.motion = p.motion.clone();
        if let Some((prefix, fps, looped)) = &p.anim {
            l.anim_type = Some("sparrow".into());
            l.animations = vec![LayerAnim {
                name: "script".into(),
                prefix: prefix.clone(),
                looped: *looped,
                frame_indices: Vec::new(),
                frame_rate: Some(*fps),
                offsets: None,
            }];
        }
        l
    }

    /// Prop que a montagem do script calculou: a posição já é a do canto desenhado.
    fn from_setup(p: &SetupProp) -> Self {
        let none = LayerFallback::Solid { w: 0.0, h: 0.0, color: [0; 3] };
        let mut l = Self::builtin(&p.image, p.pos[0], p.pos[1], 1.0, 1.0, none);
        l.fallback = p.solid.map(|([w, h], color)| LayerFallback::Solid { w: w * p.scale[0], h: h * p.scale[1], color });
        (l.scroll, l.z, l.alpha, l.blend, l.pixel, l.flip_x, l.flip_y) = (p.scroll, p.z, p.alpha, p.blend, p.pixel, p.flip_x, p.flip_y);
        l.scale = if p.solid.is_some() { [1.0, 1.0] } else { p.scale };
        l.color = p.color.unwrap_or(WHITE_RGB);
        (l.motion.repeat, l.motion.velocity, l.motion.gap) = (p.repeat, p.velocity, p.gap);
        l.owner = p.owner.clone().map(Box::new);
        l.grid = p.grid;
        l.dance_every = p.dance_every;
        (l.angle, l.text) = (p.angle, p.text.clone());
        l.video_size = p.video.as_ref().map(|v| v.size);
        (l.bar, l.cut, l.adjust) = (p.bar, p.cut, p.adjust);
        if p.screen {
            (l.screen, l.scroll) = (true, [1.0, 1.0]);
            (l.over_notes, l.over_hud, l.mirror) = (p.over_notes, p.over_hud, p.mirror);
        }
        let anim = |name: &str, a: &SetupAnim| LayerAnim {
            name: name.into(),
            prefix: a.prefix.clone(),
            looped: a.looped,
            frame_indices: a.indices.clone(),
            frame_rate: Some(a.fps),
            offsets: None,
        };
        l.animations = p.anims.iter().map(|(n, a)| anim(n, a)).collect();
        for a in &mut l.animations {
            a.offsets = p.anim_offsets.iter().find(|o| o.0 == a.name).map(|o| o.1);
        }
        if let Some((_, a)) = p.anims.first() {
            l.anim_type = Some(if p.atlas { "animateatlas" } else { "sparrow" }.into());
            // Quem dança no beat repete a que está tocando.
            if p.dance_every > 0.0 && !l.has_anim("danceLeft") && !l.has_anim("idle") {
                l.animations.push(anim("idle", a));
            }
        }
        l
    }

    /// Precisa de uma imagem do disco para aparecer?
    fn is_picture(&self) -> bool {
        self.fallback.is_none() && self.text.is_none() && self.video_size.is_none()
    }

    fn has_anim(&self, name: &str) -> bool {
        self.animations.iter().any(|a| a.name == name)
    }

    /// `offsets` da animação `name` (sem ela ou sem o campo: zero).
    fn anim_offset(&self, name: Option<&str>) -> Vec2 {
        let anim = name.and_then(|n| self.animations.iter().find(|a| a.name == n));
        anim.and_then(|a| a.offsets).map_or(Vec2::ZERO, Vec2::from)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct StageData {
    #[serde(rename = "defaultZoom", default = "default_zoom")]
    pub default_zoom: f32,
    #[serde(default = "default_bf")]
    pub boyfriend: [f32; 2],
    #[serde(default = "default_gf")]
    pub girlfriend: [f32; 2],
    #[serde(default = "default_dad")]
    pub opponent: [f32; 2],
    #[serde(default)]
    pub hide_girlfriend: bool,
    #[serde(default)]
    pub camera_boyfriend: [f32; 2],
    #[serde(default)]
    pub camera_opponent: [f32; 2],
    #[serde(default)]
    pub camera_girlfriend: [f32; 2],
    #[serde(default = "one")]
    pub camera_speed: f32,
    #[serde(default, alias = "objects")]
    pub layers: Vec<StageLayer>,
    /// Posições dos personagens são os pés (v0.8) em vez do canto superior esquerdo.
    #[serde(skip)]
    pub feet_positions: bool,
    /// Fator de parallax da GF (FNF antigo: 0.95).
    #[serde(skip, default = "gf_scroll")]
    pub girlfriend_scroll: [f32; 2],
    /// Ordem e ajustes dos personagens (v0.8). `None` = a ordem antiga: fundo, GF, oponente, jogador, frente.
    #[serde(skip)]
    pub slots: Option<CharSlots>,
    /// Pasta da semana (`directory` da Psych e do v0.8), também usada para achar imagens.
    #[serde(default)]
    pub directory: Option<String>,
    /// Câmera parada no espectador com este deslocamento, em músicas sem `FocusCamera` (Blazin').
    #[serde(skip)]
    pub camera_on_spectator: Option<[f32; 2]>,
    /// Só as receptoras do jogador, no meio da tela (Blazin').
    #[serde(skip)]
    pub centered_strums: bool,
    /// Ajuste de cor do jogador, do oponente e do espectador ([`crate::stage_look`]).
    #[serde(skip)]
    pub character_adjust: [Option<ColorAdjust>; 3],
    /// O JSON (v0.8) não traz `cameraZoom`.
    #[serde(skip)]
    pub zoom_missing: bool,
    /// Filtro de cor sobre o mundo inteiro, sem o HUD.
    #[serde(skip)]
    pub camera_filter: Option<ColorAdjust>,
    /// A GF só aparece se a música declarar uma; aí o oponente anda isto ([`StageData::resolve_optional_gf`]).
    #[serde(skip)]
    pub optional_gf: Option<[f32; 2]>,
    /// O que o script do cenário calculou para esta música ([`crate::stage_setup`]). Vence posição, escala e câmera do JSON.
    #[serde(skip)]
    pub setup: Option<Box<StageSetup>>,
    /// Forks da Psych guardam a câmera de cada um junto do lugar dele: `[x, y, câmera x, câmera y, zoom, ...]`. Ponto absoluto e
    /// zoom, na ordem de [`crate::stage_setup::PLAYER`].
    #[serde(skip)]
    pub focus: [Option<([f32; 2], Option<f32>)>; 3],
    /// Veio de um XML da Codename ([`crate::codename_xml`]): a ordem das camadas é a do arquivo, e os lugares são cantos.
    #[serde(skip)]
    pub codename: bool,
    /// `startCamPosX/Y` da Codename: para onde a câmera olha antes de seguir alguém.
    #[serde(skip)]
    pub first_look: Option<[f32; 2]>,
}

fn gf_scroll() -> [f32; 2] {
    [0.95, 0.95]
}

/// `scale` do v0.8: número ou `[x, y]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Scale {
    Uniform(f32),
    Xy([f32; 2]),
}

impl Default for Scale {
    fn default() -> Self {
        Scale::Uniform(1.0)
    }
}

impl Scale {
    fn xy(&self) -> [f32; 2] {
        match *self {
            Scale::Uniform(s) => [s, s],
            Scale::Xy(v) => v,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VSliceStage {
    #[serde(default)]
    props: Vec<serde_json::Value>,
    #[serde(default)]
    camera_zoom: Option<f32>,
    #[serde(default)]
    characters: VSliceChars,
    #[serde(default)]
    directory: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VSliceProp {
    #[serde(default)]
    z_index: i32,
    #[serde(default)]
    position: [f32; 2],
    #[serde(default)]
    scale: Scale,
    #[serde(default)]
    asset_path: String,
    #[serde(default = "one2")]
    scroll: [f32; 2],
    #[serde(default = "one")]
    alpha: f32,
    #[serde(default, deserialize_with = "de_angle")]
    angle: f32,
    #[serde(default)]
    flip_x: bool,
    #[serde(default)]
    flip_y: Option<bool>,
    #[serde(default, deserialize_with = "de_blend")]
    blend: Blend,
    #[serde(default)]
    name: String,
    #[serde(default)]
    anim_type: Option<String>,
    #[serde(default)]
    animations: Vec<LayerAnim>,
    #[serde(default)]
    starting_animation: Option<String>,
    #[serde(default)]
    is_pixel: bool,
    #[serde(default)]
    dance_every: Option<f32>,
    #[serde(default)]
    atlas_settings: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct VSliceChars {
    #[serde(default)]
    bf: Option<VSliceStageChar>,
    #[serde(default)]
    dad: Option<VSliceStageChar>,
    #[serde(default)]
    gf: Option<VSliceStageChar>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct VSliceStageChar {
    z_index: i32,
    position: [f32; 2],
    camera_offsets: [f32; 2],
    scroll: Option<[f32; 2]>,
    scale: Option<f32>,
    alpha: Option<f32>,
    #[serde(deserialize_with = "de_angle")]
    angle: f32,
}

impl VSliceStageChar {
    fn slot(&self) -> CharSlot {
        CharSlot {
            z: self.z_index,
            scroll: self.scroll.unwrap_or(one2()),
            scale: self.scale.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0),
            alpha: self.alpha.unwrap_or(1.0).clamp(0.0, 1.0),
            angle: self.angle,
        }
    }
}

/// `blend` do JSON; ausente, `null` ou desconhecido = alfa normal (desconhecido avisa no log).
fn de_blend<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Blend, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(blend_of(&v))
}

fn blend_of(v: &serde_json::Value) -> Blend {
    let Some(name) = v.as_str() else { return Blend::Alpha };
    Blend::from_name(name).unwrap_or_else(|| {
        eprintln!("[stage] blend `{name}` não suportado; usando alfa normal");
        Blend::Alpha
    })
}

/// `angle` do JSON; `null` ou tipo errado = 0 (não derruba o prop).
fn de_angle<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_f64().map(|a| a as f32).filter(|a| a.is_finite()).unwrap_or(0.0))
}

/// `"#RRGGBB"` -> cor.
fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#')?;
    let v = u32::from_str_radix(h.get(h.len().saturating_sub(6)..)?, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// Cor da Psych: `#RRGGBB`, `RRGGBB`, `0xAARRGGBB`.
fn parse_color(s: &str) -> Option<[u8; 3]> {
    let t = s.trim();
    let h = t.strip_prefix('#').or_else(|| t.strip_prefix("0x")).unwrap_or(t);
    if h.len() < 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    parse_hex(&format!("#{h}"))
}

const PSYCH_PAIRS: [&str; 6] =
    ["boyfriend", "girlfriend", "opponent", "camera_boyfriend", "camera_opponent", "camera_girlfriend"];

/// Câmera guardada depois da posição ([`StageData::focus`]).
fn camera_of(v: Option<&serde_json::Value>) -> Option<([f32; 2], Option<f32>)> {
    let a = v?.as_array()?;
    let n = |i: usize| a.get(i).and_then(serde_json::Value::as_f64).filter(|n| n.abs() < 1e6).map(|n| n as f32);
    Some(([n(2)?, n(3)?], n(4).filter(|z| (0.05..=10.0).contains(z))))
}

/// Remove campos com tipo errado (`null`, arrays curtos...) para valer o padrão.
fn sanitize_psych(obj: &mut serde_json::Map<String, serde_json::Value>) {
    use serde_json::Value;
    for k in PSYCH_PAIRS {
        let ok = match obj.get_mut(k) {
            Some(Value::Array(a)) if a.len() >= 2 && a[..2].iter().all(Value::is_number) => {
                a.truncate(2);
                true
            }
            None => true,
            Some(_) => false,
        };
        if !ok {
            obj.remove(k);
        }
    }
    for k in ["defaultZoom", "camera_speed"] {
        if obj.get(k).is_some_and(|v| !v.is_number()) {
            obj.remove(k);
        }
    }
    if obj.get("hide_girlfriend").is_some_and(|v| !v.is_boolean()) {
        obj.remove("hide_girlfriend");
    }
    if obj.get("directory").is_some_and(|v| !v.is_string()) {
        obj.remove("directory");
    }
}

/// Camadas da Psych: objetos com `type` (editor da 1.0) ou o formato `layers`.
/// Na 1.0, o que vem depois do último `dad`/`boyfriend` fica na frente.
fn psych_layers(items: &[serde_json::Value]) -> Vec<StageLayer> {
    let ty = |o: &serde_json::Value| o.get("type").and_then(serde_json::Value::as_str).map(str::to_owned);
    let last_char = items
        .iter()
        .enumerate()
        .filter(|(_, o)| matches!(ty(o).as_deref(), Some("dad" | "boyfriend")))
        .map(|(i, _)| i)
        .max();
    items
        .iter()
        .enumerate()
        .filter_map(|(i, o)| {
            let r = if o.get("type").is_some() {
                Ok(psych_object(o, last_char.is_some_and(|c| i > c)))
            } else {
                serde_json::from_value::<StageLayer>(o.clone())
            };
            r.map_err(|e| eprintln!("[stage] camada {i} ignorada: {e}")).ok()
        })
        .collect()
}

/// Objeto do editor de stage da Psych 1.0 (`sprite`, `animatedSprite`,
/// `square`, marcadores `gf`/`dad`/`boyfriend`).
fn psych_object(o: &serde_json::Value, after_chars: bool) -> StageLayer {
    use serde_json::Value;
    let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let f = |k: &str, d: f32| o.get(k).and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite()).unwrap_or(d);
    let pair = |k: &str| match o.get(k) {
        Some(Value::Array(a)) => {
            let g = |i: usize| a.get(i).and_then(Value::as_f64).map(|v| v as f32).unwrap_or(1.0);
            [g(0), g(1)]
        }
        Some(Value::Number(n)) => [n.as_f64().unwrap_or(1.0) as f32; 2],
        _ => [1.0, 1.0],
    };
    let mut l = StageLayer {
        image: String::new(),
        x: f("x", 0.0),
        y: f("y", 0.0),
        scroll: pair("scroll"),
        scale: pair("scale"),
        alpha: f("alpha", 1.0).clamp(0.0, 1.0),
        angle: f("angle", 0.0),
        flip_x: o.get("flipX").and_then(Value::as_bool).unwrap_or(false),
        flip_y: o.get("flipY").and_then(Value::as_bool).unwrap_or(false),
        blend: o.get("blend").map_or(Blend::Alpha, blend_of),
        front: o.get("front").and_then(Value::as_bool).unwrap_or(after_chars),
        fallback: None,
        name: s("name"),
        anim_type: None,
        animations: Vec::new(),
        starting_animation: None,
        z: 0,
        pixel: o.get("antialiasing").and_then(Value::as_bool) == Some(false),
        dance_every: 0.0,
        stage_matrix: false,
        tile_w: 0.0,
        adjust: None,
        color: WHITE_RGB,
        motion: Motion::default(),
        screen: false,
        over_notes: false,
        over_hud: false,
        mirror: None, owner: None, grid: None,
        text: None,
        video_size: None,
        bar: None,
        cut: None,
    };
    match s("type").as_str() {
        "sprite" => l.image = s("image"),
        "animatedSprite" => {
            l.image = s("image");
            l.anim_type = Some("sparrow".into());
            l.animations = psych_anims(o);
            l.starting_animation = Some(s("firstAnimation")).filter(|a| !a.is_empty());
        }
        "square" => {
            let color = parse_color(&s("color")).unwrap_or([255, 255, 255]);
            l.fallback = Some(LayerFallback::Solid { w: l.scale[0], h: l.scale[1], color });
            l.scale = [1.0, 1.0];
        }
        "gf" | "dad" | "boyfriend" => {}
        other => eprintln!("[stage] objeto `{other}` da Psych não suportado"),
    }
    l
}

/// `animations` da Psych: `anim` = nome, `name` = prefixo, `fps`, `loop`, `indices`.
fn psych_anims(o: &serde_json::Value) -> Vec<LayerAnim> {
    use serde_json::Value;
    let Some(list) = o.get("animations").and_then(Value::as_array) else { return Vec::new() };
    list.iter()
        .filter_map(|a| {
            let name = a.get("anim").and_then(Value::as_str)?.to_string();
            let prefix = a.get("name").and_then(Value::as_str).map_or_else(|| name.clone(), str::to_owned);
            let frame_indices = a
                .get("indices")
                .and_then(Value::as_array)
                .map(|v| v.iter().filter_map(Value::as_u64).filter_map(|n| u32::try_from(n).ok()).collect())
                .unwrap_or_default();
            Some(LayerAnim {
                name,
                prefix,
                looped: a.get("loop").and_then(Value::as_bool).unwrap_or(false),
                frame_indices,
                frame_rate: a.get("fps").and_then(Value::as_f64).map(|v| v as f32).filter(|v| *v > 0.0),
                offsets: None,
            })
        })
        .collect()
}

/// Biblioteca/pasta da semana segura (sem `..` nem caminho absoluto).
fn safe_lib(d: &str) -> bool {
    !d.trim().is_empty() && !d.starts_with('/') && !d.split(['/', '\\']).any(|p| p == "..")
}

/// `<lib>/<rel>` e `<directory>/<rel>` em todas as raízes (mods primeiro,
/// depois `assets/`), sem diferenciar maiúsculas.
fn find_in_libs(rel: &str, lib: Option<&str>, directory: Option<&str>) -> Option<std::path::PathBuf> {
    [lib, directory]
        .into_iter()
        .flatten()
        .filter(|d| safe_lib(d))
        .find_map(|d| assets::find_asset(&format!("{}/{rel}", d.trim_end_matches('/'))))
}

/// Imagem de fundo de um [`StubPreset`]. `bop`: prefixo da animação (Sparrow) que toca a cada beat.
struct StubProp {
    image: &'static str,
    pos: [f32; 2],
    scale: f32,
    scroll: f32,
    z: i32,
    bop: Option<&'static str>,
}

const fn stub_prop(image: &'static str, pos: [f32; 2], scale: f32, scroll: f32) -> StubProp {
    StubProp { image, pos, scale, scroll, z: 99, bop: None }
}

/// O que um cenário define só no `.hxc`, para quando o JSON é um rascunho ([`StageData::is_stub`]). Posições: canto superior
/// esquerdo do personagem já escalado. `cam_*`: a partir do meio dele.
struct StubPreset {
    name: &'static str,
    boyfriend: [f32; 2],
    opponent: [f32; 2],
    girlfriend: [f32; 2],
    cam_boyfriend: [f32; 2],
    cam_opponent: [f32; 2],
    /// `scrollFactor` do jogador e do oponente.
    scroll: f32,
    bf_scale: f32,
    /// Quanto o oponente anda quando a música tem GF.
    shift_with_gf: [f32; 2],
    props: &'static [StubProp],
}

const STUB: StubPreset = StubPreset {
    name: "",
    boyfriend: [770.0, 450.0],
    opponent: [100.0, 100.0],
    girlfriend: [100.0, 100.0],
    cam_boyfriend: [0.0, 0.0],
    cam_opponent: [150.0, -100.0],
    scroll: 1.0,
    bf_scale: 1.0,
    shift_with_gf: [0.0, 0.0],
    props: &[],
};

/// Port V-Slice do Indie Cross: JSONs sem props, com tudo nos scripts. Os números são os dos `.hxc`, com o elenco comum de
/// cada cenário; o que muda por música (fundo do Bad Time, do Ritual...) não entra. Cenário novo = uma entrada aqui.
const STUB_PRESETS: &[StubPreset] = &[
    // Bad to the Bone; em Bonedoggle o Sans entra como GF e o Papyrus anda para a direita.
    StubPreset {
        name: "papyrus",
        boyfriend: [770.0, 415.0],
        opponent: [-384.4, 75.0],
        girlfriend: [-350.6, 305.0],
        cam_boyfriend: [-341.5, -150.5],
        cam_opponent: [148.6, -117.4],
        shift_with_gf: [250.0, 0.0],
        props: &[stub_prop("bonusSongs/Papyrus_BG", [-882.0, -223.0], 1.2, 1.0)],
        ..STUB
    },
    // Saness: sem fundo de propósito.
    StubPreset {
        name: "theVoid",
        opponent: [-179.5, 195.0],
        cam_boyfriend: [-143.0, -104.5],
        cam_opponent: [160.5, -55.8],
        ..STUB
    },
    // Sansational, Final Stretch, Whoopee.
    StubPreset {
        name: "hall",
        boyfriend: [616.3, 375.1],
        opponent: [-310.6, 245.0],
        cam_boyfriend: [-339.5, -154.5],
        cam_opponent: [182.0, -107.5],
        props: &[stub_prop("sans/hall", [-620.0, -180.0], 1.5, 1.0)],
        ..STUB
    },
    // Satanic Funkin.
    StubPreset {
        name: "devilHall",
        boyfriend: [1263.8, 799.2],
        opponent: [-424.4, -150.5],
        cam_boyfriend: [-210.4, -254.0],
        cam_opponent: [163.0, -96.1],
        scroll: 0.7,
        bf_scale: 0.879,
        props: &[stub_prop("bonusSongs/devil", [-1280.0, -720.0], 2.0, 0.7)],
        ..STUB
    },
    // Terrible Sin.
    StubPreset {
        name: "factory",
        boyfriend: [871.0, 658.9],
        opponent: [-868.8, -218.8],
        cam_boyfriend: [-341.8, -537.0],
        cam_opponent: [679.4, -340.6],
        props: &[
            stub_prop("bendy/BACKBACKgROUND", [-634.0, -556.5], 1.0, 0.8),
            stub_prop("bendy/BackgroundwhereDEEZNUTSfitINYOmOUTH", [-1034.0, -581.5], 1.0, 0.91),
            stub_prop("bendy/MidGrounUTS", [-1034.0, -581.5], 1.0, 0.95),
            stub_prop("bendy/ChainUTS", [-1044.5, -699.0], 1.0, 1.0),
            stub_prop("bendy/NUTS", [-1034.0, -648.5], 1.0, 1.0),
            StubProp { z: 500, ..stub_prop("bendy/ForegroundEEZNUTS", [1094.5, -581.5], 1.0, 1.1) },
        ],
        ..STUB
    },
    // Snake Eyes, Technicolor Tussle.
    StubPreset {
        name: "field",
        boyfriend: [945.0, 450.0],
        opponent: [-186.5, 379.4],
        cam_boyfriend: [-143.0, -174.5],
        cam_opponent: [266.6, -95.7],
        props: &[
            stub_prop("cup/BG-00", [-704.0, -396.0], 2.8, 0.2),
            stub_prop("cup/BG-01", [-779.0, -396.0], 2.8, 0.45),
            stub_prop("cup/Foreground", [-1188.0, -812.0], 3.6, 1.0),
        ],
        ..STUB
    },
    StubPreset {
        name: "gose",
        boyfriend: [770.0, 290.0],
        cam_boyfriend: [-143.0, -104.5],
        cam_opponent: [283.0, -94.5],
        props: &[StubProp { bop: Some("BG instance 1"), ..stub_prop("hiddenContent/BG", [-442.5, -266.0], 1.0, 1.0) }],
        ..STUB
    },
];

impl StubProp {
    fn layer(&self) -> StageLayer {
        let none = LayerFallback::Solid { w: 0.0, h: 0.0, color: [0; 3] };
        let mut l = StageLayer::builtin(self.image, self.pos[0], self.pos[1], self.scroll, self.scale, none);
        l.fallback = None;
        l.z = self.z;
        if let Some(prefix) = self.bop {
            l.anim_type = Some("sparrow".into());
            l.dance_every = 1.0;
            l.animations = vec![LayerAnim {
                name: "idle".into(),
                prefix: prefix.into(),
                looped: false,
                frame_indices: Vec::new(),
                frame_rate: None,
                offsets: None,
            }];
        }
        l
    }
}

impl StageData {
    /// Cada lugar da cena passa a ficar no ponto `spots[lugar]` do cenário.
    pub fn reseat(&mut self, spots: [usize; 3]) {
        let pick = |l: [[f32; 2]; 3]| spots.map(|s| l[s.min(2)]);
        [self.boyfriend, self.opponent, self.girlfriend] = pick([self.boyfriend, self.opponent, self.girlfriend]);
        [self.camera_boyfriend, self.camera_opponent, self.camera_girlfriend] = pick([self.camera_boyfriend, self.camera_opponent, self.camera_girlfriend]);
        if let Some(s) = &mut self.slots {
            let all = [s.boyfriend, s.opponent, s.girlfriend];
            [s.boyfriend, s.opponent, s.girlfriend] = spots.map(|k| all[k.min(2)]);
            self.girlfriend_scroll = s.girlfriend.scroll;
        }
    }

    /// JSON da Psych (0.6/0.7 e `objects` do editor da 1.0) ou o formato
    /// `layers` da engine. Campos com tipo errado caem no padrão.
    pub fn from_json_str(text: &str) -> Result<Self, serde_json::Error> {
        let v: serde_json::Value = crate::json::from_str(text.trim_start_matches('\u{feff}'))?;
        Self::from_psych_value(v)
    }

    fn from_psych_value(v: serde_json::Value) -> Result<Self, serde_json::Error> {
        let serde_json::Value::Object(mut obj) = v else {
            return serde_json::from_value(v);
        };
        let focus = ["boyfriend", "opponent", "girlfriend"].map(|k| camera_of(obj.get(k)));
        sanitize_psych(&mut obj);
        let layers = obj.remove("layers");
        let objects = obj.remove("objects");
        let mut d: Self = serde_json::from_value(serde_json::Value::Object(obj))?;
        if let Some(serde_json::Value::Array(items)) = layers.or(objects) {
            d.layers = psych_layers(&items);
        }
        d.directory = d.directory.filter(|s| !s.trim().is_empty());
        d.focus = focus;
        Ok(d)
    }

    /// Formato do FNF v0.8 (`props` + `characters`).
    pub fn from_vslice_str(text: &str) -> Result<Self, serde_json::Error> {
        let v: VSliceStage = crate::json::from_str(text.trim_start_matches('\u{feff}'))?;
        let ch = |c: &Option<VSliceStageChar>, d: [f32; 2]| {
            c.clone().unwrap_or(VSliceStageChar { position: d, ..Default::default() })
        };
        let bf = ch(&v.characters.bf, [989.5, 885.0]);
        let dad = ch(&v.characters.dad, [335.0, 885.0]);
        let gf = ch(&v.characters.gf, [751.5, 787.0]);
        let front_z = bf.z_index.max(dad.z_index);
        let zoom = v.camera_zoom.filter(|z| z.is_finite() && *z > 0.0);
        // Um prop inválido não derruba o stage inteiro.
        let mut props: Vec<VSliceProp> = v
            .props
            .into_iter()
            .enumerate()
            .filter_map(|(i, p)| {
                serde_json::from_value(p).map_err(|e| eprintln!("[stage] prop {i} ignorado: {e}")).ok()
            })
            .collect();
        props.sort_by_key(|p| p.z_index);
        let layers = props
            .into_iter()
            .filter(|p| !p.asset_path.is_empty())
            .map(|p| {
                let scale = p.scale.xy();
                let solid = parse_hex(&p.asset_path);
                StageLayer {
                    image: if solid.is_some() { String::new() } else { p.asset_path },
                    x: p.position[0],
                    y: p.position[1],
                    scroll: p.scroll,
                    // Cor sólida: `scale` é o tamanho em px.
                    scale: if solid.is_some() { [1.0, 1.0] } else { scale },
                    alpha: p.alpha,
                    angle: p.angle,
                    flip_x: p.flip_x,
                    flip_y: p.flip_y.unwrap_or(false),
                    blend: p.blend,
                    front: p.z_index > front_z,
                    fallback: solid.map(|color| LayerFallback::Solid { w: scale[0], h: scale[1], color }),
                    name: p.name,
                    anim_type: p.anim_type,
                    animations: p.animations,
                    starting_animation: p.starting_animation,
                    z: p.z_index,
                    pixel: p.is_pixel,
                    dance_every: p.dance_every.filter(|d| d.is_finite()).unwrap_or(0.0).max(0.0),
                    tile_w: 0.0,
                    adjust: None,
                    color: WHITE_RGB,
                    motion: Motion::default(),
                    screen: false,
                    over_notes: false,
                    over_hud: false,
                    mirror: None, owner: None, grid: None,
                    text: None,
                    video_size: None,
                    bar: None,
                    cut: None,
                    stage_matrix: p.atlas_settings.is_some_and(|s| s["applyStageMatrix"].as_bool() == Some(true)),
                }
            })
            .collect();
        Ok(Self {
            codename: false,
            first_look: None,
            focus: [None; 3],
            default_zoom: zoom.unwrap_or(1.0),
            zoom_missing: zoom.is_none(),
            boyfriend: bf.position,
            girlfriend: gf.position,
            opponent: dad.position,
            hide_girlfriend: false,
            camera_boyfriend: bf.camera_offsets,
            camera_opponent: dad.camera_offsets,
            camera_girlfriend: gf.camera_offsets,
            camera_speed: 1.0,
            layers,
            feet_positions: true,
            girlfriend_scroll: gf.slot().scroll,
            slots: Some(CharSlots { girlfriend: gf.slot(), boyfriend: bf.slot(), opponent: dad.slot() }),
            directory: v.directory.filter(|d| !d.trim().is_empty()),
            camera_on_spectator: None,
            centered_strums: false,
            character_adjust: [None; 3],
            camera_filter: None,
            optional_gf: None,
            setup: None,
        })
    }

    /// O que os cenários do weekend 1 definem fora do JSON: céu em ladrilhos, luzes somadas ao fundo e, em Blazin', os
    /// clarões apagados (uma das camadas é branca e cobriria tudo), a câmera parada e as receptoras no meio. Só mexe em
    /// campo que o JSON deixou no padrão: o que um mod mudar por `_merge/` continua valendo.
    fn native_setup(&mut self, name: &str) {
        if self.slots.is_none() {
            return;
        }
        let sky = match name {
            "phillyStreets" => StageLayer::tiled_sky("phillyStreets/phillySkybox", [-650.0, -375.0], 0.1, 2922.0),
            "phillyStreetsErect" => StageLayer::tiled_sky("phillyStreets/erect/phillySkybox", [-650.0, -375.0], 0.1, 2922.0),
            "phillyBlazin" | "phillyBlazinErect" => {
                self.camera_on_spectator = Some(if name == "phillyBlazin" { [50.0, -90.0] } else { [50.0, -50.0] });
                self.centered_strums = true;
                StageLayer::tiled_sky("phillyBlazin/skyBlur", [-700.0, -120.0], 0.0, 4000.0)
            }
            _ => return,
        };
        for l in &mut self.layers {
            let (blend, alpha) = match l.name.as_str() {
                n if n.ends_with("_lightmap") => (Blend::Additive, 0.6),
                "grey1" => (Blend::Additive, l.alpha),
                "grey2" => (Blend::Multiply, l.alpha),
                "skyAdditive" | "additionalLighten" => (Blend::Additive, 0.0),
                "foregroundMultiply" => (Blend::Multiply, 0.0),
                "lightning" => (l.blend, 0.0),
                _ => continue,
            };
            if l.blend == Blend::Alpha {
                l.blend = blend;
            }
            if l.alpha == 1.0 {
                l.alpha = alpha;
            }
        }
        self.layers.push(sky);
        self.layers.sort_by_key(|l| l.z);
    }

    /// JSON de rascunho do V-Slice: sem nenhum prop e com a GF em `[100, 100]`, que em pés cai fora do lugar em qualquer
    /// cenário.
    fn is_stub(&self) -> bool {
        self.feet_positions && self.layers.is_empty() && self.girlfriend == [100.0, 100.0]
    }

    /// Completa um rascunho conhecido ([`STUB_PRESETS`]). O zoom do JSON continua valendo. Imagem que falta fica de fora
    /// aqui, para o cenário não ser descartado por estar "sem imagens". JSON completo não muda.
    fn apply_stub_preset(&mut self, name: &str) {
        if !self.is_stub() {
            return;
        }
        let Some(p) = STUB_PRESETS.iter().find(|p| p.name == name) else { return };
        let dir = self.directory.as_deref();
        self.layers = p.props.iter().filter(|l| find_layer_image(l.image, dir).is_some()).map(StubProp::layer).collect();
        eprintln!(
            "[stage] `{name}`: JSON incompleto (sem props, posições de rascunho); usando o preset de compatibilidade ({} de {} imagens)",
            self.layers.len(),
            p.props.len()
        );
        // Canto superior esquerdo, como na Psych: lá o jogador tem 350 px somados ao `y` do cenário.
        self.feet_positions = false;
        self.boyfriend = [p.boyfriend[0], p.boyfriend[1] - 350.0];
        (self.opponent, self.girlfriend) = (p.opponent, p.girlfriend);
        (self.camera_boyfriend, self.camera_opponent) = (p.cam_boyfriend, p.cam_opponent);
        self.optional_gf = Some(p.shift_with_gf);
        if let Some(s) = &mut self.slots {
            (s.boyfriend.scroll, s.opponent.scroll) = ([p.scroll; 2], [p.scroll; 2]);
            s.boyfriend.scale = p.bf_scale;
        }
    }

    /// Monta o rascunho com o que o script calcula para `cast`. `false` = não deu (sem script, ou ele não posiciona os
    /// cantores): vale o preset.
    fn apply_script_setup(&mut self, name: &str, cast: &Cast) -> bool {
        if !self.is_stub() || cast.names[0].is_none() {
            return false;
        }
        let s = self.slots.unwrap_or_default();
        let draft = crate::stage_setup::Draft {
            name,
            zoom: self.default_zoom,
            characters: [
                (self.boyfriend, self.camera_boyfriend, s.boyfriend.scroll),
                (self.opponent, self.camera_opponent, s.opponent.scroll),
                (self.girlfriend, self.camera_girlfriend, s.girlfriend.scroll),
            ],
        };
        let Some(setup) = crate::stage_setup::for_stage(&draft, cast, self.directory.as_deref()) else { return false };
        self.default_zoom = setup.zoom;
        self.zoom_missing = false;
        self.layers = setup.props.iter().map(StageLayer::from_setup).collect();
        if let Some(slots) = &mut self.slots {
            for (slot, p) in [&mut slots.boyfriend, &mut slots.opponent, &mut slots.girlfriend].into_iter().zip(&setup.characters) {
                slot.scroll = p.as_ref().map_or(slot.scroll, |p| p.scroll);
            }
        }
        eprintln!("[stage] `{name}`: montado pelo script para `{}` ({} props, {} mudanças)", cast.title, self.layers.len(), setup.cues.len());
        self.setup = Some(Box::new(setup));
        true
    }

    /// Põe em cena o que os scripts Lua da Psych montam. Só num cenário sem camadas próprias: os números das mudanças são os dos
    /// sprites deles.
    fn apply_board(&mut self, name: &str, board: Option<&StageSetup>) {
        // Cenário da Codename: as camadas do XML já vêm junto com o que os scripts põem entre elas.
        if let Some((b, order)) = board.and_then(|b| Some((b, b.whole?)))
            .filter(|_| (self.codename || self.slots.is_none()) && self.setup.is_none())
        {
            self.night_slots();
            self.layers = b.props.iter().map(StageLayer::from_setup).collect();
            if let Some(s) = &mut self.slots {
                (s.boyfriend.z, s.opponent.z, s.girlfriend.z) = (order[0], order[1], order[2]);
            }
            eprintln!("[stage] `{name}`: montado pelos scripts soltos do mod ({} props, {} mudanças)", b.props.len(), b.cues.len());
            self.setup = Some(Box::new(StageSetup { zoom: self.default_zoom, ..b.clone() }));
            return;
        }
        let Some(b) = board.filter(|_| self.setup.is_none() && self.slots.is_none()) else { return };
        // Só câmera, HUD e personagens: as camadas do JSON ficam.
        if b.props.is_empty() {
            self.setup = Some(Box::new(StageSetup { zoom: self.default_zoom, ..b.clone() }));
            return;
        }
        if !self.layers.is_empty() {
            crate::song::warn_once(format!("[stage] WARN: `{name}` já tem camadas no JSON; os sprites criados por Lua ficam de fora"));
            return;
        }
        let mut b = b.clone();
        if b.zoom > 0.0 {
            (self.default_zoom, self.zoom_missing) = (b.zoom, false);
        }
        b.zoom = self.default_zoom;
        self.layers = b.props.iter().map(StageLayer::from_setup).collect();
        for (l, p) in self.layers.iter_mut().zip(&b.props) {
            l.front = p.z >= crate::lua_runtime::BOARD_FRONT;
            if l.video_size.is_some() {
                l.fallback = None;
            }
        }
        eprintln!("[stage] `{name}`: montado pelos scripts Lua ({} props, {} mudanças)", b.props.len(), b.cues.len());
        self.setup = Some(Box::new(b));
    }

    /// Um cenário da Psych passa a ter uma altura para cada personagem entre as camadas, na ordem de lá: espectador, oponente, jogador.
    pub(crate) fn night_slots(&mut self) {
        if self.slots.is_none() {
            let mut s = CharSlots::default();
            (s.girlfriend.z, s.opponent.z, s.boyfriend.z) = (1, 2, 3);
            s.girlfriend.scroll = self.girlfriend_scroll;
            self.slots = Some(s);
        }
    }

    /// Decide a GF de um cenário com [`optional_gf`](Self::optional_gf): sem GF na música, fica escondida.
    pub fn resolve_optional_gf(&mut self, gf: Option<&str>) {
        let Some(shift) = self.optional_gf.take() else { return };
        if gf.is_none_or(|g| g.trim().is_empty()) {
            self.hide_girlfriend = true;
        } else {
            self.opponent = [self.opponent[0] + shift[0], self.opponent[1] + shift[1]];
        }
    }

    /// Acrescenta os props que o script cria. O céu do script vence o embutido ([`native_setup`](Self::native_setup)). Só
    /// vale nos cenários com `zIndex`.
    fn add_script_props(&mut self, props: &[ScriptProp]) {
        if self.slots.is_none() || props.is_empty() {
            return;
        }
        if props.iter().any(|p| p.motion.repeat[0] && self.layers.iter().any(|l| l.tile_w > 0.0 && l.z == p.z)) {
            self.layers.retain(|l| l.tile_w == 0.0);
        }
        self.layers.extend(props.iter().map(StageLayer::scripted));
        self.layers.sort_by_key(|l| l.z);
    }

    /// Põe por cima do JSON o que o script do cenário declara em constantes. Em cenário com comportamento nativo a
    /// opacidade fica de fora: é ele que acende e apaga os props.
    fn apply_look(&mut self, name: &str, look: &StageLook) {
        let native = !matches!(crate::stage_script::native_behavior(name), crate::stage_script::Behavior::None);
        self.character_adjust = look.characters;
        self.camera_filter = look.camera;
        if let Some(zoom) = look.zoom {
            (self.default_zoom, self.zoom_missing) = (zoom, false);
        }
        if let Some(hide) = look.hide_girlfriend {
            (self.hide_girlfriend, self.optional_gf) = (hide, None);
        }
        let cameras = [&mut self.camera_boyfriend, &mut self.camera_opponent, &mut self.camera_girlfriend];
        for (camera, offset) in cameras.into_iter().zip(look.camera_offsets) {
            *camera = offset.unwrap_or(*camera);
        }
        for l in &mut self.layers {
            let Some(p) = look.props.get(&l.name) else { continue };
            l.blend = p.blend.unwrap_or(l.blend);
            l.color = p.color.unwrap_or(l.color);
            l.adjust = p.adjust.or(l.adjust);
            if let Some(alpha) = p.alpha.filter(|_| !native) {
                l.alpha = alpha;
            }
        }
    }

    /// Sem zoom no JSON nem no script: o do cenário mais genérico que tiver um (`xErect` -> `x`), ou o padrão do V-Slice (1).
    fn inherit_zoom(&mut self, name: &str) {
        if self.zoom_missing
            && let Some(parent) = stage_chain(name).skip(1).filter_map(Self::find_json).find(|d| !d.zoom_missing)
        {
            self.default_zoom = parent.default_zoom;
        }
    }

    /// Detecta o formato (v0.8 tem `props`/`characters`).
    pub fn from_any_str(text: &str) -> Result<Self, serde_json::Error> {
        let v: serde_json::Value = crate::json::from_str(text.trim_start_matches('\u{feff}'))?;
        if v.get("props").is_some() || v.get("characters").is_some() {
            Self::from_vslice_str(text)
        } else {
            Self::from_psych_value(v)
        }
    }

    /// Semana 1 do FNF (`stage`).
    pub fn builtin_stage() -> Self {
        Self {
            focus: [None; 3],
            codename: false,
            first_look: None,
            default_zoom: 0.9,
            boyfriend: default_bf(),
            girlfriend: default_gf(),
            opponent: default_dad(),
            hide_girlfriend: false,
            camera_boyfriend: [0.0, 0.0],
            camera_opponent: [0.0, 0.0],
            camera_girlfriend: [0.0, 0.0],
            camera_speed: 1.0,
            feet_positions: false,
            girlfriend_scroll: gf_scroll(),
            slots: None,
            directory: None,
            camera_on_spectator: None,
            centered_strums: false,
            character_adjust: [None; 3],
            camera_filter: None,
            optional_gf: None,
            setup: None,
            zoom_missing: false,
            layers: vec![
                StageLayer::builtin("stageback", -600.0, -200.0, 0.9, 1.0, LayerFallback::Wall { w: 2560.0, h: 1440.0 }),
                StageLayer::builtin("stagefront", -650.0, 600.0, 0.9, 1.1, LayerFallback::Floor { w: 2414.0, h: 320.0 }),
                StageLayer::builtin("stagecurtains", -500.0, -300.0, 1.3, 0.9, LayerFallback::Curtains { w: 2400.0, h: 1440.0 }),
            ],
        }
    }

    /// JSON do stage exato `name`: `data/stages/<nome>.json` (v0.8) ou `stages/<nome>.json` (Psych) do mod de maior
    /// prioridade (ou do jogo), com os remendos `_merge/` dos mods ativos por cima, como nos personagens.
    /// Um JSON da Psych sem `layers` de um stage chamado `stage` herda as camadas embutidas.
    pub(crate) fn find_json(name: &str) -> Option<Self> {
        for rel in [format!("data/stages/{name}.json"), format!("stages/{name}.json")] {
            let Some(path) = assets::find_asset(&rel) else { continue };
            match crate::assets::read_text(&path).map_err(|e| e.to_string()).and_then(|t| {
                let json: serde_json::Value = crate::json::from_str(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
                let parse = |v: &serde_json::Value| Self::from_any_str(&v.to_string());
                crate::merge::merge_json(json, &assets::mods().merge_files(&rel), parse).map_err(|e| e.to_string())
            }) {
                Ok(mut d) => {
                    d.layers.retain(|l| !l.image.is_empty() || l.fallback.is_some());
                    if d.layers.is_empty() && name == "stage" {
                        d.layers = Self::builtin_stage().layers;
                    }
                    return Some(d);
                }
                Err(e) => eprintln!("[stage] {}: {e}", path.display()),
            }
        }
        crate::codename_xml::find_stage(name)
    }
}

/// `name` e as versões mais genéricas dele, sem o último trecho (`-x`, `_x` ou `X` maiúsculo): `mainStageErect` ->
/// `mainStage` -> `main`. Um mix que pede a versão Erect de um cenário que só existe na versão comum usa a comum.
fn stage_chain(name: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(name), |n| {
        let cut = n.char_indices().skip(1).filter(|(_, c)| matches!(c, '-' | '_') || c.is_uppercase()).last()?.0;
        n.get(..cut).filter(|s| !s.is_empty())
    })
}

/// `name` (ou uma versão mais genérica dele) existe nos assets e tem algo para mostrar? Não carrega textura nenhuma.
pub fn stage_exists(name: &str) -> bool {
    let shows = |d: &StageData, l: &StageLayer| {
        let dir = d.directory.as_deref();
        l.fallback.is_some() || find_layer_image(&l.image, dir).is_some() || find_layer_atlas_dir(&l.image, dir).is_some()
    };
    stage_chain(name).filter_map(StageData::find_json).any(|d| d.layers.is_empty() || d.layers.iter().any(|l| shows(&d, l)))
}

/// Acha a imagem de uma camada: `images/<img>.png` nas raízes, aceitando o
/// prefixo de biblioteca do v0.8 (`week1:erect/bg`) e a pasta da semana.
pub fn find_layer_image(image: &str, directory: Option<&str>) -> Option<std::path::PathBuf> {
    let (lib, path) = match image.split_once(':') {
        Some((l, p)) => (Some(l), p),
        None => (None, image),
    };
    assets::find_image(path).or_else(|| find_in_libs(&format!("images/{path}.png"), lib, directory))
}

/// Câmera do mundo no estilo `FlxCamera`: segue um alvo com lerp, volta ao
/// zoom padrão depois dos "bumps" do beat.
#[derive(Debug, Clone)]
pub struct StageCamera {
    /// Centro da câmera no mundo.
    pub pos: Vec2,
    pub target: Vec2,
    pub zoom: f32,
    pub default_zoom: f32,
    /// Multiplica o zoom na hora de desenhar (`camGame.zoom` dos scripts).
    pub by: f32,
    /// Zoom da HUD (bump de 0.03 por compasso no FNF).
    pub hud_zoom: f32,
    /// Giro da câmera do mundo e da HUD, em radianos.
    pub angle: f32,
    pub hud_angle: f32,
    pub speed: f32,
    /// Tremor em andamento: força (fração da tela) e segundos que faltam.
    shake: (f32, f32),
    shake_offset: Vec2,
    shake_rng: crate::stage_script::Rng,
}

impl StageCamera {
    pub fn new(default_zoom: f32, speed: f32) -> Self {
        let center = vec2(VIRTUAL_W / 2.0, VIRTUAL_H / 2.0);
        Self {
            pos: center,
            target: center,
            zoom: default_zoom,
            default_zoom,
            by: 1.0,
            hud_zoom: 1.0,
            angle: 0.0,
            hud_angle: 0.0,
            speed,
            shake: (0.0, 0.0),
            shake_offset: Vec2::ZERO,
            shake_rng: crate::stage_script::Rng::new(0x5EED),
        }
    }

    /// `FlxCamera.shake`: `intensity` = fração da tela, por `seconds`. Um tremor não corta outro, como lá.
    pub fn shake(&mut self, intensity: f32, seconds: f32) {
        if self.shake.1 <= 0.0 {
            self.shake = (intensity, seconds);
        }
    }

    pub fn snap(&mut self) {
        self.pos = self.target;
    }

    /// Quanto o zoom do jogo salta no compasso.
    pub const BUMP: f32 = 0.015;

    /// Bump de zoom do compasso (FNF: +0.015 no jogo, +0.03 na HUD).
    pub fn bump(&mut self) {
        self.bump_by(1.0);
    }

    /// Bump com a força do evento `SetCameraBop`.
    pub fn bump_by(&mut self, intensity: f32) {
        self.zoom += Self::BUMP * intensity;
        self.hud_zoom += 0.03 * intensity;
    }

    pub fn update(&mut self, dt: f32) {
        let frames = dt * 60.0;
        // FNF: lerp 0.04 por frame a 60 fps.
        let follow = 1.0 - (1.0 - (0.04 * self.speed).min(1.0)).powf(frames);
        self.pos += (self.target - self.pos) * follow;
        // FNF: zoom = lerp(default, zoom, 0.95) por frame.
        let back = 1.0 - 0.95f32.powf(frames);
        self.zoom += (self.default_zoom - self.zoom) * back;
        self.hud_zoom += (1.0 - self.hud_zoom) * back;
        self.shake.1 -= dt;
        self.shake_offset = if self.shake.1 > 0.0 {
            let mut side = |size: f32| (self.shake_rng.next_f32() * 2.0 - 1.0) * self.shake.0 * size;
            vec2(side(VIRTUAL_W), side(VIRTUAL_H))
        } else {
            Vec2::ZERO
        };
    }

    /// Canto superior esquerdo da visão (o `scroll` do Flixel).
    pub fn scroll(&self) -> Vec2 {
        self.pos - vec2(VIRTUAL_W / 2.0, VIRTUAL_H / 2.0)
    }

    /// Onde desenhar algo em `world` com fator de parallax `factor` para que,
    /// pela câmera do mundo, apareça como no Flixel (`pos - scroll * factor`).
    pub fn parallax(&self, world: Vec2, factor: Vec2) -> Vec2 {
        world + self.scroll() * (Vec2::ONE - factor)
    }

    pub fn camera(&self) -> Camera2D {
        crate::render::world_camera(self.pos, self.zoom * self.by)
    }

    /// Câmera do mundo no contrato (`SetView`): mesmo centro e zoom de [`camera`](Self::camera).
    pub fn view(&self) -> View {
        View { center: (self.pos + self.shake_offset).into(), zoom: self.zoom * self.by, angle: self.angle }
    }
}

/// Pasta de atlas do Animate de uma camada (`images/<img>/Animation.json`),
/// nas raízes ou na pasta da semana.
pub fn find_layer_atlas_dir(image: &str, directory: Option<&str>) -> Option<std::path::PathBuf> {
    let (lib, path) = match image.split_once(':') {
        Some((l, p)) => (Some(l), p),
        None => (None, image),
    };
    let rel = format!("images/{path}/Animation.json");
    assets::find_asset(&rel)
        .or_else(|| find_in_libs(&rel, lib, directory))
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
}

/// Arquivo da semana do stage (`assets/<directory>/<rel>`) ou das raízes.
pub fn find_stage_asset(rel: &str, directory: Option<&str>) -> Option<std::path::PathBuf> {
    find_in_libs(rel, None, directory).or_else(|| assets::find_asset(rel))
}

/// Gráfico carregado de uma camada (texturas do contrato [`crate::gfx`]).
pub enum LayerGraphic {
    Texture(Tex),
    Sparrow(Sprite2D),
    /// Atlas do Animate (em caixa: bem maior que as outras variantes) + caixa local (min, max) da linha do tempo da
    /// animação inicial, calculada na carga.
    Animate(Box<AnimateSprite2D>, (Vec2, Vec2)),
}

impl LayerGraphic {
    fn release(self, store: &mut dyn TextureStore) {
        match self {
            Self::Texture(t) => store.release(t.id),
            Self::Sparrow(sp) => store.release(sp.tex.id),
            Self::Animate(mut a, _) => a.release(store),
        }
    }
}

/// Estado mutável de uma camada (scripts de stage).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerState {
    /// Substitui o `x` do JSON (trem do Philly).
    pub x: Option<f32>,
    pub y: Option<f32>,
    /// Substitui o `angle` do JSON (graus).
    pub angle: Option<f32>,
    /// Substitui a opacidade do JSON (clarões).
    pub alpha: Option<f32>,
    pub tint: Color,
    /// Substitui a cor da camada.
    pub color: Option<[u8; 3]>,
    /// Substitui a escala da camada.
    pub scale: Option<[f32; 2]>,
    /// Quanto uma barra está cheia.
    pub fill: Option<f32>,
    /// O shader dela.
    pub fx: crate::screen_fx::FxClock,
    pub visible: bool,
}

/// Como está o dono dos props que são parte de um personagem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Host {
    pub pos: Vec2,
    pub alpha: f32,
    pub tint: [f32; 3],
    pub idle: bool,
}

impl Default for Host {
    fn default() -> Self {
        Self { pos: Vec2::ZERO, alpha: 1.0, tint: [1.0; 3], idle: true }
    }
}

impl Default for LayerState {
    fn default() -> Self {
        Self { x: None, y: None, angle: None, alpha: None, tint: WHITE, color: None, scale: None, fill: None, fx: Default::default(), visible: true }
    }
}

pub struct Stage {
    pub name: String,
    pub data: StageData,
    graphics: Vec<Option<LayerGraphic>>,
    pub states: Vec<LayerState>,
    /// Na ordem de [`crate::stage_setup`]; quem monta a cena os põe em dia a cada quadro.
    pub hosts: [Host; 3],
    /// Fontes do mod que os textos usam, nas vagas 1 em diante de [`FontId::Mod`].
    pub fonts: Vec<String>,
    /// Luz de todas as camadas (1 = normal): o cenário escurece sem os personagens.
    pub light: f32,
    /// Setas embaixo: os props com [`Mirror`](crate::stage_setup::Mirror) trocam de lado. Pode mudar no meio da música.
    pub downscroll: bool,
    /// Sem os shaders que piscam.
    pub calm: bool,
    dances: Vec<Option<LayerDance>>,
    /// Relógio dos props que se movem sozinhos (s) e tempo da música (ms).
    clock: f32,
    song_ms: f64,
    /// Num cenário montado por script: a animação de cada camada e quando ela começou (tempo da música). Vazio nos outros.
    playing: Vec<Option<Playing>>,
    /// Vídeos do cenário e a camada de cada um.
    clips: Vec<(usize, SongClip)>,
}

/// Animação de uma camada que segue o tempo da música.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Playing {
    /// Índice em [`StageLayer::animations`].
    anim: usize,
    at_ms: f64,
    first: u32,
}

/// Dança de um prop com `danceEvery` (`Bopper` do v0.8). Nomes prontos: dançar não monta texto.
#[derive(Debug, Clone, PartialEq)]
struct LayerDance {
    every_steps: i64,
    /// `danceLeft`/`danceRight`, ou `idle` nos dois.
    anims: [String; 2],
    right: bool,
}

impl LayerDance {
    fn new(l: &StageLayer, suffix: &str) -> Option<Self> {
        let every_steps = (l.dance_every * 4.0).round() as i64;
        // Sem a versão com o sufixo, a comum (como o `correctAnimationName`).
        let pick = |n: &str| {
            let full = format!("{n}{suffix}");
            if l.has_anim(&full) { full } else { n.to_string() }
        };
        let anims = if l.has_anim("danceLeft") { [pick("danceLeft"), pick("danceRight")] } else { [pick("idle"), pick("idle")] };
        (every_steps > 0 && l.has_anim(&anims[0])).then_some(Self { every_steps, anims, right: false })
    }
}

fn clips_of(data: &StageData) -> Vec<(usize, SongClip)> {
    let props = data.setup.iter().flat_map(|s| s.props.iter().enumerate());
    props.filter_map(|(i, p)| p.video.as_ref().map(|v| (i, SongClip::new(v.file.clone(), v.size, v.start_ms, v.looped)))).collect()
}

impl Stage {
    /// Sem texturas (tudo em fallback). Não precisa de janela.
    pub fn placeholder(name: &str, data: StageData) -> Self {
        let n = data.layers.len();
        let dances = data.layers.iter().map(|l| LayerDance::new(l, "")).collect();
        let mut stage = Self { name: name.into(), hosts: Default::default(), fonts: Vec::new(), data, graphics: (0..n).map(|_| None).collect(), states: vec![LayerState::default(); n], dances, light: 1.0, clock: 0.0, song_ms: 0.0, downscroll: false, calm: false, playing: Vec::new(), clips: Vec::new() };
        stage.clips = clips_of(&stage.data);
        stage.rewind();
        stage
    }

    /// Carrega dados e gráficos no painter global do macroquad. Precisa da janela.
    pub fn load(name: &str) -> Self {
        crate::gfx::mq::with_global(|p| Self::load_with(p, name))
            .unwrap_or_else(|| Self::placeholder(name, StageData::builtin_stage()))
    }

    /// Carrega dados e gráficos no `store`.
    /// O primeiro de [`stage_chain`] que existir e tiver algo para mostrar; senão o stage padrão embutido. Um stage com
    /// camadas em que nenhuma carrega (as imagens são de outro pacote) seria um fundo vazio: passa ao próximo. Com só
    /// parte das imagens, vale: a camada que falta não é desenhada e as outras mantêm a ordem.
    pub fn load_with(store: &mut dyn TextureStore, name: &str) -> Self {
        Self::load_for(store, name, &SongContext::default())
    }

    /// [`load_with`](Self::load_with) para uma música: vale também o que o script do cenário só faz nela.
    pub fn load_for(store: &mut dyn TextureStore, name: &str, song: &SongContext) -> Self {
        Self::load_cast(store, name, song, &Cast::default())
    }

    /// [`load_for`](Self::load_for) com o elenco: um cenário que só o script monta sai como ele o calcula.
    pub fn load_cast(store: &mut dyn TextureStore, name: &str, song: &SongContext, cast: &Cast) -> Self {
        let _scope = crate::preload::scope(format!("stage:{name}"));
        for candidate in stage_chain(name) {
            let Some(mut data) = StageData::find_json(candidate) else { continue };
            data.native_setup(candidate);
            let built = data.apply_script_setup(candidate, cast);
            data.apply_board(candidate, cast.board.as_ref());
            if !built {
                data.apply_stub_preset(candidate);
            }
            if let Some(script) = crate::script_entry::stage_script(candidate) {
                let mut look = crate::stage_look::parse_for(&script, song);
                if built {
                    // Já entraram na montagem, com as contas e as condições resolvidas.
                    (look.zoom, look.script_props) = (None, Vec::new());
                    look.props.clear();
                }
                data.apply_look(candidate, &look);
                data.add_script_props(&look.script_props);
            }
            data.inherit_zoom(candidate);
            let mut s = Self::from_data_with(store, candidate, data);
            if s.is_blank() {
                eprintln!("[stage] `{candidate}`: nenhuma das {} imagens foi encontrada", s.data.layers.len());
                s.release(store);
                continue;
            }
            if candidate != name {
                eprintln!("[stage] `{name}` não existe nos assets: usando `{candidate}`");
            }
            return s;
        }
        if name != "stage" {
            eprintln!("[stage] `{name}` sem cenário nos assets: usando o stage padrão");
            // O palco do V-Slice põe os personagens pelos pés; no embutido, os do V-Slice ficariam fora do chão.
            let palco = DEFAULT_STAGES.iter().find(|s| !DEFAULT_STAGES.contains(&name) && StageData::find_json(s).is_some());
            if let Some(palco) = palco {
                return Self::load_cast(store, palco, song, cast);
            }
        }
        let mut data = StageData::builtin_stage();
        // Na Psych um cenário pode ser só o `.lua`: o palco comum não entra por trás dele.
        if cast.board.as_ref().is_some_and(|b| b.props.iter().any(|p| !p.screen)) && !crate::script_entry::stage_scripts(name).is_empty() {
            data.layers.clear();
        }
        data.apply_board(name, cast.board.as_ref());
        Self::from_data_with(store, name, data)
    }

    /// Só os sprites de `setup`, sem cenário (a camada que um script põe por cima do Game Over).
    pub(crate) fn of_props(store: &mut dyn TextureStore, name: &str, setup: StageSetup) -> Self {
        let layers = setup.props.iter().map(StageLayer::from_setup).collect();
        Self::from_data_with(store, name, StageData { layers, setup: Some(Box::new(setup)), ..StageData::builtin_stage() })
    }

    fn from_data_with(store: &mut dyn TextureStore, name: &str, data: StageData) -> Self {
        let mut shared = SharedStore::new(store);
        // Num cenário montado por script, cada prop diz em que trechos da música aparece.
        let spans = data.setup.as_ref().filter(|s| s.branch.is_none() && s.props.len() == data.layers.len()).map(|s| crate::cast_plan::props(s));
        let graphics: Vec<_> = data
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                shared.shown_in(spans.as_ref().and_then(|s| s.get(i)).map(Vec::as_slice));
                load_layer_graphic(&mut AdjustStore::new(&mut shared, l.adjust), l, data.directory.as_deref())
            })
            .collect();
        shared.shown_in(None);
        for (l, _) in data.layers.iter().zip(&graphics).filter(|(l, g)| g.is_none() && l.is_picture()) {
            eprintln!("[stage] WARN `{name}`: imagem `{}` não encontrada; camada fora", l.image);
        }
        let states = vec![LayerState::default(); data.layers.len()];
        let dances = data.layers.iter().map(|l| LayerDance::new(l, "")).collect();
        let mut stage = Self { name: name.into(), hosts: Default::default(), fonts: Vec::new(), data, graphics, states, dances, light: 1.0, clock: 0.0, song_ms: 0.0, downscroll: false, calm: false, playing: Vec::new(), clips: Vec::new() };
        stage.clips = clips_of(&stage.data);
        stage.rewind();
        stage
    }

    /// Tem camadas, mas nenhuma com gráfico nem substituto geométrico.
    fn is_blank(&self) -> bool {
        !self.data.layers.is_empty()
            && self.data.layers.iter().zip(&self.graphics).all(|(l, g)| g.is_none() && l.is_picture())
    }

    /// Devolve as texturas ao `store` de onde vieram (as camadas passam ao fallback geométrico, se houver).
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        for g in &mut self.graphics {
            if let Some(g) = g.take() {
                g.release(store);
            }
        }
        self.clips.iter_mut().for_each(|(_, c)| c.release(store));
    }

    /// Passa os quadros novos dos vídeos do cenário para as texturas deles: uma vez por quadro, fora do desenho.
    pub fn sync_clips(&mut self, store: &mut dyn TextureStore) {
        self.clips.iter_mut().for_each(|(_, c)| c.sync(store));
    }

    /// Alguma imagem que as camadas pedem não foi achada?
    pub(crate) fn misses_images(&self) -> bool {
        self.data.layers.iter().zip(&self.graphics).any(|(l, g)| g.is_none() && l.is_picture())
    }

    pub fn camera(&self) -> StageCamera {
        StageCamera::new(self.data.default_zoom, self.data.camera_speed)
    }

    pub fn loaded_textures(&self) -> usize {
        self.graphics.iter().filter(|t| t.is_some()).count()
    }

    pub fn layer_index(&self, name: &str) -> Option<usize> {
        self.data.layers.iter().position(|l| l.name == name)
    }

    /// Tamanho de um quadro da camada `i`, sem escala.
    pub fn layer_size(&self, i: usize) -> Option<[f32; 2]> {
        match self.graphics.get(i)?.as_ref()? {
            LayerGraphic::Texture(t) => Some([t.w, t.h]),
            LayerGraphic::Sparrow(sp) => sp.atlas.frame_clamped(0).map(|f| f.logical_size().into()),
            LayerGraphic::Animate(_, (a, b)) => Some((*b - *a).into()),
        }
    }

    /// Toca uma animação de um prop animado. `false` se não existir.
    pub fn play_layer_anim(&mut self, layer: &str, anim: &str) -> bool {
        let Some(i) = self.layer_index(layer) else { return false };
        match &mut self.graphics[i] {
            Some(LayerGraphic::Animate(a, _)) => a.play(anim, true),
            Some(LayerGraphic::Sparrow(sp)) => sp.play(anim, true),
            _ => false,
        }
    }

    /// Props com `danceEvery` dançam nos steps deles (a contagem antes da música também conta).
    pub fn on_step(&mut self, step: i64) {
        for (dance, g) in self.dances.iter_mut().zip(&mut self.graphics) {
            let Some(d) = dance.as_mut().filter(|d| step.rem_euclid(d.every_steps) == 0) else { continue };
            let anim = &d.anims[d.right as usize];
            d.right = !d.right;
            match g {
                Some(LayerGraphic::Animate(a, _)) => a.play(anim, true),
                Some(LayerGraphic::Sparrow(sp)) => sp.play(anim, true),
                _ => false,
            };
        }
    }

    /// `danceEvery` de um prop animado, mudado no meio da música. 0 = para.
    pub fn set_layer_bop(&mut self, layer: &str, beats: f64) {
        let Some(i) = self.layer_index(layer) else { return };
        let mut l = self.data.layers[i].clone();
        l.dance_every = if beats.is_finite() { beats.max(0.0) as f32 } else { return };
        self.dances[i] = LayerDance::new(&l, "");
    }

    /// Troca a dança de um prop pela versão com sufixo (`danceLeft-scared`), se ele a tiver.
    pub fn set_dance_suffix(&mut self, layer: &str, suffix: &str) {
        if let Some(i) = self.layer_index(layer) {
            self.dances[i] = LayerDance::new(&self.data.layers[i], suffix);
        }
    }

    /// Volta posição, cor e dança dos props ao começo (reinício da música).
    pub fn reset_layers(&mut self) {
        self.states.fill(LayerState::default());
        (self.clock, self.song_ms) = (0.0, 0.0);
        self.rewind();
        for (d, l) in self.dances.iter_mut().zip(&self.data.layers) {
            // Um evento pode ter mudado a velocidade, e até parado a dança.
            let own = LayerDance::new(l, "");
            if d.as_ref().map(|d| d.every_steps) != own.as_ref().map(|d| d.every_steps) {
                *d = own;
            }
            d.iter_mut().for_each(|d| d.right = false);
        }
    }

    /// Cenário de `setup` com folhas de mentira: `frames` quadros por animação.
    #[cfg(test)]
    pub(crate) fn layer_pos(&self, i: usize) -> Vec2 {
        self.layer_now(i).0.into()
    }

    #[cfg(test)]
    pub(crate) fn of_setup(setup: StageSetup, frames: usize) -> Self {
        let mut data = StageData::from_vslice_str(r#"{"cameraZoom": 1, "characters": {}, "props": []}"#).unwrap();
        data.layers = setup.props.iter().map(StageLayer::from_setup).collect();
        data.default_zoom = setup.zoom;
        data.setup = Some(Box::new(setup));
        let mut stage = Self::placeholder("teste", data);
        for (l, g) in stage.data.layers.iter().zip(&mut stage.graphics).filter(|(l, _)| !l.animations.is_empty()) {
            let sub = |p: &str| (0..frames).map(|i| format!(r#"<SubTexture name="{p}{i:04}" x="0" y="0" width="10" height="10"/>"#)).collect::<String>();
            let xml = format!("<TextureAtlas>{}</TextureAtlas>", l.animations.iter().map(|a| sub(&a.prefix)).collect::<String>());
            let mut sp = Sprite2D::new(crate::sparrow::SparrowAtlas::parse(&xml).unwrap(), Tex { id: crate::gfx::TexId(9), w: 10.0, h: 10.0 });
            for a in &l.animations {
                assert!(sp.add_by_prefix(&a.name, &a.prefix, a.frame_rate.unwrap(), a.looped));
            }
            *g = Some(LayerGraphic::Sparrow(sp));
        }
        stage.rewind();
        stage
    }

    /// Num cenário montado por script, volta ao começo da contagem.
    fn rewind(&mut self) {
        let Some(setup) = &self.data.setup else { return };
        self.song_ms = setup.start_ms;
        self.clips.iter_mut().for_each(|(_, c)| c.rewind());
        self.playing.clear();
        self.playing.extend(setup.props.iter().map(|p| p.playing.then_some(Playing { anim: 0, at_ms: setup.start_ms, first: 0 })));
        self.follow_song();
    }

    /// Recomeça a animação `anim` da camada `i` como se fosse em `at_ms` da música, no quadro `first`. `false` se ela não existir.
    pub fn play_layer_at(&mut self, i: usize, anim: &str, at_ms: f64, first: u32) -> bool {
        let known = self.data.layers.get(i).and_then(|l| l.animations.iter().position(|a| a.name == anim));
        let (Some(anim), Some(slot)) = (known, self.playing.get_mut(i)) else { return false };
        *slot = Some(Playing { anim, at_ms, first });
        true
    }

    /// Quem segue um prop agora: o quadro dele (parado) e quanto sai do lugar (cantando). `None` = ninguém o conduz.
    pub fn lead_of(&self, who: usize) -> Option<(usize, [f32; 3])> {
        self.data.layers.iter().enumerate().find_map(|(i, l)| {
            let o = l.owner.as_ref().filter(|o| o.leads && o.who == who)?;
            let Some(LayerGraphic::Sparrow(sp)) = self.graphics.get(i)? else { return None };
            if self.layer_now(i).1 <= 0.0 {
                return None;
            }
            let (at, count) = (sp.player.cursor(), sp.player.current_len().max(1));
            Some((at, o.sing.get(at * o.sing.len() / count).copied().unwrap_or_default()))
        })
    }

    /// `(animação, quadro)` que a camada `i` mostra, num cenário montado por script.
    pub fn layer_frame(&self, i: usize) -> Option<(&str, usize)> {
        let Some(LayerGraphic::Sparrow(sp)) = self.graphics.get(i)? else { return None };
        Some((sp.player.current()?, sp.player.cursor()))
    }

    /// Relógio e quadros de um cenário montado por script: saem só do tempo da música.
    fn follow_song(&mut self) {
        let Some(setup) = &self.data.setup else { return };
        self.clock = ((self.song_ms - setup.start_ms).max(0.0) / 1000.0) as f32;
        self.clips.iter_mut().for_each(|(_, c)| c.follow(self.song_ms));
        for (((layer, g), dance), p) in self.data.layers.iter().zip(&mut self.graphics).zip(&self.dances).zip(&self.playing) {
            let (Some(LayerGraphic::Sparrow(sp)), None) = (g, dance) else { continue };
            match p {
                Some(p) => sp.player.seek(&layer.animations[p.anim].name, ((self.song_ms - p.at_ms) / 1000.0) as f32, p.first),
                // Ninguém mandou tocar: o primeiro quadro, parado.
                None => layer.animations.first().is_some_and(|a| sp.player.seek(&a.name, 0.0, 0)),
            };
        }
    }

    pub fn set_layer_x(&mut self, layer: &str, x: f32) {
        if let Some(i) = self.layer_index(layer) {
            self.states[i].x = Some(x);
        }
    }

    /// Afasta um prop, na vertical, do lugar que o JSON lhe dá.
    pub fn shift_layer_y(&mut self, layer: &str, dy: f32) {
        if let Some(i) = self.layer_index(layer) {
            self.states[i].y = Some(self.data.layers[i].y + dy);
        }
    }

    /// Posição e giro absolutos de um prop (carros, tanque).
    pub fn set_layer_place(&mut self, layer: &str, [x, y]: [f32; 2], angle: f32) {
        if let Some(i) = self.layer_index(layer) {
            let s = &mut self.states[i];
            (s.x, s.y, s.angle) = (Some(x), Some(y), Some(angle));
        }
    }

    /// Posição e opacidade da camada `i` no lugar das do cenário.
    pub fn set_layer_state(&mut self, i: usize, pos: Option<[f32; 2]>, alpha: Option<f32>) {
        let Some(s) = self.states.get_mut(i) else { return };
        if let Some([x, y]) = pos {
            (s.x, s.y) = (Some(x), Some(y));
        }
        s.alpha = alpha.or(s.alpha);
    }

    /// Posição e opacidade da camada `i` neste instante.
    pub fn layer_now(&self, i: usize) -> ([f32; 2], f32) {
        let (Some(l), Some(s)) = (self.data.layers.get(i), self.states.get(i)) else { return Default::default() };
        ([s.x.unwrap_or(l.x), s.y.unwrap_or(l.y)], s.alpha.unwrap_or(l.alpha))
    }

    /// Opacidade no lugar da do JSON.
    pub fn set_layer_alpha(&mut self, layer: &str, alpha: f32) {
        if let Some(i) = self.layer_index(layer) {
            self.states[i].alpha = Some(alpha);
        }
    }

    /// Tempo da música, para os props que se movem com ela.
    pub fn set_song_ms(&mut self, song_ms: f64) {
        self.song_ms = song_ms;
    }

    /// Um frame de conversa, antes da contagem: o fundo se mexe, mas a música não anda.
    pub fn idle(&mut self, dt: f32) {
        if self.data.setup.is_some() {
            self.song_ms += f64::from(dt) * 1000.0;
        }
        self.update(dt);
    }

    pub fn set_layer_tint(&mut self, layer: &str, tint: Color) {
        if let Some(i) = self.layer_index(layer) {
            self.states[i].tint = tint;
        }
    }

    /// Avança as animações dos props; animação não-loop que terminou volta à inicial.
    pub fn update(&mut self, dt: f32) {
        self.clock += dt;
        let scripted = self.data.setup.is_some();
        if scripted {
            self.follow_song();
        }
        for ((layer, g), dance) in self.data.layers.iter().zip(self.graphics.iter_mut()).zip(&self.dances) {
            // Quem dança espera o próximo passo no último quadro.
            let rests = dance.is_none();
            if scripted && rests {
                continue;
            }
            let start = layer.starting_animation.as_deref().or(layer.animations.first().map(|a| a.name.as_str()));
            match g {
                Some(LayerGraphic::Animate(a, _)) => {
                    a.update(dt);
                    if rests && a.player.is_finished() {
                        if let Some(s) = start {
                            let cur_is_start = a.player.current().is_some_and(|(anim, _)| a.player.anims.get(s).is_some_and(|x| x.source == anim.source));
                            if !cur_is_start {
                                a.play(s, true);
                            }
                        }
                    }
                }
                Some(LayerGraphic::Sparrow(sp)) => {
                    sp.update(dt);
                    if rests && sp.player.is_finished() && sp.player.current() != start {
                        if let Some(s) = start {
                            sp.play(s, true);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Empilha as camadas de trás (`front == false`) ou da frente. Espera a câmera do mundo
    /// ([`StageCamera::view`]) já ativa na lista. Não aloca.
    pub fn render_layers(&self, out: &mut RenderList, cam: &StageCamera, front: bool) {
        for i in 0..self.data.layers.len() {
            if self.data.layers[i].front == front && !self.data.layers[i].screen {
                self.render_layer(out, cam, i);
            }
        }
    }

    /// v0.8: as camadas a partir de `from` com `zIndex` até `z` (no empate o prop vem antes do personagem). Devolve a
    /// próxima camada a desenhar.
    pub fn render_layers_until(&self, out: &mut RenderList, cam: &StageCamera, from: usize, z: i32) -> usize {
        let mut i = from;
        while let Some(l) = self.data.layers.get(i).filter(|l| l.z <= z) {
            if !l.screen {
                self.render_layer(out, cam, i);
            }
            i += 1;
        }
        i
    }

    /// As camadas da câmera da tela, por cima do mundo pronto.
    pub fn render_screen_layers(&self, out: &mut RenderList, cam: &StageCamera) {
        self.render_on_screen(out, cam, false);
    }

    /// Alguma camada fica entre as notas e a barra de vida?
    pub fn covers_notes(&self) -> bool {
        self.data.layers.iter().any(|l| l.screen && l.over_notes && !l.over_hud)
    }

    /// As camadas da tela de um dos lados das notas.
    pub fn render_on_screen(&self, out: &mut RenderList, cam: &StageCamera, over_notes: bool) {
        for i in 0..self.data.layers.len() {
            let l = &self.data.layers[i];
            if l.screen && !l.over_hud && l.over_notes == over_notes {
                self.render_layer(out, cam, i);
            }
        }
    }

    /// As camadas que cobrem até o HUD.
    pub fn render_over_hud(&self, out: &mut RenderList, cam: &StageCamera) {
        for i in 0..self.data.layers.len() {
            if self.data.layers[i].screen && self.data.layers[i].over_hud {
                self.render_layer(out, cam, i);
            }
        }
    }

    fn render_layer(&self, out: &mut RenderList, cam: &StageCamera, i: usize) {
        let start = out.len();
        self.draw_layer(out, cam, i);
        if let Some(p) = self.states[i].fx.pack(self.song_ms, self.calm) {
            out.shade_since(start, p);
        }
    }

    fn draw_layer(&self, out: &mut RenderList, cam: &StageCamera, i: usize) {
        let (layer, g, st) = (&self.data.layers[i], &self.graphics[i], &self.states[i]);
        if !st.visible {
            return;
        }
        let host = layer.owner.as_ref().and_then(|o| Some((self.hosts.get(o.who)?, o.idle_only)));
        if host.is_some_and(|(h, idle_only)| idle_only && !h.idle) {
            return;
        }
        let host = host.map(|h| *h.0).unwrap_or_default();
        let m = &layer.motion;
        let formula = |f: &Option<Formula>| f.as_ref().map(|f| f.eval(self.song_ms as f32, self.clock));
        let place = |st: Option<f32>, f: &Option<Formula>, json: f32, speed: f32| {
            st.or_else(|| formula(f)).unwrap_or(json) + speed * self.clock
        };
        let mut world = vec2(place(st.x, &m.x, layer.x, m.velocity[0]), place(st.y, &m.y, layer.y, m.velocity[1]));
        if m.centered || m.from_center {
            let size = match g {
                Some(LayerGraphic::Texture(t)) => vec2(t.w, t.h),
                Some(LayerGraphic::Sparrow(sp)) => sp.frame().logical_size(),
                _ => Vec2::ZERO,
            };
            let scaled = size * Vec2::from(st.scale.unwrap_or(layer.scale));
            if m.centered {
                let middle = (vec2(VIRTUAL_W, VIRTUAL_H) - if m.from_center { size } else { scaled }) / 2.0;
                world = middle + vec2(m.velocity[0], m.velocity[1]) * self.clock;
            }
            if m.from_center {
                world += (size - scaled) / 2.0;
            }
        }
        world += host.pos;
        let mirror = layer.mirror.filter(|_| self.downscroll);
        if let Some(m) = mirror {
            world.y = m.rest.filter(|_| st.y.is_none()).unwrap_or(m.from - world.y);
        }
        let pos = cam.parallax(world, vec2(layer.scroll[0], layer.scroll[1]));
        let scale = Vec2::from(st.scale.unwrap_or(layer.scale));
        let current = match g {
            Some(LayerGraphic::Sparrow(sp)) => sp.player.current(),
            Some(LayerGraphic::Animate(a, _)) => a.player.current_name(),
            _ => None,
        };
        let pos = pos - layer.anim_offset(current) * scale;
        let rgb = st.color.unwrap_or(layer.color);
        let [red, green, blue] = std::array::from_fn(|i| f32::from(rgb[i]) / 255.0 * host.tint[i]);
        let opacity = st.tint.a * host.alpha * st.alpha.unwrap_or(layer.alpha);
        let color = color_u32(Color::new(st.tint.r * red * self.light, st.tint.g * green * self.light, st.tint.b * blue * self.light, opacity));
        if color & 0xFF == 0 {
            return; // `alpha: 0` até um script ligar: não gasta quad nem cópia de tela.
        }
        if m.repeat != [false; 2] {
            return self.render_repeated(out, cam, i, pos, color);
        }
        // `scale.set()` + `updateHitbox()` do Flixel: `pos` é o canto superior esquerdo depois da escala
        // (com escala negativa a imagem espelha dentro da mesma caixa).
        let corner = |size: Vec2| pos + size * (scale.abs() - scale) / 2.0;
        // Centro da caixa escalada (o `origin` do Flixel), em torno do qual o `angle` gira.
        let center = |size: Vec2| pos + size * scale.abs() / 2.0;
        let start = out.len();
        let angle = st.angle.or_else(|| formula(&m.angle)).unwrap_or(layer.angle);
        if let Some(t) = &layer.text {
            self.render_text(out, t, pos, color);
            return out.rotate_since(start, [pos.x + t.width / 2.0, pos.y + t.size / 2.0], angle.to_radians());
        }
        if let Some(size) = layer.video_size {
            let Some(picture) = self.clips.iter().find(|c| c.0 == i).and_then(|c| c.1.picture()) else { return };
            let (size, dest) = (Vec2::from(size), Vec2::from(size) * scale);
            let p = corner(size);
            let params = SpriteParams { dest_size: Some([dest.x, dest.y]), flip_x: layer.flip_x, ..Default::default() };
            out.sprite(picture, p.x, p.y, color, &params, layer.blend);
            return out.rotate_since(start, center(size).into(), angle.to_radians());
        }
        let pivot = match (g, layer.fallback) {
            (Some(LayerGraphic::Texture(t)), _) => {
                let size = vec2(t.w, t.h);
                let p = corner(size);
                let dest = size * scale;
                let params = SpriteParams { dest_size: Some([dest.x, dest.y]), flip_x: layer.flip_x, ..Default::default() };
                out.sprite(*t, p.x, p.y, color, &params, layer.blend);
                let mut next = dest.x;
                while dest.x >= 1.0 && next < layer.tile_w {
                    out.sprite(*t, p.x + next, p.y, color, &params, layer.blend);
                    next += dest.x;
                }
                center(size)
            }
            (Some(LayerGraphic::Sparrow(sp)), _) => {
                // Quadro lógico (sem o trim): o centro não treme de um quadro para o outro.
                let size = sp.frame().logical_size();
                sp.draw_blend(out, corner(size), scale, color, layer.flip_x, layer.blend);
                if let Some(cut) = layer.cut {
                    out.cut_since(start, pos.x + st.fill.unwrap_or(cut) * scale.x.abs());
                }
                center(size)
            }
            (Some(LayerGraphic::Animate(a, (min, max))), _) => {
                if layer.stage_matrix {
                    // A matriz do palco entra depois da escala, em torno do centro da caixa (flixel-animate).
                    let m = a.atlas.stage_matrix;
                    let origin = (*max - *min) * vec2(m.0[0], m.0[3]) / 2.0;
                    let local = Affine([scale.x, 0.0, 0.0, scale.y, -origin.x * scale.x, -origin.y * scale.y]);
                    let at = Affine([1.0, 0.0, 0.0, 1.0, pos.x + origin.x * scale.x, pos.y + origin.y * scale.y]);
                    a.draw_blend(out, at.then(&m.then(&local)), color, layer.blend);
                } else {
                    // O canto da caixa da linha do tempo inteira fica na posição do prop.
                    let p = corner(*max - *min) - *min * scale;
                    a.draw_blend(out, Affine([scale.x, 0.0, 0.0, scale.y, p.x, p.y]), color, layer.blend);
                }
                center(*max - *min)
            }
            (None, Some(fb)) if layer.bar.is_some() => {
                let size = fb.size() * scale;
                if let Some(b) = &layer.bar {
                    draw_bar(out, b, pos, size, st.fill.unwrap_or(b.value), [red, green, blue], opacity);
                }
                pos + size / 2.0
            }
            (None, Some(fb)) => {
                let fb = match fb {
                    // Um retângulo pintado no meio da música: a cor nova vale no lugar da dele.
                    LayerFallback::Solid { w, h, color } => LayerFallback::Solid { w, h, color: st.color.unwrap_or(color) },
                    fb => fb,
                };
                draw_fallback(out, fb, pos, scale, opacity);
                pos + fb.size() / 2.0 // as formas escalam pelo centro
            }
            (None, None) => return,
        };
        if layer.flip_y != mirror.is_some_and(|m| m.flip_y) {
            out.flip_y_since(start, pivot.y); // como no Flixel: espelha dentro da caixa, antes do giro
        }
        out.rotate_since(start, pivot.into(), angle.to_radians());
    }

    /// Texto de uma tela: as letras aparecem no ritmo dela.
    fn render_text(&self, out: &mut RenderList, t: &SetupText, pos: Vec2, color: u32) {
        let shown = match t.typing > 0.0 {
            true => ((self.song_ms - t.since_ms).max(0.0) / 1000.0 * f64::from(t.typing)) as usize,
            false => usize::MAX,
        };
        let end = t.text.char_indices().nth(shown).map_or(t.text.len(), |c| c.0);
        let (x, align) = if t.centered { (pos.x + t.width / 2.0, Align::Center) } else { (pos.x, Align::Left) };
        let [r, g, b] = t.color;
        let font = self.fonts.iter().position(|f| !t.font.is_empty() && *f == t.font).map_or(FontId::Vcr, |i| FontId::Mod(i as u8 + 1));
        let ink = u32::from_be_bytes([r, g, b, color as u8]);
        // Cada linha na sua altura: os backends desenham uma por vez.
        for (i, line) in t.text[..end].split('\n').enumerate() {
            let y = pos.y + t.size * (i + 1) as f32;
            if let Some((w, [r, g, b])) = t.border {
                let edge = u32::from_be_bytes([r, g, b, color as u8]);
                for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-0.7, -0.7), (0.7, 0.7), (-0.7, 0.7), (0.7, -0.7)] {
                    out.text(font, line, x + dx * w, y + dy * w, t.size, edge, align);
                }
            }
            out.text(font, line, x, y, t.size, ink, align);
        }
    }

    /// Prop que se repete sem fim (`FlxBackdrop`): só as cópias que aparecem na câmera.
    fn render_repeated(&self, out: &mut RenderList, cam: &StageCamera, i: usize, pos: Vec2, color: u32) {
        /// Cópias por eixo: mais que isto só com uma imagem minúscula.
        const MAX_COPIES: i32 = 40;
        let layer = &self.data.layers[i];
        let scale = Vec2::from(self.states[i].scale.unwrap_or(layer.scale)).abs();
        let size = match &self.graphics[i] {
            Some(LayerGraphic::Texture(t)) => vec2(t.w, t.h),
            Some(LayerGraphic::Sparrow(sp)) => sp.frame().logical_size(),
            _ => return,
        } * scale;
        let step = size + Vec2::from(layer.motion.gap).max(Vec2::ZERO);
        if size.x < 1.0 || size.y < 1.0 || cam.zoom <= 0.0 {
            return;
        }
        // Folga para o "bump" e o tremor.
        let (at, zoom) = if layer.screen { (vec2(VIRTUAL_W, VIRTUAL_H) / 2.0, 1.0) } else { (cam.pos, cam.zoom) };
        let half = vec2(VIRTUAL_W, VIRTUAL_H) / 2.0 / zoom + 32.0;
        let (min, max) = (at - half, at + half);
        let span = |on: bool, at: f32, step: f32, lo: f32, hi: f32| {
            if !on {
                return (at, 1);
            }
            let first = at + ((lo - at) / step).floor() * step;
            (first, (((hi - first) / step).ceil() as i32).clamp(1, MAX_COPIES))
        };
        let [rx, ry] = layer.motion.repeat;
        let (x0, nx) = span(rx, pos.x, step.x, min.x, max.x);
        let (y0, ny) = span(ry, pos.y, step.y, min.y, max.y);
        for (ix, iy) in (0..ny).flat_map(|iy| (0..nx).map(move |ix| (ix, iy))) {
            let p = vec2(x0 + ix as f32 * step.x, y0 + iy as f32 * step.y);
            match &self.graphics[i] {
                Some(LayerGraphic::Texture(t)) => {
                    let params = SpriteParams { dest_size: Some([size.x, size.y]), flip_x: layer.flip_x, ..Default::default() };
                    out.sprite(*t, p.x, p.y, color, &params, layer.blend);
                }
                Some(LayerGraphic::Sparrow(sp)) => sp.draw_blend(out, p, scale, color, layer.flip_x, layer.blend),
                _ => {}
            }
        }
    }
}

/// Durante a carga de um cenário, a mesma imagem em várias camadas é uma textura só (um corredor de cinco trechos usa cinco
/// vezes a mesma folha de 8192²). Na devolução os ids se repetem, e o store de baixo ignora os repetidos.
pub(crate) struct SharedStore<'a> {
    inner: &'a mut dyn TextureStore,
    /// Arquivo, filtro, textura e quantas camadas a usam.
    seen: Vec<(std::path::PathBuf, Filter, Tex, u32)>,
}

impl<'a> SharedStore<'a> {
    pub(crate) fn new(inner: &'a mut dyn TextureStore) -> Self {
        Self { inner, seen: Vec::new() }
    }
}

impl TextureStore for SharedStore<'_> {
    fn load_image(&mut self, path: &std::path::Path, filter: Filter) -> Result<Tex, GfxError> {
        if let Some((.., tex, uses)) = self.seen.iter_mut().find(|s| s.0 == path && s.1 == filter) {
            *uses += 1;
            let tex = *tex;
            self.inner.shared(tex.id);
            return Ok(tex);
        }
        let tex = self.inner.load_image(path, filter)?;
        self.seen.push((path.into(), filter, tex, 1));
        Ok(tex)
    }

    fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], filter: Filter) -> Result<Tex, GfxError> {
        self.inner.upload_rgba(w, h, rgba, filter)
    }

    fn release(&mut self, id: TexId) {
        if let Some(i) = self.seen.iter().position(|s| s.2.id == id) {
            self.seen[i].3 -= 1;
            if self.seen[i].3 > 0 {
                return;
            }
            self.seen.swap_remove(i);
        }
        self.inner.release(id);
    }

    fn shown_in(&mut self, spans: Option<&[crate::gfx::stream::Span]>) {
        self.inner.shown_in(spans);
    }
}

impl Stage {
    /// Troca o texto da camada `i`.
    pub fn retext(&mut self, i: usize, text: String) {
        if let Some(t) = self.data.layers.get_mut(i).and_then(|l| l.text.as_mut()) {
            t.text = text;
        }
    }
}

impl Target for Stage {
    /// Só as mudanças dos props.
    fn start(&mut self, cue: &Cue) -> Option<[f32; 2]> {
        match &cue.change {
            Change::PropPos(p, _) => Some(cue.from.unwrap_or_else(|| self.layer_now(*p).0)),
            Change::PropAlpha(p, _) => Some([self.layer_now(*p).1, 0.0]),
            Change::PropAngle(p, _) => Some([self.states.get(*p)?.angle.unwrap_or(self.data.layers.get(*p)?.angle), 0.0]),
            Change::PropTint(p, _) => Some([crate::stage_setup::pack(self.states.get(*p)?.color.unwrap_or(self.data.layers.get(*p)?.color)), 0.0]),
            Change::PropScale(p, _) => Some(self.states.get(*p)?.scale.unwrap_or(self.data.layers.get(*p)?.scale)),
            Change::PropBar(p, _) => Some([self.states.get(*p)?.fill.or_else(|| { let l = self.data.layers.get(*p)?; l.bar.map(|b| b.value).or(l.cut) })?, 0.0]),
            Change::PropFx(p, to) => Some([self.states.get(*p)?.fx.start(to), 0.0]),
            Change::PropPlay(p, anim, first) => {
                self.play_layer_at(*p, anim, cue.at_ms, *first);
                None
            }
            _ => None,
        }
    }

    fn set(&mut self, change: &Change, from: [f32; 2], k: f32) {
        match change {
            Change::PropPos(p, to) => self.set_layer_state(*p, Some([mix(from[0], to[0], k), mix(from[1], to[1], k)]), None),
            Change::PropAlpha(p, a) => self.set_layer_state(*p, None, Some(mix(from[0], *a, k))),
            Change::PropAngle(p, a) => {
                if let Some(s) = self.states.get_mut(*p) {
                    s.angle = Some(mix(from[0], *a, k));
                }
            }
            Change::PropScale(p, to) => {
                if let Some(s) = self.states.get_mut(*p) {
                    s.scale = Some([mix(from[0], to[0], k), mix(from[1], to[1], k)]);
                }
            }
            Change::PropBar(p, v) => {
                if let Some(s) = self.states.get_mut(*p) {
                    s.fill = Some(mix(from[0], *v, k));
                }
            }
            Change::PropFx(p, to) => {
                let now = self.song_ms;
                if let Some(s) = self.states.get_mut(*p) {
                    s.fx.set(crate::screen_fx::SpriteFx { force: mix(from[0], to.force, k), ..*to }, now);
                }
            }
            Change::PropTint(p, c) => {
                if let Some(s) = self.states.get_mut(*p) {
                    s.color = Some(crate::stage_setup::mix_color(from[0], *c, k));
                }
            }
            _ => {}
        }
    }
}

/// Uma barra de vida do mod: o fundo inteiro e, por cima, a parte cheia.
fn draw_bar(out: &mut RenderList, b: &crate::stage_setup::Bar, at: Vec2, size: Vec2, value: f32, tint: [f32; 3], opacity: f32) {
    use crate::stage_setup::BarFrom;
    let ink = |c: [u8; 4]| color_u32(Color::new(f32::from(c[0]) / 255.0 * tint[0], f32::from(c[1]) / 255.0 * tint[1], f32::from(c[2]) / 255.0 * tint[2], f32::from(c[3]) / 255.0 * opacity));
    let k = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
    let (w, h) = match b.from {
        BarFrom::Left | BarFrom::Right => (size.x * k, size.y),
        BarFrom::Top | BarFrom::Bottom => (size.x, size.y * k),
    };
    let x = if b.from == BarFrom::Right { at.x + size.x - w } else { at.x };
    let y = if b.from == BarFrom::Bottom { at.y + size.y - h } else { at.y };
    if b.empty[3] > 0 {
        out.rect(at.x, at.y, size.x, size.y, ink(b.empty));
    }
    if w > 0.0 && h > 0.0 {
        out.rect(x, y, w, h, ink(b.fill));
    }
}

/// Carrega o gráfico de uma camada no `store`: atlas do Animate, Sparrow animado ou
/// PNG estático (nessa ordem conforme `animType`); `None` se faltar tudo.
/// Tentativas descartadas devolvem as texturas ao `store`.
fn load_layer_graphic(store: &mut dyn TextureStore, l: &StageLayer, directory: Option<&str>) -> Option<LayerGraphic> {
    if l.image.is_empty() {
        return None;
    }
    let anims = &l.animations;
    if l.anim_type.as_deref() == Some("animateatlas") {
        if let Some(mut a) = find_layer_atlas_dir(&l.image, directory).and_then(|d| AnimateSprite2D::load(store, &d)) {
            for an in anims {
                if !a.add(&an.name, &an.prefix, &an.frame_indices, an.frame_rate.unwrap_or(0.0), an.looped) {
                    eprintln!("[stage] {}: animação `{}` (`{}`) não está no atlas", l.name, an.name, an.prefix);
                }
            }
            let start = l.starting_animation.clone().or_else(|| anims.first().map(|a| a.name.clone()));
            if start.as_deref().is_some_and(|s| a.play(s, true)) {
                let bounds = start.as_deref().and_then(|s| a.timeline_box(s)).unwrap_or((Vec2::ZERO, Vec2::ZERO));
                return Some(LayerGraphic::Animate(Box::new(a), bounds));
            }
            eprintln!("[stage] {}: atlas sem animação inicial utilizável", l.name);
            a.release(store);
        } else {
            eprintln!("[stage] {}: atlas `{}` não encontrado", l.name, l.image);
        }
    }
    let png = find_layer_image(&l.image, directory);
    if let (Some([w, h]), Some(path)) = (l.grid.filter(|_| !anims.is_empty()), &png) {
        let tex = load_tex_filter(store, path, pixel_filter(l.pixel)).map_err(|e| eprintln!("[stage] {e}")).ok()?;
        let (cols, rows) = (((tex.w / w).floor() as u32).clamp(1, 64), ((tex.h / h).floor() as u32).clamp(1, 64));
        let sub = |i: u32| format!(r#"<SubTexture name="q{i:04}" x="{}" y="{}" width="{w}" height="{h}"/>"#, (i % cols) as f32 * w, (i / cols) as f32 * h);
        let xml = format!("<TextureAtlas>{}</TextureAtlas>", (0..cols * rows).map(sub).collect::<String>());
        let mut sp = Sprite2D::new(crate::sparrow::SparrowAtlas::parse(&xml).unwrap_or_default(), tex);
        for an in anims {
            sp.add_by_indices(&an.name, "q", &an.frame_indices.iter().map(|i| *i as u32).collect::<Vec<_>>(), an.frame_rate.unwrap_or(24.0), an.looped);
        }
        if anims.first().is_some_and(|a| sp.play(&a.name, true)) {
            return Some(LayerGraphic::Sparrow(sp));
        }
        store.release(sp.tex.id);
        return None;
    }
    if !anims.is_empty() {
        let order = if l.anim_type.as_deref() == Some("packer") { ["txt", "xml"] } else { ["xml", "txt"] };
        let sheet = png.as_ref().and_then(|p| order.map(|e| p.with_extension(e)).into_iter().find(|p| p.exists()));
        if let Some(mut sp) = try_load_sheet_2d(store, png.clone(), sheet, pixel_filter(l.pixel)) {
            for an in anims {
                if an.frame_indices.is_empty() {
                    sp.add_by_prefix(&an.name, &an.prefix, an.frame_rate.unwrap_or(24.0), an.looped);
                } else {
                    sp.add_by_indices(&an.name, &an.prefix, &an.frame_indices, an.frame_rate.unwrap_or(24.0), an.looped);
                }
            }
            let start = l.starting_animation.clone().or_else(|| anims.first().map(|a| a.name.clone()));
            if start.as_deref().is_some_and(|s| sp.play(s, true)) {
                return Some(LayerGraphic::Sparrow(sp));
            }
            store.release(sp.tex.id);
        }
    }
    let path = png?;
    load_tex_filter(store, &path, pixel_filter(l.pixel)).map_err(|e| eprintln!("[stage] {e}")).ok().map(LayerGraphic::Texture)
}

fn shade(c: Color, k: f32) -> Color {
    Color::new(c.r * k, c.g * k, c.b * k, c.a)
}

fn draw_fallback(out: &mut RenderList, fb: LayerFallback, pos: Vec2, scale: Vec2, alpha: f32) {
    let a = |c: Color| color_u32(Color::new(c.r, c.g, c.b, c.a * alpha));
    let sized = |w: f32, h: f32| {
        let size = vec2(w, h) * scale;
        (pos + vec2(w, h) * (Vec2::ONE - scale) / 2.0, size)
    };
    match fb {
        LayerFallback::Wall { w, h } => {
            let (p, s) = sized(w, h);
            let base = Color::from_rgba(38, 30, 52, 255);
            const BANDS: usize = 12;
            for i in 0..BANDS {
                let t = i as f32 / BANDS as f32;
                let c = shade(base, 0.6 + 0.6 * t);
                out.rect(p.x, p.y + s.y * t, s.x, s.y / BANDS as f32 + 1.0, a(c));
            }
            // Tábuas verticais
            let plank = s.x / 28.0;
            for i in 0..28 {
                let x = p.x + i as f32 * plank;
                out.rect(x, p.y, 3.0 * scale.x, s.y, a(Color::new(0.0, 0.0, 0.0, 0.18)));
            }
            // Holofotes
            for fx in [0.3, 0.5, 0.7] {
                let c = vec2(p.x + s.x * fx, p.y + s.y * 0.58);
                for (r, al) in [(260.0, 0.06), (190.0, 0.07), (120.0, 0.08)] {
                    fill_ellipse(out, c.x, c.y, r * scale.x * 1.4, r * scale.y, a(Color::new(1.0, 0.95, 0.8, al)));
                }
            }
        }
        LayerFallback::Floor { w, h } => {
            let (p, s) = sized(w, h);
            out.rect(p.x, p.y, s.x, s.y, a(Color::from_rgba(120, 78, 48, 255)));
            out.rect(p.x, p.y, s.x, 18.0 * scale.y, a(Color::from_rgba(170, 120, 75, 255)));
            for i in 1..7 {
                let y = p.y + s.y * i as f32 / 7.0;
                out.line([p.x, y], [p.x + s.x, y], 3.0, a(Color::from_rgba(80, 50, 30, 255)));
            }
            out.rect(p.x, p.y + s.y * 0.75, s.x, s.y * 0.25, a(Color::new(0.0, 0.0, 0.0, 0.25)));
        }
        LayerFallback::Curtains { w, h } => {
            let (p, s) = sized(w, h);
            let red = Color::from_rgba(150, 20, 35, 255);
            // Bandô no topo
            out.rect(p.x, p.y, s.x, s.y * 0.16, a(shade(red, 0.8)));
            for i in 0..24 {
                let x = p.x + s.x * i as f32 / 24.0;
                out.tri([x, p.y + s.y * 0.16], [x + s.x / 24.0, p.y + s.y * 0.16], [x + s.x / 48.0, p.y + s.y * 0.2], a(shade(red, 0.8)));
            }
            // Laterais com pregas
            for side in [0.0, 1.0] {
                let cw = s.x * 0.17;
                let x0 = p.x + side * (s.x - cw);
                for k in 0..6 {
                    let fx = x0 + cw * k as f32 / 6.0;
                    let c = if k % 2 == 0 { red } else { shade(red, 0.7) };
                    out.rect(fx, p.y, cw / 6.0 + 1.0, s.y, a(c));
                }
            }
        }
        LayerFallback::Solid { w, h, color } => {
            let (p, s) = sized(w, h);
            out.rect(p.x, p.y, s.x, s.y, a(Color::from_rgba(color[0], color[1], color[2], 255)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_chain_drops_one_word_at_a_time() {
        let v = |n: &'static str| stage_chain(n).collect::<Vec<_>>();
        assert_eq!(v("mainStageErect"), ["mainStageErect", "mainStage", "main"]);
        assert_eq!(v("school-evil"), ["school-evil", "school"]);
        assert_eq!(v("stage"), ["stage"]);
        assert_eq!(v("Philly"), ["Philly"]);
        assert_eq!(v("ÁreaÉpica"), ["ÁreaÉpica", "Área"]);
        assert!(v("").len() <= 1);
    }

    /// O JSON que os 7 cenários do Indie Cross trazem.
    fn draft(props: &str, gf: &str) -> StageData {
        let json = format!(
            r#"{{"props": [{props}], "cameraZoom": 0.45, "characters": {{"bf": {{"zIndex": 300, "position": [770, 450]}},
            "dad": {{"zIndex": 200, "position": [100, 100]}}, "gf": {{"zIndex": 100, "position": {gf}}}}}}}"#
        );
        StageData::from_any_str(&json).unwrap()
    }

    #[test]
    fn stub_presets_cover_the_seven_drafts_and_nothing_else() {
        for name in ["papyrus", "theVoid", "hall", "devilHall", "factory", "field", "gose"] {
            let mut d = draft("", "[100, 100]");
            d.apply_stub_preset(name);
            assert!(!d.feet_positions && d.optional_gf.is_some(), "{name}");
            assert_eq!(d.default_zoom, 0.45, "{name}: o zoom do JSON fica");
            assert!(d.layers.iter().all(|l| find_layer_image(&l.image, None).is_some()), "{name}: sem a imagem, sem camada");
            // Os dois não ficam colados.
            assert!(d.boyfriend[0] - d.opponent[0] > 600.0, "{name}");
        }
        let untouched = |name: &str, d: StageData| {
            let mut e = d.clone();
            e.apply_stub_preset(name);
            assert_eq!(e, d, "{name}");
        };
        untouched("outro", draft("", "[100, 100]"));
        untouched("hall", draft(r#"{"assetPath": "bg", "position": [0, 0]}"#, "[100, 100]"));
        untouched("hall", draft("", "[751.5, 787]"));
        untouched("hall", StageData::from_any_str(r#"{"girlfriend": [100, 100]}"#).unwrap());
        untouched("stage", StageData::builtin_stage());
    }

    #[test]
    fn optional_gf_follows_the_song_and_the_script_wins() {
        let preset = || {
            let mut d = draft("", "[100, 100]");
            d.apply_stub_preset("papyrus");
            d
        };
        for none in [None, Some(""), Some(" ")] {
            let mut d = preset();
            d.resolve_optional_gf(none);
            assert!(d.hide_girlfriend);
        }
        let mut d = preset();
        d.resolve_optional_gf(Some("sanswinter"));
        assert!(!d.hide_girlfriend);
        assert_eq!(d.opponent, [-384.4 + 250.0, 75.0]);
        // Cenário comum: não decide nada.
        let mut d = StageData::builtin_stage();
        d.resolve_optional_gf(None);
        assert!(!d.hide_girlfriend);
        let mut d = preset();
        let bf = d.camera_boyfriend;
        d.apply_look("papyrus", &StageLook { hide_girlfriend: Some(false), camera_offsets: [None, Some([1.0, 2.0]), None], ..Default::default() });
        d.resolve_optional_gf(None);
        assert_eq!((d.hide_girlfriend, d.camera_opponent, d.camera_boyfriend), (false, [1.0, 2.0], bf));
    }

    #[test]
    fn parses_psych_stage_json_with_layers() {
        let json = r#"{
            "directory": "", "defaultZoom": 0.85, "isPixelStage": false,
            "boyfriend": [770, 100], "girlfriend": [400, 130], "opponent": [100, 100],
            "hide_girlfriend": true, "camera_boyfriend": [0, -50], "camera_opponent": [0, 0],
            "camera_girlfriend": [0, 0], "camera_speed": 1.5,
            "layers": [
                {"image": "bg", "x": -100, "y": -50, "scroll": [0.5, 0.5], "front": false},
                {"image": "fg", "scale": [2, 2], "front": true},
                {"type": "gf"}
            ]
        }"#;
        let d = StageData::from_json_str(json).unwrap();
        assert_eq!(d.default_zoom, 0.85);
        assert!(d.hide_girlfriend);
        assert_eq!(d.camera_boyfriend, [0.0, -50.0]);
        assert_eq!(d.layers.len(), 3);
        assert_eq!(d.layers[0].scroll, [0.5, 0.5]);
        assert!(d.layers[1].front);
        assert_eq!(d.layers[1].scroll, [1.0, 1.0]);
        assert!(d.layers[2].image.is_empty());
        let min = StageData::from_json_str("{}").unwrap();
        assert_eq!(min.boyfriend, [770.0, 100.0]);
        assert_eq!(min.default_zoom, 0.9);
    }

    #[test]
    fn parses_vslice_main_stage() {
        let json = r##"{
          "props": [
            {"zIndex": 20, "position": [-650, 600], "scale": [1.1, 1.1], "assetPath": "stagefront", "scroll": [0.9, 0.9]},
            {"zIndex": 10, "position": [-600, -200], "scale": 1, "assetPath": "stageback", "scroll": [0.9, 0.9]},
            {"zIndex": 400, "position": [0, 0], "scale": [100, 50], "assetPath": "#FF0000"}
          ],
          "cameraZoom": 1.1, "version": "1.0.0",
          "characters": {
            "bf": {"zIndex": 300, "position": [989.5, 885], "cameraOffsets": [-100, -100]},
            "dad": {"zIndex": 200, "position": [335, 885], "cameraOffsets": [150, -100]},
            "gf": {"zIndex": 100, "cameraOffsets": [0, 0], "position": [751.5, 787]}
          },
          "name": "Main Stage", "directory": "week1"
        }"##;
        let d = StageData::from_any_str(json).unwrap();
        assert!(d.feet_positions);
        assert_eq!(d.default_zoom, 1.1);
        assert_eq!(d.boyfriend, [989.5, 885.0]);
        assert_eq!(d.camera_opponent, [150.0, -100.0]);
        assert_eq!(d.girlfriend_scroll, [1.0, 1.0]);
        assert_eq!(d.directory.as_deref(), Some("week1"));
        let names: Vec<_> = d.layers.iter().map(|l| l.image.as_str()).collect();
        assert_eq!(names, ["stageback", "stagefront", ""]);
        assert_eq!(d.layers[0].scale, [1.0, 1.0]);
        assert!(!d.layers[1].front && d.layers[2].front);
        assert_eq!(d.layers[2].fallback, Some(LayerFallback::Solid { w: 100.0, h: 50.0, color: [255, 0, 0] }));
        assert_eq!(parse_hex("#00ff80"), Some([0, 255, 128]));
    }

    #[test]
    fn vslice_animated_prop_and_layer_state() {
        let json = r#"{"props": [{"zIndex": -100, "position": [-395, -505], "animType": "animateatlas",
            "name": "halloweenBG", "startingAnimation": "idle", "assetPath": "halloween_bg",
            "animations": [{"name": "idle", "prefix": "static"}, {"name": "lightning", "prefix": "thunder", "looped": false}]}],
            "cameraZoom": 1.0, "characters": {}, "directory": "week2"}"#;
        let d = StageData::from_any_str(json).unwrap();
        let l = &d.layers[0];
        assert_eq!(l.name, "halloweenBG");
        assert_eq!(l.anim_type.as_deref(), Some("animateatlas"));
        assert_eq!(l.animations[1].prefix, "thunder");
        assert_eq!(l.starting_animation.as_deref(), Some("idle"));
        let mut s = Stage::placeholder("spookyMansion", d);
        // Sem gráfico carregado: nada quebra.
        assert!(!s.play_layer_anim("halloweenBG", "lightning"));
        s.set_layer_x("halloweenBG", 10.0);
        assert_eq!(s.states[0].x, Some(10.0));
        s.update(0.1);
    }

    #[test]
    fn psych_1_objects_and_bad_fields() {
        let json = r##"{"directory": "week1", "defaultZoom": null, "boyfriend": [770, 100, 5],
            "camera_opponent": null, "camera_speed": "x",
            "objects": [
                {"type": "square", "name": "sky", "x": 1, "y": 2, "scale": [300, 200], "color": "FF0000"},
                {"type": "animatedSprite", "name": "crowd", "image": "crowd", "flipX": true,
                 "animations": [{"anim": "idle", "name": "crowd bop", "fps": 24, "loop": true, "indices": [0, 1]}],
                 "firstAnimation": "idle"},
                {"type": "gf"}, {"type": "dad"}, {"type": "boyfriend"},
                {"type": "sprite", "name": "fg", "image": "front", "scroll": [1.3, 1.3]},
                {"type": "sprite", "name": "bad", "x": "nope"}
            ]}"##;
        let d = StageData::from_any_str(json).unwrap();
        assert_eq!(d.default_zoom, 0.9);
        assert_eq!(d.boyfriend, [770.0, 100.0]);
        assert_eq!(d.camera_opponent, [0.0, 0.0]);
        assert_eq!(d.camera_speed, 1.0);
        assert_eq!(d.directory.as_deref(), Some("week1"));
        assert_eq!(d.layers[0].fallback, Some(LayerFallback::Solid { w: 300.0, h: 200.0, color: [255, 0, 0] }));
        let crowd = &d.layers[1];
        assert!(crowd.flip_x && !crowd.front);
        assert_eq!(crowd.animations[0].prefix, "crowd bop");
        assert_eq!(crowd.animations[0].frame_indices, [0, 1]);
        assert_eq!(crowd.starting_animation.as_deref(), Some("idle"));
        assert!(d.layers[5].front && d.layers[5].image == "front");
        assert_eq!(d.layers[6].x, 0.0);
        assert_eq!(parse_color("#00ff80"), Some([0, 255, 128]));
        assert_eq!(parse_color("cafe"), None);
        assert!(!safe_lib("../x") && !safe_lib("/etc") && safe_lib("week1"));
        let e = StageData::from_json_str(r#"{"directory": ""}"#).unwrap();
        assert_eq!(e.directory, None);
    }

    #[test]
    fn vslice_bad_prop_is_skipped() {
        let json = r#"{"props": [{"assetPath": "ok", "position": [0, 0]}, {"assetPath": "bad", "position": "x"}],
            "characters": {}}"#;
        let d = StageData::from_any_str(json).unwrap();
        assert_eq!(d.layers.len(), 1);
    }

    #[test]
    fn builtin_stage_matches_week1() {
        let d = StageData::builtin_stage();
        let names: Vec<_> = d.layers.iter().map(|l| l.image.as_str()).collect();
        assert_eq!(names, ["stageback", "stagefront", "stagecurtains"]);
        assert!(d.layers.iter().all(|l| l.fallback.is_some()));
        let s = Stage::placeholder("stage", d);
        assert_eq!(s.loaded_textures(), 0);
    }

    // ------------------------------------------------------------ contrato gfx

    use crate::animate::AnimateAtlas;
    use crate::gfx::{RenderCmd, LOGICAL_HD};

    #[derive(Default)]
    struct Released(Vec<TexId>);
    impl TextureStore for Released {
        fn load_image(&mut self, _: &std::path::Path, _: crate::gfx::Filter) -> Result<Tex, crate::gfx::GfxError> {
            unreachable!()
        }
        fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: crate::gfx::Filter) -> Result<Tex, crate::gfx::GfxError> {
            unreachable!()
        }
        fn release(&mut self, id: TexId) {
            self.0.push(id);
        }
    }

    const ATLAS: &str = r#"{"AN": {"N": "t", "SN": "root", "TL": {"L": [
        {"LN": "labels", "FR": [{"N": "idle", "I": 0, "DU": 1, "E": []}]},
        {"LN": "art", "FR": [{"I": 0, "DU": 1, "E": [{"ASI": {"N": "0", "MX": [1,0,0,1,-20,-10]}}]}]}]}},
        "MD": {"FRT": 24}}"#;
    const MAP: &str = r#"{"ATLAS": {"SPRITES": [{"SPRITE": {"name": "0", "x": 0, "y": 0, "w": 40, "h": 30, "rotated": false}}]}}"#;

    fn layer(json: &str) -> StageLayer {
        serde_json::from_str(json).unwrap()
    }

    /// Stage com textura (de trás, escala 2, espelhada) + prop do Animate (da frente) + sólido.
    fn textured_stage() -> Stage {
        let mut d = StageData::from_json_str("{}").unwrap();
        d.layers = vec![
            layer(r#"{"image": "bg", "x": 100, "y": 50, "scale": [2, 2], "scroll": [0.5, 0.5], "flipX": true}"#),
            layer(r#"{"image": "prop", "name": "prop", "x": 0, "y": 0, "front": true, "starting_animation": "idle"}"#),
            StageLayer { fallback: Some(LayerFallback::Solid { w: 10.0, h: 10.0, color: [255, 0, 0] }), ..layer(r#"{"alpha": 0.5}"#) },
        ];
        let mut s = Stage::placeholder("t", d);
        s.graphics[0] = Some(LayerGraphic::Texture(Tex { id: TexId(3), w: 100.0, h: 40.0 }));
        let mut a = AnimateSprite2D::from_atlas(AnimateAtlas::parse(ATLAS, &[MAP]).unwrap(), vec![Tex { id: TexId(4), w: 64.0, h: 64.0 }]);
        assert!(a.add("idle", "idle", &[], 0.0, true) && a.play("idle", true));
        let bounds = a.anim_bounds("idle").unwrap();
        s.graphics[1] = Some(LayerGraphic::Animate(Box::new(a), bounds));
        s
    }

    fn quads(l: &RenderList) -> Vec<(TexId, [[f32; 2]; 4], u32)> {
        l.cmds().iter().filter_map(|c| match *c { RenderCmd::Quad { tex, pos, color, .. } => Some((tex, pos, color[0])), _ => None }).collect()
    }

    #[test]
    fn render_layers_texture_animate_and_fallback() {
        let s = textured_stage();
        let mut cam = s.camera();
        cam.pos = vec2(640.0 + 200.0, 360.0); // scroll (200, 0)
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render_layers(&mut out, &cam, false);
        let back = quads(&out);
        assert_eq!(back.len(), 2, "textura + sólido (o prop é da frente)");
        // Parallax 0.5: x = 100 + 200·0.5 = 200; escala 2 a partir do canto (`updateHitbox`); espelho troca os cantos.
        let (id, pos, color) = back[0];
        assert_eq!((id, color), (TexId(3), 0xFFFF_FFFF));
        assert_eq!(pos[0], [400.0, 50.0]);
        assert_eq!(pos[1], [200.0, 50.0]);
        assert_eq!(pos[2], [200.0, 130.0]);
        // Sólido com alfa da camada (0.5 -> 127, como o `Color` do macroquad); scroll 1 = posição do mundo.
        assert_eq!(back[1].0, TexId::WHITE);
        assert_eq!(back[1].2, 0xFF00_007F);
        assert_eq!(back[1].1[0], [0.0, 0.0]);

        out.begin(LOGICAL_HD);
        s.render_layers(&mut out, &cam, true);
        let front = quads(&out);
        // Caixa (-20,-10)..(20,20) em cache: o canto dela fica na posição do prop (flixel-animate).
        assert_eq!(front.len(), 1);
        assert_eq!(front[0].0, TexId(4));
        assert_eq!(front[0].1[0], [0.0, 0.0]);
        assert_eq!(out.legacy_count(), 0);
    }

    fn stage_of(layers: Vec<StageLayer>, tex: [f32; 2]) -> Stage {
        let mut d = StageData::from_json_str("{}").unwrap();
        d.layers = layers;
        let mut s = Stage::placeholder("t", d);
        for g in &mut s.graphics {
            *g = Some(LayerGraphic::Texture(Tex { id: TexId(3), w: tex[0], h: tex[1] }));
        }
        s
    }

    #[test]
    fn a_mirrored_screen_prop_changes_sides_with_the_arrows() {
        let mut p = crate::stage_setup::SetupProp { image: "lava".into(), pos: [-18.0, 750.0], screen: true, over_notes: true, ..crate::stage_setup::SetupProp::blank() };
        p.mirror = Some(crate::stage_setup::Mirror { from: 350.0, rest: Some(-440.0), flip_y: true });
        let mut s = stage_of(vec![StageLayer::from_setup(&p)], [100.0, 40.0]);
        // Altura do topo e se a imagem está de cabeça para baixo.
        let seen = |s: &Stage| {
            let mut out = RenderList::default();
            s.render_screen_layers(&mut out, &StageCamera::new(1.0, 1.0));
            assert!(out.is_empty(), "não é do lado de baixo das notas");
            s.render_on_screen(&mut out, &StageCamera::new(1.0, 1.0), true);
            let Some(RenderCmd::Quad { pos, uv, .. }) = out.cmds().iter().find(|c| matches!(c, RenderCmd::Quad { .. })) else { panic!("sem quad") };
            let top = pos.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
            let first = pos.iter().position(|p| p[1] == top).unwrap_or(0);
            (top, uv[first][1] > 0.5)
        };
        assert!(s.covers_notes());
        assert_eq!(seen(&s), (750.0, false));
        s.downscroll = true;
        assert_eq!(seen(&s), (-440.0, true));
        s.states[0].y = Some(600.0);
        assert_eq!(seen(&s), (-250.0, true), "y = 350 - 600");
        s.downscroll = false;
        assert_eq!(seen(&s), (600.0, false), "a opção muda no meio da música");
    }

    #[test]
    fn layers_with_the_same_image_share_one_texture() {
        #[derive(Default)]
        struct Counting(u32, Vec<u32>);
        impl TextureStore for Counting {
            fn load_image(&mut self, _: &std::path::Path, _: Filter) -> Result<Tex, GfxError> {
                self.0 += 1;
                Ok(Tex { id: TexId(self.0), w: 1.0, h: 1.0 })
            }
            fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], f: Filter) -> Result<Tex, GfxError> {
                self.load_image("".as_ref(), f)
            }
            fn release(&mut self, id: TexId) {
                self.1.push(id.0);
            }
        }
        let mut inner = Counting::default();
        let mut s = SharedStore { inner: &mut inner, seen: Vec::new() };
        let load = |s: &mut SharedStore, p: &str, f| s.load_image(p.as_ref(), f).unwrap().id;
        let (a, b, c) = (load(&mut s, "a", Filter::Linear), load(&mut s, "a", Filter::Linear), load(&mut s, "a", Filter::Nearest));
        assert!(a == b && a != c, "o filtro faz parte da textura");
        // Uma tentativa descartada não tira a textura de quem ficou com ela.
        s.release(a);
        assert_eq!(load(&mut s, "a", Filter::Linear), a);
        s.release(a);
        s.release(a);
        assert_ne!(load(&mut s, "a", Filter::Linear), a);
        assert_eq!((inner.0, inner.1), (3, vec![1]));
    }

    /// Retângulo que nasce apagado e um script acende (o fundo preto de um Game Over): ficava invisível.
    #[test]
    fn a_solid_layer_obeys_the_alpha_a_script_gives() {
        let solid = StageLayer { fallback: Some(LayerFallback::Solid { w: 10.0, h: 10.0, color: [0; 3] }), ..layer(r#"{"alpha": 0}"#) };
        let mut s = stage_of(vec![solid], [1.0; 2]);
        s.graphics[0] = None;
        let mut out = RenderList::default();
        let alphas = [None, Some(1.0), Some(0.0)].map(|a| {
            s.states[0].alpha = a;
            out.begin(LOGICAL_HD);
            s.render_layers(&mut out, &s.camera(), false);
            quads(&out).first().map(|q| q.2 & 0xFF)
        });
        assert_eq!(alphas, [None, Some(0xFF), None]);
    }

    /// Overlays de tela cheia do V-Slice (`scale` 2–5 a partir do canto) precisam cobrir a tela inteira:
    /// escalados pelo centro, acabavam no meio dela com um corte seco.
    #[test]
    fn scaled_overlay_covers_the_screen() {
        let json = r#"{"cameraZoom": 0.7, "characters": {"bf": {"zIndex": 300}, "dad": {"zIndex": 200}}, "props": [
            {"assetPath": "vignette", "blend": "overlay", "alpha": 0.5, "position": [-1330, -700], "scale": 5, "scroll": [0.2, 0.2], "zIndex": 418}]}"#;
        let d = StageData::from_any_str(json).unwrap();
        assert!(d.layers[0].front);
        let s = stage_of(d.layers, [895.0, 446.0]);
        let mut cam = StageCamera::new(0.7, 1.0);
        cam.pos = vec2(750.0, 560.0);
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render_layers(&mut out, &cam, true);
        let (_, pos, _) = quads(&out)[0];
        let (tl, br) = (cam.view().apply(pos[0], LOGICAL_HD), cam.view().apply(pos[2], LOGICAL_HD));
        assert!(tl[0] <= 0.0 && tl[1] <= 0.0 && br[0] >= 1280.0 && br[1] >= 720.0, "{tl:?} {br:?}");
        assert!(matches!(out.cmds()[0], RenderCmd::Quad { blend: Blend::Backdrop(crate::gfx::BlendFn::Overlay), .. }));
    }

    #[test]
    fn blend_is_parsed_in_every_format_and_reaches_the_quad() {
        use crate::gfx::BlendFn;
        let v = StageData::from_any_str(
            r#"{"characters": {}, "props": [{"assetPath": "a", "blend": "multiply"}, {"assetPath": "b", "blend": "hue"},
                {"assetPath": "c", "blend": ""}, {"assetPath": "d", "blend": null}, {"assetPath": "e", "blend": "xyz"}, {"assetPath": "f"}]}"#,
        )
        .unwrap();
        let got: Vec<Blend> = v.layers.iter().map(|l| l.blend).collect();
        assert_eq!(got, [Blend::Multiply, Blend::Backdrop(BlendFn::Hue), Blend::Alpha, Blend::Alpha, Blend::Alpha, Blend::Alpha]);
        let p = StageData::from_any_str(
            r#"{"objects": [{"type": "sprite", "image": "a", "blend": "ADD"}, {"image": "b", "blend": "screen"}]}"#,
        )
        .unwrap();
        assert_eq!([p.layers[0].blend, p.layers[1].blend], [Blend::Additive, Blend::Backdrop(BlendFn::Screen)]);

        let s = stage_of(p.layers, [10.0, 10.0]);
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render_layers(&mut out, &s.camera(), false);
        assert!(matches!(out.cmds()[0], RenderCmd::Quad { blend: Blend::Additive, .. }));
        assert!(matches!(out.cmds()[1], RenderCmd::Quad { blend: Blend::Backdrop(BlendFn::Screen), .. }));
    }

    #[test]
    fn negative_scale_mirrors_in_place_and_zero_alpha_is_skipped() {
        let s = stage_of(
            vec![layer(r#"{"image": "a", "x": 5, "y": 7, "scale": [-2, 1]}"#), layer(r#"{"image": "b", "alpha": 0}"#)],
            [10.0, 20.0],
        );
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render_layers(&mut out, &s.camera(), false);
        let q = quads(&out);
        assert_eq!(q.len(), 1);
        assert_eq!((q[0].1[0], q[0].1[2]), ([25.0, 7.0], [5.0, 27.0]));
    }

    /// O `gradientBottom` do `theShiftManifest` (sky-reborn): sem o `flipY`, o lado opaco do degradê ficava em cima, com
    /// uma borda reta sobre os personagens.
    #[test]
    fn flip_y_mirrors_in_place_in_every_format() {
        let v = StageData::from_any_str(
            r#"{"characters": {}, "props": [{"assetPath": "a", "position": [5, 7], "scale": [2, 3], "flipY": true}, {"assetPath": "b", "flipY": null}]}"#,
        )
        .unwrap();
        assert_eq!([v.layers[0].flip_y, v.layers[1].flip_y], [true, false]);
        let p = StageData::from_any_str(r#"{"objects": [{"type": "sprite", "image": "a", "flipY": true}, {"image": "b", "flipY": true}]}"#).unwrap();
        assert!(p.layers.iter().all(|l| l.flip_y));

        let mut layers = v.layers;
        layers.truncate(1);
        let (tl, size) = (vec2(5.0, 7.0), vec2(20.0, 60.0));
        let [a, b, c, d] = turned(tl, size, tl, 0.0);
        assert_corners(only_layer(&stage_of(layers.clone(), [10.0, 20.0])), [d, c, b, a]);
        // Com `angle`: espelha primeiro, gira depois.
        layers[0].angle = 30.0;
        let [a, b, c, d] = turned(tl, size, tl + size / 2.0, 30.0);
        assert_corners(only_layer(&stage_of(layers, [10.0, 20.0])), [d, c, b, a]);
    }

    fn assert_corners(got: [[f32; 2]; 4], want: [Vec2; 4]) {
        for (g, w) in got.iter().zip(want) {
            assert!((g[0] - w.x).abs() < 0.01 && (g[1] - w.y).abs() < 0.01, "{got:?} != {want:?}");
        }
    }

    /// Cantos (TL, TR, BR, BL) de uma caixa girada `deg` graus em torno de `c`.
    fn turned(tl: Vec2, size: Vec2, c: Vec2, deg: f32) -> [Vec2; 4] {
        [tl, tl + vec2(size.x, 0.0), tl + size, tl + vec2(0.0, size.y)].map(|p| c + Vec2::from_angle(deg.to_radians()).rotate(p - c))
    }

    fn only_layer(s: &Stage) -> [[f32; 2]; 4] {
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render_layers(&mut out, &s.camera(), s.data.layers[0].front);
        let q = quads(&out);
        assert_eq!(q.len(), 1);
        q[0].1
    }

    /// Feixe do V-Slice: Sparrow com trim, `scale` diferente por eixo e `angle` (o `vampLaser` do Vs. Vamp).
    #[test]
    fn sparrow_prop_uses_both_scale_axes_and_angle() {
        const XML: &str = r#"<TextureAtlas>
            <SubTexture name="beam0000" x="5" y="5" width="110" height="1326" frameX="-14" frameY="0" frameWidth="137" frameHeight="1326"/>
            <SubTexture name="beam0001" x="120" y="5" width="137" height="1326"/></TextureAtlas>"#;
        for (scale, angle) in [([0.5, 1.0], -10.0), ([1.0, 2.0], 10.0), ([1.5, 1.5], 0.0)] {
            let json = format!(
                r#"{{"characters": {{}}, "props": [{{"assetPath": "beam", "position": [-170, -500], "scale": [{}, {}], "angle": {angle},
                    "animations": [{{"name": "a", "prefix": "beam", "looped": true, "frameRate": 24}}], "startingAnimation": "a"}}]}}"#,
                scale[0], scale[1]
            );
            let d = StageData::from_any_str(&json).unwrap();
            assert_eq!((d.layers[0].scale, d.layers[0].angle), (scale, angle));
            let mut sp = Sprite2D::new(crate::sparrow::SparrowAtlas::parse(XML).unwrap(), Tex { id: TexId(9), w: 512.0, h: 1340.0 });
            assert!(sp.add_by_prefix("a", "beam", 24.0, true) && sp.play("a", true));
            let mut s = Stage::placeholder("t", d);
            s.graphics[0] = Some(LayerGraphic::Sparrow(sp));

            let (pos, k) = (vec2(-170.0, -500.0), Vec2::from(scale));
            let c = pos + vec2(137.0, 1326.0) * k / 2.0;
            assert_corners(only_layer(&s), turned(pos + vec2(14.0, 0.0) * k, vec2(110.0, 1326.0) * k, c, angle));
            // Outro quadro, outro trim: gira em torno do mesmo centro.
            s.update(1.5 / 24.0);
            assert_corners(only_layer(&s), turned(pos, vec2(137.0, 1326.0) * k, c, angle));
        }
    }

    #[test]
    fn angle_turns_texture_animate_and_solid_around_the_scaled_center() {
        // Textura, também com escala negativa (espelha dentro da mesma caixa, o centro não muda).
        let c = vec2(5.0 + 10.0, 7.0 + 30.0);
        let s = stage_of(vec![layer(r#"{"image": "a", "x": 5, "y": 7, "scale": [2, 3], "angle": 30}"#)], [10.0, 20.0]);
        assert_corners(only_layer(&s), turned(vec2(5.0, 7.0), vec2(20.0, 60.0), c, 30.0));
        let s = stage_of(vec![layer(r#"{"image": "a", "x": 5, "y": 7, "scale": [2, -3], "angle": 30}"#)], [10.0, 20.0]);
        assert_corners(only_layer(&s), turned(vec2(5.0, 67.0), vec2(20.0, -60.0), c, 30.0));

        // Animate: caixa de 40x30 com o canto na posição do prop; a escala cresce para a direita/baixo.
        let mut s = textured_stage();
        s.data.layers.swap(0, 1);
        s.graphics.swap(0, 1);
        s.data.layers[0].scale = [0.5, 2.0];
        s.data.layers[0].angle = -45.0;
        assert_corners(only_layer(&s), turned(vec2(0.0, 0.0), vec2(20.0, 60.0), vec2(10.0, 30.0), -45.0));

        // Cor sólida da Psych.
        let d = StageData::from_any_str(
            r#"{"objects": [{"type": "square", "x": 1, "y": 2, "scale": [300, 200], "color": "FF0000", "angle": 90}]}"#,
        )
        .unwrap();
        assert_corners(only_layer(&Stage::placeholder("t", d)), turned(vec2(1.0, 2.0), vec2(300.0, 200.0), vec2(151.0, 102.0), 90.0));
    }

    #[test]
    fn stage_matrix_keeps_the_place_it_had_in_animate() {
        let json = ATLAS.replacen(r#""AN": {"#, r#""AN": {"STI": {"SI": {"SN": "s", "MX": [2,0,0,2,100,50]}}, "#, 1);
        assert_ne!(json, ATLAS);
        let mut s = textured_stage();
        s.data.layers.swap(0, 1);
        let mut a = AnimateSprite2D::from_atlas(AnimateAtlas::parse(&json, &[MAP]).unwrap(), vec![Tex { id: TexId(4), w: 64.0, h: 64.0 }]);
        assert!(a.add("idle", "idle", &[], 0.0, true) && a.play("idle", true));
        let b = a.timeline_box("idle").unwrap();
        s.graphics[0] = Some(LayerGraphic::Animate(Box::new(a), b));
        s.data.layers[0].stage_matrix = true;
        // origin = caixa·matriz/2 = (40, 30): matriz·(local - origin) + posição + origin, com a peça em (-20, -10).
        let o = vec2(40.0, 30.0);
        let tl = (vec2(-20.0, -10.0) - o) * 2.0 + vec2(100.0, 50.0) + o;
        assert_corners(only_layer(&s), turned(tl, vec2(80.0, 60.0), tl, 0.0));
    }

    #[test]
    fn props_dance_on_their_own_steps() {
        let json = r#"{"characters": {}, "props": [
            {"name": "a", "assetPath": "a", "danceEvery": 1, "animations": [{"name": "danceLeft", "prefix": "l"}, {"name": "danceRight", "prefix": "r"}, {"name": "danceLeft-x", "prefix": "lx"}]},
            {"name": "b", "assetPath": "b", "danceEvery": 0.5, "animations": [{"name": "idle", "prefix": "l", "offsets": [3, 4]}], "startingAnimation": "idle", "scale": 2},
            {"name": "c", "assetPath": "c", "animations": [{"name": "idle", "prefix": "l"}]}]}"#;
        const XML: &str = r#"<TextureAtlas><SubTexture name="l0" x="0" y="0" width="1" height="1"/><SubTexture name="r0" x="0" y="0" width="1" height="1"/>
            <SubTexture name="lx0" x="0" y="0" width="1" height="1"/></TextureAtlas>"#;
        let mut s = Stage::placeholder("t", StageData::from_any_str(json).unwrap());
        for (l, g) in s.data.layers.iter().zip(&mut s.graphics) {
            let mut sp = Sprite2D::new(crate::sparrow::SparrowAtlas::parse(XML).unwrap(), Tex { id: TexId(9), w: 8.0, h: 8.0 });
            l.animations.iter().for_each(|a| assert!(sp.add_by_prefix(&a.name, &a.prefix, 24.0, false)));
            *g = Some(LayerGraphic::Sparrow(sp));
        }
        let cur = |s: &Stage, i: usize| match &s.graphics[i] {
            Some(LayerGraphic::Sparrow(sp)) => sp.player.current().map(str::to_owned),
            _ => None,
        };
        s.on_step(1);
        assert_eq!((cur(&s, 0), cur(&s, 1)), (None, None));
        s.on_step(-4); // contagem
        assert_eq!((cur(&s, 0).as_deref(), cur(&s, 1).as_deref(), cur(&s, 2)), (Some("danceLeft"), Some("idle"), None));
        s.on_step(2);
        assert_eq!(cur(&s, 0).as_deref(), Some("danceLeft"));
        s.on_step(4);
        assert_eq!(cur(&s, 0).as_deref(), Some("danceRight"));
        s.update(1.0); // terminou: espera o próximo passo, sem voltar à inicial
        assert_eq!(cur(&s, 0).as_deref(), Some("danceRight"));
        s.set_dance_suffix("a", "-x");
        s.on_step(8);
        assert_eq!(cur(&s, 0).as_deref(), Some("danceLeft-x"));
        s.on_step(12);
        assert_eq!(cur(&s, 0).as_deref(), Some("danceRight"), "sem a versão com sufixo, a comum");
        // `offsets` da animação, multiplicados pela escala do prop.
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render_layer(&mut out, &StageCamera::new(1.0, 1.0), 1);
        assert_eq!(quads(&out)[0].1[0], [-6.0, -8.0]);
    }

    #[test]
    fn bad_angle_is_zero_and_keeps_the_prop() {
        let v = StageData::from_any_str(
            r#"{"characters": {}, "props": [{"assetPath": "a", "angle": null}, {"assetPath": "b", "angle": "x"}, {"assetPath": "c"}]}"#,
        )
        .unwrap();
        assert_eq!(v.layers.iter().map(|l| l.angle).collect::<Vec<_>>(), [0.0; 3]);
        assert_eq!(layer(r#"{"image": "a", "angle": null}"#).angle, 0.0);
    }

    #[test]
    fn tint_and_visibility_and_release() {
        let mut s = textured_stage();
        s.set_layer_tint("prop", Color::new(1.0, 0.0, 0.0, 0.5));
        let cam = s.camera();
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render_layers(&mut out, &cam, true);
        assert_eq!(quads(&out)[0].2, 0xFF00_007F);
        s.states[1].visible = false;
        out.begin(LOGICAL_HD);
        s.render_layers(&mut out, &cam, true);
        assert!(out.is_empty());

        let mut store = Released::default();
        s.release(&mut store);
        assert_eq!(store.0, [TexId(3), TexId(4)]);
        assert_eq!(s.loaded_textures(), 0);
        s.release(&mut store);
        assert_eq!(store.0.len(), 2, "liberar duas vezes não repete ids");
    }

    #[test]
    fn builtin_fallbacks_render_through_contract() {
        let s = Stage::placeholder("stage", StageData::builtin_stage());
        let cam = s.camera();
        assert_eq!(cam.view(), View { center: [640.0, 360.0], zoom: 0.9, angle: 0.0 });
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render_layers(&mut out, &cam, false);
        // Parede (12 faixas + 28 tábuas + 9 holofotes de 20 triângulos) + chão (3 retângulos + 6 linhas)
        // + cortinas (bandô + 24 triângulos + 2 × 6 pregas).
        let tris = out.cmds().iter().filter(|c| matches!(c, RenderCmd::Tri { .. })).count();
        assert_eq!(tris, 9 * 20 + 24);
        assert_eq!(out.len(), 12 + 28 + 9 * 20 + 3 + 6 + 1 + 24 + 12);
        assert_eq!((out.skipped(), out.legacy_count()), (0, 0));
    }

    #[test]
    fn a_psych_fork_keeps_each_camera_next_to_its_character() {
        let d = StageData::from_json_str(r#"{"defaultZoom":0.8,"boyfriend":[770,100,1020,500,0.5,true],"girlfriend":[400,130],"opponent":[100,100,470,350,"x"]}"#).expect("json");
        assert_eq!(d.boyfriend, [770.0, 100.0]);
        assert_eq!(d.focus, [Some(([1020.0, 500.0], Some(0.5))), Some(([470.0, 350.0], None)), None]);
    }

    #[test]
    fn camera_follow_zoom_and_parallax() {
        let mut cam = StageCamera::new(0.9, 1.0);
        cam.target = cam.pos + vec2(100.0, 0.0);
        cam.update(1.0 / 60.0);
        assert!((cam.pos.x - (640.0 + 4.0)).abs() < 0.01);
        for _ in 0..600 {
            cam.update(1.0 / 60.0);
        }
        assert!((cam.pos.x - 740.0).abs() < 0.1);
        cam.bump();
        assert!(cam.zoom > 0.91 && cam.hud_zoom > 1.02);
        for _ in 0..600 {
            cam.update(1.0 / 60.0);
        }
        assert!((cam.zoom - 0.9).abs() < 1e-3 && (cam.hud_zoom - 1.0).abs() < 1e-3);
        // scroll factor 1: posição real; 0: presa na tela.
        let w = vec2(10.0, 20.0);
        assert_eq!(cam.parallax(w, Vec2::ONE), w);
        assert_eq!(cam.parallax(w, Vec2::ZERO), w + cam.scroll());
    }

    #[test]
    fn a_gap_spreads_the_copies_and_a_part_follows_its_owner() {
        use crate::stage_setup::{BodyPart, SetupProp};
        let anim = || vec![("a".to_owned(), crate::stage_setup::SetupAnim { prefix: "a".into(), fps: 24.0, looped: true, indices: Vec::new() })];
        let wall = |gap: f32| SetupProp { anims: anim(), repeat: [true, false], gap: [gap, 0.0], scale: [10.0; 2], ..SetupProp::blank() };
        let part = BodyPart { who: 1, idle_only: true, leads: false, sing: Vec::new() };
        let arm = SetupProp { anims: anim(), pos: [5.0, 7.0], owner: Some(part), ..SetupProp::blank() };
        let quads = |props: Vec<SetupProp>, host: Host| {
            let mut s = Stage::of_setup(crate::stage_setup::StageSetup { zoom: 1.0, props, ..Default::default() }, 4);
            s.hosts[1] = host;
            let mut out = RenderList::default();
            s.render_layers(&mut out, &StageCamera::new(1.0, 1.0), false);
            out.cmds().iter().filter_map(|c| if let crate::gfx::RenderCmd::Quad { pos, .. } = c { Some(pos[0]) } else { None }).collect::<Vec<_>>()
        };
        let (tight, loose) = (quads(vec![wall(0.0)], Host::default()), quads(vec![wall(300.0)], Host::default()));
        assert!(tight.len() > 2 * loose.len() && loose.len() >= 3, "{} {}", tight.len(), loose.len());
        assert!((loose[1][0] - loose[0][0] - 400.0).abs() < 0.01);
        assert_eq!(quads(vec![arm.clone()], Host { pos: vec2(100.0, 200.0), ..Default::default() }), [[105.0, 207.0]]);
        assert!(quads(vec![arm.clone()], Host { idle: false, ..Default::default() }).is_empty(), "cantando, o braço já está no desenho");
        assert!(quads(vec![arm], Host { alpha: 0.0, ..Default::default() }).is_empty());
    }
}
