//! O que uma cena põe na tela: imagens, folhas, atlas do Animate, retângulos e textos que se escrevem sozinhos.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use macroquad::prelude::{vec2, Vec2};

use super::eval::V;
use crate::animate::{Affine, AnimateAtlas, AnimateSprite2D, AtlasAnim};
use crate::assets;
use crate::gfx::{Align, Blend, FontId, RenderList, SpriteParams, Tex, TexId, TextMetrics};
use crate::sparrow::{SparrowAtlas, Sprite2D};

pub(super) const W: f32 = 1280.0;
pub(super) const H: f32 = 720.0;
/// Margem que o Flash dá ao texto dentro da caixa.
const GUTTER: f32 = 2.0;
const NO_TEX: Tex = Tex { id: TexId(u32::MAX), w: 1.0, h: 1.0 };

/// Câmera em que um sprite é desenhado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cam {
    World,
    Hud,
    /// Por cima do HUD.
    Cutscene,
}

pub(super) enum Gfx {
    None,
    Image { path: PathBuf, tex: Option<Tex> },
    Solid,
    Sheet { sprite: Box<Sprite2D>, path: PathBuf, ready: bool },
    Atlas { sprite: Box<AnimateSprite2D>, paths: Vec<PathBuf>, ready: bool },
    Text(Box<TextBox>),
    /// Texto com as letras numa imagem (`FlxBitmapText`).
    Bitmap(Box<BitmapText>),
    /// Outros sprites, que andam com ele.
    Group(Vec<usize>),
}

/// Um arquivo dos assets, também nas bibliotecas das semanas.
pub(super) fn find(rel: &str) -> Option<PathBuf> {
    let safe = !rel.contains("..") && !rel.starts_with('/') && !rel.contains(['\\', ':']);
    let rel = rel.replace("//", "/");
    safe.then(|| crate::dialogue::find(&rel)).flatten()
}

impl Gfx {
    /// `name` em `images/`: a folha Sparrow, se ela tem um XML.
    pub fn sheet(name: &str) -> Option<Self> {
        let (path, xml) = (find(&format!("images/{name}.png"))?, find(&format!("images/{name}.xml"))?);
        let atlas = SparrowAtlas::from_file(&xml).map_err(|e| eprintln!("[cena] {}: {e}", xml.display())).ok()?;
        Some(Self::Sheet { sprite: Box::new(Sprite2D::new(atlas, NO_TEX)), path, ready: false })
    }

    pub fn atlas(name: &str) -> Option<Self> {
        let dir = find(&format!("images/{name}/Animation.json"))?.parent()?.to_path_buf();
        let (atlas, paths) = AnimateAtlas::from_dir(&dir).map_err(|e| eprintln!("[cena] {}: {e}", dir.display())).ok()?;
        Some(Self::Atlas { sprite: Box::new(AnimateSprite2D::from_atlas(atlas, Vec::new())), paths, ready: false })
    }

    pub fn image(name: &str) -> Option<(Self, [f32; 2])> {
        let path = assets::find_image(name).or_else(|| find(&format!("images/{name}.png")))?;
        let size = crate::stage_setup::image_size(&path)?;
        Some((Self::Image { path, tex: None }, size))
    }

    /// Tamanho de um quadro, sem escala: o que o Flixel chama de `frameWidth`/`frameHeight`.
    pub fn frame_size(&self) -> Option<[f32; 2]> {
        match self {
            Self::Sheet { sprite, .. } => sprite.atlas.frame_clamped(0).map(|f| f.logical_size().into()),
            Self::Atlas { sprite, .. } => sprite.atlas.whole_bounds().map(|(a, b)| (b - a).into()),
            _ => None,
        }
    }

    /// As imagens de que ele precisa e ainda não tem.
    pub fn missing(&self) -> &[PathBuf] {
        match self {
            Self::Image { path, tex: None } | Self::Sheet { path, ready: false, .. } => std::slice::from_ref(path),
            Self::Bitmap(b) if b.tex.is_none() => std::slice::from_ref(&b.path),
            Self::Atlas { paths, ready: false, .. } => paths,
            _ => &[],
        }
    }

