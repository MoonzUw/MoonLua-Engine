//! Props que o script de um cenário (`.hxc`) cria fora do JSON e o movimento deles: névoa e céus repetidos (`FlxBackdrop`,
//! `FlxTiledSprite`), feixes, paredes de texto.
//!
//! Como em [`crate::stage_look`], o script **não é executado**: na montagem só valem constantes, e em `onUpdate` só contas
//! com `+ - * /`, `Math.sin`/`Math.cos`, o tempo da música e um relógio (`_timer += event.elapsed`), que viram uma
//! [`Formula`]. O que não couber nisso fica parado onde a montagem o deixou.
//!
//! ```haxe
//! mist = new FlxBackdrop(Paths.image('x/mist'), 0x01);      // repete na horizontal
//! mist.setPosition(-650, -100);  mist.velocity.x = 172;  mist.scale.set(0.8, 0.8);
//! add(mist);                                                 // sem `add`, não aparece
//! mist.y = 660 + (Math.sin(_timer * 0.35) * 70);             // em onUpdate
//! ```

use crate::gfx::Blend;
use crate::script_entry::{quoted, safe_name};
use std::collections::HashMap;

/// Operações de uma conta, em notação polonesa reversa.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Num(f32),
    /// Tempo da música, em ms.
    Song,
    /// Segundos desde o começo da cena.
    Clock,
    Add,
    Sub,
    Mul,
    Div,
    Neg,
    Sin,
    Cos,
}

/// Conta que depende do tempo. Avaliar não aloca.
#[derive(Debug, Clone, PartialEq)]
pub struct Formula(Vec<Op>);

/// Pilha de uma avaliação: conta que precisar de mais é recusada na leitura.
const STACK: usize = 16;
const MAX_OPS: usize = 128;

impl Formula {
    /// Compila `text`. `vars` = outras contas do script, por nome. `None` = tem algo que não se sabe.
    fn compile(text: &str, vars: &HashMap<String, String>) -> Option<Self> {
        let mut c = Compiler { rest: text.trim(), vars, ops: Vec::new(), depth: 0 };
        c.sum()?;
        (c.rest.is_empty() && c.ops.len() <= MAX_OPS && fits(&c.ops)).then_some(Self(c.ops))
    }

    pub fn eval(&self, song_ms: f32, clock: f32) -> f32 {
        let mut s = [0.0f32; STACK];
        let mut n = 0;
        for op in &self.0 {
            match op {
                Op::Num(_) | Op::Song | Op::Clock => {
                    s[n] = match op {
                        Op::Num(v) => *v,
                        Op::Song => song_ms,
                        _ => clock,
                    };
                    n += 1;
                }
                Op::Neg => s[n - 1] = -s[n - 1],
                Op::Sin => s[n - 1] = s[n - 1].sin(),
                Op::Cos => s[n - 1] = s[n - 1].cos(),
                Op::Add | Op::Sub | Op::Mul | Op::Div => {
                    n -= 1;
                    let (a, b) = (s[n - 1], s[n]);
                    s[n - 1] = match op {
                        Op::Add => a + b,
                        Op::Sub => a - b,
                        Op::Mul => a * b,
                        _ => a / b,
                    };
                }
            }
        }
        if s[0].is_finite() { s[0] } else { 0.0 }
    }

    /// Muda com o tempo?
    fn moves(&self) -> bool {
        self.0.iter().any(|o| matches!(o, Op::Song | Op::Clock))
    }
}

/// A conta termina com um valor e nunca passa da pilha?
fn fits(ops: &[Op]) -> bool {
    let mut n = 0usize;
    for op in ops {
        match op {
            Op::Num(_) | Op::Song | Op::Clock => n += 1,
            Op::Neg | Op::Sin | Op::Cos if n >= 1 => {}
            Op::Add | Op::Sub | Op::Mul | Op::Div if n >= 2 => n -= 1,
            _ => return false,
        }
        if n > STACK {
            return false;
        }
    }
    n == 1
}

