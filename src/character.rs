//! Personagens (Boyfriend, Girlfriend, oponente) com Sparrow v2 ou texture
//! atlas do Adobe Animate.
//!
//! Formatos de definição aceitos:
//!
//! 1. **FNF v0.8 ("V-Slice")**, `data/characters/<nome>.json` (em
//!    `assets/preload/`): `renderType` (`sparrow`/`animateatlas`/...),
//!    `assetPath` (`shared:characters/bf`), `flipX`, `offsets`,
//!    `cameraOffsets`, `singTime`, `animations` com `name`/`prefix`/
//!    `frameIndices`/`offsets`. O personagem fica com os **pés** na posição
//!    do stage (centro-base do primeiro quadro), como no `BaseCharacter.hx`.
//! 2. **Psych Engine**, `characters/<nome>.json`:
//!
//! ```json
//! { "image": "characters/BOYFRIEND", "scale": 1, "flip_x": true,
//!   "sing_duration": 4, "position": [0, 350], "camera_position": [0, 0],
//!   "healthicon": "bf", "healthbar_colors": [49, 176, 209],
//!   "animations": [
//!     { "anim": "idle", "name": "BF idle dance", "fps": 24, "loop": false,
//!       "indices": [], "offsets": [-5, 0] } ] }
//! ```
//!
//! Mods podem remendar o JSON pela pasta `_merge/` ([`crate::merge`]): as animações acrescentadas (mortes, gestos)
//! entram no personagem, cada uma na sua folha (`assetPath` próprio, Sparrow ou Animate). Nome repetido: vale a
//! última definição que carregar, então a do mod vence a da base.
//!
//! Sem JSON, `bf`, `gf`, `dad` e `gf-title` usam definições embutidas com os
//! prefixos e offsets do FNF base. Sem spritesheet, o BF vira um
//! boneco geométrico (os outros não são desenhados) que reage às mesmas animações (idle/dance/sing/miss),
//! então a lógica é idêntica com ou sem asset — e testável sem GPU.
//!
//! Convenções do Flixel/FNF mantidas:
//! - `offsets` são subtraídos da posição (`x - offset.x`); no v0.8, já multiplicados pela escala, junto com os
//!   `offsets` globais do personagem (`Bopper.getScreenPosition`).
//! - Tamanho do personagem no v0.8: a caixa do primeiro quadro do idle (Sparrow) ou da linha do tempo inteira de onde
//!   o idle sai (Animate). É dela que saem os pés, o foco da câmera e o canto de desenho de cada animação.
//! - O jogador é espelhado (`flip_x != is_player`); na Psych/embutido, se o jogador não for um `bf*`,
//!   `singLEFT`/`singRIGHT` são trocados, como no `Character.hx`. O v0.8 nunca troca.
//! - Volta ao idle depois de `stepCrochet * 0.0011 * sing_duration` s.
//!
//! Desenho pelo contrato [`crate::gfx`]: [`Character::render`] empilha o personagem numa [`RenderList`]
//! (Sparrow via [`Sprite2D`], atlas do Animate via [`AnimateSprite2D`] com `affine` + `Blend::Masked`, boneco em
//! quads/triângulos). As texturas vêm de um [`TextureStore`] ([`Character::load_with`]); quem carrega devolve
//! com [`Character::release`]. [`Character::load`] / [`Character::from_data`] usam o painter global do
//! macroquad (`gfx::mq::with_global`).

use crate::note_anims::NoteAnim;
use crate::stage_setup::Voice;
use crate::animate::{Affine, AnimateSprite2D};
use crate::assets;
use crate::chart::Direction;
use crate::gfx::mq::color_u32;
use crate::stage_script::SupportLayout;
use crate::support::{self, Support};
use crate::gfx::{RenderList, TextureStore};
use crate::merge;
use crate::sparrow::{pixel_filter, try_load_sheet_2d, Sprite2D};
use macroquad::prelude::*;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

fn default_fps() -> f32 {
    24.0
}
fn one() -> f32 {
    1.0
}
fn default_sing_duration() -> f32 {
    4.0
}
fn default_bar() -> [u8; 3] {
    [161, 161, 161]
}

/// Uma animação que só a tela de derrota toca, com ou sem sufixo.
fn is_death(anim: &str) -> bool {
    crate::stage_setup::DEATH_ANIMS.iter().chain(&["fakeoutDeath"]).any(|d| anim.starts_with(d))
}

/// Uma animação do JSON (Psych).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AnimDef {
    /// Nome interno (`idle`, `singLEFT`, `singLEFTmiss`, `danceLeft`...).
    pub anim: String,
    /// Prefixo no XML (`BF NOTE LEFT0`).
    pub name: String,
    #[serde(default = "default_fps")]
    pub fps: f32,
    #[serde(default, rename = "loop")]
    pub looped: bool,
    #[serde(default)]
    pub indices: Vec<u32>,
    #[serde(default)]
    pub offsets: [f32; 2],
    /// Spritesheet desta animação quando o personagem é dividido em vários
    /// atlas (`assetPath` por animação do v0.8). `None` = procura em todos.
    #[serde(skip)]
    pub sheet: Option<String>,
}

impl AnimDef {
    fn new(anim: &str, name: &str, offsets: [f32; 2]) -> Self {
        Self { anim: anim.into(), name: name.into(), fps: 24.0, looped: false, indices: Vec::new(), offsets, sheet: None }
    }

    fn indexed(anim: &str, name: &str, indices: Vec<u32>, offsets: [f32; 2]) -> Self {
        Self { indices, ..Self::new(anim, name, offsets) }
    }
}

/// Visual de fallback quando não há spritesheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaceholderKind {
    Boyfriend,
    Girlfriend,
    Opponent,
}

impl PlaceholderKind {
    pub fn guess(name: &str) -> Self {
        let n = name.to_lowercase();
        if n.starts_with("bf") || n.contains("boyfriend") {
            Self::Boyfriend
        } else if n.starts_with("gf") || n.contains("girlfriend") {
            Self::Girlfriend
        } else {
            Self::Opponent
        }
    }

    /// Tamanho do quadro lógico do boneco (aprox. o sprite real do FNF).
    pub fn size(self) -> Vec2 {
        match self {
            Self::Boyfriend => vec2(400.0, 420.0),
            Self::Girlfriend => vec2(700.0, 640.0),
            Self::Opponent => vec2(420.0, 760.0),
        }
    }

    /// Animações que o boneco sabe "fazer".
    fn default_anims(self) -> &'static [&'static str] {
        const SING: [&str; 4] = ["singLEFT", "singDOWN", "singUP", "singRIGHT"];
        match self {
            Self::Boyfriend => &[
                "idle", SING[0], SING[1], SING[2], SING[3], "singLEFTmiss", "singDOWNmiss", "singUPmiss",
                "singRIGHTmiss", "hey",
            ],
            Self::Girlfriend => &["danceLeft", "danceRight", SING[0], SING[1], SING[2], SING[3], "sad", "cheer"],
            Self::Opponent => &["idle", SING[0], SING[1], SING[2], SING[3]],
        }
    }
}

/// Personagem no formato JSON da Psych (campos extras são ignorados).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CharacterData {
    /// Caminho em `images/` sem extensão (`characters/BOYFRIEND`).
    pub image: String,
    #[serde(default = "one")]
    pub scale: f32,
    #[serde(default)]
    pub animations: Vec<AnimDef>,
    #[serde(default)]
    pub position: [f32; 2],
    #[serde(default)]
    pub camera_position: [f32; 2],
    #[serde(default)]
    pub flip_x: bool,
    #[serde(default = "default_sing_duration")]
    pub sing_duration: f32,
    #[serde(default)]
    pub healthicon: String,
    #[serde(default = "default_bar")]
    pub healthbar_colors: [u8; 3],
    #[serde(default)]
    pub no_antialiasing: bool,
    /// Extensão do MoonLua Engine: força o tipo de boneco de fallback.
    #[serde(default)]
    pub placeholder: Option<PlaceholderKind>,
    /// Como desenhar `image` (Sparrow ou atlas do Animate).
    #[serde(skip)]
    pub render: RenderKind,
    /// Definição veio do formato do FNF v0.8 (pés no ponto do stage,
    /// `cameraOffsets` somados direto).
    #[serde(skip)]
    pub vslice: bool,
    /// `offsets` globais do v0.8 (somados à posição).
    #[serde(skip)]
    pub global_offset: [f32; 2],
    /// `danceEvery` explícito.
    #[serde(skip)]
    pub dance_every: Option<i64>,
    /// `startingAnimation` do v0.8.
    #[serde(skip)]
    pub starting_animation: Option<String>,
    /// Ícone de vida em pixel art (`healthIcon.isPixel` do v0.8).
    #[serde(skip)]
    pub icon_pixel: bool,
    /// Bloco `death` do v0.8: câmera e espera do Game Over.
    #[serde(skip)]
    pub death: crate::game_over::DeathJson,
    /// Veio de um XML da Codename ([`crate::codename_xml`]).
    #[serde(skip)]
    pub codename: Option<crate::codename_xml::CneCharacter>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderKind {
    #[default]
    Sparrow,
    AnimateAtlas,
}

/// JSON de personagem do FNF v0.8.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VSliceCharacter {
    #[serde(default)]
    render_type: Option<String>,
    asset_path: String,
    #[serde(default)]
    flip_x: bool,
    #[serde(default, deserialize_with = "de_offset")]
    offsets: [f32; 2],
    #[serde(default, deserialize_with = "de_offset")]
    camera_offsets: [f32; 2],
    #[serde(default = "one", deserialize_with = "de_scale")]
    scale: f32,
    #[serde(default)]
    sing_time: Option<f32>,
    #[serde(default)]
    dance_every: Option<f32>,
    #[serde(default)]
    starting_animation: Option<String>,
    #[serde(default)]
    animations: Vec<VSliceAnim>,
    /// `{"id": "bf-pixel", ...}`; sem ele o ícone é o nome do personagem.
    #[serde(default)]
    health_icon: Option<VSliceIcon>,
    #[serde(default)]
    is_pixel: bool,
    #[serde(default)]
    death: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct VSliceIcon {
    #[serde(default)]
    id: Option<String>,
    #[serde(default, rename = "isPixel")]
    is_pixel: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VSliceAnim {
    name: String,
    prefix: String,
    #[serde(default, deserialize_with = "de_offset")]
    offsets: [f32; 2],
    #[serde(default)]
    looped: bool,
    #[serde(default)]
    frame_indices: Vec<u32>,
    #[serde(default)]
    frame_rate: Option<f32>,
    /// Animação em outra folha (morte, gestos de um mod...).
    #[serde(default)]
    asset_path: Option<String>,
}

/// `[x, y]`. `null`, texto, lista curta ou número inválido = zero: um offset estragado não derruba o personagem.
fn de_offset<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[f32; 2], D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok([0, 1].map(|i| v.get(i).and_then(serde_json::Value::as_f64).map_or(0.0, |n| n as f32)).map(|n| if n.is_finite() { n } else { 0.0 }))
}

/// Escala: `null`, zero, negativa ou inválida = 1.
fn de_scale<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_f64().map(|n| n as f32).filter(|n| n.is_finite() && *n > 0.0).unwrap_or(1.0))
}

/// `name` e as versões mais genéricas dele, cortando um `-sufixo` por vez:
/// `vamp-windy-vicious` -> `vamp-windy` -> `vamp`; `bf-car` -> `bf`.
pub fn variant_chain(name: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(name), |n| n.rsplit_once('-').map(|(base, _)| base).filter(|b| !b.is_empty()))
}

/// `"shared:characters/bf"` -> `"characters/bf"`.
pub fn strip_library(path: &str) -> &str {
    path.split_once(':').map_or(path, |(_, p)| p)
}