    /// `get`: a textura de um arquivo, se ele abriu.
    pub fn fill(&mut self, get: &dyn Fn(&Path) -> Option<Tex>) {
        match self {
            Self::Image { path, tex } => *tex = Some(get(path).unwrap_or(NO_TEX)),
            Self::Bitmap(b) => b.tex = Some(get(&b.path).unwrap_or(NO_TEX)),
            Self::Sheet { sprite, path, ready } => (sprite.tex, *ready) = (get(path).unwrap_or(NO_TEX), true),
            Self::Atlas { sprite, paths, ready } => {
                sprite.textures = paths.iter().map(|p| get(p).unwrap_or(NO_TEX)).collect();
                *ready = true;
            }
            _ => {}
        }
    }

    /// Larga as texturas: elas foram devolvidas à placa.
    pub fn empty(&mut self) {
        match self {
            Self::Image { tex, .. } => *tex = None,
            Self::Bitmap(b) => b.tex = None,
            Self::Sheet { sprite, ready, .. } => (sprite.tex, *ready) = (NO_TEX, false),
            Self::Atlas { sprite, ready, .. } => {
                sprite.textures.clear();
                *ready = false;
            }
            _ => {}
        }
    }

    /// `prefix`: começo do nome dos quadros (Sparrow), rótulo ou símbolo (Animate). `None` = a linha do tempo inteira.
    pub fn add_anim(&mut self, name: &str, prefix: Option<&str>, indices: &[u32], fps: f32, looped: bool) -> bool {
        let fps = if fps.is_finite() && fps > 0.0 { fps } else { 24.0 };
        match self {
            Self::Sheet { sprite, .. } if indices.is_empty() => sprite.add_by_prefix(name, prefix.unwrap_or(""), fps, looped),
            Self::Sheet { sprite, .. } => sprite.add_by_indices(name, prefix.unwrap_or(""), indices, fps, looped),
            Self::Atlas { sprite, .. } => match prefix {
                Some(p) => sprite.add(name, p, indices, fps, looped),
                None => {
                    let source = sprite.atlas.main_source();
                    sprite.player.add(name, AtlasAnim { source, indices: indices.to_vec(), fps, looped });
                    true
                }
            },
            _ => false,
        }
    }

    pub fn has(&self, name: &str) -> bool {
        match self {
            Self::Sheet { sprite, .. } => sprite.player.has(name),
            Self::Atlas { sprite, .. } => sprite.player.anims.contains_key(name),
            _ => false,
        }
    }

    /// Toca `name`. Num atlas, um rótulo que ninguém registrou também vale, sem diferenciar maiúsculas.
    pub fn play(&mut self, name: &str, force: bool) -> bool {
        match self {
            Self::Sheet { sprite, .. } => sprite.play(name, force),
            Self::Atlas { sprite, .. } => {
                if sprite.play(name, force) {
                    return true;
                }
                let close = sprite.player.anims.keys().find(|k| k.eq_ignore_ascii_case(name)).cloned();
                close.is_some_and(|n| sprite.play(&n, force)) || sprite.add(name, name, &[], 0.0, false) && sprite.play(name, true)
            }
            _ => false,
        }
    }

    pub fn current(&self) -> Option<&str> {
        match self {
            Self::Sheet { sprite, .. } => sprite.player.current(),
            Self::Atlas { sprite, .. } => sprite.player.current_name(),
            _ => None,
        }
    }

    pub fn finished(&self) -> bool {
        match self {
            Self::Sheet { sprite, .. } => sprite.player.is_finished(),
            Self::Atlas { sprite, .. } => sprite.is_finished(),
            _ => true,
        }
    }

    pub fn set_looped(&mut self, on: bool) {
        match self {
            Self::Sheet { sprite, .. } => sprite.player.set_looped(on),
            Self::Atlas { sprite, .. } => sprite.player.set_looped(on),
            _ => {}
        }
    }

    pub fn update(&mut self, dt: f32) {
        match self {
            Self::Sheet { sprite, .. } => sprite.update(dt),
            Self::Atlas { sprite, .. } => sprite.update(dt),
            _ => {}
        }
    }
}

/// Como desenhar um sprite, já com as contas do Flixel feitas.
pub(super) struct Look {
    /// Canto do quadro na tela ou no mundo, com a escala.
    pub at: Vec2,
    pub scale: Vec2,
    pub flip_x: bool,
    pub angle: f32,
    /// RGBA.
    pub color: u32,
    pub blend: Blend,
    /// Tamanho de um quadro, sem escala.
    pub size: [f32; 2],
    /// Pedaço que aparece: `x, y, largura, altura`, em pixels da imagem.
    pub clip: Option<[f32; 4]>,
}