/// Nome que marca, em `vars`, uma variável somada com o tempo do frame.
const CLOCK: &str = "@clock";

struct Compiler<'a> {
    rest: &'a str,
    vars: &'a HashMap<String, String>,
    ops: Vec<Op>,
    depth: u32,
}

impl<'a> Compiler<'a> {
    fn eat(&mut self, c: char) -> bool {
        let found = self.rest.strip_prefix(c);
        self.rest = found.unwrap_or(self.rest).trim_start();
        found.is_some()
    }

    fn sum(&mut self) -> Option<()> {
        self.product()?;
        loop {
            let op = if self.eat('+') {
                Op::Add
            } else if self.eat('-') {
                Op::Sub
            } else {
                return Some(());
            };
            self.product()?;
            self.ops.push(op);
        }
    }

    fn product(&mut self) -> Option<()> {
        self.atom()?;
        loop {
            let op = if self.eat('*') {
                Op::Mul
            } else if self.eat('/') {
                Op::Div
            } else {
                return Some(());
            };
            self.atom()?;
            self.ops.push(op);
        }
    }

    fn atom(&mut self) -> Option<()> {
        self.depth += 1;
        if self.depth > 64 || self.ops.len() > MAX_OPS {
            return None; // conta maluca ou variável que depende dela mesma
        }
        if self.eat('-') {
            self.atom()?;
            self.ops.push(Op::Neg);
            return Some(());
        }
        if self.eat('(') {
            self.sum()?;
            return self.eat(')').then_some(());
        }
        let end = self.rest.find(|c: char| !(is_ident(c) || c == '.')).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest.trim_start();
        let call = match word {
            "Math.sin" | "FlxMath.fastSin" => Some(Op::Sin),
            "Math.cos" | "FlxMath.fastCos" => Some(Op::Cos),
            _ => None,
        };
        if let Some(op) = call {
            if !self.eat('(') {
                return None;
            }
            self.sum()?;
            self.ops.push(op);
            return self.eat(')').then_some(());
        }
        if word.ends_with("songPosition") {
            self.ops.push(Op::Song);
            return Some(());
        }
        if let Ok(n) = word.parse::<f32>() {
            self.ops.push(Op::Num(n));
            return n.is_finite().then_some(());
        }
        let vars = self.vars;
        let text = vars.get(word)?;
        if text == CLOCK {
            self.ops.push(Op::Clock);
            return Some(());
        }
        let after = std::mem::replace(&mut self.rest, text.trim());
        self.sum()?;
        let whole = self.rest.is_empty();
        self.rest = after;
        whole.then_some(())
    }
}

/// O que um prop faz sozinho com o tempo, e como a escala dele se comporta. O padrão é um prop comum do JSON.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Motion {
    /// Repete sem fim em cada eixo.
    pub repeat: [bool; 2],
    /// Px por segundo.
    pub velocity: [f32; 2],
    /// Espaço vazio entre duas cópias.
    pub gap: [f32; 2],
    pub x: Option<Formula>,
    pub y: Option<Formula>,
    pub angle: Option<Formula>,
    /// `scale` sem `updateHitbox()`: cresce em volta do meio da imagem, não do canto.
    pub from_center: bool,
    /// `screenCenter()`: no meio da tela, com a câmera na origem.
    pub centered: bool,
}

/// Prop criado pelo script.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptProp {
    pub name: String,
    /// Caminho em `images/`.
    pub image: String,
    pub pos: [f32; 2],
    pub scroll: [f32; 2],
    pub scale: [f32; 2],
    pub z: i32,
    pub alpha: f32,
    pub blend: Blend,
    pub color: Option<[u8; 3]>,
    pub pixel: bool,
    /// `(prefixo, quadros por segundo, repete)` da animação que toca, se for uma folha.
    pub anim: Option<(String, f32, bool)>,
    pub motion: Motion,
}

