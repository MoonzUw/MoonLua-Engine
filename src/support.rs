//! Apoio de um personagem: o conjunto de props que o script dele (V-Slice, `scripts/characters/<id>.hxc`) prende ao
//! corpo, como a caixa de som em que uma GF se senta ou a A-Bot, que é corpo + fundo + olhos.
//!
//! O script **não é executado**. [`parse`] lê só declarações em constantes: de onde vem a arte de cada peça
//! (`Paths.getSparrowAtlas`, `createTextureAtlas`, `Paths.image`, `makeSolidColor`...), a posição e o `zIndex` como contas
//! simples (`abot.x = this.x - 95 - (-this.globalOffsets[0] * this.scale.x)`) e em que função as animações tocam. O que
//! não couber nisso (shaders, efeitos que aparecem e somem) fica de fora, sem erro. Se faltar algum arquivo de uma peça, o
//! personagem fica sem apoio: melhor que uma caixa sem corpo ou sem olhos. O visualizador de áudio ([`crate::visualizer`])
//! é um extra: se ele falhar, o apoio aparece igual, com as barras apagadas.

use crate::animate::{Affine, AnimSource, AnimateSprite2D, AtlasAnim};
use crate::assets;
use crate::character::strip_library;
use crate::gfx::mq::color_u32;
use crate::gfx::{Blend, RenderList, SpriteParams, Tex, TextureStore};
use crate::script_entry::{character_script, class_script, quoted, safe_name};
use crate::sparrow::{load_tex_filter, pixel_filter, try_load_sheet_2d, Sprite2D};
use crate::spectrum::Levels;
use crate::stage_script::SupportLayout;
use crate::visualizer::{self, Bars, BarsSpec};
use macroquad::prelude::*;
use std::collections::HashMap;

/// De onde vem o desenho de uma peça (caminhos relativos a `images/`).
#[derive(Debug, Clone, PartialEq)]
pub enum Art {
    Image(String),
    /// Retângulo branco (`makeSolidColor`), tingido pela cor da peça.
    Solid([f32; 2]),
    /// Pasta de atlas do Animate.
    Atlas(String),
    Sparrow(String),
}

/// Quando uma animação `...Left`/`...Right` (ou o atlas) toca.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    /// A cada dança do personagem, no lado da dança (`danceLeft`/`danceRight`).
    Dance,
    /// A cada dança, para o lado de quem canta.
    LookOnDance,
    /// Só quando muda quem canta.
    Look,
}

/// Trecho de animação: prefixo (Sparrow) ou rótulo (Animate; vazio = a linha do tempo toda), do quadro `from` até `to`.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub name: String,
    pub from: u32,
    pub to: Option<u32>,
}

/// Uma peça do apoio. Posição e `z` relativos ao personagem.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub art: Art,
    pub offset: [f32; 2],
    pub z: f32,
    pub scale: [f32; 2],
    pub pixel: bool,
    /// Cor no clarão e em repouso (cenários com relâmpago).
    pub colors: [u32; 2],
    /// Atlas do Animate que cobre a peça fora do clarão (`TextureSwap` dos personagens `-dark`).
    pub dark: Option<String>,
    /// Animações para a esquerda e a direita. `None` = parada.
    pub clips: Option<(Cue, [Clip; 2])>,
}

const WHITE_RGB: u32 = 0xFF_FFFF;

/// Peças do apoio que o script de `character` declara, de trás para a frente. `offsets`/`scale` = os do JSON dele (o
/// script os usa nas contas). Vazio = sem apoio.
pub fn parts_of(character: &str, offsets: [f32; 2], scale: f32) -> Vec<Part> {
    declared_by(character, offsets, scale).0
}

/// [`parts_of`] e o visualizador de áudio que o script prende ao apoio, se houver um.
pub fn declared_by(character: &str, offsets: [f32; 2], scale: f32) -> (Vec<Part>, Option<BarsSpec>) {
    let Some(own) = character_script(character) else { return Default::default() };
    // A classe base primeiro: a do personagem só acrescenta ou troca.
    let base = superclass(&own).and_then(|class| class_script(character, class)).unwrap_or_default();
    parse_all(&[&base, &own], offsets, scale, &|class| {
        // `class ABotAtlasSprite extends FunkinSprite { ... loadTextureAtlas("characters/abot/abotSystem") }`
        let path = safe_name(class).then(|| assets::find_asset(&format!("scripts/stages/props/{class}.hxc"))).flatten()?;
        let text = std::fs::read_to_string(path).ok()?;
        quoted(text.split_once("loadTextureAtlas(")?.1.trim_start()).map(|q| q.0.to_owned())
    })
}

