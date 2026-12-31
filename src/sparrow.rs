//! Spritesheets no formato Sparrow v2 (`.png` + `.xml`), o formato de atlas
//! do FNF/HaxeFlixel.
//!
//! ```xml
//! <TextureAtlas imagePath="logoBumpin.png">
//!   <SubTexture name="logo bumpin0000" x="0" y="0" width="610" height="453"
//!               frameX="-2" frameY="0" frameWidth="614" frameHeight="455"/>
//! </TextureAtlas>
//! ```
//!
//! - [`SparrowAtlas`]: parser puro (sem GPU), testável em `cargo test`.
//! - [`AnimatedSprite`]: atlas + `Texture2D` + animações por prefixo/índices,
//!   no estilo `animation.addByPrefix` / `addByIndices` do Flixel.
//! - [`Sprite2D`]: o mesmo, com textura do contrato [`crate::gfx`] (`Tex`) e desenho numa
//!   [`RenderList`] (macroquad ou wgpu). A geometria dos dois sai de [`frame_draw`], então é a mesma.
//!
//! `frameX`/`frameY` são o deslocamento do recorte dentro do quadro lógico
//! (normalmente negativos ou zero); o desenho soma `-frameX`/`-frameY`, igual
//! ao Flixel. `rotated="true"` (TexturePacker) gira o recorte 90° de volta.

