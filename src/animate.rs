//! Texture atlas do Adobe Animate (formato "BTA" usado pelo FNF v0.8):
//! `Animation.json` + `spritemap1.json` (+ `spritemap2.json`...) + PNGs.
//!
//! Diferente do Sparrow, cada quadro não é uma imagem pronta: a linha do
//! tempo principal (`AN.TL`) tem camadas com elementos que são pedaços do
//! spritemap (`ASI`, com matriz) ou instâncias de símbolos (`SI`, com
//! matriz e linha do tempo própria em `SD.S`). Um quadro é desenhado
//! "achatando" essa árvore em uma lista de (pedaço, matriz afim).
//!
//! - Animações = rótulos (`N`) dos quadros da linha do tempo principal
//!   ("Idle", "Left", "Left Miss"...) ou, como alternativa, um símbolo pelo nome.
//! - Matriz `MX = [a, b, c, d, tx, ty]`: `x' = a·x + c·y + tx`, `y' = b·x + d·y + ty`.
//! - Pedaço `rotated` está guardado girado 90° horário no spritemap.
//!
//! O Animate também exporta o mesmo conteúdo sem abreviar (`ANIMATION`, `TIMELINE`, `Matrix3D` com nomes...), como a
//! A-Bot: os dois formatos são lidos.
//!
//! A parte de dados/achatamento é pura e testável; só [`AnimateSprite`]
//! toca na GPU.

use macroquad::miniquad::{BlendFactor, BlendState, BlendValue, Equation, PipelineParams};
use macroquad::models::{draw_mesh, Mesh, Vertex};
use macroquad::prelude::*;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;

// ---------------------------------------------------------------- JSON cru