/// `class X extends Y` -> `Y`.
fn superclass(script: &str) -> Option<&str> {
    let line = script.lines().map(str::trim).find(|l| l.starts_with("class "))?;
    line.split_once(" extends ")?.1.split(|c: char| !is_ident(c)).next().filter(|c| !c.is_empty())
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// O que se sabe de uma variável do script enquanto ele é lido.
#[derive(Default)]
struct Draft {
    art: Option<Art>,
    scale: Option<[f32; 2]>,
    pixel: bool,
    colors: Option<[u32; 2]>,
    dark: Option<String>,
    /// Aparece e some durante a música (coração do combo, clarão de tiro): não é apoio.
    transient: bool,
    /// `addByPrefix(nome, prefixo)`.
    anims: Vec<(String, String)>,
    /// `(função, rótulo, quadro)` de cada `play` num atlas.
    plays: Vec<(String, String, u32)>,
}

/// Lê os scripts em ordem (o último vence). `atlas_of` = atlas de uma classe própria de sprite.
pub fn parse(scripts: &[&str], offsets: [f32; 2], scale: f32, atlas_of: &dyn Fn(&str) -> Option<String>) -> Vec<Part> {
    parse_all(scripts, offsets, scale, atlas_of).0
}

/// [`parse`] e o visualizador de áudio.
pub fn parse_all(
    scripts: &[&str],
    offsets: [f32; 2],
    scale: f32,
    atlas_of: &dyn Fn(&str) -> Option<String>,
) -> (Vec<Part>, Option<BarsSpec>) {
    let mut env: HashMap<String, f32> = HashMap::new();
    for prefix in ["", "this."] {
        env.extend([0, 1].map(|i| (format!("{prefix}globalOffsets[{i}]"), offsets[i])));
        env.extend(["x", "y"].map(|a| (format!("{prefix}scale.{a}"), scale)));
    }
    env.extend(["this.x", "this.y", "this.zIndex"].map(|k| (k.to_string(), 0.0)));

    let mut order: Vec<String> = Vec::new();
    let mut drafts: HashMap<String, Draft> = HashMap::new();
    let mut swaps: HashMap<String, String> = HashMap::new();
    let mut viz: Option<(String, &visualizer::Sheet)> = None;
    for script in scripts {
        let mut function = String::new();
        for line in script.lines().map(str::trim).filter(|l| !l.starts_with("//") && !l.starts_with('*') && !l.starts_with("/*")) {
            if let Some((_, f)) = line.split_once("function ") {
                function = f.chars().take_while(|c| is_ident(*c)).collect();
            }
            // `if (abot != null) abot.anim.play(...)`: vale em qualquer ponto da linha.
            for call in [".animation.play(", ".anim.play("] {
                if let Some((before, args)) = line.split_once(call)
                    && let Some(d) = before.rsplit(|c: char| !is_ident(c)).next().and_then(|v| drafts.get_mut(v))
                {
                    let label = quoted(args.trim_start()).map_or("", |q| q.0);
                    let args: Vec<&str> = args.split(')').next().unwrap_or_default().split(',').collect();
                    let frame = args.get(3).and_then(|n| n.trim().parse().ok()).unwrap_or(0);
                    d.plays.push((function.clone(), label.to_owned(), frame));
                }
            }
            if let Some((var, args)) = call_on(line, ".loadSwapImage(") {
                if let Some((image, _)) = args.split_once("Paths.image(").and_then(|a| quoted(a.1.trim_start())) {
                    swaps.insert(var.into(), image.rsplit_once('/').map_or(image, |p| p.0).into());
                }
            } else if let Some((var, args)) = call_on(line, ".animation.addByPrefix(") {
                if let Some(d) = drafts.get_mut(var)
                    && let Some((name, rest)) = quoted(args)
                    && let Some((prefix, _)) = rest.trim_start().strip_prefix(',').and_then(|r| quoted(r.trim_start()))
                {
                    d.anims.push((name.into(), prefix.into()));
                }
            } else if let Some((var, args)) = call_on(line, ".scale.set(") {
                let v: Vec<Option<f32>> = args.split(')').next().unwrap_or_default().split(',').map(|n| eval(n, &env)).collect();
                if let (Some(d), &[Some(x), Some(y)]) = (drafts.get_mut(var), v.as_slice()) {
                    d.scale = Some([x, y]);
                }
            } else if let Some((target, value)) = assignment(line) {
                match target.split_once('.') {
                    None => {
                        if let Some(art) = art_of(value, atlas_of) {
                            if !drafts.contains_key(target) {
                                order.push(target.into());
                            }
                            // Criada de novo (na classe filha): começa do zero.
                            drafts.insert(target.into(), Draft { art, ..Default::default() });
                        } else if let Some(sheet) = visualizer::native(value) {
                            viz = Some((target.into(), sheet));
                        }
                    }
                    Some((_, "x" | "y" | "zIndex")) => {
                        // Conta que não dá para resolver apaga a anterior: a peça não tem lugar conhecido.
                        match eval(value, &env) {
                            Some(n) => env.insert(target.into(), n),
                            None => env.remove(target),
                        };
                    }
                    Some((var, field)) => {
                        if field == "frames" && !drafts.contains_key(var) {
                            order.push(var.into());
                            drafts.insert(var.into(), Draft::default());
                        }
                        let Some(d) = drafts.get_mut(var) else { continue };
                        match field {
                            "frames" => {
                                d.art = value.split_once("getSparrowAtlas(").and_then(|a| path_in(a.1)).map(Art::Sparrow);
                            }
                            "antialiasing" => d.pixel = value == "false",
                            "visible" => d.transient |= value != "this.visible",
                            "color" => d.colors = colors_of(value).or(d.colors),
                            "shader" => d.dark = swaps.get(value).cloned().or(d.dark.take()),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    let mut parts: Vec<Part> = order
        .iter()
        .filter_map(|var| {
            let d = drafts.remove(var).filter(|d| !d.transient)?;
            let at = |field: &str| env.get(&format!("{var}.{field}")).copied();
            Some(Part {
                clips: clips_of(&d),
                art: d.art?,
                offset: [at("x")?, at("y")?],
                z: at("zIndex")?,
                scale: d.scale.unwrap_or([1.0; 2]),
                pixel: d.pixel,
                colors: d.colors.unwrap_or([WHITE_RGB; 2]),
                dark: d.dark,
            })
        })
        .collect();
    parts.sort_by(|a, b| a.z.total_cmp(&b.z));
    // Só enfeites na frente não são apoio.
    if parts.iter().all(|p| p.z >= 0.0) {
        parts.clear();
    }
    let bars = viz.filter(|_| !parts.is_empty()).and_then(|(var, sheet)| {
        let at = |field: &str| env.get(&format!("{var}.{field}")).copied();
        Some(BarsSpec { sheet, offset: [at("x")?, at("y")?], z: at("zIndex")? })
    });
    (parts, bars)
}

/// `var<call>resto` no começo da linha -> `(var, resto)`.
fn call_on<'a>(line: &'a str, call: &str) -> Option<(&'a str, &'a str)> {
    let (var, args) = line.split_once(call)?;
    (!var.is_empty() && var.chars().all(is_ident)).then(|| (var, args.trim_start()))
}

/// `[var ]alvo[:Tipo] = valor;` -> `(alvo, valor)`, com `alvo` = `nome` ou `nome.campo`.
fn assignment(line: &str) -> Option<(&str, &str)> {
    let (target, value) = line.split_once(" = ")?;
    let target = target.trim().trim_start_matches("var ").split(':').next()?.trim();
    let simple = !target.is_empty() && target.split('.').count() <= 2 && target.chars().all(|c| is_ident(c) || c == '.');
    simple.then(|| (target, value.trim().split(';').next().unwrap_or_default().trim()))
}

/// Arte criada por `value`. `None` = não é um sprite; `Some(None)` = sprite vazio, que ainda pode receber `frames`.
fn art_of(value: &str, atlas_of: &dyn Fn(&str) -> Option<String>) -> Option<Option<Art>> {
    let after = |call: &str| value.split_once(call).map(|v| v.1);
    if let Some(a) = after("createTextureAtlas(").or_else(|| after("Paths.animateAtlas(")) {
        return Some(path_in(a).map(Art::Atlas));
    }
    if let Some(a) = after("createSparrow(") {
        return Some(path_in(a).map(Art::Sparrow));
    }
    if let Some(a) = after("Paths.image(").or_else(|| after("FunkinSprite.create(")) {
        return Some(path_in(a).map(Art::Image));
    }
    if let Some(a) = after(".makeSolidColor(") {
        let mut n = a.split([',', ')']).map(|n| n.trim().parse::<f32>().ok().filter(|n| *n > 0.0 && *n < 10_000.0));
        return Some(n.next().flatten().zip(n.next().flatten()).map(|(w, h)| Art::Solid([w, h])));
    }
    // `ScriptedFunkinSprite.init('ABotAtlasSprite', 0, 0)`: o mesmo que `new ABotAtlasSprite(0, 0)`.
    let scripted = value.strip_prefix("Scripted").and_then(|v| quoted(v.split_once(".init(")?.1.trim_start())).map(|q| q.0);
    let class = match scripted {
        Some(class) => class,
        None => value.strip_prefix("new ")?.split('(').next()?.trim(),
    };
    if matches!(class, "FunkinSprite" | "FlxSprite") {
        return Some(None);
    }
    atlas_of(class).filter(|p| safe_path(p)).map(|p| Some(Art::Atlas(p)))
}

/// Primeiro texto entre aspas dos argumentos, se for um caminho simples.
fn path_in(args: &str) -> Option<String> {
    let start = args.find(['\'', '"'])?;
    quoted(&args[start..]).map(|q| strip_library(q.0).to_owned()).filter(|p| safe_path(p))
}

fn safe_path(path: &str) -> bool {
    path.split('/').all(safe_name)
}

/// `0xAARRGGBB`, ou `FlxColor.interpolate(claro, escuro, val)` -> `[clarão, repouso]`.
fn colors_of(value: &str) -> Option<[u32; 2]> {
    let hex = |s: &str| {
        let digits = s.trim().strip_prefix("0x")?;
        u32::from_str_radix(digits, 16).ok().map(|c| c & WHITE_RGB)
    };
    match value.strip_prefix("FlxColor.interpolate(") {
        Some(args) => {
            let mut a = args.split(',').map(hex);
            Some([a.next()??, a.next()??])
        }
        None => hex(value).map(|c| [c; 2]),
    }
}

fn clips_of(d: &Draft) -> Option<(Cue, [Clip; 2])> {
    let on_dance = d.plays.iter().any(|p| p.0 == "dance");
    let whole = |name: &str| Clip { name: name.into(), from: 0, to: None };
    if let Some(Art::Atlas(_)) = d.art {
        if let Some((_, label, from)) = d.plays.iter().find(|p| p.0 == "dance") {
            let clip = Clip { from: *from, ..whole(label) };
            return Some((Cue::Dance, [clip.clone(), clip]));
        }
        // `movePupilsLeft` toca do quadro 0, `movePupilsRight` do 17: cada trecho vai até o começo do outro.
        let side = |s: &str| d.plays.iter().find(|p| p.0.ends_with(s));
        let (l, r) = (side("Left")?, side("Right")?);
        let clip = |p: &(String, String, u32), o: &(String, String, u32)| Clip { from: p.2, to: (o.2 > p.2).then_some(o.2), ..whole(&p.1) };
        return Some((Cue::Look, [clip(l, r), clip(r, l)]));
    }
    let side = |s: &str| d.anims.iter().find(|a| a.0.to_ascii_lowercase().ends_with(s));
    let (l, r) = (side("left"), side("right"));
    let cue = match l.or(r)?.0.starts_with("dance") {
        true => Cue::Dance,
        false if on_dance => Cue::LookOnDance,
        false => Cue::Look,
    };
    Some((cue, [whole(&l.or(r)?.1), whole(&r.or(l)?.1)]))
}

/// Conta com `+ - * /`, parênteses, números e nomes conhecidos. `None` = tem algo que não se sabe.
pub(crate) fn eval(text: &str, env: &HashMap<String, f32>) -> Option<f32> {
    let mut p = Expr { rest: text.trim(), env, depth: 0 };
    p.sum().filter(|n| p.rest.is_empty() && n.is_finite() && n.abs() < 100_000.0)
}

struct Expr<'a> {
    rest: &'a str,
    env: &'a HashMap<String, f32>,
    depth: u32,
}

impl Expr<'_> {
    fn eat(&mut self, c: char) -> bool {
        let found = self.rest.strip_prefix(c);
        self.rest = found.unwrap_or(self.rest).trim_start();
        found.is_some()
    }

    fn sum(&mut self) -> Option<f32> {
        let mut n = self.product()?;
        loop {
            if self.eat('+') {
                n += self.product()?;
            } else if self.eat('-') {
                n -= self.product()?;
            } else {
                return Some(n);
            }
        }
    }

    fn product(&mut self) -> Option<f32> {
        let mut n = self.atom()?;
        loop {
            if self.eat('*') {
                n *= self.atom()?;
            } else if self.eat('/') {
                n /= self.atom()?;
            } else {
                return Some(n);
            }
        }
    }

    fn atom(&mut self) -> Option<f32> {
        self.depth += 1;
        if self.depth > 64 {
            return None; // script maluco: não estoura a pilha
        }
        if self.eat('-') {
            return self.atom().map(|n| -n);
        }
        if self.eat('(') {
            let n = self.sum()?;
            return self.eat(')').then_some(n);
        }
        let end = self.rest.find(|c: char| !(is_ident(c) || matches!(c, '.' | '[' | ']'))).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest.trim_start();
        let number = word.starts_with(|c: char| c.is_ascii_digit() || c == '.');
        if number { word.parse().ok() } else { self.env.get(word).copied() }
    }
}

// ------------------------------------------------------------------------------------------------ em cena

enum Gfx {
    Image(Tex),
    Solid(Vec2),
    Sparrow(Sprite2D),
    /// Atlas e o canto da caixa da linha do tempo inteira, que fica no ponto da peça.
    Atlas(Box<AnimateSprite2D>, Vec2),
}

const SIDES: [&str; 2] = ["left", "right"];
/// Quadro parado de um atlas antes da primeira animação.
const REST: &str = "rest";

impl Gfx {
    fn load(store: &mut dyn TextureStore, art: &Art, pixel: bool) -> Option<Self> {
        match art {
            Art::Solid(s) => Some(Self::Solid(Vec2::from(*s))),
            Art::Image(path) => load_tex_filter(store, &assets::find_image(path)?, pixel_filter(pixel)).ok().map(Self::Image),
            Art::Sparrow(path) => {
                let (png, xml) = assets::find_sparrow(path);
                try_load_sheet_2d(store, png, xml, pixel_filter(pixel)).map(Self::Sparrow)
            }
            Art::Atlas(path) => {
                let json = assets::find_asset(&format!("images/{path}/Animation.json"))?;
                let mut a = AnimateSprite2D::load(store, json.parent()?)?;
                let Some((min, _)) = a.atlas.whole_bounds() else {
                    a.release(store);
                    return None;
                };
                let source = a.atlas.main_source();
                a.player.add(REST, AtlasAnim { source, indices: vec![0], fps: 24.0, looped: false });
                a.play(REST, true);
                Some(Self::Atlas(Box::new(a), min))
            }
        }
    }

    fn add(&mut self, side: &str, clip: &Clip) -> bool {
        match self {
            Self::Sparrow(s) => s.add_by_prefix(side, &clip.name, 24.0, false),
            Self::Atlas(a, _) => {
                let source = if clip.name.is_empty() { Some(a.atlas.main_source()) } else { a.atlas.find(&clip.name) };
                let Some(source) = source else { return false };
                let (AnimSource::Main { len, .. } | AnimSource::Symbol { len, .. }) = &source;
                let to = clip.to.unwrap_or(*len).min(*len);
                if clip.from >= to {
                    return false;
                }
                if let AnimSource::Symbol { name, .. } = &source {
                    a.bake_symbol(name);
                }
                a.player.add(side, AtlasAnim { source, indices: (clip.from..to).collect(), fps: 24.0, looped: false });
                true
            }
            _ => false,
        }
    }

    fn play(&mut self, side: &str) {
        match self {
            Self::Sparrow(s) => s.play(side, true),
            Self::Atlas(a, _) => a.play(side, true),
            _ => false,
        };
    }

    fn update(&mut self, dt: f32) {
        match self {
            Self::Sparrow(s) => s.update(dt),
            Self::Atlas(a, _) => a.update(dt),
            _ => {}
        }
    }

    fn size(&self) -> Vec2 {
        match self {
            Self::Image(t) => vec2(t.w, t.h),
            Self::Solid(s) => *s,
            Self::Sparrow(s) => s.size(1.0),
            Self::Atlas(a, min) => a.atlas.whole_bounds().map_or(Vec2::ZERO, |b| b.1 - *min),
        }
    }

    fn draw(&self, out: &mut RenderList, pos: Vec2, scale: Vec2, color: u32) {
        match self {
            Self::Image(t) => {
                let params = SpriteParams { dest_size: Some([t.w * scale.x, t.h * scale.y]), ..Default::default() };
                out.sprite(*t, pos.x, pos.y, color, &params, Blend::Alpha);
            }
            Self::Solid(s) => out.rect(pos.x, pos.y, s.x * scale.x, s.y * scale.y, color),
            Self::Sparrow(s) => s.draw_blend(out, pos, scale, color, false, Blend::Alpha),
            Self::Atlas(a, min) => {
                let at = pos - *min * scale;
                a.draw(out, Affine([scale.x, 0.0, 0.0, scale.y, at.x, at.y]), color);
            }
        }
    }

    fn release(&mut self, store: &mut dyn TextureStore) {
        match self {
            Self::Image(t) => store.release(t.id),
            Self::Solid(_) => {}
            Self::Sparrow(s) => store.release(s.tex.id),
            Self::Atlas(a, _) => a.release(store),
        }
    }
}

struct Piece {
    gfx: Gfx,
    /// Versão escura por cima, fora do clarão.
    dark: Option<Gfx>,
    /// Canto em relação ao do personagem, já com a escala do conjunto.
    offset: Vec2,
    scale: Vec2,
    colors: [Color; 2],
    cue: Option<Cue>,
    front: bool,
}

impl Piece {
    fn load(store: &mut dyn TextureStore, part: &Part) -> Option<Self> {
        let mut gfx = Gfx::load(store, &part.art, part.pixel)?;
        let mut dark = None;
        if let Some(path) = &part.dark {
            dark = Gfx::load(store, &Art::Atlas(path.clone()), part.pixel);
            if dark.is_none() {
                gfx.release(store);
                return None;
            }
        }
        // `scale.set` do Flixel escala em volta do meio do quadro, sem mexer no canto.
        let scale = Vec2::from(part.scale);
        let mut piece = Self {
            offset: Vec2::from(part.offset) + gfx.size() * (Vec2::ONE - scale) / 2.0,
            gfx,
            dark,
            scale,
            colors: part.colors.map(|c| Color::from_hex(c)),
            cue: part.clips.as_ref().map(|c| c.0),
            front: part.z >= 0.0,
        };
        if let Some((_, clips)) = &part.clips {
            let ok = piece.layers().all(|g| SIDES.iter().zip(clips).all(|(side, clip)| g.add(side, clip)));
            if !ok {
                piece.release(store);
                return None;
            }
        }
        Some(piece)
    }

    fn layers(&mut self) -> impl Iterator<Item = &mut Gfx> {
        std::iter::once(&mut self.gfx).chain(self.dark.as_mut())
    }

    fn play(&mut self, right: bool) {
        self.layers().for_each(|g| g.play(SIDES[right as usize]));
    }

    fn release(&mut self, store: &mut dyn TextureStore) {
        self.layers().for_each(|g| g.release(store));
    }

    /// Canto e tamanho em relação ao personagem.
    fn rect(&self) -> (Vec2, Vec2) {
        (self.offset, self.gfx.size() * self.scale)
    }
}

/// Apoio carregado, seguindo o canto do personagem.
pub struct Support {
    pieces: Vec<Piece>,
    looks_right: Option<bool>,
    /// Ponto do script -> lugar no apoio: escala `k` em volta de `pivot`.
    pivot: Vec2,
    k: f32,
    bars: Option<Bars>,
    /// As barras entram antes desta peça, na passada de trás ou da frente.
    bars_at: usize,
    bars_front: bool,
    /// Cor que multiplica o conjunto (a do personagem).
    pub tint: [f32; 3],
}

impl Support {
    /// Carrega todas as peças, encolhendo o conjunto em volta do assento até a base ficar a no máximo `room` px do canto
    /// do personagem. Falta alguma: devolve as texturas e fica sem apoio.
    pub fn load(store: &mut dyn TextureStore, parts: &[Part], layout: SupportLayout, room: f32) -> Option<Self> {
        let mut s = Self {
            pieces: Vec::with_capacity(parts.len()),
            looks_right: None,
            pivot: Vec2::ZERO,
            k: 1.0,
            bars: None,
            bars_at: 0,
            bars_front: false,
            tint: [1.0; 3],
        };
        for part in parts {
            let Some(piece) = Piece::load(store, part) else {
                eprintln!("[support] peça {:?} sem arquivo ou animação: personagem sem apoio", part.art);
                s.release(store);
                return None;
            };
            s.pieces.push(piece);
        }
        // O corpo diz a largura e o assento: a caixa que pulsa olhando para os lados tem enfeites acima do tampo; num
        // conjunto sem ela (A-Bot), senta-se na borda de cima da maior peça de trás.
        let back = || s.pieces.iter().filter(|p| !p.front).map(Piece::rect);
        let boxy = s.pieces.iter().find(|p| !p.front && p.cue == Some(Cue::LookOnDance)).map(Piece::rect);
        let seat = if boxy.is_some() { layout.pivot } else { SupportLayout::TOP_SEAT };
        let (pos, size) = boxy.or_else(|| back().max_by(|a, b| (a.1.x * a.1.y).total_cmp(&(b.1.x * b.1.y))))?;
        let pivot = pos + size * Vec2::from(seat);
        let bottom = back().map(|(p, s)| p.y + s.y).fold(f32::MIN, f32::max);
        let k = layout.fit(size.x, bottom - pivot.y, room - pivot.y);
        for p in &mut s.pieces {
            p.offset = pivot + (p.offset - pivot) * k;
            p.scale *= k;
        }
        (s.pivot, s.k) = (pivot, k);
        Some(s)
    }

    /// Prende o visualizador de áudio ao apoio carregado de `parts`. Se a arte dele faltar, nada muda.
    pub fn load_bars(&mut self, store: &mut dyn TextureStore, parts: &[Part], spec: &BarsSpec) {
        let (pivot, k) = (self.pivot, self.k);
        self.bars = Bars::load(store, spec, k, |p| pivot + (p - pivot) * k);
        self.bars_at = parts.iter().filter(|p| p.z <= spec.z).count();
        self.bars_front = spec.z >= 0.0;
    }

    pub fn has_bars(&self) -> bool {
        self.bars.is_some()
    }

    /// Alturas do visualizador neste frame. Sem visualizador, nada.
    pub fn set_levels(&mut self, levels: &Levels) {
        if let Some(b) = &mut self.bars {
            b.set_levels(levels);
        }
    }

    /// Alguma peça tem versão escura própria (não precisa do apoio da camada normal).
    pub fn has_dark(&self) -> bool {
        self.pieces.iter().any(|p| p.dark.is_some())
    }

    /// O personagem dançou (`dance_right` = `danceRight`).
    pub fn dance(&mut self, dance_right: bool) {
        let look = self.looks_right.unwrap_or(false);
        for p in &mut self.pieces {
            match p.cue {
                Some(Cue::Dance) => p.play(dance_right),
                Some(Cue::LookOnDance) => p.play(look),
                _ => {}
            }
        }
    }

    /// Quem canta está à direita? Só faz algo quando muda.
    pub fn look(&mut self, right: bool) {
        if self.looks_right.replace(right) != Some(right) {
            self.pieces.iter_mut().filter(|p| p.cue == Some(Cue::Look)).for_each(|p| p.play(right));
        }
    }

    pub fn update(&mut self, dt: f32) {
        self.pieces.iter_mut().for_each(|p| p.layers().for_each(|g| g.update(dt)));
    }

    /// Peças de trás ou da frente, com o canto do personagem em `pos`. `light` = clarão do cenário (0..1).
    pub fn render(&self, out: &mut RenderList, pos: Vec2, extra_scale: f32, alpha: f32, light: f32, front: bool) {
        let bars = |i: usize, out: &mut RenderList| {
            if let Some(b) = self.bars.as_ref().filter(|_| i == self.bars_at && front == self.bars_front) {
                b.draw(out, pos, extra_scale, color_u32(Color::new(self.tint[0], self.tint[1], self.tint[2], alpha)));
            }
        };
        for (i, p) in self.pieces.iter().enumerate() {
            bars(i, out);
            if p.front != front {
                continue;
            }
            let [lit, rest] = p.colors;
            let mix = |a: f32, b: f32| a * light + b * (1.0 - light);
            let tint = |alpha: f32| color_u32(Color::new(mix(lit.r, rest.r) * self.tint[0], mix(lit.g, rest.g) * self.tint[1], mix(lit.b, rest.b) * self.tint[2], alpha));
            let (at, scale) = (pos + p.offset * extra_scale, p.scale * extra_scale);
            if p.dark.is_none() || light > 0.0 {
                p.gfx.draw(out, at, scale, tint(alpha));
            }
            if let Some(d) = p.dark.as_ref().filter(|_| light < 1.0) {
                d.draw(out, at, scale, tint(alpha * (1.0 - light)));
            }
        }
        bars(self.pieces.len(), out);
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.pieces.drain(..).for_each(|mut p| p.release(store));
        if let Some(b) = self.bars.take() {
            b.release(store);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(script: &str) -> Vec<Part> {
        parse(&[script], [4.0, -89.0], 2.0, &|c| (c == "RobotSprite").then(|| "characters/r/body".into()))
    }

    /// Uma Nene de mod cria a A-Bot por `init`: sem o corpo, sobravam o fundo preto e os olhos.
    #[test]
    fn scripted_sprites_are_pieces_too() {
        let p = read(
            r#"class X {
            function onCreate(e) {
              body = ScriptedFunkinSprite.init('RobotSprite', 0, 0);
              body.zIndex = this.zIndex - 1;
            }
            function onUpdate(e) {
              body.x = this.x - 95;
              body.y = this.y + 384;
              body.zIndex = this.zIndex - 10;
            }
        }"#,
        );
        assert_eq!(p.len(), 1);
        assert_eq!((&p[0].art, p[0].offset, p[0].z), (&Art::Atlas("characters/r/body".into()), [-95.0, 384.0], -10.0));
    }

    const BOX: &str = r#"class X extends AnimateAtlasCharacter {
    var box:FlxSprite;
    //box = new FunkinSprite(0, 0, Paths.image("velho"));
    function onCreate() {
        box = new FunkinSprite();
        box.frames = Paths.getSparrowAtlas("characters/c/box");
        box.animation.addByPrefix("boxLeft", "idle-left", 24, false);
        box.animation.addByPrefix("boxRight", "idle-right", 24, false);
        other.box.x = box.x;
        box.x = this.x - 200 + globalOffsets[0];
        box.y = this.y + 331 + globalOffsets[1];
        box.zIndex = this.zIndex - 1;
    }
    function dance(force:Bool) {
        if (box != null)
            box.animation.play(right ? "boxRight" : "boxLeft", true);
    }"#;

    #[test]
    fn one_sparrow_box() {
        let parts = read(BOX);
        assert_eq!(parts.len(), 1, "{parts:?}");
        let p = &parts[0];
        assert_eq!((&p.art, p.offset, p.z), (&Art::Sparrow("characters/c/box".into()), [-196.0, 242.0], -1.0));
        let Some((Cue::LookOnDance, [l, r])) = &p.clips else { panic!("{:?}", p.clips) };
        assert_eq!((l.name.as_str(), r.name.as_str()), ("idle-left", "idle-right"));
        // Sem lugar conhecido, na frente do corpo ou com caminho estranho: não é apoio.
        for (from, to) in [
            ("this.x - 200", "FlxG.random.int(0, 9)"),
            ("this.y + 331", "this.y + rnd"),
            ("this.zIndex - 1", "this.zIndex + 1"),
            ("characters/c/box", "../../box"),
            ("box.zIndex = this.zIndex - 1;", "box.zIndex = this.zIndex - 1;\n box.visible = false;"),
            ("getSparrowAtlas(\"", "getSparrowAtlas("),
        ] {
            assert!(read(&BOX.replace(from, to)).is_empty(), "{to}");
        }
        assert!(read("").is_empty() && parts_of("../x", [0.0; 2], 1.0).is_empty());
    }

    /// O formato da A-Bot: várias peças presas umas às outras, criadas longe de onde são posicionadas.
    const ROBOT: &str = r#"class BaseCharacter2 extends AnimateAtlasCharacter {
    function onCreate() {
        back = new FunkinSprite(0, 0, Paths.image('characters/r/back'));
        whites = new FunkinSprite().makeSolidColor(160, 60);
        pupil = FunkinSprite.createTextureAtlas(0, 0, "characters/r/eyes", "shared");
        pupil.x = this.x;
        body = new RobotSprite(0, 0);
        body.x = this.x;
        viz = new AudioBars(FlxG.sound.music, false);
        viz.zIndex = body.zIndex + 1;
        flash = FunkinSprite.createSparrow(0, 0, "characters/r/flash");
        flash.visible = false;
    }
    public override function dance(force:Bool):Void {
        if (body?.anim != null) body.anim.play("", true, false, 1);
    }
    function lookLeft():Void { 
        pupil.anim.play('', true, false, 0);
    }
    function lookRight():Void {
        pupil.anim.play('', true, false, 17);
    }
    function onUpdate() { body.visible = this.visible; }
    function setup():Void {
        body.x = this.x - 95 - (-this.globalOffsets[0] * this.scale.x);
        body.y = this.y + 384 - (-this.globalOffsets[1] * this.scale.y);
        body.zIndex = this.zIndex - 10;
        viz.x = body.x + 207;
        viz.y = body.y + 84;
        whites.x = body.x + 40;
        whites.y = body.y + 250;
        whites.zIndex = body.zIndex - 10;
        pupil.x = body.x + 50;
        pupil.y = body.y + 238;
        pupil.zIndex = whites.zIndex + 5;
        back.x = body.x + 150;
        back.y = body.y + 30;
        back.zIndex = body.zIndex - 8;
        flash.x = this.x;
        flash.y = this.y;
        flash.zIndex = this.zIndex + 1;
    }"#;

    #[test]
    fn robot_made_of_several_pieces() {
        let parts = read(ROBOT);
        let arts: Vec<&Art> = parts.iter().map(|p| &p.art).collect();
        let s = |s: &str| s.to_string();
        // De trás para a frente; o visualizador de áudio e o clarão ficam de fora.
        let want = [Art::Solid([160.0, 60.0]), Art::Image(s("characters/r/back")), Art::Atlas(s("characters/r/eyes")), Art::Atlas(s("characters/r/body"))];
        assert_eq!(arts, want.iter().collect::<Vec<_>>());
        // -95 + 4 * 2 e 384 - 89 * 2.
        assert_eq!(parts[3].offset, [-87.0, 206.0]);
        assert_eq!(parts[2].offset, [-37.0, 444.0]);
        assert_eq!(parts.iter().map(|p| p.z).collect::<Vec<_>>(), [-20.0, -18.0, -15.0, -10.0]);
        let clip = |from, to| Clip { name: String::new(), from, to };
        assert_eq!(parts[2].clips, Some((Cue::Look, [clip(0, Some(17)), clip(17, None)])));
        assert_eq!(parts[3].clips, Some((Cue::Dance, [clip(1, None), clip(1, None)])));
        assert!(parts[0].clips.is_none() && parts.iter().all(|p| p.dark.is_none()));
    }

    #[test]
    fn engine_visualizer_follows_the_body_without_changing_the_pieces() {
        let atlas = |_: &str| Some("characters/r/body".to_string());
        let own = |script: &str| parse_all(&[script], [4.0, -89.0], 2.0, &|c| (c == "RobotSprite").then(|| "characters/r/body".into()));
        assert_eq!(own(ROBOT).1, None, "classe desconhecida continua de fora");
        let script = ROBOT.replace("AudioBars(", "ABotVis(").replace("viz.zIndex = body.zIndex + 1;", "viz.alpha = 0;");
        assert_eq!(own(&script).1, None, "sem zIndex não tem lugar conhecido");
        let script = script.replace("viz.y = body.y + 84;", "viz.y = body.y + 84;\nviz.zIndex = body.zIndex - 1;");
        let (parts, bars) = own(&script);
        assert_eq!(parts, read(ROBOT));
        let bars = bars.expect("visualizador");
        assert_eq!((bars.offset, bars.z), ([120.0, 290.0], -11.0));
        // Uma classe do mod com o mesmo nome é uma peça como outra qualquer; visualizador sem apoio não é nada.
        assert_eq!(parse_all(&[&script], [0.0; 2], 1.0, &atlas).1, None);
        assert_eq!(own("viz = new ABotVis(m, true);\nviz.x = this.x;\nviz.y = this.y;\nviz.zIndex = this.zIndex - 1;"), (vec![], None));
    }

    #[test]
    fn child_class_recolors_and_darkens_the_base_pieces() {
        let child = r#"class Dark extends BaseCharacter2 {
        whites.color = FlxColor.interpolate(0xFFFFFFFF, 0xFF6F96CE, val);
        back.color = 0xFF616785;
        swap = new TextureSwap();
        swap.loadSwapImage(Paths.image('characters/r/dark/body/spritemap1'));
        body.shader = swap;"#;
        let parts = parse(&[ROBOT, child], [0.0; 2], 1.0, &|_| Some("characters/r/body".into()));
        assert_eq!(parts[0].colors, [0xFF_FFFF, 0x6F_96CE]);
        assert_eq!(parts[1].colors, [0x61_6785; 2]);
        assert_eq!(parts[3].dark.as_deref(), Some("characters/r/dark/body"));
        assert_eq!(superclass(child), Some("BaseCharacter2"));
        assert_eq!(superclass("// nada"), None);
    }

    #[test]
    fn eval_is_plain_arithmetic() {
        let env = HashMap::from([("this.x".to_string(), 10.0), ("o[0]".to_string(), 4.0)]);
        assert_eq!(eval("this.x - 95 - (-o[0] * 2)", &env), Some(-77.0));
        assert_eq!(eval("2 + 3 * 4 / 2", &env), Some(8.0));
        for bad in ["", "this.y", "1 +", "(1", "1 2", "1 / 0", "Math.round(3)", "NaN"] {
            assert_eq!(eval(bad, &env), None, "{bad}");
        }
        assert_eq!(eval(&"(".repeat(10_000), &env), None);
    }
}