use crate::gfx::{Blend, Filter, RenderList, SpriteParams, Tex, TextureStore};
use macroquad::prelude::*;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum SparrowError {
    #[error("erro de leitura em {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("XML inválido: {0}")]
    Xml(String),
    #[error("SubTexture sem atributo obrigatório `{attr}`")]
    MissingAttr { attr: &'static str },
    #[error("SubTexture `{name}`: valor inválido em `{attr}`: {value}")]
    BadNumber { name: String, attr: &'static str, value: String },
    #[error("atlas sem nenhum SubTexture")]
    NoFrames,
    #[error("imagem inválida {path}: {msg}")]
    Image { path: PathBuf, msg: String },
}

/// Um `SubTexture` do XML.
#[derive(Debug, Clone, PartialEq)]
pub struct SparrowFrame {
    pub name: String,
    /// Recorte dentro da textura.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Deslocamento do recorte dentro do quadro lógico (Flixel: offset = -frameX).
    pub frame_x: f32,
    pub frame_y: f32,
    /// Tamanho do quadro lógico (sem trim). Igual ao recorte se ausente.
    pub frame_width: f32,
    pub frame_height: f32,
    pub rotated: bool,
}

impl SparrowFrame {
    /// Tamanho do recorte já desrotacionado (como aparece na tela).
    pub fn display_size(&self) -> Vec2 {
        if self.rotated { vec2(self.height, self.width) } else { vec2(self.width, self.height) }
    }

    /// Tamanho do quadro lógico (usado para centralizar/posicionar).
    pub fn logical_size(&self) -> Vec2 {
        vec2(self.frame_width, self.frame_height)
    }
}

/// Separa `"logo bumpin0012"` em `("logo bumpin", Some(12))`. Ignora `.png`
/// no fim (alguns exportadores incluem a extensão no nome).
pub fn split_frame_name(name: &str) -> (&str, Option<u32>) {
    let base = name.strip_suffix(".png").unwrap_or(name);
    let digits = base.bytes().rev().take_while(u8::is_ascii_digit).count();
    let (prefix, num) = base.split_at(base.len() - digits);
    (prefix, num.parse().ok())
}

#[derive(Debug, Clone, Default)]
pub struct SparrowAtlas {
    /// `imagePath` do `<TextureAtlas>`, se houver.
    pub image_path: Option<String>,
    pub frames: Vec<SparrowFrame>,
}

/// Troca por `&amp;` cada `&` que não começa uma entidade (`bold &0000`, no alfabeto de vários mods). Devolve quantos eram.
fn escape_ampersands(xml: &str) -> (std::borrow::Cow<'_, str>, usize) {
    let entity = |rest: &str| {
        let Some(name) = rest.get(..rest.len().min(12)).or(Some(rest)).and_then(|r| r.split_once(';')).map(|r| r.0) else { return false };
        let digits = |s: &str, radix| !s.is_empty() && s.chars().all(|c| c.is_digit(radix));
        match name.strip_prefix('#') {
            Some(n) => n.strip_prefix(['x', 'X']).map_or(digits(n, 10), |h| digits(h, 16)),
            None => ["amp", "lt", "gt", "quot", "apos"].contains(&name),
        }
    };
    let loose: Vec<usize> = xml.match_indices('&').map(|(i, _)| i).filter(|i| !entity(&xml[i + 1..])).collect();
    if loose.is_empty() {
        return (xml.into(), 0);
    }
    let mut out = String::with_capacity(xml.len() + loose.len() * 4);
    let mut from = 0;
    for i in &loose {
        out.push_str(&xml[from..=*i]);
        out.push_str("amp;");
        from = i + 1;
    }
    out.push_str(&xml[from..]);
    (out.into(), loose.len())
}

fn attr_map(e: &BytesStart) -> Result<HashMap<String, String>, SparrowError> {
    let mut map = HashMap::new();
    for attr in e.attributes().with_checks(false) {
        let attr = attr.map_err(|err| SparrowError::Xml(err.to_string()))?;
        let key = attr.key.local_name().as_ref().to_string();
        let value = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|err| SparrowError::Xml(err.to_string()))?
            .into_owned();
        map.insert(key, value);
    }
    Ok(map)
}

/// Quadro vazio usado quando um atlas não tem quadros.
static EMPTY_FRAME: SparrowFrame = SparrowFrame {
    name: String::new(),
    x: 0.0,
    y: 0.0,
    width: 0.0,
    height: 0.0,
    frame_x: 0.0,
    frame_y: 0.0,
    frame_width: 0.0,
    frame_height: 0.0,
    rotated: false,
};

impl SparrowAtlas {
    /// Quadro `index`, preso ao último; `None` só se o atlas estiver vazio.
    pub fn frame_clamped(&self, index: usize) -> Option<&SparrowFrame> {
        self.frames.get(index.min(self.frames.len().saturating_sub(1)))
    }

    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, SparrowError> {
        let path = path.as_ref();
        let text = crate::assets::read_text(path)
            .map_err(|source| SparrowError::Io { path: path.to_path_buf(), source })?;
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt")) { Self::parse_packer(&text) } else { Self::parse(&text) }
    }

    /// Formato "packer" do Flixel (`nome = x y largura altura` por linha), usado pelo Spirit e pelas árvores da semana 6.
    pub fn parse_packer(text: &str) -> Result<Self, SparrowError> {
        let mut atlas = SparrowAtlas::default();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some((name, rect)) = line.split_once('=') else { continue };
            let name = name.trim();
            let mut v = [0.0f32; 4];
            let mut parts = rect.split_whitespace();
            for (slot, attr) in v.iter_mut().zip(["x", "y", "width", "height"]) {
                let value = parts.next().ok_or(SparrowError::MissingAttr { attr })?;
                *slot = value.parse().map_err(|_| SparrowError::BadNumber { name: name.into(), attr, value: value.into() })?;
            }
            let [x, y, width, height] = v;
            atlas.frames.push(SparrowFrame {
                name: name.into(),
                x,
                y,
                width,
                height,
                frame_x: 0.0,
                frame_y: 0.0,
                frame_width: width,
                frame_height: height,
                rotated: false,
            });
        }
        if atlas.frames.is_empty() { Err(SparrowError::NoFrames) } else { Ok(atlas) }
    }

    pub fn parse(xml: &str) -> Result<Self, SparrowError> {
        let xml = xml.trim_start_matches('\u{feff}');
        let (xml, loose) = escape_ampersands(xml);
        let mut reader = Reader::from_str(&xml);
        // `</TextureAtlas>` que falta ou sobra não importa.
        let config = reader.config_mut();
        (config.check_end_names, config.allow_unmatched_ends) = (false, true);
        let mut atlas = SparrowAtlas::default();
        // O primeiro quadro ruim, e quantos.
        let mut bad: Option<(SparrowError, usize)> = None;
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                    "TextureAtlas" => {
                        atlas.image_path = attr_map(&e).ok().and_then(|mut m| m.remove("imagePath"));
                    }
                    "SubTexture" => match attr_map(&e).and_then(|a| Self::parse_frame(&a)) {
                        Ok(f) => atlas.frames.push(f),
                        Err(e) => bad = Some(bad.map_or((e, 1), |(first, n)| (first, n + 1))),
                    },
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Ok(_) => {}
                // Daqui em diante não dá para ler; os quadros de antes valem.
                Err(e) => {
                    bad.get_or_insert((SparrowError::Xml(e.to_string()), 1));
                    break;
                }
            }
        }
        if atlas.frames.is_empty() {
            return Err(bad.map_or(SparrowError::NoFrames, |b| b.0));
        }
        let sheet = atlas.image_path.as_deref().unwrap_or("folha sem nome");
        if loose > 0 {
            crate::song::warn_once(format!("[sparrow] WARN: {sheet}: {loose} `&` solto(s) no XML, lido(s) como `&amp;`"));
        }
        if let Some((e, n)) = bad {
            crate::song::warn_once(format!("[sparrow] WARN: {sheet}: {n} quadro(s) ignorado(s): {e}"));
        }
        Ok(atlas)
    }

    fn parse_frame(attrs: &HashMap<String, String>) -> Result<SparrowFrame, SparrowError> {
        let name = attrs.get("name").ok_or(SparrowError::MissingAttr { attr: "name" })?.clone();
        let num = |attr: &'static str| -> Result<Option<f32>, SparrowError> {
            match attrs.get(attr) {
                None => Ok(None),
                Some(v) => v.trim().parse::<f32>().map(Some).map_err(|_| SparrowError::BadNumber {
                    name: name.clone(),
                    attr,
                    value: v.clone(),
                }),
            }
        };
        let req = |attr: &'static str| num(attr)?.ok_or(SparrowError::MissingAttr { attr });
        let (x, y, width, height) = (req("x")?, req("y")?, req("width")?, req("height")?);
        let rotated = attrs.get("rotated").is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let (dw, dh) = if rotated { (height, width) } else { (width, height) };
        Ok(SparrowFrame {
            x,
            y,
            width,
            height,
            frame_x: num("frameX")?.unwrap_or(0.0),
            frame_y: num("frameY")?.unwrap_or(0.0),
            frame_width: num("frameWidth")?.filter(|w| *w > 0.0).unwrap_or(dw),
            frame_height: num("frameHeight")?.filter(|h| *h > 0.0).unwrap_or(dh),
            rotated,
            name,
        })
    }

    /// Índices dos quadros que começam com `prefix`, ordenados pelo número
    /// final (como `addByPrefix` do Flixel).
    pub fn frames_with_prefix(&self, prefix: &str) -> Vec<usize> {
        let mut found: Vec<(u32, usize)> = self
            .frames
            .iter()
            .enumerate()
            .filter(|(_, f)| f.name.starts_with(prefix))
            .map(|(i, f)| (split_frame_name(&f.name).1.unwrap_or(0), i))
            .collect();
        found.sort_by_key(|&(n, i)| (n, i));
        found.into_iter().map(|(_, i)| i).collect()
    }

    /// Quadros de `prefix` escolhidos por número (como `addByIndices`).
    /// Índices sem quadro com aquele número caem na posição da lista.
    pub fn frames_by_indices(&self, prefix: &str, indices: &[u32]) -> Vec<usize> {
        let all = self.frames_with_prefix(prefix);
        indices
            .iter()
            .filter_map(|&want| {
                all.iter()
                    .copied()
                    .find(|&i| split_frame_name(&self.frames[i].name).1 == Some(want))
                    .or_else(|| all.get(want as usize).copied())
            })
            .collect()
    }

    /// Nomes de animação (prefixos sem o número), na ordem do arquivo.
    pub fn animation_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for f in &self.frames {
            let p = split_frame_name(&f.name).0;
            if !names.iter().any(|n| n == p) {
                names.push(p.to_string());
            }
        }
        names
    }

    /// Primeiro candidato que existe no atlas (comparando sem diferenciar
    /// maiúsculas, espaços e `_`). Retorna o prefixo real do XML.
    pub fn resolve_prefix(&self, candidates: &[&str]) -> Option<String> {
        let norm = |s: &str| s.to_lowercase().replace(['_', ' '], "");
        let names = self.animation_names();
        candidates.iter().find_map(|c| {
            let c = norm(c);
            names.iter().find(|n| norm(n) == c).cloned()
        })
    }
}