/// `vocals_file` do JSON de um personagem da Psych: o dono da voz dele (`Voices-<x>.ogg`), quando não é o próprio nome.
pub fn vocals_file(id: &str) -> Option<String> {
    let path = assets::find_asset(&format!("characters/{id}.json"))?;
    let v: serde_json::Value = crate::json::read(&assets::read_text(&path).ok()?, &path.display()).ok()?;
    v.get("vocals_file")?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

impl CharacterData {
    pub fn from_json_str(text: &str) -> Result<Self, serde_json::Error> {
        crate::json::from_str(text)
    }

    fn base(image: &str, icon: &str, bar: [u8; 3], animations: Vec<AnimDef>) -> Self {
        Self {
            image: image.into(),
            scale: 1.0,
            animations,
            position: [0.0, 0.0],
            camera_position: [0.0, 0.0],
            flip_x: false,
            sing_duration: 4.0,
            healthicon: icon.into(),
            healthbar_colors: bar,
            no_antialiasing: false,
            placeholder: None,
            render: RenderKind::Sparrow,
            vslice: false,
            global_offset: [0.0, 0.0],
            dance_every: None,
            starting_animation: None,
            icon_pixel: false,
            death: Default::default(),
            codename: None,
        }
    }

    /// Base de um personagem da Codename, sem animações.
    pub(crate) fn of_codename(image: &str, icon: &str) -> Self {
        Self::base(image, icon, default_bar(), Vec::new())
    }

    /// Lê o JSON do FNF v0.8 (`renderType`/`assetPath`).
    pub fn from_vslice_str(name: &str, text: &str) -> Result<Self, serde_json::Error> {
        Self::from_vslice_value(name, &crate::json::from_str(text.trim_start_matches('\u{feff}'))?)
    }

    fn from_vslice_value(name: &str, json: &serde_json::Value) -> Result<Self, serde_json::Error> {
        let v = VSliceCharacter::deserialize(json)?;
        let render = match v.render_type.as_deref() {
            Some("animateatlas") | Some("multianimateatlas") => RenderKind::AnimateAtlas,
            _ => RenderKind::Sparrow,
        };
        let bar = Self::builtin(name).map(|b| b.healthbar_colors).unwrap_or_else(default_bar);
        let mut d = Self::base(strip_library(&v.asset_path), name, bar, Vec::new());
        d.animations = v
            .animations
            .into_iter()
            .map(|a| {
                let sheet = a
                    .asset_path
                    .as_deref()
                    .map(|p| strip_library(p).to_string())
                    .filter(|p| !p.is_empty() && *p != d.image);
                AnimDef {
                    anim: a.name,
                    name: a.prefix,
                    fps: a.frame_rate.filter(|f| *f > 0.0).unwrap_or(24.0),
                    looped: a.looped,
                    indices: a.frame_indices,
                    offsets: a.offsets,
                    sheet,
                }
            })
            .collect();
        d.render = render;
        d.vslice = true;
        d.scale = v.scale;
        d.flip_x = v.flip_x;
        d.global_offset = v.offsets;
        d.camera_position = v.camera_offsets;
        // v0.8: volta ao idle após `singTime` steps (padrão 8); aqui a fórmula
        // da Psych multiplica por 1.1, então dividimos.
        d.sing_duration = v.sing_time.unwrap_or(8.0) / 1.1;
        d.dance_every = Some(v.dance_every.map_or(1, |e| e.round().max(1.0) as i64));
        d.starting_animation = v.starting_animation;
        d.death = crate::game_over::DeathJson::parse(v.death.as_ref());
        d.no_antialiasing = v.is_pixel;
        d.icon_pixel = v.health_icon.as_ref().is_some_and(|i| i.is_pixel);
        if let Some(id) = v.health_icon.and_then(|i| i.id).filter(|i| !i.is_empty()) {
            d.healthicon = id;
        }
        Ok(d)
    }

    /// Spritesheets do personagem: `image` (a Psych aceita vários separados
    /// por vírgula, "multiatlas") e os `assetPath` por animação do v0.8.
    pub fn sheets(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let names = self.image.split(',').map(str::to_owned).chain(self.animations.iter().filter_map(|a| a.sheet.clone()));
        for n in names {
            let n = strip_library(n.trim()).to_string();
            if !n.is_empty() && !out.contains(&n) {
                out.push(n);
            }
        }
        out
    }

    /// Detecta o formato (v0.8 tem `assetPath`).
    pub fn from_any_str(name: &str, text: &str) -> Result<Self, serde_json::Error> {
        Self::from_any_value(name, &crate::json::from_str(text.trim_start_matches('\u{feff}'))?)
    }

    fn from_any_value(name: &str, v: &serde_json::Value) -> Result<Self, serde_json::Error> {
        if v.get("assetPath").is_some() {
            Self::from_vslice_value(name, v)
        } else {
            Self::deserialize(v)
        }
    }

    /// Definições embutidas (prefixos/offsets do FNF base).
    pub fn builtin(name: &str) -> Option<Self> {
        let dance_l = || std::iter::once(30).chain(0..=14).collect::<Vec<u32>>();
        let dance_r = || (15..=29).collect::<Vec<u32>>();
        Some(match name {
            "bf" => {
                let mut d = Self::base("characters/BOYFRIEND", "bf", [49, 176, 209], vec![
                    AnimDef::new("idle", "BF idle dance", [-5.0, 0.0]),
                    AnimDef::new("singLEFT", "BF NOTE LEFT0", [12.0, -6.0]),
                    AnimDef::new("singDOWN", "BF NOTE DOWN0", [-10.0, -50.0]),
                    AnimDef::new("singUP", "BF NOTE UP0", [-29.0, 27.0]),
                    AnimDef::new("singRIGHT", "BF NOTE RIGHT0", [-38.0, -7.0]),
                    AnimDef::new("singLEFTmiss", "BF NOTE LEFT MISS", [12.0, 24.0]),
                    AnimDef::new("singDOWNmiss", "BF NOTE DOWN MISS", [-11.0, -19.0]),
                    AnimDef::new("singUPmiss", "BF NOTE UP MISS", [-29.0, 27.0]),
                    AnimDef::new("singRIGHTmiss", "BF NOTE RIGHT MISS", [-30.0, 21.0]),
                    AnimDef::new("hey", "BF HEY", [7.0, 4.0]),
                ]);
                d.flip_x = true;
                d.position = [0.0, 350.0];
                d
            }
            "gf" => Self::base("characters/GF_assets", "gf", [165, 0, 77], vec![
                AnimDef::indexed("danceLeft", "GF Dancing Beat", dance_l(), [0.0, -9.0]),
                AnimDef::indexed("danceRight", "GF Dancing Beat", dance_r(), [0.0, -9.0]),
                AnimDef::new("singLEFT", "GF left note", [0.0, -19.0]),
                AnimDef::new("singDOWN", "GF Down Note", [0.0, -20.0]),
                AnimDef::new("singUP", "GF Up Note", [0.0, 4.0]),
                AnimDef::new("singRIGHT", "GF Right Note", [0.0, -20.0]),
                AnimDef::indexed("sad", "gf sad", (0..=12).collect(), [-2.0, -21.0]),
                AnimDef::new("cheer", "GF Cheer", [0.0, 0.0]),
            ]),
            // GF da tela de título (images/gfDanceTitle.xml).
            "gf-title" => {
                let mut d = Self::base("gfDanceTitle", "gf", [165, 0, 77], vec![
                    AnimDef::indexed("danceLeft", "gfDance", dance_l(), [0.0, 0.0]),
                    AnimDef::indexed("danceRight", "gfDance", dance_r(), [0.0, 0.0]),
                ]);
                d.placeholder = Some(PlaceholderKind::Girlfriend);
                d
            }
            "dad" => {
                let mut d = Self::base("characters/DADDY_DEAREST", "dad", [175, 102, 206], vec![
                    AnimDef::new("idle", "Dad idle dance", [0.0, 0.0]),
                    AnimDef::new("singLEFT", "Dad Sing Note LEFT", [-10.0, 10.0]),
                    AnimDef::new("singDOWN", "Dad Sing Note DOWN", [0.0, -30.0]),
                    AnimDef::new("singUP", "Dad Sing Note UP", [-6.0, 50.0]),
                    AnimDef::new("singRIGHT", "Dad Sing Note RIGHT", [0.0, 27.0]),
                ]);
                d.sing_duration = 6.1;
                d
            }
            _ => return None,
        })
    }

    /// Definição genérica para um nome desconhecido (só placeholder).
    pub fn generic(name: &str) -> Self {
        let kind = PlaceholderKind::guess(name);
        let mut d = Self::builtin(match kind {
            PlaceholderKind::Boyfriend => "bf",
            PlaceholderKind::Girlfriend => "gf",
            PlaceholderKind::Opponent => "dad",
        })
        .expect("builtin existe");
        d.image = format!("characters/{name}");
        d.animations.clear();
        d.healthicon = name.into();
        d.placeholder = Some(kind);
        d
    }

    /// JSON dos assets (`data/characters/` do v0.8 ou `characters/` da
    /// Psych) com os remendos `_merge/` dos mods ativos, sem fallback.
    pub fn find_json(name: &str) -> Option<Self> {
        for rel in [format!("data/characters/{name}.json"), format!("characters/{name}.json")] {
            let Some(path) = assets::find_asset(&rel) else { continue };
            match crate::assets::read_text(&path).map_err(|e| e.to_string()).and_then(|t| {
                let json = crate::json::from_str(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
                merge::merge_json(json, &assets::mods().merge_files(&rel), |v| Self::from_any_value(name, v))
                    .map_err(|e| e.to_string())
            }) {
                Ok(d) => return Some(d),
                Err(e) => eprintln!("[character] {}: {e}", path.display()),
            }
        }
        crate::codename_xml::find_character(name)
    }

    /// JSON dos assets; senão embutido; senão genérico.
    pub fn load(name: &str) -> Self {
        Self::find_json(name).or_else(|| Self::builtin(name)).unwrap_or_else(|| Self::generic(name))
    }

    pub fn offset_of(&self, anim: &str) -> Vec2 {
        // Nome repetido: a última definição vence, como na reprodução.
        self.animations
            .iter()
            .rfind(|a| a.anim == anim)
            .map(|a| vec2(a.offsets[0], a.offsets[1]))
            .unwrap_or(Vec2::ZERO)
    }

    pub fn bar_color(&self) -> Color {
        let [r, g, b] = self.healthbar_colors;
        Color::from_rgba(r, g, b, 255)
    }
}

/// `singLEFT`, `singDOWNmiss`... (sem alocar: tabela estática).
pub fn sing_anim_str(dir: Direction, miss: bool) -> &'static str {
    match (dir, miss) {
        (Direction::Left, false) => "singLEFT",
        (Direction::Down, false) => "singDOWN",
        (Direction::Up, false) => "singUP",
        (Direction::Right, false) => "singRIGHT",
        (Direction::Left, true) => "singLEFTmiss",
        (Direction::Down, true) => "singDOWNmiss",
        (Direction::Up, true) => "singUPmiss",
        (Direction::Right, true) => "singRIGHTmiss",
    }
}

/// `singLEFT`, `singDOWNmiss`... como `String` (ver [`sing_anim_str`]).
pub fn sing_anim(dir: Direction, miss: bool) -> String {
    sing_anim_str(dir, miss).to_string()
}

/// Gráfico de um personagem (texturas do contrato [`crate::gfx`]).
pub enum CharSprite {
    Sparrow(Sprite2D),
    /// Em caixa: o atlas assado é bem maior que as outras variantes.
    Animate(Box<AnimateSprite2D>),
    /// Personagem dividido em várias folhas (Psych "multiatlas", v0.8 `multisparrow`/`multianimateatlas`,
    /// animações trazidas por `_merge/`): cada animação mora em uma folha.
    Multi(MultiSheet),
}

/// Várias folhas (Sparrow e/ou atlas do Animate); só a folha da animação atual atualiza/desenha.
///
/// Cada folha tem a própria origem. Como no flixel-animate, um atlas é desenhado com o canto da caixa da linha do
/// tempo inteira no ponto do sprite; o personagem, porém, é posicionado pela caixa do primeiro quadro da animação
/// inicial. [`align`](Self::align) leva essa diferença para as outras folhas, e os `offsets` do JSON batem.
pub struct MultiSheet {
    /// `(nome da folha, gráfico)` na ordem de [`CharacterData::sheets`]. O gráfico nunca é outro `Multi`.
    pub sheets: Vec<(String, CharSprite)>,
    /// Caixa local (min, max) usada para desenhar cada folha (mesma ordem de `sheets`).
    boxes: Vec<(Vec2, Vec2)>,
    owner: std::collections::HashMap<String, usize>,
    active: usize,
}

impl MultiSheet {
    pub fn new(sheets: Vec<(String, CharSprite)>) -> Self {
        let boxes = sheets.iter().map(|(_, s)| s.whole_box()).collect();
        Self { sheets, boxes, owner: Default::default(), active: 0 }
    }

    /// Folha da animação atual.
    pub fn current(&self) -> Option<&CharSprite> {
        self.sheets.get(self.active).or(self.sheets.first()).map(|(_, s)| s)
    }

    /// Registra a animação na folha pedida (`a.sheet`) ou na primeira que tiver o prefixo.
    fn add(&mut self, a: &AnimDef) -> bool {
        let wanted = a.sheet.as_deref().and_then(|w| self.sheets.iter().position(|(n, _)| n == w));
        let order: Vec<usize> = wanted.into_iter().chain(0..self.sheets.len()).collect();
        for i in order {
            let Some((_, sp)) = self.sheets.get_mut(i) else { continue };
            if sp.add(a) {
                self.owner.insert(a.anim.clone(), i);
                return true;
            }
        }
        false
    }

    fn play(&mut self, anim: &str) {
        if let Some(&i) = self.owner.get(anim) {
            self.active = i;
            if let Some((_, sp)) = self.sheets.get_mut(i) {
                sp.play(anim);
            }
        }
    }

    fn index_of(&self, anim: &str) -> usize {
        self.owner.get(anim).copied().unwrap_or(0)
    }

    /// Alinha as caixas pela folha de `anim` (a animação que posiciona o personagem).
    fn align(&mut self, anim: &str) {
        let Some((_, main)) = self.sheets.get(self.index_of(anim)) else { return };
        let (first, whole) = (main.bounds(anim), main.whole_box());
        for (b, (_, s)) in self.boxes.iter_mut().zip(&self.sheets) {
            let w = s.whole_box();
            *b = (w.0 + first.0 - whole.0, w.1 + first.1 - whole.1);
        }
    }

    /// Caixa da folha da animação atual.
    fn current_box(&self) -> (Vec2, Vec2) {
        self.boxes.get(self.active).copied().unwrap_or((Vec2::ZERO, Vec2::ZERO))
    }
}

fn add_sparrow(sp: &mut Sprite2D, a: &AnimDef) -> bool {
    if a.indices.is_empty() {
        sp.add_by_prefix(&a.anim, &a.name, a.fps, a.looped)
    } else {
        sp.add_by_indices(&a.anim, &a.name, &a.indices, a.fps, a.looped)
    }
}

impl CharSprite {
    fn add(&mut self, a: &AnimDef) -> bool {
        match self {
            Self::Sparrow(sp) => add_sparrow(sp, a),
            Self::Animate(at) => at.add(&a.anim, &a.name, &a.indices, a.fps, a.looped),
            Self::Multi(m) => m.add(a),
        }
    }

    fn play(&mut self, anim: &str) {
        match self {
            Self::Sparrow(sp) => {
                sp.play(anim, true);
            }
            Self::Animate(at) => {
                at.play(anim, true);
            }
            Self::Multi(m) => m.play(anim),
        }
    }

    fn update(&mut self, dt: f32) {
        match self {
            Self::Sparrow(sp) => sp.update(dt),
            Self::Animate(at) => at.update(dt),
            Self::Multi(m) => {
                if let Some((_, sp)) = m.sheets.get_mut(m.active) {
                    sp.update(dt);
                }
            }
        }
    }

    fn set_looped(&mut self, on: bool) {
        match self {
            Self::Sparrow(sp) => sp.player.set_looped(on),
            Self::Animate(at) => at.player.set_looped(on),
            Self::Multi(m) => {
                if let Some((_, sp)) = m.sheets.get_mut(m.active) {
                    sp.set_looped(on);
                }
            }
        }
    }

    /// Quadro da animação atual, e pular para um (dá a volta se passar do fim).
    fn cursor(&self) -> usize {
        match self {
            Self::Sparrow(sp) => sp.player.cursor(),
            Self::Animate(_) => 0,
            Self::Multi(m) => m.current().map_or(0, Self::cursor),
        }
    }

    fn go_to(&mut self, frame: usize) {
        match self {
            Self::Sparrow(sp) => sp.player.go_to(frame),
            Self::Animate(_) => {}
            Self::Multi(m) => {
                if let Some((_, sp)) = m.sheets.get_mut(m.active) {
                    sp.go_to(frame);
                }
            }
        }
    }

    fn is_finished(&self) -> bool {
        match self {
            Self::Sparrow(sp) => sp.player.is_finished(),
            Self::Animate(at) => at.player.is_finished(),
            Self::Multi(m) => m.current().is_none_or(Self::is_finished),
        }
    }

    /// Caixa local (sem escala) do primeiro quadro de `anim`.
    fn bounds(&self, anim: &str) -> (Vec2, Vec2) {
        match self {
            Self::Sparrow(sp) => (Vec2::ZERO, sp.atlas.frames.first().map_or(Vec2::ZERO, |f| f.logical_size())),
            Self::Multi(m) => m.sheets.get(m.index_of(anim)).map_or((Vec2::ZERO, Vec2::ZERO), |(_, s)| s.bounds(anim)),
            Self::Animate(at) => at
                .anim_bounds(anim)
                .or_else(|| at.player.anims.keys().next().and_then(|k| at.anim_bounds(k)))
                .unwrap_or((Vec2::ZERO, vec2(1.0, 1.0))),
        }
    }

    /// Caixa que o Flixel põe no ponto do sprite: a linha do tempo inteira do Animate, o quadro lógico do Sparrow.
    fn whole_box(&self) -> (Vec2, Vec2) {
        match self {
            Self::Animate(at) => at.atlas.whole_bounds().unwrap_or((Vec2::ZERO, Vec2::ZERO)),
            _ => self.bounds(""),
        }
    }

    /// Caixa que o v0.8 usa como tamanho do sprite tocando `anim`: a linha do tempo inteira de onde ela sai (Animate)
    /// ou o primeiro quadro dela (Sparrow).
    fn sprite_box(&self, anim: &str) -> (Vec2, Vec2) {
        match self {
            Self::Sparrow(sp) => {
                let frame = sp.player.frame_of(anim).and_then(|i| sp.atlas.frame_clamped(i));
                frame.map_or_else(|| self.bounds(anim), |f| (Vec2::ZERO, f.logical_size()))
            }
            Self::Animate(at) => at.timeline_box(anim).unwrap_or_else(|| self.bounds(anim)),
            Self::Multi(m) => m.sheets.get(m.index_of(anim)).map_or((Vec2::ZERO, Vec2::ZERO), |(_, s)| s.sprite_box(anim)),
        }
    }

    /// Devolve as texturas ao `store` (ids repetidos entre folhas são ignorados pelo `store`).
    fn release(&mut self, store: &mut dyn TextureStore) {
        match self {
            Self::Sparrow(sp) => store.release(sp.tex.id),
            Self::Animate(at) => at.release(store),
            Self::Multi(m) => {
                for (_, mut sp) in m.sheets.drain(..) {
                    sp.release(store);
                }
                m.boxes.clear();
                m.owner.clear();
                m.active = 0;
            }
        }
    }
}

/// Personagem em cena.
pub struct Character {
    pub name: String,
    pub data: CharacterData,
    pub sprite: Option<CharSprite>,
    /// Canto superior esquerdo da caixa do personagem no mundo.
    pub pos: Vec2,
    /// Do canto da caixa ao canto do desenho ([`scale_anchor`](Self::scale_anchor)).
    anchor: Vec2,
    /// Caixa local (sem escala) usada para posicionar/centralizar.
    bounds: (Vec2, Vec2),
    /// v0.8: caixa local de cada animação (o canto dela fica em `pos`, menos os offsets).
    anim_boxes: HashMap<String, (Vec2, Vec2)>,
    /// Caixa da animação atual (de `anim_boxes`; senão `bounds`).
    draw_box: (Vec2, Vec2),
    /// Opacidade dada pelo cenário (`characters.*.alpha`).
    pub alpha: f32,
    /// Versão normal de um personagem `-dark`, mostrada no clarão do cenário ([`load_normal_layer`](Self::load_normal_layer)).
    normal: Option<Box<Character>>,
    /// Onde o script põe a camada normal, a partir deste personagem ([`crate::script_entry::normal_offset`]).
    normal_offset: Vec2,
    /// Props em que o personagem se senta, desenhados com ele ([`load_support`](Self::load_support)).
    support: Option<Box<Support>>,
    /// Clarão: 0 = só este personagem, 1 = só a camada normal. Sem camada normal não muda nada.
    pub light: f32,
    pub is_player: bool,
    pub kind: PlaceholderKind,
    /// Dança a cada N beats (2 para idle, 1 para danceLeft/danceRight).
    pub dance_every: i64,
    /// Dança a cada N steps, por ordem do evento de velocidade: vence `dance_every`. 0 = não dança.
    bop_steps: Option<i64>,
    available: HashSet<String>,
    anim: String,
    /// Buffer reaproveitado para montar `<anim>-hold` no `update` (sem alocar por frame).
    scratch: String,
    anim_time: f32,
    hold_timer: f32,
    singing: bool,
    miss_tint: bool,
    dance_left: bool,
    /// Cor que multiplica o personagem e o apoio (luz do cenário).
    tint: [f32; 3],
    /// Fica na última pose: não dança no beat (lutadores).
    pub still: bool,
    /// O que fazer em cada tipo de nota ([`crate::note_anims`]).
    note_anims: Vec<(String, NoteAnim)>,
    /// As poses de nota que nenhuma outra interrompe, e se uma delas é a de agora.
    note_holds: Vec<String>,
    posing: bool,
    /// Nomes prontos das danças e poses de canto com sufixo ([`set_suffix`](Self::set_suffix)). `None` = os comuns.
    dance_names: Option<[String; 3]>,
    sing_names: Option<[String; 4]>,
    /// O que o `playAnimation` do script dele troca ([`crate::stage_setup::Voice`]): agora, e no começo da música.
    voice: Voice,
    own_voice: Voice,
    step: usize,
    /// Desenhado para o lado do jogador: as poses já estão do lado certo ([`crate::skins::online::is_for_player`]).
    for_player: bool,
}

/// Duração que um boneco de fallback considera uma animação "terminada".
const PLACEHOLDER_ANIM_TIME: f32 = 0.4;

impl Character {
    /// Personagem sem textura (fallback total). Não precisa de janela.
    pub fn placeholder(name: &str, data: CharacterData, is_player: bool) -> Self {
        let kind = data.placeholder.unwrap_or_else(|| PlaceholderKind::guess(name));
        let mut available: HashSet<String> = data.animations.iter().map(|a| a.anim.clone()).collect();
        available.extend(kind.default_anims().iter().map(|s| s.to_string()));
        let mut c = Self {
            name: name.into(),
            data,
            sprite: None,
            pos: Vec2::ZERO,
            anchor: Vec2::ZERO,
            bounds: (Vec2::ZERO, kind.size()),
            anim_boxes: HashMap::new(),
            draw_box: (Vec2::ZERO, kind.size()),
            alpha: 1.0,
            normal: None,
            normal_offset: Vec2::ZERO,
            support: None,
            light: 0.0,
            is_player,
            kind,
            dance_every: 2,
            bop_steps: None,
            available,
            anim: String::new(),
            scratch: String::new(),
            anim_time: 0.0,
            hold_timer: 0.0,
            singing: false,
            miss_tint: false,
            dance_left: false,
            tint: [1.0; 3],
            still: false,
            note_anims: Vec::new(),
            note_holds: Vec::new(),
            posing: false,
            dance_names: None,
            sing_names: None,
            voice: Voice::default(),
            own_voice: Voice::default(),
            step: 0,
            for_player: is_player && crate::skins::online::is_for_player(name),
        };
        c.finish_setup();
        c
    }

    /// Carrega dados + gráfico no painter global do macroquad (ver [`load_with`](Self::load_with)).
    /// Precisa da janela. Sem painter disponível (chamada aninhada) fica o boneco.
    pub fn load(name: &str, is_player: bool) -> Self {
        crate::gfx::mq::with_global(|p| Self::load_with(p, name, is_player)).unwrap_or_else(|| {
            let data = CharacterData::builtin(name).unwrap_or_else(|| CharacterData::generic(name));
            Self::placeholder(name, data, is_player)
        })
    }

    /// Carrega dados + gráfico no `store`, com fallback em cascata: para `name` e depois para cada versão mais
    /// genérica dele ([`variant_chain`]: `bf-car` -> `bf`), JSON dos assets -> definição embutida (Sparrow); se nada
    /// tiver gráfico, o boneco. Em cada nome o mod vence a base, então uma variante do mod nunca perde para o
    /// personagem comum da base. Texturas de uma tentativa descartada são devolvidas.
    pub fn load_with(store: &mut dyn TextureStore, name: &str, is_player: bool) -> Self {
        if crate::chart::is_nobody(name) && CharacterData::find_json(name).is_none() {
            return Self::placeholder(name, CharacterData::generic("none"), is_player);
        }
        let _scope = crate::preload::scope(format!("char:{name}"));
        // JSON do próprio personagem sem o gráfico: o ícone que ele pede continua valendo.
        let mut own_icon = None;
        // Um ícone só deste personagem em `data/icons.json` vence o nome que o JSON dele dá, que vários podem dividir.
        let listed = crate::healthicon::listed(name).map(|_| name.to_owned());
        for candidate in variant_chain(name) {
            let json = CharacterData::find_json(candidate);
            if candidate == name {
                own_icon = json.as_ref().map(|d| d.healthicon.clone()).filter(|i| !i.is_empty());
                own_icon = listed.clone().or(own_icon);
            }
            for mut data in json.into_iter().chain(CharacterData::builtin(candidate)) {
                if let Some(icon) = &own_icon {
                    data.healthicon.clone_from(icon);
                }
                let c = Self::from_data_with(store, name, data, is_player);
                if c.has_sprite() {
                    if candidate != name {
                        eprintln!("[character] `{name}` sem assets no mod nem na base: usando `{candidate}`");
                    }
                    return c;
                }
            }
        }
        eprintln!("[character] `{name}` sem assets no mod nem na base: sem sprite (só o BF tem boneco)");
        let mut data = CharacterData::builtin(name).unwrap_or_else(|| CharacterData::generic(name));
        if let Some(icon) = own_icon {
            data.healthicon = icon;
        }
        Self::placeholder(name, data, is_player)
    }

    /// Carrega a camada normal que o script do personagem pede ([`crate::script_entry::normal_layer`]), no mesmo lugar e
    /// sem espelhar, como lá. `scale` = escala do lugar no cenário. Sem script ou sem gráfico, fica sem camada.
    pub fn load_normal_layer(&mut self, store: &mut dyn TextureStore, scale: f32) {
        let Some(name) = crate::script_entry::normal_layer(&self.name) else { return };
        let mut c = Self::load_with(store, &name, self.is_player);
        if c.has_sprite() {
            c.data.scale *= scale;
            self.normal_offset = crate::script_entry::normal_offset(&self.name).into();
            self.set_normal_layer(c);
        } else {
            c.release(store);
        }
    }

    /// `c` vira a camada normal deste personagem.
    pub fn set_normal_layer(&mut self, mut c: Character) {
        c.data.flip_x = c.is_player;
        c.play_anim(&self.anim, true);
        self.normal = Some(Box::new(c));
    }

    pub fn normal_layer(&self) -> Option<&Character> {
        self.normal.as_deref()
    }

    /// Carrega o apoio que o script do personagem declara ([`crate::support`]) e o da camada normal, no mesmo lugar, como
    /// lá. A base dele fica acima de `floor` (y do mundo), encolhendo se precisar. Chamar depois de
    /// [`load_normal_layer`](Self::load_normal_layer). Sem apoio no script ou sem os arquivos, nada muda.
    pub fn load_support(&mut self, store: &mut dyn TextureStore, layout: SupportLayout, floor: f32) {
        let (parts, bars) = support::declared_by(&self.name, self.data.global_offset, self.data.scale);
        if parts.is_empty() {
            return;
        }
        let room = floor - self.pos.y;
        self.support = Support::load(store, &parts, layout, room).map(Box::new);
        let Some(own) = &mut self.support else { return };
        if let Some(spec) = &bars {
            own.load_bars(store, &parts, spec);
        }
        // Quem tem a própria versão escura (A-Bot) já traz a clara junto.
        if own.has_dark() {
            return;
        }
        if let Some(n) = self.normal.as_mut() {
            let mut lit = support::parts_of(&n.name, n.data.global_offset, n.data.scale);
            if lit.len() == parts.len() {
                lit.iter_mut().zip(&parts).for_each(|(l, p)| l.offset = p.offset);
                n.support = Support::load(store, &lit, layout, room).map(Box::new);
            }
        }
    }

    /// Apoios deste personagem e da camada normal.
    fn supports(&mut self) -> impl Iterator<Item = &mut Support> {
        let normal = self.normal.as_mut().and_then(|n| n.support.as_deref_mut());
        self.support.as_deref_mut().into_iter().chain(normal)
    }

    /// Vira o apoio para quem canta (`right` = o jogador).
    pub fn look_support(&mut self, right: bool) {
        self.supports().for_each(|s| s.look(right));
    }

    /// O apoio tem um visualizador de áudio?
    pub fn has_visualizer(&self) -> bool {
        self.support.as_ref().is_some_and(|s| s.has_bars())
    }

    /// Alturas do visualizador do apoio ([`crate::spectrum`]).
    pub fn set_visualizer(&mut self, levels: &crate::spectrum::Levels) {
        self.supports().for_each(|s| s.set_levels(levels));
    }

    fn load_graphic(store: &mut dyn TextureStore, data: &CharacterData) -> Option<CharSprite> {
        if data.animations.is_empty() {
            return None;
        }
        let own: Vec<&str> = data.image.split(',').map(|n| strip_library(n.trim())).collect();
        let mut has_own = false;
        let mut sheets: Vec<(String, CharSprite)> = Vec::new();
        for name in data.sheets() {
            let is_own = own.contains(&name.as_str());
            // Folha extra (`assetPath` da animação): um mod pode trazer Animate para um Sparrow e vice-versa.
            let other = match data.render {
                RenderKind::Sparrow => RenderKind::AnimateAtlas,
                RenderKind::AnimateAtlas => RenderKind::Sparrow,
            };
            let sprite = Self::load_sheet(store, &name, data.render, data.no_antialiasing)
                .or_else(|| if is_own { None } else { Self::load_sheet(store, &name, other, data.no_antialiasing) });
            match sprite {
                Some(sp) => {
                    has_own |= is_own;
                    sheets.push((name, sp));
                }
                None => eprintln!("[character] folha `{name}` não encontrada"),
            }
        }
        // Só com folhas extras (mortes, gestos) não há personagem: quem chama tenta o próximo da cascata.
        if !has_own {
            sheets.iter_mut().for_each(|(_, sp)| sp.release(store));
            return None;
        }
        match sheets.len() {
            1 => sheets.pop().map(|(_, sp)| sp),
            _ => Some(CharSprite::Multi(MultiSheet::new(sheets))),
        }
    }

    fn load_sheet(store: &mut dyn TextureStore, name: &str, kind: RenderKind, pixel: bool) -> Option<CharSprite> {
        match kind {
            RenderKind::Sparrow => {
                let (png, xml) = assets::find_sparrow(name);
                // Sem `.xml`, o `.txt` do formato packer (Spirit).
                let xml = xml.or_else(|| assets::find_asset(&format!("images/{name}.txt")));
                try_load_sheet_2d(store, png, xml, pixel_filter(pixel)).map(CharSprite::Sparrow)
            }
            RenderKind::AnimateAtlas => {
                let json = assets::find_asset(&format!("images/{name}/Animation.json"))?;
                AnimateSprite2D::load(store, json.parent()?).map(|a| CharSprite::Animate(Box::new(a)))
            }
        }
    }

    /// [`from_data_with`](Self::from_data_with) no painter global do macroquad. Precisa da janela.
    pub fn from_data(name: &str, data: CharacterData, is_player: bool) -> Self {
        let fallback = data.clone();
        crate::gfx::mq::with_global(|p| Self::from_data_with(p, name, data, is_player))
            .unwrap_or_else(|| Self::placeholder(name, fallback, is_player))
    }

    /// Gráfico de `data` carregado no `store` (sem animação utilizável = boneco, texturas devolvidas).
    pub fn from_data_with(store: &mut dyn TextureStore, name: &str, data: CharacterData, is_player: bool) -> Self {
        let sprite = Self::load_graphic(store, &data);
        let mut c = Self::placeholder(name, data, is_player);
        if let Some(mut sp) = sprite {
            // Nome repetido (`_merge/` por cima da base): fica a última definição que carregou, com os offsets dela.
            let mut loaded: Vec<AnimDef> = Vec::with_capacity(c.data.animations.len());
            let mut lost: Vec<&AnimDef> = Vec::new();
            for a in &c.data.animations {
                if sp.add(a) {
                    loaded.retain(|b| b.anim != a.anim);
                    loaded.push(a.clone());
                } else {
                    lost.push(a);
                }
            }
            // Só faz falta a que ninguém define direito: numa repetida (a esquiva do BF em Despair), vale a que carregou.
            // Muitos personagens herdam a lista de outro sem ter a folha da derrota: o Game Over escolhe outra ([`crate::game_over`]).
            let (death, lost): (Vec<&AnimDef>, Vec<_>) = lost.into_iter().partition(|a| is_death(&a.anim) && !loaded.iter().any(|b| b.anim == a.anim));
            if !death.is_empty() {
                let names: Vec<&str> = death.iter().map(|a| a.anim.as_str()).collect();
                crate::song::warn_once(format!("[character] {name}: sem {} na folha ação=\"o Game Over usa outra folha ou, sem nenhuma, só o fundo e o som\"", names.join(", ")));
            }
            for a in lost {
                if loaded.iter().any(|b| b.anim == a.anim) {
                    eprintln!("[character] {name}: `{}` repetida, a do prefixo `{}` não está na folha: vale a outra", a.anim, a.name);
                } else {
                    eprintln!("[character] WARN: {name}: animação `{}` (prefixo `{}`) não encontrada", a.anim, a.name);
                }
            }
            let names: HashSet<String> = loaded.iter().map(|a| a.anim.clone()).collect();
            if !names.is_empty() {
                let first = c.data.starting_animation.clone().filter(|a| names.contains(a)).unwrap_or_else(|| {
                    ["idle", "danceRight", "danceLeft"].iter().find(|a| names.contains(**a)).map_or_else(
                        || loaded.first().map(|a| a.anim.clone()).unwrap_or_default(),
                        |a| a.to_string(),
                    )
                });
                if c.data.vslice {
                    c.anim_boxes = loaded.iter().map(|a| (a.anim.clone(), sp.sprite_box(&a.anim))).collect();
                    c.bounds = c.anim_boxes.get(&first).copied().unwrap_or_else(|| sp.bounds(&first));
                } else {
                    c.bounds = sp.bounds(&first);
                    if let CharSprite::Multi(m) = &mut sp {
                        m.align(&first);
                    }
                }
                c.data.animations = loaded;
                if c.data.codename.is_some_and(|k| k.for_player != is_player) {
                    c.mirror_offsets(&sp, &first);
                }
                c.available = names;
                c.sprite = Some(sp);
                c.note_anims = crate::note_anims::of_character(name);
                c.note_anims.retain(|(_, a)| match a {
                    NoteAnim::Play(anim) => c.available.contains(anim),
                    NoteAnim::Suffix(_) => true,
                });
                c.note_holds = crate::note_anims::held_by(name);
                c.own_voice = crate::stage_setup::voice_named(name, is_player);
                c.set_voice(None);
                c.finish_setup();
            } else {
                sp.release(store);
            }
        }
        c
    }

    /// Codename: no lado para o qual não foi feito, o personagem é desenhado de trás para a frente. O offset troca de sinal, e o
    /// quadro passa a encostar pela direita.
    fn mirror_offsets(&mut self, sp: &CharSprite, first: &str) {
        let width = |a: &str| {
            let (min, max) = sp.bounds(a);
            max.x - min.x
        };
        let home = width(first);
        for a in &mut self.data.animations {
            a.offsets[0] = -a.offsets[0] + (width(&a.anim) - home) * self.data.scale;
        }
    }

    /// Devolve as texturas ao `store` de onde vieram; o personagem passa a desenhar o boneco
    /// (a lógica de animação continua a mesma).
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        if let Some(mut sp) = self.sprite.take() {
            sp.release(store);
        }
        if let Some(mut s) = self.support.take() {
            s.release(store);
        }
        if let Some(mut n) = self.normal.take() {
            n.release(store);
        }
    }

    fn finish_setup(&mut self) {
        self.dance_every = self.own_dance_every();
        self.anim.clear();
        self.dance();
    }

    pub fn has_sprite(&self) -> bool {
        self.sprite.is_some()
    }

    pub fn has_anim(&self, anim: &str) -> bool {
        self.available.contains(anim)
    }

    pub fn dances_left_right(&self) -> bool {
        self.has_anim("danceLeft") && self.has_anim("danceRight")
    }

    pub fn current_anim(&self) -> &str {
        &self.anim
    }

    pub fn is_singing(&self) -> bool {
        self.singing
    }

    pub fn is_miss_tinted(&self) -> bool {
        self.miss_tint
    }

    /// Espelhado na tela? (Flixel: jogador inverte o `flip_x` do JSON.)
    pub fn flipped(&self) -> bool {
        self.data.flip_x != self.is_player
    }

    pub fn anim_finished(&self) -> bool {
        match &self.sprite {
            Some(sp) => sp.is_finished(),
            None => self.anim_time >= PLACEHOLDER_ANIM_TIME,
        }
    }

    /// Toca uma animação se ela existir. Retorna `false` se não existir.
    pub fn play_anim(&mut self, anim: &str, force: bool) -> bool {
        let voice = std::mem::take(&mut self.voice);
        // Nome trocado que não existe no personagem não vale: fica o pedido.
        let played = Some(voice.played(anim)).filter(|p| self.has_anim(p)).unwrap_or(anim);
        let carried = voice.carries(anim) && self.anim != played;
        let ok = self.start_anim(played, force, carried);
        self.voice = voice;
        ok
    }

    /// `carried`: a animação nova segue do quadro em que a anterior estava.
    fn start_anim(&mut self, anim: &str, force: bool, carried: bool) -> bool {
        if !self.has_anim(anim) {
            return false;
        }
        if !force && self.anim == anim && !self.anim_finished() {
            return true;
        }
        // Reaproveita a capacidade (trocar de animação não aloca depois das primeiras).
        self.anim.clear();
        self.anim.push_str(anim);
        self.draw_box = self.anim_boxes.get(anim).copied().unwrap_or(self.bounds);
        self.anim_time = 0.0;
        self.miss_tint = false;
        self.posing = false;
        if let Some(sp) = self.sprite.as_mut() {
            let next = sp.cursor() + 1;
            sp.play(anim);
            if carried {
                sp.go_to(next);
            }
        }
        if let Some(n) = self.normal.as_mut() {
            n.play_anim(anim, true);
        }
        true
    }

    fn set_miss_tint(&mut self, on: bool) {
        self.miss_tint = on;
        if let Some(n) = self.normal.as_mut() {
            n.miss_tint = on;
        }
    }

    /// Idle, ou alterna danceLeft/danceRight.
    pub fn dance(&mut self) {
        self.singing = false;
        self.hold_timer = 0.0;
        let names = self.dance_names.take();
        let name = |i: usize, common: &'static str| names.as_ref().map_or(common, |n| n[i].as_str());
        // Quem dança pelo próprio script: os passos dele, um por vez.
        let own = std::mem::take(&mut self.voice.dances);
        let danced = !own.is_empty() && {
            self.step = (self.step + 1) % own.len();
            self.start_anim(&own[self.step], true, false)
        };
        self.voice.dances = own;
        if danced {
            self.dance_names = names;
            return self.sway_support();
        }
        if self.dances_left_right() {
            self.dance_left = !self.dance_left;
            let a = if self.dance_left { name(0, "danceLeft") } else { name(1, "danceRight") };
            self.play_anim(a, true);
        } else {
            self.play_anim(name(2, "idle"), true);
        }
        self.dance_names = names;
        self.sway_support();
    }

    fn sway_support(&mut self) {
        let right = !self.dance_left;
        self.supports().for_each(|s| s.dance(right));
    }

    /// O script do personagem (`None` = o de sempre) decide que animação cada pedido toca.
    pub fn set_voice(&mut self, voice: Option<&Voice>) {
        self.voice.clone_from(voice.unwrap_or(&self.own_voice));
    }

    fn is_dance_anim(&self) -> bool {
        matches!(self.voice.asked(&self.anim), "idle" | "danceLeft" | "danceRight" | "idle-hold" | "")
            || self.dance_names.as_ref().is_some_and(|n| n.contains(&self.anim))
            || self.voice.dances.contains(&self.anim)
    }

    /// Sufixo das danças e/ou das poses de canto (`-alt`), do evento de sufixo e do "Alt Idle Animation" da Psych. Vazio =
    /// os nomes comuns. Animação que não existe com o sufixo continua a comum.
    pub fn set_suffix(&mut self, suffix: &str, on_idle: bool, on_sing: bool) {
        if on_idle || suffix.is_empty() {
            self.set_idle_suffix(suffix);
        }
        if on_sing || suffix.is_empty() {
            self.set_sing_suffix(suffix);
        }
    }

    /// Só as danças (`idleSuffix`).
    pub fn set_idle_suffix(&mut self, suffix: &str) {
        self.dance_names = (!suffix.is_empty()).then(|| ["danceLeft", "danceRight", "idle"].map(|n| self.suffixed(n, suffix)));
    }

    /// Só as poses de canto.
    pub fn set_sing_suffix(&mut self, suffix: &str) {
        self.sing_names = (!suffix.is_empty()).then(|| Direction::ALL.map(|d| self.suffixed(sing_anim_str(d, false), suffix)));
    }

    fn suffixed(&self, base: &str, suffix: &str) -> String {
        let full = format!("{base}{suffix}");
        if self.has_anim(&full) { full } else { base.to_owned() }
    }

    /// Volta à dança comum: sem sufixo e no compasso dele (começo e reinício da música).
    pub fn rest(&mut self) {
        self.set_suffix("", true, true);
        self.set_voice(None);
        self.bop_steps = None;
        self.dance_every = self.own_dance_every();
        self.dance();
    }

    fn own_dance_every(&self) -> i64 {
        self.data.dance_every.unwrap_or(if self.dances_left_right() { 1 } else { 2 })
    }

    /// Multiplica o personagem, a camada normal e o apoio por esta cor.
    pub fn tint(&self) -> [f32; 3] {
        self.tint
    }

    pub fn set_tint(&mut self, rgb: [f32; 3]) {
        self.tint = rgb;
        if let Some(n) = self.normal.as_mut() {
            n.tint = rgb;
        }
        self.supports().for_each(|s| s.tint = rgb);
    }

    /// O script dele tem uma pose ou um sufixo para este tipo de nota.
    pub fn knows_kind(&self, kind: &str) -> bool {
        self.note_anims.iter().any(|a| a.0 == kind)
    }

    /// Uma pose de nota que segura as outras (o `hey`) ainda não acabou.
    fn is_posing(&self) -> bool {
        // Uma que dá voltas não seguraria as notas para sempre.
        const LONGEST: f32 = 4.0;
        self.posing && self.anim_time < LONGEST && !self.anim_finished()
    }

    /// Canta uma nota do tipo `kind`, do jeito que o script do personagem manda. `false` = nada de especial: cante normal.
    pub fn sing_kind(&mut self, dir: Direction, kind: &str) -> bool {
        // Tipos que valem para qualquer personagem.
        if matches!(kind, "noanim" | "No Animation") {
            return true;
        }
        if self.is_posing() && !self.note_anims.iter().any(|(k, a)| k == kind && matches!(a, NoteAnim::Play(p) if self.note_holds.contains(p))) {
            return true;
        }
        let list = std::mem::take(&mut self.note_anims);
        let done = match list.iter().find(|a| a.0 == kind).map(|a| &a.1) {
            Some(NoteAnim::Play(anim)) => self.play_anim(anim, true),
            Some(NoteAnim::Suffix(suffix)) => self.play_sing_suffix(dir, suffix),
            None if kind == "Alt Animation" => self.play_sing_suffix(dir, "alt"),
            None => false,
        };
        if done {
            self.posing = list.iter().any(|(k, a)| k == kind && matches!(a, NoteAnim::Play(p) if self.note_holds.contains(p)));
            // Uma pose vai até o fim dela; o tempo de canto é só das outras.
            self.singing = !self.posing;
            self.hold_timer = 0.0;
        }
        self.note_anims = list;
        done
    }

    fn play_sing_suffix(&mut self, dir: Direction, suffix: &str) -> bool {
        let mut name = std::mem::take(&mut self.scratch);
        name.clear();
        name.push_str(sing_anim_str(dir, false));
        name.push('-');
        name.push_str(suffix);
        let ok = self.play_anim(&name, true);
        self.scratch = name;
        ok
    }

    /// Chamado a cada beat da música.
    pub fn on_beat(&mut self, beat: i64) {
        // `danceEvery` 0: um script o deixou parado na última pose.
        if self.bop_steps.is_none() && self.dance_every > 0 && beat.rem_euclid(self.dance_every.max(1)) == 0 {
            self.bop(false);
        }
    }

    /// Chamado a cada step da música: só dança por aqui quem teve a velocidade mudada ([`set_bop`](Self::set_bop)).
    pub fn on_step(&mut self, step: i64) {
        if self.bop_steps.is_some_and(|n| n > 0 && step.rem_euclid(n) == 0) {
            self.bop(false);
        }
    }

    /// `danceEvery` do V-Slice, em beats, com frações: 0,25 é um step. 0 = para na pose.
    pub fn set_bop(&mut self, beats: f64) {
        self.bop_steps = beats.is_finite().then(|| (beats * 4.0).round().clamp(0.0, 1e6) as i64);
    }

    /// Dança, se nada mais importante estiver tocando; com `force`, sempre.
    pub fn bop(&mut self, force: bool) {
        // Animação especial (hey, sad, cheer) tocando: deixa terminar.
        if force || !(self.singing || self.still) && (self.is_dance_anim() || self.anim_finished()) {
            self.dance();
        }
    }

    /// Uma pose pedida por um script. As de canto voltam a dançar depois do tempo delas; as outras ficam até o próximo pedido.
    pub fn pose(&mut self, anim: &str, restart: bool) -> bool {
        let ok = self.play_anim(anim, restart);
        if ok {
            self.singing = anim.starts_with("sing");
            self.hold_timer = 0.0;
        }
        ok
    }

    /// Conta de novo o tempo da pose de canto.
    pub fn keep_pose(&mut self) {
        self.hold_timer = 0.0;
    }

    /// A animação atual passa a dar a volta, ou a parar no fim.
    pub fn set_looped(&mut self, on: bool) {
        if let Some(sp) = &mut self.sprite {
            sp.set_looped(on);
        }
    }

    /// Canta numa direção (com ou sem miss). Sem animação de miss, usa a
    /// normal com tinta roxa (como a Psych). Só na Psych/embutido o jogador que não é um `bf*` troca esquerda/direita.
    pub fn sing(&mut self, dir: Direction, miss: bool) {
        if self.is_posing() {
            return;
        }
        let swaps = match self.data.codename {
            Some(c) => c.for_player != self.is_player,
            None => self.is_player && !self.for_player && !self.data.vslice && self.kind != PlaceholderKind::Boyfriend && !self.name.starts_with("bf"),
        };
        let dir = if swaps {
            match dir {
                Direction::Left => Direction::Right,
                Direction::Right => Direction::Left,
                d => d,
            }
        } else {
            dir
        };
        let names = self.sing_names.take();
        let own = names.as_ref().filter(|_| !miss).is_some_and(|n| self.play_anim(&n[dir.index()], true));
        self.sing_names = names;
        let played = if own || self.play_anim(sing_anim_str(dir, miss), true) {
            true
        } else if miss && self.play_anim(sing_anim_str(dir, false), true) {
            self.set_miss_tint(true);
            true
        } else {
            false
        };
        if played {
            self.singing = true;
            self.hold_timer = 0.0;
        }
    }

    /// Como [`special`](Self::special), mas não reinicia se `anim` já estiver
    /// tocando (ex.: `hairBlow` repetido enquanto o trem passa).
    pub fn special_soft(&mut self, anim: &str) -> bool {
        if self.anim == anim && !self.anim_finished() {
            return true;
        }
        self.special(anim)
    }

    /// Animação especial (`hey`, `sad`, `cheer`...), se existir.
    pub fn special(&mut self, anim: &str) -> bool {
        let ok = self.play_anim(anim, true);
        if ok {
            self.singing = false;
        }
        ok
    }

    /// `holding`: o jogador está segurando alguma tecla/sustain (mantém a pose).
    pub fn update(&mut self, dt: f32, step_crochet_ms: f64, holding: bool) {
        self.anim_time += dt;
        if let Some(sp) = self.sprite.as_mut() {
            sp.update(dt);
        }
        // A camada normal só acompanha: quem decide as animações é este personagem.
        if let Some(sp) = self.normal.as_mut().and_then(|n| n.sprite.as_mut()) {
            sp.update(dt);
        }
        self.supports().for_each(|s| s.update(dt));
        if self.still {
            // Lutadores: o fim de uma pose emenda no `-hold` dela, e não na dança.
            if self.anim_finished() && !self.anim.ends_with("-hold") {
                self.play_hold();
            }
            return;
        }
        if self.singing {
            self.hold_timer += dt;
            let limit = (step_crochet_ms * 0.0011) as f32 * self.data.sing_duration;
            if holding {
                self.hold_timer = self.hold_timer.min(limit * 0.5);
                // v0.8: `singUP-hold` em loop enquanto segura o sustain.
                if !self.anim.ends_with("-hold") && self.anim_finished() {
                    self.play_hold();
                }
            } else if self.hold_timer >= limit {
                self.dance();
            }
        }
    }

    /// Só avança a animação atual, sem voltar a dançar (Game Over). `true` = ela acabou.
    pub fn step_anim(&mut self, dt: f32) -> bool {
        self.anim_time += dt;
        if let Some(sp) = self.sprite.as_mut() {
            sp.update(dt);
        }
        self.anim_finished()
    }

    /// O quadro da pose parada, para quem a tem conduzida por um prop.
    pub fn show_idle_frame(&mut self, frame: usize) {
        match &mut self.sprite {
            Some(CharSprite::Sparrow(sp)) => sp.player.go_to(frame),
            Some(CharSprite::Multi(m)) => {
                if let Some((_, CharSprite::Sparrow(sp))) = m.sheets.get_mut(m.active) {
                    sp.player.go_to(frame);
                }
            }
            _ => {}
        }
    }

    /// Passa para `<animação>-hold`, se existir.
    fn play_hold(&mut self) {
        let mut hold = std::mem::take(&mut self.scratch);
        hold.clear();
        hold.push_str(&self.anim);
        hold.push_str("-hold");
        if self.has_anim(&hold) {
            let tint = self.miss_tint;
            self.play_anim(&hold, true);
            self.set_miss_tint(tint);
        }
        self.scratch = hold;
    }

    /// Tamanho da caixa do personagem (com escala do JSON).
    pub fn size(&self) -> Vec2 {
        (self.bounds.1 - self.bounds.0) * self.data.scale
    }

    /// Onde a animação atual é desenhada com a caixa do personagem em `pos`: `(canto, tamanho)`, com os offsets e a escala.
    pub fn anim_rect(&self, pos: Vec2) -> (Vec2, Vec2) {
        let off = self.data.offset_of(&self.anim);
        if self.data.vslice && !self.anim_boxes.is_empty() {
            let global = vec2(self.data.global_offset[0], self.data.global_offset[1]);
            return (pos - (off - global) * self.data.scale, (self.draw_box.1 - self.draw_box.0) * self.data.scale);
        }
        (pos + self.anchor - off, self.size())
    }

    pub fn midpoint(&self) -> Vec2 {
        self.pos + self.size() / 2.0
    }

    /// Posiciona a partir do ponto do stage. v0.8: `point` = pés (centro-base)
    /// + `offsets` globais. Psych/embutido: canto superior esquerdo + `position`.
    pub fn place(&mut self, point: Vec2) {
        let d = &self.data;
        self.pos = if d.vslice {
            let size = self.size();
            point + vec2(d.global_offset[0], d.global_offset[1]) - vec2(size.x / 2.0, size.y)
        } else {
            point + vec2(d.position[0], d.position[1])
        };
        self.anchor = self.scale_anchor();
    }

    /// Muda a escala no meio da música: o desenho cresce em volta do meio, no mesmo lugar.
    pub fn rescale(&mut self, scale: f32) {
        self.data.scale = scale;
        self.anchor = self.scale_anchor();
    }

    /// Põe o canto do desenho, já escalado, em `corner`.
    pub fn put(&mut self, corner: Vec2) {
        (self.pos, self.anchor) = (corner, Vec2::ZERO);
    }

    /// Na Psych, o `offset` de cada animação apaga o que o `updateHitbox()` calculou para a escala: o desenho cresce em volta do
    /// meio do primeiro quadro da folha, e não do canto. Sem isto, quem tem escala menor que 1 flutua e quem tem maior afunda.
    /// A caixa (e a câmera, que sai dela) não muda. Só as folhas Sparrow, com medidas certas.
    fn scale_anchor(&self) -> Vec2 {
        let sheet = match &self.sprite {
            Some(CharSprite::Multi(m)) => m.sheets.first().is_some_and(|s| matches!(s.1, CharSprite::Sparrow(_))),
            s => matches!(s, Some(CharSprite::Sparrow(_))),
        };
        if self.data.vslice || !sheet || !self.data.scale.is_finite() {
            return Vec2::ZERO;
        }
        (self.bounds.1 - self.bounds.0) * (1.0 - self.data.scale) / 2.0
    }

    /// Quanto o desenho está longe de `pos`, no mundo.
    pub fn anchor(&self) -> Vec2 {
        self.anchor
    }

    /// Ponto que a câmera segue. v0.8: meio + `cameraOffsets` + offsets do stage;
    /// Psych: fórmulas do PlayState da Psych.
    pub fn camera_focus(&self, stage_offset: Vec2) -> Vec2 {
        let cam = vec2(self.data.camera_position[0], self.data.camera_position[1]);
        let m = self.midpoint();
        if self.data.vslice {
            return m + cam + stage_offset;
        }
        // A Codename só separa quem é o jogador; o deslocamento do personagem não espelha.
        if self.data.codename.is_some() {
            return m + vec2(if self.is_player { -100.0 } else { 150.0 }, -100.0) + cam + stage_offset;
        }
        match (self.is_player, self.kind) {
            (true, _) => m + vec2(-100.0 - cam.x, -100.0 + cam.y) + stage_offset,
            (false, PlaceholderKind::Girlfriend) => m + cam + stage_offset,
            (false, _) => m + vec2(150.0 + cam.x, -100.0 + cam.y) + stage_offset,
        }
    }

    /// Personagem na posição do mundo (`pos`), pela câmera ativa na lista.
    pub fn render_world(&self, out: &mut RenderList) {
        self.render(out, self.pos, 1.0);
    }

    /// Empilha o personagem com o canto superior esquerdo da caixa em `pos` e escala extra (menus).
    /// Não aloca (os quadros do Animate já vêm assados da carga).
    pub fn render(&self, out: &mut RenderList, pos: Vec2, extra_scale: f32) {
        let mut alpha = self.alpha;
        let normal = self.normal.as_ref().filter(|_| self.light > 0.0);
        self.render_support(out, pos, extra_scale, false);
        if let Some(n) = normal {
            n.render_body(out, pos + self.normal_offset * extra_scale, extra_scale, n.alpha);
            alpha *= 1.0 - self.light;
        }
        if alpha > 0.0 {
            self.render_body(out, pos, extra_scale, alpha);
        }
        self.render_support(out, pos, extra_scale, true);
    }

    /// Peças do apoio atrás ou na frente do corpo. O apoio escuro só se apaga no clarão se houver um normal por baixo.
    fn render_support(&self, out: &mut RenderList, pos: Vec2, extra_scale: f32, front: bool) {
        let Some(s) = &self.support else { return };
        let light = if self.normal.is_some() { self.light } else { 0.0 };
        match self.normal.as_ref().and_then(|n| n.support.as_ref()).filter(|_| light > 0.0) {
            Some(lit) => {
                lit.render(out, pos, extra_scale, self.alpha, light, front);
                if light < 1.0 {
                    s.render(out, pos, extra_scale, self.alpha * (1.0 - light), light, front);
                }
            }
            None => s.render(out, pos, extra_scale, self.alpha, light, front),
        }
    }

    /// Só o personagem, sem apoio nem camada normal.
    fn render_body(&self, out: &mut RenderList, pos: Vec2, extra_scale: f32, alpha: f32) {
        let scale = self.data.scale * extra_scale;
        let [r, g, b] = self.tint;
        let tint = if self.miss_tint { Color::new(0.76 * r, 0.64 * g, 0.83 * b, alpha) } else { Color::new(r, g, b, alpha) };
        let tint = color_u32(tint);
        let off = (self.data.offset_of(&self.anim) - self.anchor) * extra_scale;
        if self.data.vslice && !self.anim_boxes.is_empty() {
            let global = vec2(self.data.global_offset[0], self.data.global_offset[1]) * extra_scale;
            let origin = pos - (off - global) * self.data.scale;
            match &self.sprite {
                Some(CharSprite::Multi(m)) => {
                    if let Some(sp) = m.current() {
                        self.render_boxed(out, sp, origin, scale, tint);
                    }
                }
                Some(sp) => self.render_boxed(out, sp, origin, scale, tint),
                None => draw_placeholder(self, out, pos, scale),
            }
            return;
        }
        match &self.sprite {
            Some(CharSprite::Multi(m)) => {
                if let Some(sp) = m.current() {
                    self.render_sheet(out, sp, m.current_box(), pos - off, scale, tint);
                }
            }
            Some(sp) => self.render_sheet(out, sp, self.bounds, pos - off, scale, tint),
            None => draw_placeholder(self, out, pos, scale),
        }
    }

    /// v0.8: a caixa da animação atual com o canto em `origin`, espelhando dentro dela (Animate) ou do quadro (Sparrow).
    fn render_boxed(&self, out: &mut RenderList, sp: &CharSprite, origin: Vec2, scale: f32, tint: u32) {
        match sp {
            CharSprite::Sparrow(sp) => sp.draw_ex(out, origin, scale, tint, self.flipped()),
            CharSprite::Animate(at) => at.draw(out, self.atlas_transform(self.draw_box, origin, scale), tint),
            CharSprite::Multi(_) => {}
        }
    }

    /// Uma folha com a caixa local `bounds` a partir de `origin`.
    fn render_sheet(&self, out: &mut RenderList, sp: &CharSprite, bounds: (Vec2, Vec2), origin: Vec2, scale: f32, tint: u32) {
        match sp {
            CharSprite::Sparrow(sp) => {
                // Caixa em (0, 0) no personagem todo em Sparrow; deslocada quando quem posiciona é um atlas do Animate.
                let size = sp.atlas.frames.first().map_or(Vec2::ZERO, |f| f.logical_size());
                let x = if self.flipped() { bounds.1.x - size.x } else { -bounds.0.x };
                sp.draw_ex(out, origin + vec2(x, -bounds.0.y) * scale, scale, tint, self.flipped());
            }
            CharSprite::Animate(at) => at.draw(out, self.atlas_transform(bounds, origin, scale), tint),
            CharSprite::Multi(_) => {}
        }
    }

    /// local -> mundo do atlas do Animate: `(x - min) * escala + origem`, espelhando dentro da caixa.
    fn atlas_transform(&self, (min, max): (Vec2, Vec2), origin: Vec2, scale: f32) -> Affine {
        if self.flipped() {
            Affine([-scale, 0.0, 0.0, scale, origin.x + max.x * scale, origin.y - min.y * scale])
        } else {
            Affine([scale, 0.0, 0.0, scale, origin.x - min.x * scale, origin.y - min.y * scale])
        }
    }

    /// Desenha agora no macroquad (fora de uma lista). Com textura vai pelo contrato (`gfx::mq::draw_now`,
    /// então não pode estar dentro de outro `draw_now`); o boneco desenha direto, inclusive dentro de um
    /// marcador [`crate::gfx::RenderCmd::Legacy`] (GF dos menus no macroquad sem `gfDanceTitle`).
    pub fn draw_at(&self, pos: Vec2, extra_scale: f32) {
        if self.sprite.is_some() {
            crate::gfx::mq::draw_now(|out, _| self.render(out, pos, extra_scale), |_, _| {});
        } else {
            draw_placeholder(self, &mut Immediate, pos, self.data.scale * extra_scale);
        }
    }
}