impl Gfx {
    pub fn draw(&self, out: &mut RenderList, l: &Look) {
        let start = out.len();
        let size = Vec2::from(l.size) * l.scale;
        match self {
            Self::None | Self::Group(_) => return,
            Self::Image { tex: Some(t), .. } if t.id != NO_TEX.id => {
                let mut p = SpriteParams { dest_size: Some(size.into()), flip_x: l.flip_x, ..Default::default() };
                let mut at = l.at;
                if let Some([x, y, w, h]) = l.clip {
                    let (a, b) = (vec2(x, y).max(Vec2::ZERO), (vec2(x, y) + vec2(w, h)).min(l.size.into()));
                    let cut = b - a;
                    if cut.x <= 0.0 || cut.y <= 0.0 {
                        return;
                    }
                    p.src = Some([a.x, a.y, cut.x, cut.y]);
                    p.dest_size = Some((cut * l.scale).into());
                    at += a * l.scale;
                }
                out.sprite(*t, at.x, at.y, l.color, &p, l.blend);
            }
            Self::Solid => {
                let (mut a, mut b) = (l.at, l.at + size);
                if let Some([x, y, w, h]) = l.clip {
                    (a, b) = (a + (vec2(x, y) * l.scale).max(Vec2::ZERO), b.min(l.at + (vec2(x, y) + vec2(w, h)) * l.scale));
                }
                if b.x > a.x && b.y > a.y {
                    out.quad(TexId::WHITE, [a.into(), [b.x, a.y], b.into(), [a.x, b.y]], [[0.0; 2]; 4], [l.color; 4], l.blend);
                }
            }
            Self::Sheet { sprite, ready: true, .. } if sprite.tex.id != NO_TEX.id => sprite.draw_blend(out, l.at, l.scale, l.color, l.flip_x, l.blend),
            Self::Atlas { sprite, ready: true, .. } if sprite.textures.iter().all(|t| t.id != NO_TEX.id) => {
                let Some((min, max)) = sprite.player.current_name().and_then(|n| sprite.timeline_box(n)) else { return };
                let (sx, x) = if l.flip_x { (-l.scale.x, l.at.x + max.x * l.scale.x) } else { (l.scale.x, l.at.x - min.x * l.scale.x) };
                sprite.draw_blend(out, Affine([sx, 0.0, 0.0, l.scale.y, x, l.at.y - min.y * l.scale.y]), l.color, l.blend);
            }
            Self::Text(t) => t.draw(out, l),
            Self::Bitmap(b) => b.draw(out, l),
            _ => return,
        }
        if l.angle != 0.0 {
            out.rotate_since(start, (l.at + size / 2.0).into(), l.angle.to_radians());
        }
    }
}

/// Alturas de uma fonte, em tamanhos de letra: `[acima da linha de base, linha inteira]`.
pub(super) fn font_heights(path: &Path) -> Option<[f32; 2]> {
    let b = std::fs::read(path).ok()?;
    let u16_at = |i: usize| Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]));
    let i16_at = |i: usize| u16_at(i).map(|v| f32::from(v as i16));
    let table = |tag: &[u8]| {
        (0..usize::from(u16_at(4)?)).map(|i| 12 + i * 16).find(|&i| b.get(i..i + 4) == Some(tag)).and_then(|i| Some(usize::from(u16_at(i + 8)?) << 16 | usize::from(u16_at(i + 10)?)))
    };
    let (hhea, em) = (table(b"hhea")?, f32::from(u16_at(table(b"head")? + 18)?));
    let (up, down, gap) = (i16_at(hhea + 4)?, i16_at(hhea + 6)?, i16_at(hhea + 8)?);
    let line = (up - down + gap.max(0.0)) / em;
    (em > 0.0 && up > 0.0 && (0.3..4.0).contains(&line)).then_some([up / em, line])
}