#[derive(Debug, Clone, Deserialize)]
pub struct RawAnimation {
    #[serde(rename = "AN", alias = "ANIMATION")]
    pub an: RawMain,
    #[serde(rename = "SD", alias = "SYMBOL_DICTIONARY", default)]
    pub sd: Option<RawSymbols>,
    #[serde(rename = "MD", alias = "metadata", default)]
    pub md: Option<RawMeta>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawMain {
    #[serde(rename = "TL", alias = "TIMELINE")]
    pub tl: RawTimeline,
    /// Instância exportada do palco do Animate (só a matriz interessa).
    #[serde(rename = "STI", alias = "StageInstance", default)]
    pub sti: Option<serde_json::Value>,
    /// Nome do símbolo que é a própria linha principal.
    #[serde(rename = "SN", alias = "SYMBOL_name", default)]
    pub sn: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawSymbols {
    #[serde(rename = "S", alias = "Symbols", default)]
    pub s: Vec<RawSymbol>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawSymbol {
    #[serde(rename = "SN", alias = "SYMBOL_name")]
    pub sn: String,
    #[serde(rename = "TL", alias = "TIMELINE")]
    pub tl: RawTimeline,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawMeta {
    #[serde(rename = "FRT", alias = "framerate", default)]
    pub frt: Option<f32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawTimeline {
    #[serde(rename = "L", alias = "LAYERS", default)]
    pub l: Vec<RawLayer>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawLayer {
    /// Nome da camada (`LN`); as camadas recortadas apontam para ele em `Clpb`.
    #[serde(rename = "LN", alias = "Layer_name", default)]
    pub ln: Option<String>,
    /// Tipo da camada (`LT`): `Clp` = camada-máscara (não é desenhada sozinha no Animate).
    #[serde(rename = "LT", alias = "Layer_type", default)]
    pub lt: Option<String>,
    /// `Clpb`: nome da camada-máscara que recorta esta camada.
    #[serde(rename = "Clpb", alias = "Clipped_by", default)]
    pub clpb: Option<String>,
    #[serde(rename = "FR", alias = "Frames", default)]
    pub fr: Vec<RawFrame>,
}

impl RawLayer {
    pub fn is_mask(&self) -> bool {
        matches!(self.lt.as_deref(), Some("Clp" | "Clipper"))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawFrame {
    #[serde(rename = "N", alias = "name", default)]
    pub n: Option<String>,
    #[serde(rename = "I", alias = "index")]
    pub i: u32,
    #[serde(rename = "DU", alias = "duration")]
    pub du: u32,
    #[serde(rename = "E", alias = "elements", default)]
    pub e: Vec<RawElement>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawElement {
    #[serde(rename = "ASI", alias = "ATLAS_SPRITE_instance", default)]
    pub asi: Option<RawAsi>,
    #[serde(rename = "SI", alias = "SYMBOL_Instance", default)]
    pub si: Option<RawSi>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawAsi {
    #[serde(rename = "N", alias = "name")]
    pub n: String,
    #[serde(rename = "MX", default = "identity")]
    pub mx: [f32; 6],
    /// Matriz 4x4 (`M3D`) que o Animate exporta no lugar de `MX` nos atlas novos.
    #[serde(rename = "M3D", alias = "Matrix3D", default, deserialize_with = "matrix_3d")]
    pub m3d: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawSi {
    #[serde(rename = "SN", alias = "SYMBOL_name")]
    pub sn: String,
    #[serde(rename = "FF", alias = "firstFrame", default)]
    pub ff: u32,
    /// Tipo: `G` gráfico, `MC` movie clip, `B` botão.
    #[serde(rename = "ST", alias = "symbolType", default)]
    pub st: Option<String>,
    /// Loop: `LP` loop, `PO` toca uma vez, `SF` quadro único.
    #[serde(rename = "LP", alias = "loop", default)]
    pub lp: Option<String>,
    #[serde(rename = "MX", default = "identity")]
    pub mx: [f32; 6],
    /// Matriz 4x4 (`M3D`) que o Animate exporta no lugar de `MX` nos atlas novos.
    #[serde(rename = "M3D", alias = "Matrix3D", default, deserialize_with = "matrix_3d")]
    pub m3d: Option<Vec<f32>>,
    /// Efeito de cor da instância (`{"M": "CA", "AM": 0.5}`...), ver [`instance_color`].
    #[serde(rename = "C", alias = "color", default)]
    pub color: Option<serde_json::Value>,
    /// Modo de mistura do OpenFL (0 = somar, 9 = multiplicar...).
    #[serde(rename = "B", alias = "blend", default)]
    pub blend: Option<serde_json::Value>,
}

/// Cor da instância: só o que cabe numa multiplicação (alfa, multiplicadores, brilho negativo, tinta).
pub fn instance_color(c: &serde_json::Value) -> u32 {
    let num = |keys: [&str; 2]| keys.iter().find_map(|k| c[*k].as_f64());
    let mode = c["M"].as_str().or_else(|| c["mode"].as_str()).unwrap_or("");
    let unit = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let pack = |r: f64, g: f64, b: f64, a: f64| (unit(r) << 24) | (unit(g) << 16) | (unit(b) << 8) | unit(a);
    match mode {
        "CA" | "Alpha" => pack(1.0, 1.0, 1.0, num(["AM", "alphaMultiplier"]).unwrap_or(1.0)),
        "AD" | "Advanced" => {
            let part = |m: [&str; 2], o: [&str; 2]| num(m).unwrap_or(1.0) + num(o).unwrap_or(0.0) / 255.0;
            pack(
                part(["RM", "RedMultiplier"], ["RO", "redOffset"]),
                part(["GM", "greenMultiplier"], ["GO", "greenOffset"]),
                part(["BM", "blueMultiplier"], ["BO", "blueOffset"]),
                part(["AM", "alphaMultiplier"], ["AO", "AlphaOffset"]),
            )
        }
        "CBRT" | "Brightness" => {
            let k = 1.0 + num(["BRT", "brightness"]).unwrap_or(0.0).min(0.0);
            pack(k, k, k, 1.0)
        }
        _ => u32::MAX,
    }
}

/// Modo de mistura da instância (número do OpenFL).
fn instance_blend(b: &serde_json::Value) -> Option<crate::gfx::Blend> {
    use crate::gfx::{Blend, BlendFn};
    Some(match b.as_i64()? {
        0 => Blend::Additive,
        9 => Blend::Multiply,
        2 => Blend::Backdrop(BlendFn::Darken),
        3 => Blend::Backdrop(BlendFn::Difference),
        5 => Blend::Backdrop(BlendFn::HardLight),
        8 => Blend::Backdrop(BlendFn::Lighten),
        11 => Blend::Backdrop(BlendFn::Overlay),
        12 => Blend::Backdrop(BlendFn::Screen),
        14 => Blend::Backdrop(BlendFn::Subtract),
        _ => return None,
    })
}

/// `a × b`, canal a canal (`0xRRGGBBAA`).
fn mul_rgba(a: u32, b: u32) -> u32 {
    if b == u32::MAX {
        return a;
    }
    (0..4).fold(0, |out, i| {
        let k = |c: u32| (c >> (i * 8)) & 0xFF;
        out | (((k(a) * k(b) + 127) / 255) << (i * 8))
    })
}

/// `M3D`: lista de 16 números ou, no formato sem abreviação, um objeto `m00`..`m33` na mesma ordem.
fn matrix_3d<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<f32>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Matrix {
        List(Vec<f32>),
        Named(HashMap<String, f32>),
    }
    Ok(Option::<Matrix>::deserialize(d)?.map(|m| match m {
        Matrix::List(l) => l,
        Matrix::Named(n) => (0..16)
            .map(|i| n.get(&format!("m{}{}", i / 4, i % 4)).copied().unwrap_or(if i % 5 == 0 { 1.0 } else { 0.0 }))
            .collect(),
    }))
}

fn identity() -> [f32; 6] {
    [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
}

/// `MX` ou, se houver, o 2D de `M3D` (`[a, b, _, _, c, d, _, _, _, _, _, _, tx, ty, _, _]`).
pub fn element_matrix(mx: &[f32; 6], m3d: &Option<Vec<f32>>) -> Affine {
    match m3d.as_deref() {
        Some(m) if m.len() >= 14 => Affine([m[0], m[1], m[4], m[5], m[12], m[13]]),
        _ => Affine(*mx),
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RawSpritemap {
    #[serde(rename = "ATLAS")]
    atlas: RawAtlasList,
    #[serde(default)]
    meta: Option<RawSpritemapMeta>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawAtlasList {
    #[serde(rename = "SPRITES")]
    sprites: Vec<RawSpriteWrap>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawSpriteWrap {
    #[serde(rename = "SPRITE")]
    sprite: RawSprite,
}

#[derive(Debug, Clone, Deserialize)]
struct RawSprite {
    name: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    #[serde(default)]
    rotated: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct RawSpritemapMeta {
    #[serde(default)]
    image: Option<String>,
}

/// Um pedaço do spritemap (coordenadas na textura).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpriteRect {
    /// Índice da textura (spritemap1 = 0).
    pub texture: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub rotated: bool,
}

impl SpriteRect {
    /// Tamanho do pedaço já desrotacionado.
    pub fn size(&self) -> Vec2 {
        if self.rotated { vec2(self.h, self.w) } else { vec2(self.w, self.h) }
    }

    /// UV (em pixels da textura) dos cantos locais (0,0), (W,0), (W,H), (0,H).
    pub fn corner_pixels(&self) -> [Vec2; 4] {
        let (x, y, w, h) = (self.x, self.y, self.w, self.h);
        if self.rotated {
            // Guardado girado 90° horário: local (lx, ly) = região (w - ly, lx).
            [vec2(x + w, y), vec2(x + w, y + h), vec2(x, y + h), vec2(x, y)]
        } else {
            [vec2(x, y), vec2(x + w, y), vec2(x + w, y + h), vec2(x, y + h)]
        }
    }
}

// ---------------------------------------------------------------- recorte (Clp/Clpb)

const CLIP_VERT: &str = "#version 100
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

const CLIP_FRAG: &str = "#version 100
varying lowp vec4 color;
varying lowp vec2 uv;
uniform sampler2D Texture;
void main() {
    gl_FragColor = color * texture2D(Texture, uv);
}";

thread_local! {
    /// Vive até o fim do processo: o macroquad apaga o pipeline quando o último `Material` é
    /// dropado, e draws ainda em lote panicam se ele sumir no meio do frame.
    static CLIP_MATERIAL: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
}

/// Material dos pedaços recortados (`Clpb`): a cor vem do pedaço, mas só entra onde o destino
/// já tem alfa (a silhueta da máscara) — `src * dstA + dst * (1 - dstA)` — e o alfa do destino
/// não muda. Fora da silhueta nada é desenhado, sem stencil nem shader próprio de máscara.
/// `None` se o driver recusar: os recortados saem sem recorte (comportamento antigo).
fn clip_material() -> Option<Material> {
    CLIP_MATERIAL.with(|c| c.get_or_init(build_clip_material).clone())
}

fn build_clip_material() -> Option<Material> {
    let params = MaterialParams {
        pipeline_params: PipelineParams {
            color_blend: Some(BlendState::new(
                Equation::Add,
                BlendFactor::Value(BlendValue::DestinationAlpha),
                BlendFactor::OneMinusValue(BlendValue::DestinationAlpha),
            )),
            alpha_blend: Some(BlendState::new(Equation::Add, BlendFactor::Zero, BlendFactor::One)),
            ..Default::default()
        },
        ..Default::default()
    };
    match load_material(ShaderSource::Glsl { vertex: CLIP_VERT, fragment: CLIP_FRAG }, params) {
        Ok(m) => Some(m),
        Err(e) => {
            eprintln!("[animate] recorte Clp/Clpb indisponível ({e}); camadas recortadas saem sem máscara");
            None
        }
    }
}

// ---------------------------------------------------------------- matriz afim

/// `[a, b, c, d, tx, ty]` no padrão do Flash.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine(pub [f32; 6]);

impl Affine {
    pub const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// `self ∘ child` (aplica `child` primeiro).
    pub fn then(&self, child: &Affine) -> Affine {
        let [a, b, c, d, tx, ty] = self.0;
        let [a2, b2, c2, d2, tx2, ty2] = child.0;
        Affine([
            a * a2 + c * b2,
            b * a2 + d * b2,
            a * c2 + c * d2,
            b * c2 + d * d2,
            a * tx2 + c * ty2 + tx,
            b * tx2 + d * ty2 + ty,
        ])
    }

    pub fn apply(&self, p: Vec2) -> Vec2 {
        let [a, b, c, d, tx, ty] = self.0;
        vec2(a * p.x + c * p.y + tx, b * p.x + d * p.y + ty)
    }
}

// ---------------------------------------------------------------- atlas pronto

#[derive(Debug, Clone)]
pub struct Timeline {
    pub layers: Vec<RawLayer>,
    pub length: u32,
}

impl Timeline {
    fn new(tl: RawTimeline) -> Self {
        let length = tl.l.iter().flat_map(|l| l.fr.iter()).map(|f| f.i + f.du).max().unwrap_or(1).max(1);
        Self { layers: tl.l, length }
    }
}

/// Onde uma animação está.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimSource {
    /// Intervalo da linha do tempo principal (rótulo).
    Main { start: u32, len: u32 },
    /// Linha do tempo de um símbolo.
    Symbol { name: String, len: u32 },
}

/// Papel de um pedaço no recorte (`Clp`/`Clpb`) do Animate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PieceRole {
    #[default]
    Plain,
    /// Pedaço de uma camada-máscara: define a silhueta (alfa) onde o recortado aparece.
    Mask,
    /// Pedaço de uma camada recortada: só fica visível sobre a silhueta já desenhada.
    Masked,
}

/// Um pedaço a desenhar: nome no spritemap + matriz acumulada.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub sprite: String,
    pub matrix: Affine,
    pub role: PieceRole,
    /// Cor das instâncias por onde ele passou, multiplicada (`0xRRGGBBAA`).
    pub color: u32,
    /// Mistura da instância mais próxima que pede uma.
    pub blend: Option<crate::gfx::Blend>,
}

#[derive(Debug, Clone)]
pub struct AnimateAtlas {
    pub main: Timeline,
    pub symbols: HashMap<String, Timeline>,
    pub sprites: HashMap<String, SpriteRect>,
    /// Rótulos da linha principal: (nome, início, duração), em ordem.
    pub labels: Vec<(String, u32, u32)>,
    pub fps: f32,
    /// Matriz da instância no palco (`STI`), usada por `atlasSettings.applyStageMatrix`. Sem ela, identidade.
    pub stage_matrix: Affine,
    /// Nome do símbolo da linha principal (`SN`): pedir por ele toca a linha inteira.
    pub root: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum AnimateError {
    #[error("erro de leitura em {0}: {1}")]
    Io(String, std::io::Error),
    #[error("JSON inválido em {0}: {1}")]
    Json(String, serde_json::Error),
    #[error("atlas sem spritemap")]
    NoSpritemap,
}

const MAX_DEPTH: usize = 32;

fn strip_bom(s: &str) -> &str {
    s.trim_start_matches('\u{feff}')
}

impl AnimateAtlas {
    /// Monta a partir dos textos de `Animation.json` e dos `spritemapN.json`.
    pub fn parse(animation: &str, spritemaps: &[&str]) -> Result<Self, AnimateError> {
        let raw: RawAnimation =
            crate::json::from_str(strip_bom(animation)).map_err(|e| AnimateError::Json("Animation.json".into(), e))?;
        let mut sprites = HashMap::new();
        for (texture, text) in spritemaps.iter().enumerate() {
            let map: RawSpritemap =
                crate::json::from_str(strip_bom(text)).map_err(|e| AnimateError::Json(format!("spritemap{}", texture + 1), e))?;
            for RawSpriteWrap { sprite: r } in map.atlas.sprites {
                sprites.insert(r.name, SpriteRect { texture, x: r.x, y: r.y, w: r.w, h: r.h, rotated: r.rotated });
            }
        }
        if sprites.is_empty() {
            return Err(AnimateError::NoSpritemap);
        }
        let mut labels: Vec<(String, u32, u32)> = raw
            .an
            .tl
            .l
            .iter()
            .flat_map(|l| l.fr.iter())
            .filter_map(|f| f.n.as_ref().filter(|n| !n.is_empty()).map(|n| (n.clone(), f.i, f.du)))
            .collect();
        labels.sort_by_key(|l| l.1);
        labels.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
        let symbols = raw
            .sd
            .map(|sd| sd.s.into_iter().map(|s| (s.sn, Timeline::new(s.tl))).collect())
            .unwrap_or_default();
        let instance = raw.an.sti.as_ref().map(|s| s.get("SI").or_else(|| s.get("SYMBOL_Instance")).unwrap_or(s));
        let stage_matrix = instance.and_then(|i| RawSi::deserialize(i).ok()).map(|i| element_matrix(&i.mx, &i.m3d).0);
        Ok(Self {
            root: raw.an.sn.filter(|n| !n.is_empty()),
            stage_matrix: stage_matrix.map_or(Affine::IDENTITY, Affine),
            main: Timeline::new(raw.an.tl),
            symbols,
            sprites,
            labels,
            fps: raw.md.and_then(|m| m.frt).filter(|f| *f > 0.0).unwrap_or(24.0),
        })
    }

    /// Lê `dir/Animation.json` + `dir/spritemap1.json`, `spritemap2.json`...
    /// Retorna também os caminhos dos PNGs (na ordem das texturas).
    pub fn from_dir(dir: &Path) -> Result<(Self, Vec<std::path::PathBuf>), AnimateError> {
        let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| AnimateError::Io(p.display().to_string(), e));
        let animation = read(&dir.join("Animation.json"))?;
        let mut maps = Vec::new();
        let mut images = Vec::new();
        for n in 1.. {
            let p = dir.join(format!("spritemap{n}.json"));
            if !p.exists() {
                break;
            }
            let text = read(&p)?;
            let image = crate::json::from_str::<RawSpritemap>(strip_bom(&text))
                .ok()
                .and_then(|m| m.meta)
                .and_then(|m| m.image)
                .unwrap_or_else(|| format!("spritemap{n}.png"));
            images.push(dir.join(image));
            maps.push(text);
        }
        let refs: Vec<&str> = maps.iter().map(String::as_str).collect();
        Ok((Self::parse(&animation, &refs)?, images))
    }

    /// Animação por rótulo (exato, depois sem os espaços do fim, como no
    /// flixel-animate, depois sem diferenciar maiúsculas), ou por nome de símbolo (inclusive o da linha principal).
    pub fn find(&self, prefix: &str) -> Option<AnimSource> {
        let label = self
            .labels
            .iter()
            .find(|l| l.0 == prefix)
            .or_else(|| self.labels.iter().find(|l| l.0.trim_end() == prefix.trim_end()))
            .or_else(|| self.labels.iter().find(|l| l.0.trim_end().eq_ignore_ascii_case(prefix.trim_end())));
        if let Some((_, start, len)) = label {
            return Some(AnimSource::Main { start: *start, len: *len });
        }
        let symbol = self.symbols.get(prefix).map(|t| AnimSource::Symbol { name: prefix.into(), len: t.length });
        // Como no Sparrow, o começo do nome basta para a linha principal (`Texture` para `TextureAtlas`).
        symbol.or_else(|| self.root.as_deref().is_some_and(|r| !prefix.is_empty() && r.starts_with(prefix)).then(|| self.main_source()))
    }

    /// Achata o quadro `frame` de uma linha do tempo em pedaços com matriz.
    pub fn collect(&self, source: &AnimSource, frame: u32) -> Vec<Piece> {
        let mut out = Vec::new();
        match source {
            AnimSource::Main { start, .. } => self.flatten(&self.main, start + frame, Affine::IDENTITY, &mut out, 0),
            AnimSource::Symbol { name, .. } => {
                if let Some(tl) = self.symbols.get(name) {
                    self.flatten(tl, frame, Affine::IDENTITY, &mut out, 0);
                }
            }
        }
        out
    }

    fn flatten(&self, tl: &Timeline, frame: u32, m: Affine, out: &mut Vec<Piece>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        // No Animate a camada recortada fica *abaixo* da máscara na lista. Como desenhamos de
        // baixo para cima, a camada recortada chega antes: guarda-a até a máscara aparecer e
        // emite a máscara primeiro (a silhueta precisa estar no destino antes do recortado).
        let mut pending: Vec<(&str, Vec<Piece>)> = Vec::new();
        // `Clpb` apontando para uma máscara que não existe nesta linha do tempo = camada comum.
        let has_mask = |name: &str| tl.layers.iter().any(|l| l.is_mask() && l.ln.as_deref() == Some(name));
        // Primeira camada = topo: desenha de trás para frente.
        for layer in tl.layers.iter().rev() {
            let start = out.len();
            if let Some(key) = layer.fr.iter().find(|f| f.i <= frame && frame < f.i + f.du) {
                for e in &key.e {
                    if let Some(asi) = &e.asi {
                        out.push(Piece {
                            sprite: asi.n.clone(),
                            matrix: m.then(&element_matrix(&asi.mx, &asi.m3d)),
                            role: PieceRole::Plain,
                            color: u32::MAX,
                            blend: None,
                        });
                    } else if let Some(si) = &e.si {
                        let Some(child) = self.symbols.get(&si.sn) else { continue };
                        let rel = frame - key.i;
                        let cf = match si.lp.as_deref() {
                            Some("SF" | "singleframe") => si.ff,
                            Some("PO" | "playonce") => (si.ff + rel).min(child.length - 1),
                            // Movie clips tocam sozinhos; gráficos seguem o pai.
                            _ => (si.ff + rel) % child.length,
                        };
                        let color = si.color.as_ref().map_or(u32::MAX, instance_color);
                        let blend = si.blend.as_ref().and_then(instance_blend);
                        let from = out.len();
                        self.flatten(child, cf, m.then(&element_matrix(&si.mx, &si.m3d)), out, depth + 1);
                        if (color, blend) != (u32::MAX, None) {
                            for p in &mut out[from..] {
                                p.color = mul_rgba(p.color, color);
                                p.blend = p.blend.or(blend);
                            }
                        }
                    }
                }
            }
            if layer.is_mask() {
                for p in &mut out[start..] {
                    p.role = PieceRole::Mask;
                    // Da máscara só vale a forma.
                    (p.color, p.blend) = (u32::MAX, None);
                }
                // Mesmo sem pedaços neste quadro a máscara "fecha" o que ela recorta
                // (nada aparece), então os recortados são liberados de qualquer jeito.
                if let Some(name) = layer.ln.as_deref() {
                    let mut i = 0;
                    while i < pending.len() {
                        if pending[i].0 == name {
                            out.extend(pending.remove(i).1);
                        } else {
                            i += 1;
                        }
                    }
                }
            } else if let Some(mask) = layer.clpb.as_deref().filter(|n| has_mask(n)) {
                let mut tail = out.split_off(start);
                for p in &mut tail {
                    p.role = PieceRole::Masked;
                }
                pending.push((mask, tail));
            }
        }
        // Máscara abaixo da recortada (fora do padrão do Animate): desenha sem recorte.
        for (_, mut tail) in pending {
            for p in &mut tail {
                p.role = PieceRole::Plain;
            }
            out.extend(tail);
        }
    }

    /// A linha do tempo principal inteira (o que o Flixel toca com `play("")`).
    pub fn main_source(&self) -> AnimSource {
        AnimSource::Main { start: 0, len: self.main.length }
    }

    /// Caixa de todos os quadros da linha principal: o flixel-animate desenha
    /// o atlas com o canto dessa caixa na posição do sprite.
    pub fn whole_bounds(&self) -> Option<(Vec2, Vec2)> {
        self.timeline_bounds(&self.main_source())
    }

    /// Caixa de todos os quadros da linha do tempo **inteira** de onde `source` sai: a principal para um rótulo, a do
    /// próprio símbolo para um símbolo. É a caixa que o flixel-animate usa como tamanho do sprite.
    pub fn timeline_bounds(&self, source: &AnimSource) -> Option<(Vec2, Vec2)> {
        let (source, len) = match source {
            AnimSource::Main { .. } => (self.main_source(), self.main.length),
            AnimSource::Symbol { name, .. } => (source.clone(), self.symbols.get(name)?.length),
        };
        let mut acc: Option<(Vec2, Vec2)> = None;
        for f in 0..len {
            if let Some((a, b)) = self.bounds(&source, f) {
                acc = Some(match acc {
                    Some((min, max)) => (min.min(a), max.max(b)),
                    None => (a, b),
                });
            }
        }
        acc
    }

    /// Caixa (min, max) dos pedaços de um quadro, em coordenadas locais.
    pub fn bounds(&self, source: &AnimSource, frame: u32) -> Option<(Vec2, Vec2)> {
        let mut min = vec2(f32::MAX, f32::MAX);
        let mut max = vec2(f32::MIN, f32::MIN);
        let mut any = false;
        for p in self.collect(source, frame) {
            let Some(r) = self.sprites.get(&p.sprite) else { continue };
            let s = r.size();
            for c in [Vec2::ZERO, vec2(s.x, 0.0), s, vec2(0.0, s.y)] {
                let w = p.matrix.apply(c);
                min = min.min(w);
                max = max.max(w);
                any = true;
            }
        }
        any.then_some((min, max))
    }
}

// ---------------------------------------------------------------- reprodução

#[derive(Debug, Clone)]
pub struct AtlasAnim {
    pub source: AnimSource,
    /// Quadros relativos ao início da animação (vazio = todos).
    pub indices: Vec<u32>,
    pub fps: f32,
    pub looped: bool,
}

impl AtlasAnim {
    pub fn len(&self) -> u32 {
        if self.indices.is_empty() {
            match &self.source {
                AnimSource::Main { len, .. } | AnimSource::Symbol { len, .. } => (*len).max(1),
            }
        } else {
            self.indices.len() as u32
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Quadro real (relativo ao início do rótulo/símbolo) para o cursor.
    pub fn frame_at(&self, cursor: u32) -> u32 {
        if self.indices.is_empty() { cursor } else { self.indices[cursor as usize % self.indices.len()] }
    }
}

/// Reprodução de animações sobre um [`AnimateAtlas`] (sem textura: puro).
#[derive(Debug, Clone, Default)]
pub struct AtlasPlayer {
    pub anims: HashMap<String, AtlasAnim>,
    current: Option<String>,
    cursor: u32,
    timer: f32,
    finished: bool,
}

impl AtlasPlayer {
    pub fn add(&mut self, name: &str, anim: AtlasAnim) {
        self.anims.insert(name.into(), anim);
    }

    pub fn play(&mut self, name: &str, force: bool) -> bool {
        if !self.anims.contains_key(name) {
            return false;
        }
        if !force && self.current.as_deref() == Some(name) && !self.finished {
            return true;
        }
        // Reaproveita o texto: props e personagens trocam de animação a cada beat.
        let current = self.current.get_or_insert_default();
        current.clear();
        current.push_str(name);
        self.cursor = 0;
        self.timer = 0.0;
        self.finished = false;
        true
    }

    /// A animação atual passa a dar a volta, ou a parar no fim.
    pub fn set_looped(&mut self, on: bool) {
        if let Some(a) = self.current.as_ref().and_then(|n| self.anims.get_mut(n)) {
            a.looped = on;
        }
    }

    pub fn update(&mut self, dt: f32) {
        let Some(anim) = self.current.as_ref().and_then(|n| self.anims.get(n)) else { return };
        if self.finished || anim.fps <= 0.0 {
            return;
        }
        let step = 1.0 / anim.fps;
        self.timer += dt;
        while self.timer >= step {
            self.timer -= step;
            if self.cursor + 1 < anim.len() {
                self.cursor += 1;
            } else if anim.looped {
                self.cursor = 0;
            } else {
                self.finished = true;
                self.timer = 0.0;
                break;
            }
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn current_name(&self) -> Option<&str> {
        self.current.as_deref()
    }

    pub fn current(&self) -> Option<(&AtlasAnim, u32)> {
        let a = self.anims.get(self.current.as_ref()?)?;
        Some((a, a.frame_at(self.cursor)))
    }
}

/// Atlas + texturas + animações.
#[derive(Clone)]
pub struct AnimateSprite {
    pub atlas: AnimateAtlas,
    pub textures: Vec<Texture2D>,
    pub player: AtlasPlayer,
}

impl AnimateSprite {
    /// Carrega uma pasta de atlas (precisa da janela). `None` se não existir.
    pub fn load(dir: &Path) -> Option<Self> {
        if !dir.join("Animation.json").exists() {
            return None;
        }
        let (atlas, images) = match AnimateAtlas::from_dir(dir) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[animate] {}: {e}", dir.display());
                return None;
            }
        };
        let mut textures = Vec::new();
        for img in images {
            match crate::sparrow::load_texture_file(&img) {
                Ok(t) => textures.push(t),
                Err(e) => {
                    eprintln!("[animate] {e}");
                    return None;
                }
            }
        }
        Some(Self { atlas, textures, player: AtlasPlayer::default() })
    }

    /// Registra `name` a partir de um rótulo/símbolo. `false` se não existir.
    pub fn add(&mut self, name: &str, prefix: &str, indices: &[u32], fps: f32, looped: bool) -> bool {
        match self.atlas.find(prefix) {
            Some(source) => {
                let fps = if fps > 0.0 { fps } else { self.atlas.fps };
                self.player.add(name, AtlasAnim { source, indices: indices.to_vec(), fps, looped });
                true
            }
            None => false,
        }
    }

    pub fn play(&mut self, name: &str, force: bool) -> bool {
        self.player.play(name, force)
    }

    pub fn update(&mut self, dt: f32) {
        self.player.update(dt);
    }

    /// Caixa local do primeiro quadro de uma animação registrada.
    pub fn anim_bounds(&self, name: &str) -> Option<(Vec2, Vec2)> {
        let a = self.player.anims.get(name)?;
        self.atlas.bounds(&a.source, a.frame_at(0))
    }

    /// Desenha o quadro atual com `transform` (local -> mundo).
    pub fn draw(&self, transform: Affine, color: Color) {
        let Some((anim, frame)) = self.player.current() else { return };
        self.draw_pieces(&self.atlas.collect(&anim.source, frame), transform, color);
    }

    /// Desenha o quadro `frame` da linha principal (sem passar pelo player).
    pub fn draw_main_frame(&self, frame: u32, transform: Affine, color: Color) {
        let source = AnimSource::Main { start: 0, len: self.atlas.main.length };
        self.draw_pieces(&self.atlas.collect(&source, frame), transform, color);
    }

    /// Desenha o quadro `frame` (relativo ao início) de qualquer rótulo/símbolo.
    /// Usado para "assar" quadros do Animate em textura (ex.: telas de seleção).
    pub fn draw_source_frame(&self, source: &AnimSource, frame: u32, transform: Affine, color: Color) {
        self.draw_pieces(&self.atlas.collect(source, frame), transform, color);
    }

    fn draw_pieces(&self, pieces: &[Piece], transform: Affine, color: Color) {
        // Um mesh por (textura, recortado?), na ordem dos pedaços (troca = novo mesh).
        let clip = clip_material();
        let mut clipping = false;
        let mut current: Option<usize> = None;
        let mut vertices: Vec<Vertex> = Vec::new();
        let mut indices: Vec<u16> = Vec::new();
        let flush = |tex: Option<usize>, v: &mut Vec<Vertex>, i: &mut Vec<u16>| {
            if let Some(t) = tex {
                if !i.is_empty() {
                    draw_mesh(&Mesh {
                        vertices: std::mem::take(v),
                        indices: std::mem::take(i),
                        texture: Some(self.textures[t].clone()),
                    });
                }
            }
        };
        for p in pieces {
            let Some(r) = self.atlas.sprites.get(&p.sprite) else { continue };
            if r.texture >= self.textures.len() {
                continue;
            }
            let want_clip = p.role == PieceRole::Masked && clip.is_some();
            if current != Some(r.texture) || want_clip != clipping || vertices.len() > 60_000 {
                flush(current, &mut vertices, &mut indices);
                if want_clip != clipping {
                    match (&clip, want_clip) {
                        (Some(m), true) => gl_use_material(m),
                        _ => gl_use_default_material(),
                    }
                    clipping = want_clip;
                }
                current = Some(r.texture);
            }
            let tex = &self.textures[r.texture];
            let (tw, th) = (tex.width(), tex.height());
            let m = transform.then(&p.matrix);
            let s = r.size();
            let corners = [Vec2::ZERO, vec2(s.x, 0.0), s, vec2(0.0, s.y)];
            let uvs = r.corner_pixels();
            let base = vertices.len() as u16;
            let [pr, pg, pb, pa] = p.color.to_be_bytes().map(|c| f32::from(c) / 255.0);
            let color = Color::new(color.r * pr, color.g * pg, color.b * pb, color.a * pa);
            for (c, uv) in corners.iter().zip(uvs) {
                let w = m.apply(*c);
                vertices.push(Vertex::new(w.x, w.y, 0.0, uv.x / tw, uv.y / th, color));
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        flush(current, &mut vertices, &mut indices);
        if clipping {
            gl_use_default_material();
        }
    }
}

// ---------------------------------------------------------------- atlas "assado" (contrato / wgpu)

/// Um pedaço já resolvido: textura, tamanho desrotacionado, `uv` em **pixels** e matriz local.
/// Montado uma vez na carga ([`AnimateAtlas::bake`]); desenhar não aloca nem procura nomes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BakedPiece {
    /// Índice da textura (spritemap1 = 0).
    pub texture: u16,
    pub size: [f32; 2],
    /// Cantos locais (0,0), (W,0), (W,H), (0,H) na textura (px), como [`SpriteRect::corner_pixels`].
    pub uv: [[f32; 2]; 4],
    pub matrix: Affine,
    /// Pedaço de camada recortada (`Clpb`): desenhado com [`crate::gfx::Blend::Masked`].
    pub masked: bool,
    /// Efeito de cor da instância (`0xRRGGBBAA`) e mistura dela.
    pub color: u32,
    pub blend: Option<crate::gfx::Blend>,
}

/// Todos os quadros de uma linha do tempo, achatados: `frames[f] = (início, quantidade)` em `pieces`.
#[derive(Debug, Clone, Default)]
pub struct BakedTimeline {
    pieces: Vec<BakedPiece>,
    frames: Vec<(u32, u32)>,
}

impl BakedTimeline {
    /// Pedaços do quadro `f` (fora do intervalo = nenhum, igual ao [`AnimateAtlas::collect`]).
    pub fn frame(&self, f: u32) -> &[BakedPiece] {
        let Some(&(s, n)) = self.frames.get(f as usize) else { return &[] };
        self.pieces.get(s as usize..s as usize + n as usize).unwrap_or(&[])
    }
    pub fn len(&self) -> u32 {
        self.frames.len() as u32
    }
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
    pub fn piece_count(&self) -> usize {
        self.pieces.len()
    }
}

impl AnimateAtlas {
    /// Acha todos os quadros da linha principal (`symbol = None`) ou de um símbolo. Só na carga (aloca).
    /// Pedaços sem sprite no spritemap são pulados, como no desenho do macroquad.
    pub fn bake(&self, symbol: Option<&str>) -> BakedTimeline {
        let (source, len) = match symbol {
            None => (self.main_source(), self.main.length),
            Some(name) => match self.symbols.get(name) {
                Some(t) => (AnimSource::Symbol { name: name.into(), len: t.length }, t.length),
                None => return BakedTimeline::default(),
            },
        };
        let mut out = BakedTimeline::default();
        for f in 0..len {
            let start = out.pieces.len();
            for p in self.collect(&source, f) {
                let Some(r) = self.sprites.get(&p.sprite) else { continue };
                let Ok(texture) = u16::try_from(r.texture) else { continue };
                let s = r.size();
                out.pieces.push(BakedPiece {
                    texture,
                    size: [s.x, s.y],
                    uv: r.corner_pixels().map(|c| [c.x, c.y]),
                    matrix: p.matrix,
                    masked: p.role == PieceRole::Masked,
                    color: p.color,
                    blend: p.blend,
                });
            }
            // u32 basta: um atlas com mais de 4 bilhões de pedaços não carrega de qualquer jeito.
            out.frames.push((start as u32, (out.pieces.len() - start) as u32));
        }
        out
    }
}

/// Atlas do Animate desenhado pelo contrato [`crate::gfx`] (wgpu, ou macroquad via `MqPainter2D`).
///
/// Mesma API de reprodução do [`AnimateSprite`], mas as texturas vêm de um [`TextureStore`] e o desenho vai
/// para uma [`RenderList`] (`affine_uv` + `Blend::Masked` nos recortados `Clpb`). Os quadros são
/// "assados" na carga, então desenhar é **zero alocação** (só empilha quads na lista).
#[derive(Clone)]
pub struct AnimateSprite2D {
    pub atlas: AnimateAtlas,
    pub textures: Vec<crate::gfx::Tex>,
    pub player: AtlasPlayer,
    main: BakedTimeline,
    symbols: HashMap<String, BakedTimeline>,
    /// Caixa da linha principal (vários rótulos a pedem na carga).
    main_box: std::sync::OnceLock<Option<(Vec2, Vec2)>>,
}

impl AnimateSprite2D {
    /// Monta a partir de um atlas já lido e das texturas (na ordem dos spritemaps). Assa a linha principal.
    pub fn from_atlas(atlas: AnimateAtlas, textures: Vec<crate::gfx::Tex>) -> Self {
        let main = atlas.bake(None);
        Self { atlas, textures, player: AtlasPlayer::default(), main, symbols: HashMap::new(), main_box: Default::default() }
    }

    /// Carrega uma pasta de atlas no `store`. `None` se não existir (sem barulho) ou se algo falhar (com log);
    /// nesse caso as texturas já subidas são liberadas.
    pub fn load(store: &mut dyn crate::gfx::TextureStore, dir: &Path) -> Option<Self> {
        if !dir.join("Animation.json").exists() {
            return None;
        }
        let (atlas, images) = match AnimateAtlas::from_dir(dir) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[animate] {}: {e}", dir.display());
                return None;
            }
        };
        let mut textures = Vec::with_capacity(images.len());
        for img in &images {
            match store.load_image(img, crate::gfx::Filter::Linear) {
                Ok(t) => textures.push(t),
                Err(e) => {
                    eprintln!("[animate] {e}");
                    for t in &textures {
                        store.release(t.id);
                    }
                    return None;
                }
            }
        }
        Some(Self::from_atlas(atlas, textures))
    }

    /// Libera as texturas no `store` (o sprite fica sem desenhar nada).
    pub fn release(&mut self, store: &mut dyn crate::gfx::TextureStore) {
        for t in self.textures.drain(..) {
            store.release(t.id);
        }
    }

    /// Registra `name` a partir de um rótulo/símbolo (assa o símbolo se preciso). `false` se não existir.
    pub fn add(&mut self, name: &str, prefix: &str, indices: &[u32], fps: f32, looped: bool) -> bool {
        let Some(source) = self.atlas.find(prefix) else { return false };
        if let AnimSource::Symbol { name: sym, .. } = &source {
            self.bake_symbol(sym);
        }
        let fps = if fps > 0.0 { fps } else { self.atlas.fps };
        self.player.add(name, AtlasAnim { source, indices: indices.to_vec(), fps, looped });
        true
    }

    /// Assa um símbolo para [`draw_source_frame`](Self::draw_source_frame) (só na carga). `false` se não existir.
    pub fn bake_symbol(&mut self, name: &str) -> bool {
        if self.symbols.contains_key(name) {
            return true;
        }
        if !self.atlas.symbols.contains_key(name) {
            return false;
        }
        let baked = self.atlas.bake(Some(name));
        self.symbols.insert(name.to_string(), baked);
        true
    }

    pub fn play(&mut self, name: &str, force: bool) -> bool {
        self.player.play(name, force)
    }

    pub fn update(&mut self, dt: f32) {
        self.player.update(dt);
    }

    pub fn is_finished(&self) -> bool {
        self.player.is_finished()
    }

    /// Caixa local do primeiro quadro de uma animação registrada.
    pub fn anim_bounds(&self, name: &str) -> Option<(Vec2, Vec2)> {
        let a = self.player.anims.get(name)?;
        self.atlas.bounds(&a.source, a.frame_at(0))
    }

    /// Caixa da linha do tempo de onde a animação `name` sai ([`AnimateAtlas::timeline_bounds`]).
    pub fn timeline_box(&self, name: &str) -> Option<(Vec2, Vec2)> {
        match &self.player.anims.get(name)?.source {
            AnimSource::Main { .. } => *self.main_box.get_or_init(|| self.atlas.whole_bounds()),
            symbol => self.atlas.timeline_bounds(symbol),
        }
    }

    /// Linha principal assada (quadros absolutos).
    pub fn baked_main(&self) -> &BakedTimeline {
        &self.main
    }

    /// Pedaços do quadro `frame` (relativo ao início) de `source`; símbolo não assado = nenhum.
    pub fn frame_pieces(&self, source: &AnimSource, frame: u32) -> &[BakedPiece] {
        match source {
            AnimSource::Main { start, .. } => self.main.frame(start.saturating_add(frame)),
            AnimSource::Symbol { name, .. } => self.symbols.get(name.as_str()).map_or(&[], |t| t.frame(frame)),
        }
    }

    /// Desenha o quadro atual com `transform` (local -> mundo). `color` = `0xRRGGBBAA` (tinta e alfa).
    pub fn draw(&self, out: &mut crate::gfx::RenderList, transform: Affine, color: u32) {
        self.draw_blend(out, transform, color, crate::gfx::Blend::Alpha);
    }

    /// [`draw`](Self::draw) com modo de mistura (props de stage); os pedaços recortados seguem em `Masked`.
    pub fn draw_blend(&self, out: &mut crate::gfx::RenderList, transform: Affine, color: u32, blend: crate::gfx::Blend) {
        let Some((anim, frame)) = self.player.current() else { return };
        self.emit(out, self.frame_pieces(&anim.source, frame), transform, color, blend);
    }

    /// Desenha o quadro `frame` da linha principal (sem passar pelo player), como no Results.
    pub fn draw_main_frame(&self, out: &mut crate::gfx::RenderList, frame: u32, transform: Affine, color: u32) {
        self.emit(out, self.main.frame(frame), transform, color, crate::gfx::Blend::Alpha);
    }

    /// Desenha o quadro `frame` (relativo ao início) de qualquer rótulo ou símbolo assado.
    pub fn draw_source_frame(&self, out: &mut crate::gfx::RenderList, source: &AnimSource, frame: u32, transform: Affine, color: u32) {
        self.emit(out, self.frame_pieces(source, frame), transform, color, crate::gfx::Blend::Alpha);
    }

    fn emit(&self, out: &mut crate::gfx::RenderList, pieces: &[BakedPiece], transform: Affine, color: u32, base: crate::gfx::Blend) {
        use crate::gfx::Blend;
        for p in pieces {
            let Some(t) = self.textures.get(p.texture as usize) else { continue };
            let color = mul_rgba(color, p.color);
            if color & 0xFF == 0 {
                continue;
            }
            // Quem pede uma mistura para o desenho todo (silhueta, prop aditivo) manda nos pedaços.
            let blend = match base {
                _ if p.masked => Blend::Masked,
                Blend::Alpha => p.blend.unwrap_or(base),
                _ => base,
            };
            out.affine_uv(t.id, p.size, p.uv, transform.then(&p.matrix).0, color, blend);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANIM: &str = r#"{
      "AN": {"N": "t", "SN": "root", "TL": {"L": [
        {"LN": "labels", "FR": [
          {"N": "Idle", "I": 0, "DU": 2, "E": []},
          {"N": "Left", "I": 2, "DU": 1, "E": []},
          {"N": "Left Miss", "I": 3, "DU": 1, "E": []}]},
        {"LN": "art", "FR": [
          {"I": 0, "DU": 4, "E": [{"SI": {"SN": "body", "FF": 0, "ST": "G", "LP": "LP", "MX": [1,0,0,1,100,0]}}]}]}
      ]}},
      "SD": {"S": [
        {"SN": "body", "TL": {"L": [{"LN": "L", "FR": [
          {"I": 0, "DU": 1, "E": [{"ASI": {"N": "0", "MX": [2,0,0,2,0,0]}}]},
          {"I": 1, "DU": 3, "E": [{"ASI": {"N": "1", "MX": [1,0,0,1,5,5]}}]}]}]}}
      ]},
      "MD": {"V": "BTA 1.2.0", "FRT": 24}
    }"#;
    const MAP: &str = r#"{"ATLAS": {"SPRITES": [
        {"SPRITE": {"name": "0", "x": 0, "y": 0, "w": 10, "h": 20, "rotated": false}},
        {"SPRITE": {"name": "1", "x": 10, "y": 0, "w": 30, "h": 10, "rotated": true}}]},
      "meta": {"image": "spritemap1.png"}}"#;

    #[test]
    fn affine_compose() {
        let p = Affine([2.0, 0.0, 0.0, 2.0, 10.0, 0.0]);
        let c = Affine([1.0, 0.0, 0.0, 1.0, 3.0, 4.0]);
        assert_eq!(p.then(&c).apply(Vec2::ZERO), vec2(16.0, 8.0));
        // rotação 90°: (1,0) -> (0,1)
        let r = Affine([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
        assert_eq!(r.apply(vec2(1.0, 0.0)), vec2(0.0, 1.0));
    }

    #[test]
    fn parses_labels_symbols_and_flattens() {
        let a = AnimateAtlas::parse(ANIM, &[MAP]).unwrap();
        assert_eq!(a.fps, 24.0);
        assert_eq!(a.labels.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["Idle", "Left", "Left Miss"]);
        assert_eq!(a.find("Left"), Some(AnimSource::Main { start: 2, len: 1 }));
        assert_eq!(a.find("left miss"), Some(AnimSource::Main { start: 3, len: 1 }));
        assert_eq!(a.find("body"), Some(AnimSource::Symbol { name: "body".into(), len: 4 }));
        assert!(a.find("nada").is_none());

        let idle = a.find("Idle").unwrap();
        let f0 = a.collect(&idle, 0);
        assert_eq!(f0.len(), 1);
        assert_eq!(f0[0].sprite, "0");
        assert_eq!(f0[0].matrix, Affine([2.0, 0.0, 0.0, 2.0, 100.0, 0.0]));
        let f1 = a.collect(&idle, 1);
        assert_eq!(f1[0].sprite, "1");
        assert_eq!(f1[0].matrix.apply(Vec2::ZERO), vec2(105.0, 5.0));

        // Caixa: quadro 0 = pedaço 10x20 escalado 2x em (100,0).
        assert_eq!(a.bounds(&idle, 0), Some((vec2(100.0, 0.0), vec2(120.0, 40.0))));
        // Pedaço rotacionado: tamanho desrotacionado.
        assert_eq!(a.sprites["1"].size(), vec2(10.0, 30.0));
        assert_eq!(a.sprites["1"].corner_pixels()[0], vec2(40.0, 0.0));
    }

    #[test]
    fn player_with_indices() {
        let a = AnimateAtlas::parse(ANIM, &[MAP]).unwrap();
        let mut p = AtlasPlayer::default();
        p.add("danceLeft", AtlasAnim { source: a.find("body").unwrap(), indices: vec![3, 1], fps: 10.0, looped: false });
        assert!(p.play("danceLeft", true));
        assert_eq!(p.current().unwrap().1, 3);
        p.update(0.15);
        assert_eq!(p.current().unwrap().1, 1);
        p.update(1.0);
        assert!(p.is_finished());
        assert!(!p.play("x", true));
    }

    const CLIP_ANIM: &str = r#"{
      "AN": {"N": "t", "SN": "root", "TL": {"L": [
        {"LN": "top", "FR": [{"I": 0, "DU": 1, "E": [{"ASI": {"N": "0", "MX": [1,0,0,1,0,0]}}]}]},
        {"LN": "mask", "LT": "Clp", "FR": [{"I": 0, "DU": 1, "E": [{"SI": {"SN": "shape", "FF": 0, "ST": "G", "LP": "LP", "MX": [1,0,0,1,0,0]}}]}]},
        {"LN": "static", "Clpb": "mask", "FR": [{"I": 0, "DU": 1, "E": [{"ASI": {"N": "1", "MX": [1,0,0,1,0,0]}}]}]},
        {"LN": "orphan", "Clpb": "nope", "FR": [{"I": 0, "DU": 1, "E": [{"ASI": {"N": "0", "MX": [1,0,0,1,9,0]}}]}]}
      ]}},
      "SD": {"S": [
        {"SN": "shape", "TL": {"L": [{"LN": "L", "FR": [
          {"I": 0, "DU": 1, "E": [{"ASI": {"N": "0", "MX": [1,0,0,1,3,0]}}]}]}]}}
      ]},
      "MD": {"V": "BTA 1.2.0", "FRT": 24}
    }"#;

    #[test]
    fn clip_layers_emit_mask_before_masked() {
        let a = AnimateAtlas::parse(CLIP_ANIM, &[MAP]).unwrap();
        let src = a.main_source();
        let pieces = a.collect(&src, 0);
        let got: Vec<(&str, f32, PieceRole)> = pieces.iter().map(|p| (p.sprite.as_str(), p.matrix.0[4], p.role)).collect();
        // Do fundo para o topo: órfã (`Clpb` sem máscara = comum) -> máscara -> recortada -> topo.
        assert_eq!(
            got,
            [
                ("0", 9.0, PieceRole::Plain),
                ("0", 3.0, PieceRole::Mask),
                ("1", 0.0, PieceRole::Masked),
                ("0", 0.0, PieceRole::Plain),
            ]
        );
    }

    #[test]
    fn layers_without_clip_keep_plain_role() {
        let a = AnimateAtlas::parse(ANIM, &[MAP]).unwrap();
        let idle = a.find("Idle").unwrap();
        assert!(a.collect(&idle, 0).iter().all(|p| p.role == PieceRole::Plain));
    }

    // ------------------------------------------------ atlas assado / contrato

    use crate::gfx::{Blend, RenderCmd, RenderList, Tex, TexId, LOGICAL_HD};

    fn tex2() -> Vec<Tex> {
        vec![Tex { id: TexId(11), w: 64.0, h: 64.0 }]
    }

    #[test]
    fn bake_matches_collect_frame_by_frame() {
        let a = AnimateAtlas::parse(CLIP_ANIM, &[MAP]).unwrap();
        let b = a.bake(None);
        assert_eq!(b.len(), a.main.length);
        let pieces = b.frame(0);
        assert_eq!(pieces.len(), 4);
        assert_eq!(pieces.iter().map(|p| p.masked).collect::<Vec<_>>(), [false, false, true, false]);
        // "1" está girado no spritemap: tamanho desrotacionado e uv do canto (0,0) em (x + w, y).
        assert_eq!(pieces[2].size, [10.0, 30.0]);
        assert_eq!(pieces[2].uv[0], [40.0, 0.0]);
        assert!(b.frame(99).is_empty());
        assert!(a.bake(Some("nada")).is_empty());
        assert_eq!(a.bake(Some("shape")).frame(0).len(), 1);
    }

    #[test]
    fn sprite2d_emits_affine_quads_with_masked_blend() {
        let a = AnimateAtlas::parse(CLIP_ANIM, &[MAP]).unwrap();
        let s = AnimateSprite2D::from_atlas(a, tex2());
        let mut l = RenderList::default();
        s.draw_main_frame(&mut l, 0, Affine([1.0, 0.0, 0.0, 1.0, 100.0, 0.0]), 0xFFFF_FFFF);
        let quads: Vec<(TexId, [[f32; 2]; 4], Blend)> = l
            .cmds()
            .iter()
            .filter_map(|c| match *c {
                RenderCmd::Quad { tex, pos, blend, .. } => Some((tex, pos, blend)),
                _ => None,
            })
            .collect();
        assert_eq!(quads.len(), 4);
        assert!(quads.iter().all(|q| q.0 == TexId(11)));
        assert_eq!(quads.iter().map(|q| q.2).collect::<Vec<_>>(), [Blend::Alpha, Blend::Alpha, Blend::Masked, Blend::Alpha]);
        // Órfã: pedaço "0" (10×20) em tx = 9, mais a translação 100.
        assert_eq!(quads[0].1, [[109.0, 0.0], [119.0, 0.0], [119.0, 20.0], [109.0, 20.0]]);
    }

    #[test]
    fn sprite2d_player_labels_symbols_and_missing_texture() {
        let a = AnimateAtlas::parse(ANIM, &[MAP]).unwrap();
        let mut s = AnimateSprite2D::from_atlas(a.clone(), tex2());
        assert!(s.add("idle", "Idle", &[], 0.0, true));
        assert!(s.add("body", "body", &[], 0.0, true));
        assert!(!s.add("x", "nada", &[], 0.0, true));
        let mut l = RenderList::default();
        assert!(s.play("idle", true));
        s.draw(&mut l, Affine::IDENTITY, 0xFFFF_FFFF);
        assert_eq!(l.len(), 1);
        // Símbolo assado no `add`: mesmos pedaços do `collect`.
        let src = a.find("body").unwrap();
        assert_eq!(s.frame_pieces(&src, 1).len(), a.collect(&src, 1).len());
        // Sem textura (carga falhou / liberada): nada é desenhado, sem panic.
        let empty = AnimateSprite2D::from_atlas(a, Vec::new());
        l.begin(LOGICAL_HD);
        empty.draw_main_frame(&mut l, 0, Affine::IDENTITY, 0xFFFF_FFFF);
        assert!(l.is_empty());
    }

    /// Exportação sem abreviar (A-Bot, `bfFakeOut`): dá os mesmos pedaços que a curta.
    #[test]
    fn unabbreviated_export_reads_like_the_short_one() {
        let map = r#"{"ATLAS":{"SPRITES":[{"SPRITE":{"name":"0000","x":0,"y":0,"w":10,"h":20,"rotated":false}}]}}"#;
        let short = r#"{"AN":{"SN":"root","TL":{"L":[
            {"LN":"m","LT":"Clp","FR":[{"I":0,"DU":3,"E":[{"SI":{"SN":"s","FF":0,"LP":"SF","MX":[1,0,0,1,0,0]}}]}]},
            {"LN":"a","Clpb":"m","FR":[{"N":"go","I":0,"DU":3,"E":[{"SI":{"SN":"s","FF":1,"LP":"PO","MX":[2,0,0,2,5,7]}}]}]}]}},
            "SD":{"S":[{"SN":"s","TL":{"L":[{"LN":"x","FR":[{"I":0,"DU":1,"E":[]},{"I":1,"DU":2,"E":[{"ASI":{"N":"0000","MX":[1,0,0,1,3,4]}}]}]}]}}]},"MD":{"FRT":12}}"#;
        let m = |a: f32, x: f32, y: f32| {
            format!(r#"{{"m00":{a},"m01":0,"m02":0,"m03":0,"m10":0,"m11":{a},"m12":0,"m13":0,"m20":0,"m21":0,"m22":1,"m23":0,"m30":{x},"m31":{y},"m32":0,"m33":1}}"#)
        };
        let long = format!(
            r#"{{"ANIMATION":{{"name":"doc","SYMBOL_name":"root","TIMELINE":{{"LAYERS":[
            {{"Layer_name":"m","Layer_type":"Clipper","Frames":[{{"index":0,"duration":3,"elements":[{{"SYMBOL_Instance":{{"SYMBOL_name":"s","firstFrame":0,"symbolType":"graphic","loop":"singleframe","Matrix3D":{}}}}}]}}]}},
            {{"Layer_name":"a","Clipped_by":"m","Frames":[{{"name":"go","index":0,"duration":3,"elements":[{{"SYMBOL_Instance":{{"SYMBOL_name":"s","firstFrame":1,"loop":"playonce","Matrix3D":{}}}}}]}}]}}]}}}},
            "SYMBOL_DICTIONARY":{{"Symbols":[{{"SYMBOL_name":"s","TIMELINE":{{"LAYERS":[{{"Layer_name":"x","Frames":[{{"index":0,"duration":1,"elements":[]}},{{"index":1,"duration":2,"elements":[{{"ATLAS_SPRITE_instance":{{"name":"0000","Matrix3D":{}}}}}]}}]}}]}}}}]}},"metadata":{{"framerate":12}}}}"#,
            m(1.0, 0.0, 0.0), m(2.0, 5.0, 7.0), m(1.0, 3.0, 4.0)
        );
        let (a, b) = (AnimateAtlas::parse(short, &[map]).expect("curto"), AnimateAtlas::parse(&long, &[map]).expect("longo"));
        assert_eq!((&a.labels, &a.root, a.fps), (&b.labels, &b.root, b.fps));
        for f in 0..3 {
            let pieces = a.collect(&a.main_source(), f);
            assert_eq!(pieces, b.collect(&b.main_source(), f), "quadro {f}");
            assert_eq!(pieces.last().map(|p| (p.matrix.0, p.role)), Some(([2.0, 0.0, 0.0, 2.0, 11.0, 15.0], PieceRole::Masked)));
        }
        assert_eq!(a.whole_bounds(), b.whole_bounds());
    }

    #[test]
    fn sprite2d_draw_is_zero_alloc_after_warmup() {
        let a = AnimateAtlas::parse(CLIP_ANIM, &[MAP]).unwrap();
        let s = AnimateSprite2D::from_atlas(a, tex2());
        let mut l = RenderList::with_capacity(1, 1);
        for _ in 0..2 {
            l.begin(LOGICAL_HD);
            for _ in 0..50 {
                s.draw_main_frame(&mut l, 0, Affine::IDENTITY, 0xFFFF_FFFF);
            }
        }
        let caps = l.capacities();
        l.begin(LOGICAL_HD);
        for _ in 0..50 {
            s.draw_main_frame(&mut l, 0, Affine::IDENTITY, 0xFFFF_FFFF);
        }
        assert_eq!(l.capacities(), caps);
    }
}