// ---------------------------------------------------------------- boneco de fallback

/// Pose do boneco a partir da animação e do tempo dentro dela.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Deslocamento da parte de cima do corpo (px no quadro lógico).
    pub lean: Vec2,
    /// Escala vertical do corpo (1 = normal).
    pub stretch: f32,
    /// Direção do braço com microfone (unitário, ou zero).
    pub arm: Vec2,
    pub sad: bool,
}

pub fn placeholder_pose(anim: &str, t: f32) -> Pose {
    let k = (1.0 - t / 0.35).clamp(0.0, 1.0);
    let ease = k * k;
    let miss = anim.ends_with("miss");
    let base = anim.trim_end_matches("miss");
    let (lean, stretch, arm) = match base {
        "singLEFT" => (vec2(-34.0, 0.0), 1.0, vec2(-1.0, 0.0)),
        "singRIGHT" => (vec2(34.0, 0.0), 1.0, vec2(1.0, 0.0)),
        "singUP" => (vec2(0.0, -26.0), 1.07, vec2(0.0, -1.0)),
        "singDOWN" => (vec2(0.0, 24.0), 0.9, vec2(0.0, 1.0)),
        "danceLeft" => (vec2(-14.0 * (0.4 + ease), 6.0 * ease), 1.0 - 0.04 * ease, Vec2::ZERO),
        "danceRight" => (vec2(14.0 * (0.4 + ease), 6.0 * ease), 1.0 - 0.04 * ease, Vec2::ZERO),
        "hey" | "cheer" => (vec2(0.0, -20.0), 1.08, vec2(0.0, -1.0)),
        "sad" => (vec2(0.0, 18.0), 0.95, Vec2::ZERO),
        _ => (vec2(0.0, 8.0 * ease), 1.0 - 0.05 * ease, Vec2::ZERO),
    };
    // Sing: "impacto" no começo que assenta na pose.
    let lean = if base.starts_with("sing") { lean * (0.75 + 0.25 * ease) } else { lean };
    Pose { lean: if miss { lean + vec2(0.0, 14.0) } else { lean }, stretch, arm, sad: miss || base == "sad" }
}