/// A letra com acento sem ele. As duas têm um caractere só, para o texto não mudar de tamanho enquanto se escreve.
fn plain_letter(c: char) -> char {
    match c {
        'À'..='Å' => 'A',
        'Ç' => 'C',
        'È'..='Ë' => 'E',
        'Ì'..='Ï' => 'I',
        'Ñ' => 'N',
        'Ò'..='Ö' => 'O',
        'Ù'..='Ü' => 'U',
        'Ý' => 'Y',
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    }
}

/// As letras com acento que uma fonte não desenha: as que faltam nela, e as que ela declara mas deixou em branco. Só com a tabela de
/// formato 4, a comum; noutra, nenhuma.
pub(super) fn blank_letters(path: &Path) -> Vec<char> {
    std::fs::read(path).ok().and_then(|b| blank_in(&b)).unwrap_or_default()
}

fn blank_in(b: &[u8]) -> Option<Vec<char>> {
    let u16_at = |i: usize| Some(usize::from(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?])));
    let u32_at = |i: usize| Some(u16_at(i)? << 16 | u16_at(i + 2)?);
    let table = |tag: &[u8]| (0..u16_at(4)?).map(|i| 12 + i * 16).find(|&i| b.get(i..i + 4) == Some(tag)).and_then(|i| u32_at(i + 8));
    let cmap = table(b"cmap")?;
    let map = (0..u16_at(cmap + 2)?).filter_map(|i| Some(cmap + u32_at(cmap + 8 + i * 8)?)).find(|&m| u16_at(m) == Some(4))?;
    let twice = u16_at(map + 6)?;
    let glyph = |c: usize| -> Option<usize> {
        let ends = map + 14;
        let seg = (0..twice / 2).map(|s| s * 2).find(|s| u16_at(ends + s).is_some_and(|e| e >= c))?;
        let starts = ends + twice + 2;
        let (start, delta) = (u16_at(starts + seg)?, u16_at(starts + twice + seg)?);
        if c < start {
            return Some(0);
        }
        let at = starts + 2 * twice + seg;
        let far = u16_at(at)?;
        let g = if far == 0 { c } else { u16_at(at + far + 2 * (c - start))? };
        Some(if g == 0 { 0 } else { (g + delta) & 0xFFFF })
    };
    // Sem `loca` (fontes `.otf`), só dá para saber quem falta.
    let place = table(b"loca").zip(table(b"head").and_then(|h| u16_at(h + 50)));
    let empty = |g: usize| {
        let Some((loca, long)) = place else { return false };
        let at = |g: usize| if long == 0 { u16_at(loca + g * 2) } else { u32_at(loca + g * 4) };
        at(g).is_some() && at(g) == at(g + 1)
    };
    let accents = (0xC0u32..=0xFF).filter_map(char::from_u32).filter(|c| plain_letter(*c) != *c);
    Some(accents.filter(|c| glyph(*c as usize).is_none_or(|g| g == 0 || empty(g))).collect())
}

/// Um texto, com o que já se escreveu dele.
pub(super) struct TextBox {
    pub font: FontId,
    pub heights: [f32; 2],
    /// Letras que a fonte não desenha: saem sem o acento.
    pub blank: Rc<[char]>,
    pub size: f32,
    /// 0 = do tamanho do texto.
    pub width: f32,
    pub align: Align,
    /// RGB. A opacidade é a do sprite.
    pub color: u32,
    pub outline: Option<(u32, f32)>,
    pub prefix: String,
    pub target: String,
    /// Letras de `target` à mostra.
    pub shown: usize,
    /// Segundos por letra e o tempo juntado, enquanto se escreve.
    pub typing: Option<(f32, f32)>,
    /// Para que texto e tamanho as linhas valem, as linhas, e a mais larga.
    lines: ([f32; 2], String, Vec<String>, f32),
}

impl TextBox {
    pub fn new(width: f32, text: &str, size: f32) -> Self {
        Self {
            font: FontId::Vcr,
            heights: [0.9, 1.0],
            blank: Rc::default(),
            size,
            width,
            align: Align::Left,
            color: 0xFFFF_FF00,
            outline: None,
            prefix: String::new(),
            target: text.to_owned(),
            shown: usize::MAX,
            typing: None,
            lines: Default::default(),
        }
    }

    /// O que está à mostra.
    pub fn text(&self) -> String {
        let end = self.target.char_indices().nth(self.shown).map_or(self.target.len(), |c| c.0);
        format!("{}{}", self.prefix, &self.target[..end])
    }