#[derive(Default)]
struct Draft {
    image: Option<String>,
    pos: [f32; 2],
    scroll: Option<[f32; 2]>,
    scale: Option<[f32; 2]>,
    z: i32,
    alpha: Option<f32>,
    blend: Option<Blend>,
    color: Option<[u8; 3]>,
    pixel: bool,
    anims: Vec<(String, String, f32, bool)>,
    playing: Option<String>,
    motion: Motion,
    hitbox: bool,
    added: bool,
    hidden: bool,
}

/// Junta o que as instruções da montagem e do `onUpdate` dizem.
#[derive(Default)]
pub struct Reader {
    order: Vec<String>,
    drafts: HashMap<String, Draft>,
    /// Conta de cada variável simples.
    vars: HashMap<String, String>,
    /// `(prop, eixo, conta)`.
    moves: Vec<(String, String, String)>,
}

impl Reader {
    /// `var x = 1;` no corpo da classe.
    pub fn class_var(&mut self, code: &str) {
        if let Some((name, value)) = assignment(code) {
            self.vars.insert(name.into(), value.into());
        }
    }

    /// Instrução direta de uma função de montagem.
    pub fn setup(&mut self, code: &str) {
        if let Some((_, inner)) = code.split_once("add(")
            && let Some(d) = inner.strip_suffix(')').and_then(|v| self.drafts.get_mut(v.trim()))
        {
            d.added = true;
            return;
        }
        if let Some((name, value)) = assignment(code) {
            if let Some((var, field)) = name.split_once('.') {
                if let Some(d) = self.drafts.get_mut(var) {
                    d.field(field, value);
                }
            } else if let Some(d) = Draft::new(value) {
                if !self.drafts.contains_key(name) {
                    self.order.push(name.into());
                }
                self.drafts.insert(name.into(), d);
            } else {
                self.vars.insert(name.into(), value.into());
            }
            return;
        }
        // `laser.scale.set(1, 4)`
        let Some((path, args)) = code.split_once('(') else { return };
        let Some((var, call)) = path.split_once('.') else { return };
        if let Some(d) = self.drafts.get_mut(var.trim()) {
            d.call(call, args.strip_suffix(')').unwrap_or(args));
        }
    }

    /// Instrução direta do `onUpdate`.
    pub fn update(&mut self, code: &str) {
        if let Some((name, value)) = code.split_once("+=").map(|(n, v)| (n.trim(), v.trim())) {
            if is_name(name) && matches!(value, "event.elapsed" | "elapsed" | "FlxG.elapsed") {
                self.vars.insert(name.into(), CLOCK.into());
            } else {
                self.vars.remove(name);
            }
            return;
        }
        let Some((name, value)) = assignment(code) else { return };
        match name.split_once('.') {
            Some((var, field)) => self.moves.push((var.into(), field.into(), value.into())),
            None => {
                self.vars.insert(name.into(), value.into());
            }
        }
    }

    /// `if (ceu != null) ceu.scrollX -= FlxG.elapsed * 22;`: a textura anda dentro do prop.
    pub fn scroll(&mut self, code: &str) {
        let Some((target, value)) = code.split_once(".scrollX ") else { return };
        let var = target.rsplit(|c: char| !is_ident(c)).next().unwrap_or_default();
        let (sign, value) = match value.split_once('=') {
            Some(("-", v)) => (-1.0, v),
            Some(("+", v)) => (1.0, v),
            _ => return,
        };
        let speed = value.split_once("elapsed").and_then(|(_, k)| match k.trim().strip_prefix('*') {
            Some(k) => number(k),
            None => k.trim().is_empty().then_some(1.0),
        });
        if let (Some(d), Some(v)) = (self.drafts.get_mut(var), speed) {
            d.motion.velocity[0] = sign * v;
        }
    }