/// Elipse cheia com a geometria do `draw_ellipse` do macroquad (leque de 20 lados, sem rotação).
pub(crate) fn fill_ellipse(out: &mut RenderList, x: f32, y: f32, w: f32, h: f32, color: u32) {
    const SIDES: u32 = 20;
    let c = [x, y];
    let mut prev = [x + w, y];
    for i in 1..=SIDES {
        let (s, co) = (i as f32 / SIDES as f32 * std::f32::consts::TAU).sin_cos();
        let p = [x + w * co, y + h * s];
        out.tri(c, prev, p, color);
        prev = p;
    }
}

/// Destino das formas do boneco: a [`RenderList`] do contrato ou o macroquad direto ([`Immediate`]).
trait Shapes {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color);
    fn circle(&mut self, x: f32, y: f32, r: f32, color: Color);
    fn ellipse(&mut self, x: f32, y: f32, rx: f32, ry: f32, color: Color);
    fn tri(&mut self, a: Vec2, b: Vec2, c: Vec2, color: Color);
    fn line(&mut self, a: Vec2, b: Vec2, thick: f32, color: Color);
}

impl Shapes for RenderList {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        RenderList::rect(self, x, y, w, h, color_u32(color));
    }
    fn circle(&mut self, x: f32, y: f32, r: f32, color: Color) {
        RenderList::circle(self, [x, y], r, color_u32(color));
    }
    fn ellipse(&mut self, x: f32, y: f32, rx: f32, ry: f32, color: Color) {
        fill_ellipse(self, x, y, rx, ry, color_u32(color));
    }
    fn tri(&mut self, a: Vec2, b: Vec2, c: Vec2, color: Color) {
        RenderList::tri(self, a.into(), b.into(), c.into(), color_u32(color));
    }
    fn line(&mut self, a: Vec2, b: Vec2, thick: f32, color: Color) {
        RenderList::line(self, a.into(), b.into(), thick, color_u32(color));
    }
}