    /// `(uma letra nova apareceu, acabou agora)`.
    pub fn update(&mut self, dt: f32) -> (bool, bool) {
        let Some((delay, timer)) = &mut self.typing else { return (false, false) };
        let total = self.target.chars().count();
        *timer += dt;
        let steps = if *delay > 0.0 { (*timer / *delay) as usize } else { total };
        let before = self.shown.min(total);
        if steps > 0 {
            *timer -= steps as f32 * *delay;
            self.shown = before.saturating_add(steps).min(total);
        }
        let done = self.shown >= total;
        if done {
            self.typing = None;
        }
        (self.shown.min(total) > before, done)
    }

    /// Quebra o texto inteiro, para as palavras não pularem de linha enquanto se escreve.
    pub fn layout(&mut self, m: &dyn TextMetrics) {
        let key = [self.size, self.width];
        let same = self.lines.0 == key && self.lines.1.strip_prefix(self.prefix.as_str()) == Some(self.target.as_str());
        if same {
            return;
        }
        let whole = format!("{}{}", self.prefix, self.target);
        let room = if self.width > 0.0 { self.width - 2.0 * GUTTER } else { f32::MAX };
        let mut lines = Vec::new();
        let drawn: String = whole.chars().map(|c| if self.blank.contains(&c) { plain_letter(c) } else { c }).collect();
        for paragraph in drawn.split('\n') {
            let mut line = String::new();
            for word in paragraph.split_inclusive(' ') {
                if !line.is_empty() && m.measure(self.font, self.size, &format!("{line}{}", word.trim_end())) > room {
                    lines.push(std::mem::take(&mut line));
                }
                line.push_str(word);
            }
            lines.push(line);
        }
        let widest = lines.iter().map(|l| m.measure(self.font, self.size, l.trim_end())).fold(0.0, f32::max);
        self.lines = (key, whole, lines, widest);
    }

    pub fn height(&self) -> f32 {
        self.lines.2.len().max(1) as f32 * self.size * self.heights[1] + 2.0 * GUTTER
    }

    fn draw(&self, out: &mut RenderList, l: &Look) {
        let mut left = self.prefix.chars().count().saturating_add(self.shown);
        let size = self.size * l.scale.y;
        let width = if self.width > 0.0 { self.width } else { self.lines.3 + 2.0 * GUTTER } * l.scale.x;
        let x = l.at.x + match self.align {
            Align::Left => GUTTER,
            Align::Center => width / 2.0,
            Align::Right => width - GUTTER,
        };
        let alpha = l.color & 0xFF;
        for (n, line) in self.lines.2.iter().enumerate() {
            let end = line.char_indices().nth(left).map_or(line.len(), |c| c.0);
            let text = line[..end].trim_end();
            let y = l.at.y + GUTTER + size * (self.heights[0] + n as f32 * self.heights[1]);
            if let Some((c, d)) = self.outline {
                for (dx, dy) in [(-d, -d), (d, -d), (-d, d), (d, d), (0.0, -d), (0.0, d), (-d, 0.0), (d, 0.0)] {
                    out.text(self.font, text, x + dx, y + dy, size, c & 0xFFFF_FF00 | alpha, self.align);
                }
            }
            out.text(self.font, text, x, y, size, self.color & 0xFFFF_FF00 | alpha, self.align);
            left = left.saturating_sub(line.chars().count());
            if left == 0 {
                break;
            }
        }
    }
}

/// Uma letra de uma [`BitmapFont`]: o pedaço da imagem, onde ele cai e quanto a linha anda.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Letter {
    src: [f32; 4],
    offset: [f32; 2],
    advance: f32,
}

/// Fonte no formato AngelCode (`.fnt`, em texto ou XML), ou em grade.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct BitmapFont {
    line: f32,
    letters: HashMap<char, Letter>,
}