    pub fn finish(mut self) -> Vec<ScriptProp> {
        for (var, field, value) in std::mem::take(&mut self.moves) {
            let Some(d) = self.drafts.get_mut(&var) else { continue };
            let Some(f) = Formula::compile(&value, &self.vars).filter(Formula::moves) else { continue };
            match field.as_str() {
                "x" => d.motion.x = Some(f),
                "y" => d.motion.y = Some(f),
                "angle" => d.motion.angle = Some(f),
                _ => {}
            }
        }
        let mut drafts = self.drafts;
        self.order.iter().filter_map(|name| drafts.remove(name)?.prop(name)).collect()
    }
}

impl Draft {
    /// Sprite novo. `None` = `value` não cria um.
    fn new(value: &str) -> Option<Self> {
        let mut d = Self::default();
        let args = |class: &str| value.strip_prefix(class);
        if let Some(a) = args("new FlxBackdrop(") {
            d.image = image_in(a);
            // `FlxAxes`: X = 0x01, Y = 0x10, XY = 0x11 (o padrão).
            let axes = a.split_once("0x").map_or("11", |v| v.1.get(..2).unwrap_or("11"));
            d.motion.repeat = [axes.ends_with('1'), axes.starts_with('1')];
        } else if let Some(a) = args("new FlxTiledSprite(") {
            d.image = image_in(a);
            // `(imagem, largura, altura, repeteX, repeteY)`
            let flags: Vec<bool> = a.trim_end_matches(')').rsplit(',').take(2).filter_map(|b| b.trim().parse().ok()).collect();
            d.motion.repeat = match flags.as_slice() {
                &[y, x] => [x, y],
                _ => [true, true],
            };
        } else {
            let a = args("new FlxSprite(").or_else(|| args("new FunkinSprite("))?;
            d.image = image_in(a);
            let at: Vec<&str> = a.split(')').next()?.split(',').collect();
            if let [x, y, ..] = at.as_slice() {
                // Posição que não é constante fica no zero até o `onUpdate` dizer outra.
                d.pos = [number(x).unwrap_or(0.0), number(y).unwrap_or(0.0)];
            }
        }
        Some(d)
    }

    fn field(&mut self, field: &str, value: &str) {
        let n = number(value);
        match field {
            "x" => self.pos[0] = n.unwrap_or(self.pos[0]),
            "y" => self.pos[1] = n.unwrap_or(self.pos[1]),
            "zIndex" => self.z = n.map_or(self.z, |v| v as i32),
            "alpha" => self.alpha = n.or(self.alpha),
            "blend" => self.blend = crate::stage_look::blend_number(value).or(self.blend),
            "color" => self.color = crate::stage_look::hex(value).or(self.color),
            "visible" => self.hidden = value == "false",
            "antialiasing" => self.pixel = value == "false",
            "velocity.x" => self.motion.velocity[0] = n.unwrap_or(0.0),
            "velocity.y" => self.motion.velocity[1] = n.unwrap_or(0.0),
            "frames" => self.image = image_in(value).or(self.image.take()),
            _ => {}
        }
    }

    fn call(&mut self, call: &str, args: &str) {
        let pair = || {
            let (x, y) = args.split_once(',')?;
            Some([number(x)?, number(y)?])
        };
        match call {
            "setPosition" => self.pos = pair().unwrap_or(self.pos),
            "scrollFactor.set" => self.scroll = pair().or(self.scroll),
            "velocity.set" => self.motion.velocity = pair().unwrap_or_default(),
            "scale.set" => (self.scale, self.hitbox) = (pair().or(self.scale), false),
            "updateHitbox" => self.hitbox = true,
            "screenCenter" => self.motion.centered = args.trim().is_empty(),
            "loadGraphic" => self.image = image_in(args).or(self.image.take()),
            "animation.play" => self.playing = quoted(args.trim()).map(|q| q.0.to_owned()),
            "animation.addByPrefix" => {
                let parts: Vec<&str> = args.split(',').map(str::trim).collect();
                let text = |i: usize| parts.get(i).and_then(|p| quoted(p)).map(|q| q.0.to_owned());
                if let (Some(name), Some(prefix)) = (text(0), text(1)) {
                    let fps = parts.get(2).and_then(|f| number(f)).filter(|f| *f > 0.0).unwrap_or(24.0);
                    self.anims.push((name, prefix, fps, parts.get(3) != Some(&"false")));
                }
            }
            _ => {}
        }
    }