/// Macroquad direto (só para o boneco dentro de um marcador `Legacy`, ver [`Character::draw_at`]).
struct Immediate;

impl Shapes for Immediate {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        draw_rectangle(x, y, w, h, color);
    }
    fn circle(&mut self, x: f32, y: f32, r: f32, color: Color) {
        draw_circle(x, y, r, color);
    }
    fn ellipse(&mut self, x: f32, y: f32, rx: f32, ry: f32, color: Color) {
        draw_ellipse(x, y, rx, ry, 0.0, color);
    }
    fn tri(&mut self, a: Vec2, b: Vec2, c: Vec2, color: Color) {
        draw_triangle(a, b, c, color);
    }
    fn line(&mut self, a: Vec2, b: Vec2, thick: f32, color: Color) {
        draw_line(a.x, a.y, b.x, b.y, thick, color);
    }
}

/// Desenha em coordenadas locais do quadro lógico (0..w, 0..h), com espelho e escala.
struct Painter<'a> {
    out: &'a mut dyn Shapes,
    origin: Vec2,
    scale: f32,
    width: f32,
    flip: bool,
    tint: Option<Color>,
}

impl Painter<'_> {
    fn p(&self, x: f32, y: f32) -> Vec2 {
        let x = if self.flip { self.width - x } else { x };
        self.origin + vec2(x, y) * self.scale
    }
    fn c(&self, c: Color) -> Color {
        match self.tint {
            Some(t) => Color::new(c.r * t.r, c.g * t.g, c.b * t.b, c.a),
            None => c,
        }
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        let a = self.p(x, y);
        let b = self.p(x + w, y + h);
        let c = self.c(color);
        self.out.rect(a.x.min(b.x), a.y, (b.x - a.x).abs(), b.y - a.y, c);
    }
    fn circle(&mut self, x: f32, y: f32, r: f32, color: Color) {
        let (p, c) = (self.p(x, y), self.c(color));
        self.out.circle(p.x, p.y, r * self.scale, c);
    }
    fn ellipse(&mut self, x: f32, y: f32, rx: f32, ry: f32, color: Color) {
        let (p, c) = (self.p(x, y), self.c(color));
        self.out.ellipse(p.x, p.y, rx * self.scale, ry * self.scale, c);
    }
    fn tri(&mut self, a: (f32, f32), b: (f32, f32), c: (f32, f32), color: Color) {
        let (pa, pb, pc, col) = (self.p(a.0, a.1), self.p(b.0, b.1), self.p(c.0, c.1), self.c(color));
        self.out.tri(pa, pb, pc, col);
    }
    fn line(&mut self, a: Vec2, b: Vec2, thick: f32, color: Color) {
        let (pa, pb, c) = (self.p(a.x, a.y), self.p(b.x, b.y), self.c(color));
        self.out.line(pa, pb, thick * self.scale, c);
    }
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgba(r, g, b, 255)
}