impl BitmapFont {
    /// `None` = não há letra nenhuma nela.
    pub fn parse(text: &str) -> Option<Self> {
        let mut font = Self::default();
        // As duas formas têm as mesmas palavras: `char id=65 x=2 ...` e `<char id="65" x="2" .../>`.
        for line in text.split(['\n', '<']).map(str::trim) {
            let Some((tag, rest)) = line.split_once(char::is_whitespace) else { continue };
            let field = |name: &str| {
                rest.match_indices(name).find_map(|(i, _)| {
                    let own = i == 0 || rest[..i].ends_with(char::is_whitespace);
                    let value = rest[i + name.len()..].strip_prefix('=').filter(|_| own)?.trim_start_matches('"');
                    let end = value.find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '.'))).unwrap_or(value.len());
                    value[..end].parse::<f32>().ok().filter(|v| v.is_finite())
                })
            };
            let of = |name: &str| field(name).unwrap_or(0.0);
            match tag {
                "common" => font.line = of("lineHeight"),
                "char" => {
                    let Some(c) = field("id").and_then(|id| char::from_u32(id as u32)) else { continue };
                    font.letters.insert(c, Letter { src: [of("x"), of("y"), of("width"), of("height")], offset: [of("xoffset"), of("yoffset")], advance: of("xadvance") });
                }
                _ => {}
            }
        }
        if font.line <= 0.0 {
            font.line = font.letters.values().map(|l| l.offset[1] + l.src[3]).fold(0.0, f32::max);
        }
        (!font.letters.is_empty()).then_some(font)
    }

    /// `letters` na ordem em que estão numa imagem de `width` de largura, cada uma numa casa de `cell`.
    pub fn grid(letters: &str, cell: [f32; 2], width: f32) -> Option<Self> {
        let cols = if cell[0] > 0.0 { (width / cell[0]).floor() } else { 0.0 };
        if !(cols >= 1.0 && cell[1] > 0.0) {
            return None;
        }
        let place = |i: usize| [i as f32 % cols * cell[0], (i as f32 / cols).floor() * cell[1], cell[0], cell[1]];
        let letters: HashMap<char, Letter> = letters.chars().enumerate().map(|(i, c)| (c, Letter { src: place(i), offset: [0.0; 2], advance: cell[0] })).collect();
        (!letters.is_empty()).then_some(Self { line: cell[1], letters })
    }

    /// A letra, ou a maiúscula ou minúscula dela. Espaço sem desenho anda um terço da linha.
    fn letter(&self, c: char) -> Letter {
        let other = |c: char| self.letters.get(&c).copied();
        let folded = c.to_uppercase().chain(c.to_lowercase()).find_map(other);
        other(c).or(folded).unwrap_or(Letter { advance: if c == ' ' { self.line / 3.0 } else { 0.0 }, ..Default::default() })
    }

    fn width(&self, line: &str, spacing: f32) -> f32 {
        let n = line.chars().count().saturating_sub(1) as f32;
        line.chars().map(|c| self.letter(c).advance).sum::<f32>() + n * spacing
    }
}

/// `FlxBitmapText`.
pub(super) struct BitmapText {
    pub font: Rc<BitmapFont>,
    path: PathBuf,
    tex: Option<Tex>,
    pub text: String,
    pub align: Align,
    pub spacing: f32,
    pub line_spacing: f32,
    /// Largura da caixa; 0 = a do texto.
    pub width: f32,
    /// RGB do texto e do contorno, e a grossura e o jeito dele.
    pub color: u32,
    pub border: u32,
    pub border_size: f32,
    pub outline: Outline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outline {
    None,
    Shadow,
    Around,
}

impl BitmapText {
    pub fn new(font: Rc<BitmapFont>, path: PathBuf, text: String) -> Self {
        Self { font, path, tex: None, text, align: Align::Left, spacing: 0.0, line_spacing: 0.0, width: 0.0, color: 0xFFFF_FF00, border: 0, border_size: 1.0, outline: Outline::None }
    }

    pub fn size(&self) -> [f32; 2] {
        let widest = self.text.split('\n').map(|l| self.font.width(l, self.spacing)).fold(self.width, f32::max);
        let lines = self.text.split('\n').count() as f32;
        [widest, lines * self.font.line + (lines - 1.0) * self.line_spacing]
    }