    /// `None` = não está em cena, está apagado ou não se sabe que imagem é.
    fn prop(mut self, name: &str) -> Option<ScriptProp> {
        let alpha = self.alpha.unwrap_or(1.0).clamp(0.0, 1.0);
        if !self.added || self.hidden || alpha == 0.0 {
            return None;
        }
        // Uma folha só serve com a animação que toca.
        let anim = match self.playing {
            Some(p) => Some(self.anims.into_iter().find(|a| a.0 == p).map(|a| (a.1, a.2, a.3))?),
            None => None,
        };
        let scale = self.scale.unwrap_or([1.0; 2]);
        self.motion.from_center = !self.hitbox && scale != [1.0; 2];
        Some(ScriptProp {
            name: name.into(),
            image: self.image?,
            pos: self.pos,
            scroll: self.scroll.unwrap_or([1.0; 2]),
            scale,
            z: self.z,
            alpha,
            blend: self.blend.unwrap_or(Blend::Alpha),
            color: self.color,
            pixel: self.pixel,
            anim,
            motion: self.motion,
        })
    }
}

/// `Paths.image('x')` / `Paths.getSparrowAtlas('x')` -> `x`.
fn image_in(text: &str) -> Option<String> {
    let args = text.split_once("Paths.image(").or_else(|| text.split_once("Paths.getSparrowAtlas("))?.1;
    let path = crate::character::strip_library(quoted(args.trim_start())?.0);
    path.split('/').all(safe_name).then(|| path.to_owned())
}

/// `[var ]alvo[:Tipo] = valor` -> `(alvo, valor)`, com `alvo` de nomes separados por ponto.
fn assignment(code: &str) -> Option<(&str, &str)> {
    let (target, value) = code.split_once(" = ")?;
    let name = target.split(':').next()?.split_whitespace().last()?;
    let simple = name.split('.').all(is_name);
    simple.then(|| (name, value.trim()))
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_ident)
}