const OUTLINE: Color = Color::new(0.05, 0.03, 0.08, 1.0);

/// Olhos + boca simples (posição relativa à cabeça).
fn face(p: &mut Painter, hx: f32, hy: f32, r: f32, look: f32, sad: bool) {
    for dx in [-0.32, 0.22] {
        p.ellipse(hx + (dx + look * 0.12) * r, hy - 0.1 * r, 0.13 * r, 0.2 * r, WHITE);
        p.circle(hx + (dx + 0.03 + look * 0.16) * r, hy - 0.08 * r, 0.07 * r, OUTLINE);
    }
    let my = hy + 0.38 * r;
    if sad {
        p.rect(hx - 0.2 * r, my, 0.4 * r, 0.06 * r, OUTLINE);
    } else {
        p.ellipse(hx + look * 0.1 * r, my, 0.18 * r, 0.12 * r, OUTLINE);
    }
}

fn mic(p: &mut Painter, hand: Vec2) {
    p.rect(hand.x - 6.0, hand.y - 4.0, 12.0, 34.0, rgb(60, 60, 70));
    p.circle(hand.x, hand.y - 8.0, 13.0, rgb(120, 120, 135));
}

fn draw_placeholder(c: &Character, out: &mut dyn Shapes, pos: Vec2, scale: f32) {
    let size = c.kind.size();
    let tint = c.miss_tint.then_some(Color::new(0.7, 0.55, 0.95, 1.0));
    let p = &mut Painter { out, origin: pos, scale, width: size.x, flip: c.flipped(), tint };
    let mut pose = placeholder_pose(&c.anim, c.anim_time);
    if c.miss_tint {
        pose.sad = true;
    }
    // "look" em coordenadas de tela: o espelho inverte o lado.
    let look = if c.flipped() { -pose.lean.x.signum() } else { pose.lean.x.signum() } * (pose.lean.x != 0.0) as i32 as f32;
    match c.kind {
        PlaceholderKind::Boyfriend => draw_bf(p, size, pose, look),
        PlaceholderKind::Girlfriend | PlaceholderKind::Opponent => {} // sem desenho: só a lógica (animação, câmera, caixa)
    }
}