    fn draw(&self, out: &mut RenderList, l: &Look) {
        let Some(tex) = self.tex.filter(|t| t.id != NO_TEX.id) else { return };
        let alpha = l.color & 0xFF;
        let whole = self.size()[0];
        let mut pass = |dx: f32, dy: f32, rgb: u32| {
            for (n, line) in self.text.split('\n').enumerate() {
                let room = whole - self.font.width(line, self.spacing);
                let mut x = match self.align {
                    Align::Left => 0.0,
                    Align::Center => room / 2.0,
                    Align::Right => room,
                };
                let y = n as f32 * (self.font.line + self.line_spacing);
                for c in line.chars() {
                    let g = self.font.letter(c);
                    if g.src[2] > 0.0 && g.src[3] > 0.0 {
                        let at = l.at + (vec2(x + dx, y + dy) + Vec2::from(g.offset)) * l.scale;
                        let size = vec2(g.src[2], g.src[3]) * l.scale;
                        let p = SpriteParams { src: Some(g.src), dest_size: Some(size.into()), ..Default::default() };
                        out.sprite(tex, at.x, at.y, rgb & 0xFFFF_FF00 | alpha, &p, l.blend);
                    }
                    x += g.advance + self.spacing;
                }
            }
        };
        let b = self.border_size;
        match self.outline {
            Outline::None => {}
            Outline::Shadow => pass(b, b, self.border),
            Outline::Around => [(-b, -b), (0.0, -b), (b, -b), (-b, 0.0), (b, 0.0), (-b, b), (0.0, b), (b, b)].into_iter().for_each(|(x, y)| pass(x, y, self.border)),
        }
        pass(0.0, 0.0, self.color);
    }
}

/// O sprite de um script. O que ele tem de `FlxPoint` (`scale`, `offset`, `scrollFactor`) são objetos à parte.
pub(super) struct Sprite {
    pub gfx: Gfx,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub alpha: f64,
    pub angle: f64,
    pub visible: bool,
    pub flip_x: bool,
    /// RGB nos bits de cima.
    pub color: u32,
    pub blend: Blend,
    pub cam: Cam,
    pub size: [f32; 2],
    /// `updateHitbox()`: o canto é o do desenho já com a escala.
    pub fitted: bool,
    /// Alguém o pôs na tela.
    pub added: bool,
    pub group: Option<usize>,
    /// Entre os da mesma altura, a ordem em que entraram.
    pub turn: u32,
    pub was_finished: bool,
}

impl Default for Sprite {
    fn default() -> Self {
        Self {
            gfx: Gfx::None,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            alpha: 1.0,
            angle: 0.0,
            visible: true,
            flip_x: false,
            color: 0xFFFF_FF00,
            blend: Blend::Alpha,
            cam: Cam::World,
            size: [0.0; 2],
            fitted: false,
            added: false,
            group: None,
            turn: 0,
            was_finished: true,
        }
    }
}

impl Sprite {
    /// Troca a imagem.
    pub fn wear(&mut self, gfx: Gfx) {
        if let Some(size) = gfx.frame_size() {
            self.size = size;
        }
        self.gfx = gfx;
        // Uma folha recém-aberta mostra o primeiro quadro, e um atlas, a linha do tempo dele.
        if matches!(self.gfx, Gfx::Atlas { .. }) {
            self.gfx.add_anim("", None, &[], 0.0, false);
            self.gfx.play("", true);
        }
        self.was_finished = true;
    }
}

/// Os modos do OpenFL, que os scripts escrevem como número ou nome.
pub(super) fn blend_of(v: &V) -> Blend {
    const NAMES: [&str; 15] =
        ["add", "alpha", "darken", "difference", "erase", "hardlight", "invert", "layer", "lighten", "multiply", "normal", "overlay", "screen", "shader", "subtract"];
    let name = match v {
        V::Num(n) => NAMES.get(*n as usize).copied().unwrap_or(""),
        V::Str(s) => s,
        _ => "",
    };
    Blend::from_name(name).unwrap_or(Blend::Alpha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::RenderCmd;

    const FNT: &str = "info face=\"x\" size=8\ncommon lineHeight=10 base=8 scaleW=64 scaleH=64\nchar id=65 x=0 y=0 width=6 height=8 xoffset=1 yoffset=2 xadvance=8\nchar id=49 x=8 y=0 width=4 height=8 xoffset=0 yoffset=2 xadvance=6\n";

    #[test]
    fn a_bitmap_font_reads_the_same_as_text_and_as_xml() {
        let xml = r#"<font><common lineHeight="10" base="8"/><chars count="2"><char id="65" x="0" y="0" width="6" height="8" xoffset="1" yoffset="2" xadvance="8"/><char id="49" x="8" y="0" width="4" height="8" xoffset="0" yoffset="2" xadvance="6" /></chars></font>"#;
        let f = BitmapFont::parse(FNT).unwrap();
        assert_eq!(Some(&f), BitmapFont::parse(xml).as_ref());
        assert_eq!((f.line, f.width("A1", 0.0), f.width("a1", -1.0), f.width("", 5.0)), (10.0, 14.0, 13.0, 0.0));
        assert!(BitmapFont::parse("char id=x").is_none() && BitmapFont::parse("").is_none());
        let g = BitmapFont::grid("AB1", [8.0, 9.0], 16.0).unwrap();
        assert_eq!((g.letter('1').src, g.line), ([0.0, 9.0, 8.0, 9.0], 9.0));
        assert!(BitmapFont::grid("AB", [0.0, 9.0], 16.0).is_none());
    }

    /// Uma fonte com `Ç` em branco, `Ã` desenhado e nenhuma outra letra com acento.
    #[test]
    fn letters_the_font_leaves_blank_lose_the_accent() {
        let be = |v: &[u16]| v.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<u8>>();
        // Um segmento de `Ã` (0xC3) a `Ç` (0xC7), com os glifos 1 a 5, e o do fim.
        let map = be(&[4, 32, 0, 4, 0, 0, 0, 0xC7, 0xFFFF, 0, 0xC3, 0xFFFF, (1i32 - 0xC3) as u16, 1, 0, 0]);
        let mut cmap = be(&[0, 1, 3, 1, 0, 12]);
        cmap.extend(map);
        let mut head = vec![0u8; 54];
        head[51] = 0;
        // Só o glifo 1 tem desenho.
        let loca = be(&[0, 0, 9, 9, 9, 9, 9]);
        let mut font = be(&[0, 1, 3, 0, 0, 0]);
        let mut at = 12 + 3 * 16;
        for (tag, t) in [(b"cmap", &cmap), (b"head", &head), (b"loca", &loca)] {
            font.extend(tag);
            font.extend([0; 4]);
            font.extend((at as u32).to_be_bytes());
            font.extend((t.len() as u32).to_be_bytes());
            at += t.len();
        }
        [cmap, head, loca].iter().for_each(|t| font.extend(t));
        let blank = blank_in(&font).unwrap();
        assert!(blank.contains(&'Ç') && blank.contains(&'é') && !blank.contains(&'Ã'), "{blank:?}");
        assert!(blank_in(b"").is_none() && blank_in(&font[..70]).is_none_or(|b| !b.is_empty()));
        struct Mono;
        impl TextMetrics for Mono {
            fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
                s.chars().count() as f32 * size
            }
        }
        let mut t = TextBox::new(0.0, "AÇÃO", 10.0);
        t.blank = blank.into();
        t.layout(&Mono);
        assert_eq!((t.lines.2[0].as_str(), t.text().as_str()), ("ACÃO", "AÇÃO"));
    }

    #[test]
    fn a_bitmap_text_draws_each_letter_and_its_outline() {
        let mut t = BitmapText::new(Rc::new(BitmapFont::parse(FNT).unwrap()), "x.png".into(), "A1\n1".into());
        assert_eq!(t.size(), [14.0, 20.0]);
        let look = Look { at: vec2(100.0, 50.0), scale: vec2(2.0, 2.0), flip_x: false, angle: 0.0, color: 0xFFFF_FFFF, blend: Blend::Alpha, size: [0.0; 2], clip: None };
        let quads = |t: &BitmapText| {
            let mut out = RenderList::with_capacity(8, 8);
            t.draw(&mut out, &look);
            out.cmds().iter().filter_map(|c| if let RenderCmd::Quad { pos, .. } = c { Some(pos[0]) } else { None }).collect::<Vec<_>>()
        };
        assert!(quads(&t).is_empty(), "sem a imagem, nada");
        t.tex = Some(Tex { id: TexId(3), w: 64.0, h: 64.0 });
        assert_eq!(quads(&t), [[102.0, 54.0], [116.0, 54.0], [100.0, 74.0]]);
        t.align = Align::Right;
        assert_eq!(quads(&t)[2], [116.0, 74.0]);
        t.outline = Outline::Around;
        assert_eq!(quads(&t).len(), 27);
    }
}