fn number(s: &str) -> Option<f32> {
    s.trim().parse().ok().filter(|n: &f32| n.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage_look::parse;

    const MIST: &str = r#"class S extends Stage {
      var mist:FlxBackdrop; var laser:FlxSprite; var _timer:Float = 0; var home = 1600; var side = 0;
      override function buildStage() {
        super.buildStage();
        mist = new FlxBackdrop(Paths.image('a/mist'), 0x01);
        mist.setPosition(-650, -100); mist.scrollFactor.set(1.2, 1.1); mist.zIndex = 1000; mist.blend = 0;
        mist.color = 0xFF5c5c5c; mist.alpha = 0.6; mist.velocity.x = 172; mist.scale.set(0.8, 0.8);
        this.add(mist);
        sky = new FlxTiledSprite(Paths.image('a/sky'), 2922, 718, true, false);
        sky.setPosition(-650, -375); sky.zIndex = 10;
        PlayState.instance.currentStage.add(sky);
        laser = new FlxSprite(home, -500).loadGraphic(Paths.image('a/ray'));
        laser.updateHitbox(); laser.frames = Paths.getSparrowAtlas('a/ray');
        laser.animation.addByPrefix('idle', 'ray beam', 12, true); laser.animation.play('idle');
        laser.scale.set(1, 4); laser.alpha = 1; add(laser);
        var wall = new FlxBackdrop((Paths.image('a/wall')), 0x10, 0, 0);
        wall.velocity.set(0,-2000); wall.scale.set(2, 2); wall.updateHitbox(); wall.screenCenter(); add(wall);
        lost = new FlxBackdrop(Paths.image('a/lost'), 0x11);
        off = new FlxSprite(0, 0, Paths.image('a/off')); off.alpha = 0; add(off);
        if (x) { extra = new FlxSprite(0, 0, Paths.image('a/x')); add(extra); }
      }
      override function onUpdate(event:UpdateScriptEvent) {
        super.onUpdate(event);
        _timer += event.elapsed;
        mist.y = 660 + (Math.sin(_timer * 0.5) * 70);
        if (sky != null) sky.scrollX -= FlxG.elapsed * 22;
        laser.angle = turn; laser.x = home + side * 2;
        side = 1 - Math.sin((Conductor.instance.songPosition  / 2500) * 10) * 100 ;
        turn = 1 + Math.sin((Conductor.instance.songPosition / 500) * 1) * 10;
        mist.x = FlxG.random.float(0, 1);
      }
    }"#;

    #[test]
    fn reads_the_props_a_script_builds_and_how_they_move() {
        let props = parse(MIST).script_props;
        let names: Vec<&str> = props.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["mist", "sky", "laser", "wall"], "sem `add`, apagado ou em condição: fora");
        let [mist, sky, laser, wall] = props.as_slice() else { panic!() };
        assert_eq!((mist.image.as_str(), mist.pos, mist.scroll, mist.scale, mist.z), ("a/mist", [-650.0, -100.0], [1.2, 1.1], [0.8; 2], 1000));
        assert_eq!((mist.blend, mist.alpha, mist.color), (Blend::Additive, 0.6, Some([0x5C; 3])));
        assert_eq!((mist.motion.repeat, mist.motion.velocity, mist.motion.from_center), ([true, false], [172.0, 0.0], true));
        assert!(mist.motion.x.is_none(), "sorteio não é conta");
        let y = mist.motion.y.as_ref().unwrap();
        assert!((y.eval(9e5, 0.0) - 660.0).abs() < 1e-3 && (y.eval(0.0, std::f32::consts::PI) - 730.0).abs() < 1e-3);
        assert_eq!((sky.motion.repeat, sky.motion.velocity), ([true, false], [-22.0, 0.0]));
        assert_eq!((laser.pos, laser.anim.clone()), ([0.0, -500.0], Some(("ray beam".into(), 12.0, true))));
        assert!((laser.motion.x.as_ref().unwrap().eval(0.0, 5.0) - 1602.0).abs() < 1e-3);
        assert!((laser.motion.angle.as_ref().unwrap().eval(500.0 * std::f32::consts::FRAC_PI_2, 0.0) - 11.0).abs() < 1e-3);
        assert_eq!((wall.motion.repeat, wall.motion.velocity), ([false, true], [0.0, -2000.0]));
        assert!(wall.motion.centered && !wall.motion.from_center);
    }

    #[test]
    fn odd_formulas_are_refused() {
        let vars: HashMap<String, String> = [("a", "b + 1"), ("b", "a + 1"), ("t", CLOCK)].map(|(k, v)| (k.into(), v.into())).into();
        for bad in ["", "a", "1 +", "(1", "x", "Math.sin 1", "Math.tan(1)", "1 1", "FlxG.random.int(0, 1)"] {
            assert_eq!(Formula::compile(bad, &vars), None, "{bad}");
        }
        assert_eq!(Formula::compile(&"(".repeat(200), &vars), None);
        assert_eq!(Formula::compile(&format!("{}1{}", "1 + (".repeat(20), ")".repeat(20)), &vars), None, "fundo demais");
        assert_eq!(Formula::compile("-(2 + 4) * t / 0", &vars).unwrap().eval(0.0, 1.0), 0.0, "infinito vira 0");
    }
}