#[derive(Debug, Clone)]
pub struct Animation {
    pub frames: Vec<usize>,
    pub fps: f32,
    pub looped: bool,
}

/// Estado de reprodução de animações sobre um atlas (sem textura: puro).
#[derive(Debug, Clone, Default)]
pub struct AnimationPlayer {
    anims: HashMap<String, Animation>,
    current: Option<String>,
    cursor: usize,
    timer: f32,
    finished: bool,
}

impl AnimationPlayer {
    pub fn add(&mut self, name: &str, anim: Animation) -> bool {
        if anim.frames.is_empty() {
            return false;
        }
        self.anims.insert(name.to_string(), anim);
        true
    }

    pub fn has(&self, name: &str) -> bool {
        self.anims.contains_key(name)
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// Quadro do atlas em que `name` começa.
    pub fn frame_of(&self, name: &str) -> Option<usize> {
        self.anims.get(name)?.frames.first().copied()
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Toca `name`. Sem `force`, não reinicia a mesma animação em andamento.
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
            if self.cursor + 1 < anim.frames.len() {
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

    /// Põe `name` no quadro que ela mostraria `seconds` depois de começar no quadro `first`. Só depende dos argumentos: o
    /// mesmo instante dá sempre o mesmo quadro.
    pub fn seek(&mut self, name: &str, seconds: f32, first: u32) -> bool {
        if self.current.as_deref() != Some(name) && !self.play(name, true) {
            return false;
        }
        let Some(anim) = self.anims.get(name) else { return false };
        let at = first as usize + (seconds.max(0.0) * anim.fps.max(0.0)) as usize;
        let len = anim.frames.len();
        self.cursor = if anim.looped { at % len } else { at.min(len - 1) };
        self.finished = !anim.looped && at >= len;
        self.timer = 0.0;
        true
    }

    /// Segundos que `name` dura.
    pub fn length_of(&self, name: &str) -> Option<f32> {
        self.anims.get(name).filter(|a| a.fps > 0.0).map(|a| a.frames.len() as f32 / a.fps)
    }

    /// Quadro do atlas que `name` mostra `seconds` depois de começar, sem mexer no que está tocando.
    pub fn frame_at(&self, name: &str, seconds: f32) -> Option<usize> {
        let a = self.anims.get(name)?;
        let at = (seconds.max(0.0) * a.fps.max(0.0)) as usize;
        a.frames.get(if a.looped { at % a.frames.len() } else { at.min(a.frames.len() - 1) }).copied()
    }

    /// Pula para um quadro da animação atual: um laço dá a volta, as outras param no último.
    pub fn go_to(&mut self, frame: usize) {
        let Some(anim) = self.current.as_ref().and_then(|n| self.anims.get(n)) else { return };
        let len = anim.frames.len();
        self.cursor = if anim.looped { frame % len } else { frame.min(len - 1) };
    }

    /// Quantos quadros a animação atual tem. 0 = nenhuma.
    pub fn current_len(&self) -> usize {
        self.current.as_ref().and_then(|n| self.anims.get(n)).map_or(0, |a| a.frames.len())
    }

    /// Posição na sequência de quadros da animação atual.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Índice do quadro atual no atlas (quadro 0 sem animação ativa).
    pub fn frame_index(&self) -> usize {
        self.current
            .as_ref()
            .and_then(|n| self.anims.get(n))
            .and_then(|a| a.frames.get(self.cursor).copied())
            .unwrap_or(0)
    }
}

/// Atlas + textura + animações (clonar compartilha a mesma textura).
#[derive(Clone)]
pub struct AnimatedSprite {
    pub atlas: SparrowAtlas,
    pub texture: Texture2D,
    pub player: AnimationPlayer,
}

impl AnimatedSprite {
    /// Carrega `png` + `xml`. Precisa da janela do macroquad já aberta.
    pub fn load(png: &Path, xml: &Path) -> Result<Self, SparrowError> {
        let atlas = SparrowAtlas::from_file(xml)?;
        let texture = load_texture_file(png)?;
        Ok(Self { atlas, texture, player: AnimationPlayer::default() })
    }

    pub fn add_by_prefix(&mut self, name: &str, prefix: &str, fps: f32, looped: bool) -> bool {
        let frames = self.atlas.frames_with_prefix(prefix);
        self.player.add(name, Animation { frames, fps, looped })
    }

    pub fn add_by_indices(&mut self, name: &str, prefix: &str, indices: &[u32], fps: f32, looped: bool) -> bool {
        let frames = self.atlas.frames_by_indices(prefix, indices);
        self.player.add(name, Animation { frames, fps, looped })
    }

    /// Adiciona usando o primeiro prefixo candidato que existir no XML.
    pub fn add_first_prefix(&mut self, name: &str, candidates: &[&str], fps: f32, looped: bool) -> bool {
        match self.atlas.resolve_prefix(candidates) {
            Some(prefix) => self.add_by_prefix(name, &prefix, fps, looped),
            None => false,
        }
    }

    pub fn play(&mut self, name: &str, force: bool) -> bool {
        self.player.play(name, force)
    }

    pub fn update(&mut self, dt: f32) {
        self.player.update(dt);
    }

    /// Quadro atual. Um atlas vazio (só possível montando à mão, o parser
    /// recusa) devolve um quadro zerado em vez de entrar em pânico.
    pub fn frame(&self) -> &SparrowFrame {
        self.atlas.frame_clamped(self.player.frame_index()).unwrap_or(&EMPTY_FRAME)
    }

    /// Tamanho do quadro lógico atual já com escala.
    pub fn size(&self, scale: f32) -> Vec2 {
        self.frame().logical_size() * scale
    }

    /// Desenha com o canto superior esquerdo do quadro lógico em `pos`.
    pub fn draw(&self, pos: Vec2, scale: f32, color: Color) {
        self.draw_ex(pos, scale, color, false);
    }

    /// Como [`draw`](Self::draw), espelhando horizontalmente dentro do quadro
    /// lógico quando `flip_x` (como `flipX` do Flixel).
    pub fn draw_ex(&self, pos: Vec2, scale: f32, color: Color, flip_x: bool) {
        self.draw_frame_ex(self.player.frame_index(), pos, scale, color, flip_x);
    }

    /// Desenha um quadro qualquer do atlas (ex.: letras do Alphabet).
    pub fn draw_frame_ex(&self, index: usize, pos: Vec2, scale: f32, color: Color, flip_x: bool) {
        let Some(f) = self.atlas.frame_clamped(index) else { return };
        let (p, params) = frame_draw(f, pos, scale, flip_x);
        draw_texture_ex(&self.texture, p.x, p.y, color, crate::gfx::mq::to_mq_params(&params));
    }

    /// Desenha com o centro do quadro lógico em `center`.
    pub fn draw_centered(&self, center: Vec2, scale: f32, color: Color) {
        self.draw(center - self.size(scale) / 2.0, scale, color);
    }
}

/// Onde e como desenhar o quadro `f` com o canto do quadro lógico em `pos` (a conta do `draw_frame_ex`,
/// compartilhada por [`AnimatedSprite`] e [`Sprite2D`]): canto do retângulo exibido + parâmetros de
/// `draw_texture_ex`.
pub fn frame_draw(f: &SparrowFrame, pos: Vec2, scale: f32, flip_x: bool) -> (Vec2, SpriteParams) {
    frame_draw_xy(f, pos, Vec2::splat(scale), flip_x)
}

/// [`frame_draw`] com escala por eixo (`scale.set(x, y)` do Flixel), nos eixos da **tela**: num quadro
/// `rotated` o `x` da tela é o `y` do recorte guardado.
pub fn frame_draw_xy(f: &SparrowFrame, pos: Vec2, scale: Vec2, flip_x: bool) -> (Vec2, SpriteParams) {
    let src = Some([f.x, f.y, f.width, f.height]);
    let shown = f.display_size();
    let mut inner = vec2(-f.frame_x, -f.frame_y);
    if flip_x {
        inner.x = f.frame_width - inner.x - shown.x;
    }
    let top_left = pos + inner * scale;
    if f.rotated {
        // Guardado girado 90° horário no atlas: gira -90° em torno do centro.
        // Espelhar depois de girar equivale a espelhar no eixo y antes.
        let center = top_left + shown * scale / 2.0;
        let raw = vec2(f.width * scale.y, f.height * scale.x);
        let p = center - raw / 2.0;
        let params = SpriteParams {
            src,
            dest_size: Some([raw.x, raw.y]),
            rotation: -std::f32::consts::FRAC_PI_2,
            flip_y: flip_x,
            ..Default::default()
        };
        (p, params)
    } else {
        let params = SpriteParams { src, dest_size: Some([f.width * scale.x, f.height * scale.y]), flip_x, ..Default::default() };
        (top_left, params)
    }
}

/// Atlas Sparrow + textura do contrato [`crate::gfx`] + animações (clonar compartilha a textura).
/// Mesma API de animação do [`AnimatedSprite`]; o desenho vai para uma [`RenderList`].
#[derive(Clone)]
pub struct Sprite2D {
    pub atlas: SparrowAtlas,
    pub tex: Tex,
    pub player: AnimationPlayer,
}

impl Sprite2D {
    pub fn new(atlas: SparrowAtlas, tex: Tex) -> Self {
        Self { atlas, tex, player: AnimationPlayer::default() }
    }

    pub fn add_by_prefix(&mut self, name: &str, prefix: &str, fps: f32, looped: bool) -> bool {
        let frames = self.atlas.frames_with_prefix(prefix);
        self.player.add(name, Animation { frames, fps, looped })
    }

    pub fn add_by_indices(&mut self, name: &str, prefix: &str, indices: &[u32], fps: f32, looped: bool) -> bool {
        let frames = self.atlas.frames_by_indices(prefix, indices);
        self.player.add(name, Animation { frames, fps, looped })
    }

    pub fn add_first_prefix(&mut self, name: &str, candidates: &[&str], fps: f32, looped: bool) -> bool {
        match self.atlas.resolve_prefix(candidates) {
            Some(prefix) => self.add_by_prefix(name, &prefix, fps, looped),
            None => false,
        }
    }

    pub fn play(&mut self, name: &str, force: bool) -> bool {
        self.player.play(name, force)
    }

    pub fn update(&mut self, dt: f32) {
        self.player.update(dt);
    }

    pub fn frame(&self) -> &SparrowFrame {
        self.atlas.frame_clamped(self.player.frame_index()).unwrap_or(&EMPTY_FRAME)
    }

    pub fn size(&self, scale: f32) -> Vec2 {
        self.frame().logical_size() * scale
    }

    pub fn draw(&self, out: &mut RenderList, pos: Vec2, scale: f32, color: u32) {
        self.draw_ex(out, pos, scale, color, false);
    }

    pub fn draw_ex(&self, out: &mut RenderList, pos: Vec2, scale: f32, color: u32, flip_x: bool) {
        self.draw_frame(out, self.player.frame_index(), pos, scale, color, flip_x);
    }

    /// [`draw_ex`](Self::draw_ex) com escala por eixo e modo de mistura (props de stage).
    pub fn draw_blend(&self, out: &mut RenderList, pos: Vec2, scale: Vec2, color: u32, flip_x: bool, blend: Blend) {
        self.frame_blend(out, self.player.frame_index(), pos, scale, color, flip_x, blend);
    }

    /// Quadro qualquer do atlas, com o canto do quadro lógico em `pos`.
    pub fn draw_frame(&self, out: &mut RenderList, index: usize, pos: Vec2, scale: f32, color: u32, flip_x: bool) {
        self.frame_blend(out, index, pos, Vec2::splat(scale), color, flip_x, Blend::Alpha);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn frame_blend(&self, out: &mut RenderList, index: usize, pos: Vec2, scale: Vec2, color: u32, flip_x: bool, blend: Blend) {
        let Some(f) = self.atlas.frame_clamped(index) else { return };
        let (p, params) = frame_draw_xy(f, pos, scale, flip_x);
        out.sprite(self.tex, p.x, p.y, color, &params, blend);
    }

    pub fn draw_centered(&self, out: &mut RenderList, center: Vec2, scale: f32, color: u32) {
        self.draw(out, center - self.size(scale) / 2.0, scale, color);
    }
}

/// Lê uma imagem para o `store` do contrato (filtro linear). Erro vira [`SparrowError::Image`].
pub fn load_tex(store: &mut dyn TextureStore, path: &Path) -> Result<Tex, SparrowError> {
    load_tex_filter(store, path, Filter::Linear)
}

/// Filtro de uma imagem: `isPixel` do v0.8 / `no_antialiasing` da Psych = vizinho mais próximo.
pub fn pixel_filter(pixel: bool) -> Filter {
    if pixel { Filter::Nearest } else { Filter::Linear }
}

/// [`load_tex`] com o filtro pedido.
pub fn load_tex_filter(store: &mut dyn TextureStore, path: &Path, filter: Filter) -> Result<Tex, SparrowError> {
    store
        .load_image(path, filter)
        .map_err(|e| SparrowError::Image { path: path.to_path_buf(), msg: e.to_string() })
}

/// Como [`try_load_sparrow`], para o contrato: `None` sem barulho se faltar arquivo, log se estiver ruim.
pub fn try_load_sparrow_2d(store: &mut dyn TextureStore, png: Option<PathBuf>, xml: Option<PathBuf>) -> Option<Sprite2D> {
    try_load_sheet_2d(store, png, xml, Filter::Linear)
}

/// [`try_load_sparrow_2d`] com o filtro pedido; `xml` também pode ser o `.txt` do formato packer.
pub fn try_load_sheet_2d(
    store: &mut dyn TextureStore,
    png: Option<PathBuf>,
    xml: Option<PathBuf>,
    filter: Filter,
) -> Option<Sprite2D> {
    let xml = xml?;
    let png = png.or_else(|| {
        let image = SparrowAtlas::from_file(&xml).ok()?.image_path?;
        Some(xml.parent()?.join(image)).filter(|p| p.exists())
    })?;
    let loaded = SparrowAtlas::from_file(&xml).and_then(|atlas| Ok(Sprite2D::new(atlas, load_tex_filter(store, &png, filter)?)));
    match loaded {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[sparrow] {}: {e}", xml.display());
            None
        }
    }
}

/// Lê uma imagem do disco para `Texture2D` (filtro linear). Precisa da janela.
pub fn load_texture_file(path: &Path) -> Result<Texture2D, SparrowError> {
    let image = crate::preload::image(path).map_err(|msg| SparrowError::Image { path: path.to_path_buf(), msg })?;
    let texture = Texture2D::from_image(&image);
    texture.set_filter(FilterMode::Linear);
    Ok(texture)
}

/// Carrega `<base>.png` + `<base>.xml`. Se o `.png` não existir com o mesmo
/// nome, tenta o `imagePath` do XML. Retorna `None` sem barulho quando os
/// arquivos não existem e registra no stderr quando existem mas estão ruins.
pub fn try_load_sparrow(png: Option<PathBuf>, xml: Option<PathBuf>) -> Option<AnimatedSprite> {
    let xml = xml?;
    let png = png.or_else(|| {
        let image = SparrowAtlas::from_file(&xml).ok()?.image_path?;
        Some(xml.parent()?.join(image)).filter(|p| p.exists())
    })?;
    match AnimatedSprite::load(&png, &xml) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[sparrow] {}: {e}", xml.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packer_text_becomes_frames() {
        let a = SparrowAtlas::parse_packer("\u{feff}idle spirit_0 = 0 1028 128 64\r\nidle spirit_1 = 5 6 7 8\n\nlixo\n").unwrap();
        assert_eq!(a.frames.len(), 2);
        assert_eq!((a.frames[0].name.as_str(), a.frames[0].y, a.frames[0].logical_size()), ("idle spirit_0", 1028.0, vec2(128.0, 64.0)));
        assert_eq!(a.frames_with_prefix("idle spirit_"), [0, 1]);
        assert!(matches!(SparrowAtlas::parse_packer(""), Err(SparrowError::NoFrames)));
        assert!(matches!(SparrowAtlas::parse_packer("a = 1 2 x 4"), Err(SparrowError::BadNumber { .. })));
        assert!(matches!(SparrowAtlas::parse_packer("a = 1 2"), Err(SparrowError::MissingAttr { .. })));
    }

    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<TextureAtlas imagePath="logoBumpin.png">
  <!-- comentário -->
  <SubTexture name="logo bumpin0001" x="10" y="0" width="100" height="50" frameX="-2" frameY="-3" frameWidth="104" frameHeight="56"/>
  <SubTexture name="logo bumpin0000" x="0" y="0" width="10" height="50"/>
  <SubTexture name="gfDance0002" x="0" y="60" width="20" height="40" rotated="true"/>
  <SubTexture name="gfDance0000" x="20" y="60" width="20" height="40"/>
  <SubTexture name="gfDance0001.png" x="40" y="60" width="20" height="40"/>
</TextureAtlas>"#;

    #[test]
    fn parses_subtextures_and_offsets() {
        let atlas = SparrowAtlas::parse(XML).unwrap();
        assert_eq!(atlas.image_path.as_deref(), Some("logoBumpin.png"));
        assert_eq!(atlas.frames.len(), 5);
        let f = &atlas.frames[0];
        assert_eq!(f.name, "logo bumpin0001");
        assert_eq!((f.x, f.width, f.frame_x, f.frame_y), (10.0, 100.0, -2.0, -3.0));
        assert_eq!(f.logical_size(), vec2(104.0, 56.0));
        // Sem frameWidth: quadro lógico = recorte.
        assert_eq!(atlas.frames[1].logical_size(), vec2(10.0, 50.0));
        // Rotacionado: tamanho na tela invertido.
        assert!(atlas.frames[2].rotated);
        assert_eq!(atlas.frames[2].logical_size(), vec2(40.0, 20.0));
    }

    #[test]
    fn prefix_frames_sorted_by_number() {
        let atlas = SparrowAtlas::parse(XML).unwrap();
        assert_eq!(atlas.frames_with_prefix("logo bumpin"), vec![1, 0]);
        assert_eq!(atlas.frames_with_prefix("gfDance"), vec![3, 4, 2]);
        assert_eq!(atlas.frames_by_indices("gfDance", &[2, 0]), vec![2, 3]);
        assert_eq!(atlas.animation_names(), vec!["logo bumpin", "gfDance"]);
        assert_eq!(atlas.resolve_prefix(&["nada", "LOGO_BUMPIN"]).as_deref(), Some("logo bumpin"));
    }

    #[test]
    fn split_names() {
        assert_eq!(split_frame_name("idle0012"), ("idle", Some(12)));
        assert_eq!(split_frame_name("story mode basic0003.png"), ("story mode basic", Some(3)));
        assert_eq!(split_frame_name("static"), ("static", None));
    }

    #[test]
    fn sprite2d_geometry_matches_frame_draw_rotated_and_trimmed() {
        use crate::gfx::{RenderCmd, TexId};
        let atlas = SparrowAtlas::parse(XML).unwrap();
        let tex = Tex { id: TexId(5), w: 200.0, h: 200.0 };
        let mut sp = Sprite2D::new(atlas, tex);
        assert!(sp.add_by_prefix("logo", "logo bumpin", 24.0, false));
        sp.play("logo", true);
        let mut out = RenderList::default();
        // Quadro 0 do atlas = "logo bumpin0001" (frameX -2, frameY -3).
        sp.draw_frame(&mut out, 0, vec2(10.0, 20.0), 2.0, 0xFFFF_FFFF, false);
        let RenderCmd::Quad { pos, uv, .. } = out.cmds()[0] else { panic!("quad") };
        // `inner = (2, 3)` * 2 -> canto em (14, 26), 100x50 * 2.
        assert_eq!(pos[0], [14.0, 26.0]);
        assert_eq!(pos[2], [214.0, 126.0]);
        assert_eq!(uv[0], [10.0, 0.0]);
        // Rotacionado (gfDance0002): vira -90° em torno do centro do quadro exibido.
        let f = &sp.atlas.frames[2];
        let (p, params) = frame_draw(f, Vec2::ZERO, 1.0, false);
        assert_eq!(params.rotation, -std::f32::consts::FRAC_PI_2);
        assert_eq!(params.dest_size, Some([20.0, 40.0]));
        // Centro do exibido (40x20) = (20, 10); recorte cru 20x40 centrado ali.
        assert_eq!(p, vec2(10.0, -10.0));
        out.begin(crate::gfx::LOGICAL_HD);
        sp.draw_frame(&mut out, 2, Vec2::ZERO, 1.0, 0xFFFF_FFFF, false);
        let RenderCmd::Quad { pos, .. } = out.cmds()[0] else { panic!("quad") };
        // Depois de girar, o quadro ocupa (0,0)-(40,20), como o recorte desrotacionado.
        let (minx, maxx) = pos.iter().fold((f32::MAX, f32::MIN), |(a, b), q| (a.min(q[0]), b.max(q[0])));
        let (miny, maxy) = pos.iter().fold((f32::MAX, f32::MIN), |(a, b), q| (a.min(q[1]), b.max(q[1])));
        assert!((minx - 0.0).abs() < 1e-3 && (maxx - 40.0).abs() < 1e-3, "{pos:?}");
        assert!((miny - 0.0).abs() < 1e-3 && (maxy - 20.0).abs() < 1e-3, "{pos:?}");
    }

    #[test]
    fn per_axis_scale_follows_screen_axes_in_rotated_and_trimmed_frames() {
        let atlas = SparrowAtlas::parse(XML).unwrap();
        let sp = Sprite2D::new(atlas, Tex { id: crate::gfx::TexId(5), w: 200.0, h: 200.0 });
        let bounds = |index: usize| {
            let mut out = RenderList::default();
            sp.frame_blend(&mut out, index, vec2(10.0, 20.0), vec2(0.5, 3.0), 0xFFFF_FFFF, false, Blend::Alpha);
            let crate::gfx::RenderCmd::Quad { pos, .. } = out.cmds()[0] else { panic!("quad") };
            pos.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, p| {
                [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]
            })
        };
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
        // Recorte 100x50 com deslocamento (2, 3): o deslocamento também escala por eixo.
        assert!(near(bounds(0), [11.0, 29.0, 61.0, 179.0]), "{:?}", bounds(0));
        // Guardado girado (20x40 no atlas, 40x20 na tela): 40·0.5 por 20·3.
        assert!(near(bounds(2), [10.0, 20.0, 30.0, 80.0]), "{:?}", bounds(2));
    }

    #[test]
    fn rejects_bad_atlas() {
        assert!(matches!(SparrowAtlas::parse("<TextureAtlas/>"), Err(SparrowError::NoFrames)));
        assert!(matches!(
            SparrowAtlas::parse(r#"<TextureAtlas><SubTexture name="a" x="0" y="0" width="1"/></TextureAtlas>"#),
            Err(SparrowError::MissingAttr { attr: "height" })
        ));
        assert!(matches!(
            SparrowAtlas::parse(r#"<TextureAtlas><SubTexture name="a" x="z" y="0" width="1" height="1"/></TextureAtlas>"#),
            Err(SparrowError::BadNumber { .. })
        ));
    }

    #[test]
    fn animation_player_loops_and_stops() {
        let mut p = AnimationPlayer::default();
        assert!(p.add("loop", Animation { frames: vec![5, 6, 7], fps: 10.0, looped: true }));
        assert!(p.add("once", Animation { frames: vec![1, 2], fps: 10.0, looped: false }));
        assert!(!p.add("vazia", Animation { frames: vec![], fps: 10.0, looped: false }));
        assert_eq!(p.frame_index(), 0);
        p.play("loop", false);
        p.update(0.25); // 2 quadros
        assert_eq!(p.frame_index(), 7);
        p.update(0.1);
        assert_eq!(p.frame_index(), 5);
        p.play("once", false);
        p.update(1.0);
        assert!(p.is_finished());
        assert_eq!(p.frame_index(), 2);
        assert!(!p.play("inexistente", true));
    }

    #[test]
    fn a_loose_ampersand_is_a_character_of_the_name() {
        let a = SparrowAtlas::parse(
            r##"<TextureAtlas><SubTexture name="bold &0000" x="0" y="0" width="1" height="1"/><SubTexture name="a &amp; b &#33; &#x21; &é" x="0" y="0" width="1" height="1"/>
               <SubTexture name="fim &" x="0" y="0" width="1" height="1"/></TextureAtlas>"##,
        )
        .expect("a folha inteira");
        assert_eq!(a.frames.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["bold &0000", "a & b ! ! &é", "fim &"]);
    }

    #[test]
    fn a_bad_frame_or_a_cut_file_keeps_the_good_frames() {
        let a = SparrowAtlas::parse(
            r#"<TextureAtlas><SubTexture name="a0" x="0" y="0" width="1" height="1"/><SubTexture name="a1" x="z" y="0" width="1" height="1"/>
               <SubTexture name="a2" x="0" y="0" width="1" height="1"/><SubTexture name="a3" x="#,
        )
        .expect("dois quadros bons");
        assert_eq!(a.frames.len(), 2);
    }
}