fn draw_bf(p: &mut Painter, size: Vec2, pose: Pose, look: f32) {
    let (w, h) = (size.x, size.y);
    let feet = h - 10.0;
    // Pernas + tênis
    for x in [w * 0.38, w * 0.58] {
        p.rect(x - 22.0, feet - 140.0, 44.0, 120.0, rgb(40, 70, 170));
        p.ellipse(x + 8.0, feet - 12.0, 46.0, 20.0, rgb(220, 40, 50));
        p.rect(x - 30.0, feet - 6.0, 76.0, 8.0, WHITE);
    }
    let top = feet - 140.0;
    let body_h = 120.0 * pose.stretch;
    let lx = pose.lean.x;
    let ly = pose.lean.y;
    let cx = w * 0.48 + lx;
    // Tronco (camisa branca com faixa vermelha)
    p.rect(cx - 62.0, top - body_h + ly, 124.0, body_h, OUTLINE);
    p.rect(cx - 56.0, top - body_h + 6.0 + ly, 112.0, body_h - 6.0, rgb(245, 245, 245));
    p.rect(cx - 56.0, top - body_h * 0.55 + ly, 112.0, 18.0, rgb(220, 40, 50));
    // Braço com microfone
    let shoulder = vec2(cx + 50.0, top - body_h + 30.0 + ly);
    let hand = if pose.arm == Vec2::ZERO { shoulder + vec2(30.0, 60.0) } else { shoulder + pose.arm * 95.0 + vec2(10.0, 10.0) };
    p.line(shoulder, hand, 26.0, rgb(245, 220, 190));
    mic(p, hand);
    // Cabeça
    let hx = cx + lx * 0.4;
    let hy = top - body_h - 62.0 + ly * 1.2;
    p.circle(hx, hy, 68.0, OUTLINE);
    p.circle(hx, hy, 62.0, rgb(250, 222, 196));
    // Cabelo azul espetado
    let hair = rgb(60, 170, 230);
    for i in 0..5 {
        let x0 = hx - 70.0 + i as f32 * 28.0;
        p.tri((x0, hy - 30.0), (x0 + 36.0, hy - 30.0), (x0 - 18.0 + i as f32 * 6.0, hy - 95.0), hair);
    }
    p.rect(hx - 66.0, hy - 48.0, 132.0, 26.0, hair);
    // Boné vermelho virado
    p.ellipse(hx - 6.0, hy - 52.0, 64.0, 24.0, rgb(220, 40, 50));
    p.rect(hx - 100.0, hy - 52.0, 50.0, 12.0, rgb(180, 30, 40));
    face(p, hx, hy + 10.0, 58.0, look, pose.sad);
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f64 = 125.0; // 120 BPM

    #[test]
    fn split_atlas_sheets() {
        let psych = r#"{"image": "characters/bf-a, characters/bf-b,", "animations": [{"anim": "idle", "name": "BF idle"}]}"#;
        let d = CharacterData::from_any_str("bf", psych).unwrap();
        assert_eq!(d.sheets(), ["characters/bf-a", "characters/bf-b"]);
        let v = r#"{"renderType": "multisparrow", "assetPath": "shared:characters/pico",
            "animations": [{"name": "idle", "prefix": "Pico Idle"},
                           {"name": "firstDeath", "prefix": "Pico Dies", "assetPath": "shared:characters/picoDeath"},
                           {"name": "singUP", "prefix": "Pico Up", "assetPath": "characters/pico"}]}"#;
        let d = CharacterData::from_vslice_str("pico", v).unwrap();
        assert_eq!(d.animations.len(), 3);
        assert_eq!(d.animations[1].sheet.as_deref(), Some("characters/picoDeath"));
        assert_eq!(d.animations[2].sheet, None);
        assert_eq!(d.sheets(), ["characters/pico", "characters/picoDeath"]);
        // Sem texturas: Multi vazio não quebra.
        let m = MultiSheet::new(Vec::new());
        assert!(m.current().is_none());
        let mut c = CharSprite::Multi(m);
        c.play("idle");
        c.update(0.1);
        assert!(c.is_finished());
        assert_eq!(c.bounds("idle"), (Vec2::ZERO, Vec2::ZERO));
    }

    #[test]
    fn parses_psych_character_json() {
        let json = r#"{
            "animations": [
                {"loop": false, "offsets": [-5, 0], "anim": "idle", "fps": 24, "name": "BF idle dance", "indices": []},
                {"offsets": [12, -6], "anim": "singLEFT", "fps": 24, "name": "BF NOTE LEFT0", "indices": [], "loop": false}
            ],
            "no_antialiasing": false, "image": "characters/BOYFRIEND", "position": [0, 350],
            "healthicon": "bf", "flip_x": true, "healthbar_colors": [49, 176, 209],
            "camera_position": [0, 0], "sing_duration": 4, "scale": 1, "vocals_file": ""
        }"#;
        let d = CharacterData::from_json_str(json).unwrap();
        assert_eq!(d.image, "characters/BOYFRIEND");
        assert_eq!(d.animations.len(), 2);
        assert_eq!(d.offset_of("singLEFT"), vec2(12.0, -6.0));
        assert_eq!(d.offset_of("nada"), Vec2::ZERO);
        assert!(d.flip_x);
        assert_eq!(d.position, [0.0, 350.0]);
        // Campos mínimos.
        let min = CharacterData::from_json_str(r#"{"image":"x"}"#).unwrap();
        assert_eq!((min.scale, min.sing_duration), (1.0, 4.0));
    }

    #[test]
    fn bad_offsets_and_scale_fall_back_without_losing_the_character() {
        let c = CharacterData::from_vslice_str(
            "x",
            r#"{"assetPath": "a", "scale": null, "offsets": null, "cameraOffsets": [5], "animations": [
                {"name": "idle", "prefix": "i"}, {"name": "singLEFT", "prefix": "l", "offsets": null},
                {"name": "singUP", "prefix": "u", "offsets": ["a", 7]}, {"name": "singDOWN", "prefix": "d", "offsets": [3, 4]}]}"#,
        )
        .unwrap();
        assert_eq!((c.scale, c.global_offset, c.camera_position), (1.0, [0.0; 2], [5.0, 0.0]));
        let off = |a: &str| c.offset_of(a).to_array();
        assert_eq!([off("idle"), off("singLEFT"), off("singUP"), off("singDOWN"), off("nada")], [[0.0; 2], [0.0; 2], [0.0, 7.0], [3.0, 4.0], [0.0; 2]]);
        assert_eq!(CharacterData::from_vslice_str("x", r#"{"assetPath": "a", "scale": 0}"#).unwrap().scale, 1.0);
    }

    #[test]
    fn vslice_health_icon_id() {
        let d = CharacterData::from_any_str("bf", r#"{"assetPath": "shared:characters/bf", "animations": []}"#).unwrap();
        assert_eq!(d.healthicon, "bf");
        let d = CharacterData::from_any_str("bf-car", r#"{"assetPath": "x", "healthIcon": {"id": "bf"}}"#).unwrap();
        assert_eq!(d.healthicon, "bf");
    }

    #[test]
    fn variant_chain_drops_one_suffix_at_a_time() {
        let v = |n: &'static str| variant_chain(n).collect::<Vec<_>>();
        assert_eq!(v("bf"), ["bf"]);
        assert_eq!(v("bf-car"), ["bf-car", "bf"]);
        assert_eq!(v("vamp-windy-vicious"), ["vamp-windy-vicious", "vamp-windy", "vamp"]);
        assert_eq!(v("-x"), ["-x"]);
        assert_eq!(v(""), [""]);
    }

    #[test]
    fn builtins_and_generic() {
        for n in ["bf", "gf", "dad", "gf-title"] {
            assert!(CharacterData::builtin(n).is_some(), "{n}");
        }
        let gf = CharacterData::builtin("gf").unwrap();
        let left = gf.animations.iter().find(|a| a.anim == "danceLeft").unwrap();
        assert_eq!(left.indices[0], 30);
        assert_eq!(left.indices.len(), 16);
        let g = CharacterData::generic("monster");
        assert_eq!(g.placeholder, Some(PlaceholderKind::Opponent));
        assert!(g.animations.is_empty());
        assert_eq!(PlaceholderKind::guess("bf-pixel"), PlaceholderKind::Boyfriend);
        assert_eq!(PlaceholderKind::guess("gf-christmas"), PlaceholderKind::Girlfriend);
    }

    #[test]
    fn idle_sing_and_return_to_idle() {
        let mut dad = Character::placeholder("dad", CharacterData::builtin("dad").unwrap(), false);
        assert_eq!(dad.current_anim(), "idle");
        assert_eq!(dad.dance_every, 2);
        dad.sing(Direction::Up, false);
        assert_eq!(dad.current_anim(), "singUP");
        assert!(dad.is_singing());
        dad.on_beat(2); // não interrompe o canto
        assert_eq!(dad.current_anim(), "singUP");
        // 6.1 * 125 * 0.0011 = 0.839 s
        dad.update(0.5, STEP, false);
        assert!(dad.is_singing());
        dad.update(0.4, STEP, false);
        assert_eq!(dad.current_anim(), "idle");
        assert!(!dad.is_singing());
    }

    #[test]
    fn player_holds_pose_and_misses() {
        let mut bf = Character::placeholder("bf", CharacterData::builtin("bf").unwrap(), true);
        assert!(!bf.flipped()); // flip_x do JSON + jogador = sprite original
        bf.sing(Direction::Left, false);
        assert_eq!(bf.current_anim(), "singLEFT"); // bf não troca esquerda/direita
        bf.update(2.0, STEP, true);
        assert_eq!(bf.current_anim(), "singLEFT");
        bf.update(1.0, STEP, false);
        assert_eq!(bf.current_anim(), "idle");
        bf.sing(Direction::Down, true);
        assert_eq!(bf.current_anim(), "singDOWNmiss");
        assert!(!bf.is_miss_tinted());
    }

    #[test]
    fn vslice_player_never_swaps_left_and_right() {
        let json = r#"{"assetPath": "x", "flipX": true, "animations": [{"name": "singLEFT", "prefix": "l"}, {"name": "singRIGHT", "prefix": "r"}]}"#;
        let mut nene = Character::placeholder("nene-playable", CharacterData::from_any_str("nene-playable", json).unwrap(), true);
        nene.sing(Direction::Left, false);
        assert_eq!(nene.current_anim(), "singLEFT");
    }

    #[test]
    fn miss_without_miss_anim_uses_tint() {
        let mut dad = Character::placeholder("dad", CharacterData::builtin("dad").unwrap(), true);
        assert!(dad.flipped());
        dad.sing(Direction::Left, true);
        // Jogador não-bf: esquerda/direita trocadas; sem miss: tinta.
        assert_eq!(dad.current_anim(), "singRIGHT");
        assert!(dad.is_miss_tinted());
    }

    #[test]
    fn gf_dances_every_beat_and_special_anims_finish() {
        let mut gf = Character::placeholder("gf", CharacterData::builtin("gf").unwrap(), false);
        assert_eq!(gf.dance_every, 1);
        let first = gf.current_anim().to_string();
        gf.on_beat(1);
        assert_ne!(gf.current_anim(), first);
        gf.on_beat(2);
        assert_eq!(gf.current_anim(), first);
        assert!(gf.special("sad"));
        gf.on_beat(3);
        assert_eq!(gf.current_anim(), "sad");
        gf.update(1.0, STEP, false);
        gf.on_beat(4);
        assert!(gf.current_anim().starts_with("dance"));
        assert!(!gf.special("hey"));
    }

    #[test]
    fn the_dance_speed_can_be_a_fraction_of_a_beat() {
        let mut gf = Character::placeholder("gf", CharacterData::builtin("gf").unwrap(), false);
        // Quantas vezes dança em 4 beats (16 steps), com o beat e o step chegando juntos.
        let mut dances = |beats: Option<f64>| {
            gf.rest();
            if let Some(b) = beats {
                gf.set_bop(b);
            }
            let mut last = gf.current_anim().to_string();
            (1..=16).filter(|&step| {
                gf.on_step(step);
                if step % 4 == 0 {
                    gf.on_beat(step / 4);
                }
                std::mem::replace(&mut last, gf.current_anim().to_string()) != gf.current_anim()
            }).count()
        };
        assert_eq!([None, Some(1.0), Some(0.5), Some(0.25), Some(2.0), Some(0.0), None].map(&mut dances), [4, 4, 8, 16, 2, 0, 4]);
        for bad in [f64::NAN, f64::INFINITY, -1.0, 1e300] {
            dances(Some(bad));
        }
    }

    #[test]
    fn camera_focus_sides() {
        let mut bf = Character::placeholder("bf", CharacterData::builtin("bf").unwrap(), true);
        bf.pos = vec2(770.0, 450.0);
        let mut dad = Character::placeholder("dad", CharacterData::builtin("dad").unwrap(), false);
        dad.pos = vec2(100.0, 100.0);
        assert_eq!(bf.camera_focus(Vec2::ZERO), bf.midpoint() + vec2(-100.0, -100.0));
        assert_eq!(dad.camera_focus(Vec2::ZERO), dad.midpoint() + vec2(150.0, -100.0));
    }

    // ------------------------------------------------------------ contrato gfx

    use crate::animate::AnimateAtlas;
    use crate::gfx::{Blend, RenderCmd, Tex, TexId, LOGICAL_HD};
    use crate::sparrow::SparrowAtlas;

    /// Store falso: só registra o que foi devolvido.
    #[derive(Default)]
    struct Released(Vec<TexId>);
    impl TextureStore for Released {
        fn load_image(&mut self, _: &std::path::Path, _: crate::gfx::Filter) -> Result<Tex, crate::gfx::GfxError> {
            unreachable!("o teste não carrega arquivos")
        }
        fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: crate::gfx::Filter) -> Result<Tex, crate::gfx::GfxError> {
            unreachable!("o teste não sobe texturas")
        }
        fn release(&mut self, id: TexId) {
            self.0.push(id);
        }
    }

    /// Personagem com um gráfico já montado (o caminho de `from_data_with`, sem arquivos).
    fn with_sprite(mut c: Character, mut sp: CharSprite) -> Character {
        let mut names = HashSet::new();
        for a in &c.data.animations {
            if sp.add(a) {
                names.insert(a.anim.clone());
            }
        }
        assert!(!names.is_empty(), "nenhuma animação do teste entrou no gráfico");
        c.bounds = sp.bounds("idle");
        c.available = names;
        c.sprite = Some(sp);
        c.finish_setup();
        c
    }

    /// `(pos, uv, textura, blend, cor do 1º canto)` de cada quad.
    type QuadInfo = ([[f32; 2]; 4], [[f32; 2]; 4], TexId, Blend, u32);

    fn quads(l: &RenderList) -> Vec<QuadInfo> {
        l.cmds()
            .iter()
            .filter_map(|c| match *c {
                RenderCmd::Quad { pos, uv, tex, blend, color } => Some((pos, uv, tex, blend, color[0])),
                _ => None,
            })
            .collect()
    }

    const XML: &str = r#"<TextureAtlas>
      <SubTexture name="Dad idle dance0000" x="0" y="0" width="100" height="200"/>
      <SubTexture name="Dad Sing Note UP0000" x="100" y="0" width="120" height="210" frameX="-5" frameY="-3" frameWidth="130" frameHeight="215"/>
    </TextureAtlas>"#;

    #[test]
    fn sparrow_character_renders_same_geometry_as_frame_draw() {
        let tex = Tex { id: TexId(9), w: 256.0, h: 256.0 };
        let sp = Sprite2D::new(SparrowAtlas::parse(XML).unwrap(), tex);
        let mut dad = with_sprite(Character::placeholder("dad", CharacterData::builtin("dad").unwrap(), false), CharSprite::Sparrow(sp));
        dad.pos = vec2(100.0, 50.0);
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        dad.render_world(&mut out);
        let q = quads(&out);
        assert_eq!(q.len(), 1);
        let (pos, uv, id, blend, color) = q[0];
        assert_eq!((id, blend, color), (TexId(9), Blend::Alpha, 0xFFFF_FFFF));
        assert_eq!(uv[0], [0.0, 0.0]);
        // idle: offset [0, 0], sem espelho (dad não é jogador e o JSON não espelha).
        assert_eq!(pos[0], [100.0, 50.0]);
        assert_eq!(pos[2], [200.0, 250.0]);

        // singUP: offset [-6, 50] e frameX/Y -5/-3 -> canto em pos - off + (5, 3).
        dad.sing(Direction::Up, false);
        out.begin(LOGICAL_HD);
        dad.render_world(&mut out);
        let (pos, uv, ..) = quads(&out)[0];
        assert_eq!(uv[0], [100.0, 0.0]);
        assert_eq!(pos[0], [100.0 + 6.0 + 5.0, 50.0 - 50.0 + 3.0]);

        // Miss sem animação própria: tinta roxa (mesma conta do `Color` do macroquad).
        dad.sing(Direction::Up, true);
        out.begin(LOGICAL_HD);
        dad.render_world(&mut out);
        assert_eq!(quads(&out)[0].4, color_u32(Color::new(0.76, 0.64, 0.83, 1.0)));
        assert_eq!(out.legacy_count(), 0);

        let mut store = Released::default();
        dad.release(&mut store);
        assert_eq!(store.0, [TexId(9)]);
        assert!(!dad.has_sprite());
        // Sem textura: o oponente não é desenhado.
        out.begin(LOGICAL_HD);
        dad.render_world(&mut out);
        assert!(out.is_empty() && out.legacy_count() == 0 && out.skipped() == 0);
    }

    const ATLAS: &str = r#"{
      "AN": {"N": "t", "SN": "root", "TL": {"L": [
        {"LN": "labels", "FR": [{"N": "idle", "I": 0, "DU": 1, "E": []}, {"N": "up", "I": 1, "DU": 1, "E": []}]},
        {"LN": "top", "FR": [{"I": 0, "DU": 2, "E": [{"ASI": {"N": "0", "MX": [1,0,0,1,10,0]}}]}]},
        {"LN": "mask", "LT": "Clp", "FR": [{"I": 0, "DU": 2, "E": [{"ASI": {"N": "0", "MX": [1,0,0,1,0,0]}}]}]},
        {"LN": "clipped", "Clpb": "mask", "FR": [{"I": 0, "DU": 2, "E": [{"ASI": {"N": "1", "MX": [1,0,0,1,0,0]}}]}]}
      ]}},
      "MD": {"V": "BTA 1.2.0", "FRT": 24}
    }"#;
    const MAP: &str = r#"{"ATLAS": {"SPRITES": [
        {"SPRITE": {"name": "0", "x": 0, "y": 0, "w": 40, "h": 80, "rotated": false}},
        {"SPRITE": {"name": "1", "x": 40, "y": 0, "w": 20, "h": 20, "rotated": false}}]}}"#;

    #[test]
    fn animate_character_uses_affine_and_masked_blend() {
        let atlas = AnimateAtlas::parse(ATLAS, &[MAP]).unwrap();
        let tex = Tex { id: TexId(4), w: 64.0, h: 128.0 };
        let mut data = CharacterData::base("x", "bf", [0, 0, 0], vec![AnimDef::new("idle", "idle", [0.0, 0.0])]);
        data.render = RenderKind::AnimateAtlas;
        data.scale = 2.0;
        let sprite = CharSprite::Animate(Box::new(AnimateSprite2D::from_atlas(atlas, vec![tex])));
        // `bf` jogador com `flip_x = false`: espelhado na tela.
        let mut bf = with_sprite(Character::placeholder("bf", data, true), sprite);
        assert!(bf.flipped());
        // Caixa do quadro 0: x 0..50, y 0..80.
        assert_eq!(bf.bounds, (vec2(0.0, 0.0), vec2(50.0, 80.0)));
        bf.pos = vec2(300.0, 100.0);
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        bf.render_world(&mut out);
        let q = quads(&out);
        // Do fundo para o topo: máscara, recortado (Masked), topo.
        let blends: Vec<Blend> = q.iter().map(|x| x.3).collect();
        assert_eq!(blends, [Blend::Alpha, Blend::Masked, Blend::Alpha]);
        assert!(q.iter().all(|x| x.2 == TexId(4)));
        // Espelho dentro da caixa: local x=0 -> 300 + 50·2, local x=40 -> 300 + (50-40)·2.
        assert_eq!(q[0].0[0], [400.0, 100.0]);
        assert_eq!(q[0].0[1], [320.0, 100.0]);
        // Peça "topo" (tx 10): 400 - 10·2.
        assert_eq!(q[2].0[0], [380.0, 100.0]);
        assert_eq!(out.legacy_count(), 0);

        let mut store = Released::default();
        bf.release(&mut store);
        assert_eq!(store.0, [TexId(4)]);
    }

    #[test]
    fn multi_sparrow_releases_every_sheet() {
        let a = Sprite2D::new(SparrowAtlas::parse(XML).unwrap(), Tex { id: TexId(5), w: 1.0, h: 1.0 });
        let b = Sprite2D::new(SparrowAtlas::parse(XML).unwrap(), Tex { id: TexId(6), w: 1.0, h: 1.0 });
        let mut c = CharSprite::Multi(MultiSheet::new(vec![("a".into(), CharSprite::Sparrow(a)), ("b".into(), CharSprite::Sparrow(b))]));
        let mut store = Released::default();
        c.release(&mut store);
        assert_eq!(store.0, [TexId(5), TexId(6)]);
    }

    #[test]
    fn placeholder_renders_with_contract_shapes_and_mirrors() {
        let mut out = RenderList::default();
        // Sem sprite só o BF aparece.
        for (name, drawn) in [("bf", true), ("gf", false), ("dad", false)] {
            let c = Character::placeholder(name, CharacterData::builtin(name).unwrap(), name == "bf");
            out.begin(LOGICAL_HD);
            c.render(&mut out, vec2(10.0, 20.0), 1.0);
            assert_eq!(out.len() > 50, drawn, "{name}");
            assert!(drawn || out.is_empty(), "{name}");
            assert_eq!((out.skipped(), out.legacy_count()), (0, 0), "{name}");
            assert!(out.cmds().iter().all(|c| matches!(c, RenderCmd::Quad { tex: TexId::WHITE, .. } | RenderCmd::Tri { .. })));
        }
        // Espelho: o mesmo boneco com `flip` muda a geometria (a caixa continua no lugar).
        let mut bf = Character::placeholder("bf", CharacterData::builtin("bf").unwrap(), false);
        out.begin(LOGICAL_HD);
        bf.render(&mut out, Vec2::ZERO, 1.0);
        let a: Vec<RenderCmd> = out.cmds().to_vec();
        bf.is_player = true;
        out.begin(LOGICAL_HD);
        bf.render(&mut out, Vec2::ZERO, 1.0);
        assert_eq!(a.len(), out.len());
        assert_ne!(a, out.cmds());
        // Elipse do contrato: leque de 20 triângulos, como o `draw_ellipse` do macroquad.
        out.begin(LOGICAL_HD);
        fill_ellipse(&mut out, 0.0, 0.0, 10.0, 5.0, 0xFFFF_FFFF);
        assert_eq!(out.len(), 20);
        match out.cmds()[4] {
            RenderCmd::Tri { pos, .. } => {
                let (s, c) = (5.0f32 / 20.0 * std::f32::consts::TAU).sin_cos();
                assert!((pos[2][0] - 10.0 * c).abs() < 1e-4 && (pos[2][1] - 5.0 * s).abs() < 1e-4);
            }
            _ => panic!("esperava triângulo"),
        }
    }

    #[test]
    fn hold_and_sing_do_not_allocate_after_warmup() {
        let mut data = CharacterData::builtin("dad").unwrap();
        data.animations.push(AnimDef::new("singUP-hold", "Dad Sing Note UP", [0.0, 0.0]));
        let mut dad = Character::placeholder("dad", data, false);
        dad.sing(Direction::Up, false);
        dad.update(1.0, STEP, true);
        assert_eq!(dad.current_anim(), "singUP-hold");
        // Capacidade estável: nem o `-hold` nem as trocas de canto realocam o nome da animação.
        let cap = (dad.anim.capacity(), dad.scratch.capacity());
        for d in [Direction::Left, Direction::Down, Direction::Right, Direction::Up] {
            dad.sing(d, true);
            dad.update(1.0, STEP, true);
        }
        assert!(dad.anim.capacity() >= "singRIGHTmiss".len());
        assert_eq!(dad.scratch.capacity(), cap.1);
        assert_eq!(sing_anim_str(Direction::Down, true), sing_anim(Direction::Down, true));
    }

    #[test]
    fn placeholder_poses() {
        assert!(placeholder_pose("singLEFT", 0.0).lean.x < 0.0);
        assert!(placeholder_pose("singRIGHTmiss", 0.0).sad);
        assert!(placeholder_pose("singUP", 1.0).stretch > 1.0);
        assert_eq!(placeholder_pose("idle", 1.0).lean, Vec2::ZERO);
    }

    /// O Boyfriend ficava parado na música toda: as poses dele têm outro nome, que só o script conhece.
    #[test]
    fn the_names_the_script_asks_for_are_the_ones_that_play() {
        let anims = ["idle", "singLEFTA", "singDOWNA", "singUPA", "singRIGHTA", "singLEFTmiss", "brava"];
        let mut data = CharacterData::generic("x");
        data.vslice = true;
        data.animations = anims.iter().map(|a| AnimDef::new(a, a, [0.0; 2])).collect();
        let mut c = Character::placeholder("x", data, true);
        c.available = anims.iter().map(|a| a.to_string()).collect();
        let names = |l: &[(&str, &str)]| l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        c.sing(Direction::Up, false);
        assert!(!c.is_singing(), "sem o script não há pose com esse nome");
        c.own_voice = Voice { names: names(&[("singLEFT", "singLEFTA"), ("singDOWN", "singDOWNA"), ("singUP", "singUPA"), ("singRIGHT", "singRIGHTA"), ("idle", "nao-existe")]), ..Default::default() };
        c.rest();
        assert_eq!(c.current_anim(), "idle", "nome trocado que não existe fica com o pedido");
        for d in Direction::ALL {
            c.sing(d, false);
            assert_eq!((c.current_anim(), c.is_singing()), (format!("{}A", sing_anim(d, false)).as_str(), true));
        }
        // Volta a dançar sozinho, e dança no beat.
        for _ in 0..120 {
            c.update(1.0 / 60.0, 150.0, false);
        }
        assert_eq!((c.current_anim(), c.is_singing()), ("idle", false));
        c.on_beat(2);
        assert!(c.is_dance_anim());
        // A música muda a voz no meio; tentar de novo devolve a do começo.
        c.set_voice(Some(&Voice { names: names(&[("singLEFT", "brava")]), ..Default::default() }));
        c.sing(Direction::Left, false);
        assert_eq!(c.current_anim(), "brava");
        c.rest();
        c.sing(Direction::Left, false);
        assert_eq!(c.current_anim(), "singLEFTA");
        c.sing(Direction::Left, true);
        assert_eq!(c.current_anim(), "singLEFTmiss");
    }
}
