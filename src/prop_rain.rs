//! Objetos que caem sobre o cenário num trecho da música (a chuva de doces), lidos do `.hxc` do cenário **sem executá-lo**.
//!
//! Vale para qualquer cenário que faça isso do mesmo jeito: uma lista de imagens (`Array<String>`), uma função que sorteia uma
//! delas e lhe dá velocidade, um temporizador que chama a função, e um `onBeatHit` que liga e desliga a chuva. O cenário pode
//! ainda acender uma imagem sobre a tela enquanto chove. Nada aloca durante a música.

use macroquad::math::{vec2, Vec2};

use crate::gfx::{Blend, RenderList, SpriteParams, Tex, TextureStore};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::script_entry::quoted;
use crate::sparrow::load_tex;
use crate::stage::find_layer_image;
use crate::stage_look::SongContext;
use crate::stage_script::Rng;

/// Faixa sorteada (`FlxG.random.float(a, b)`); número fixo = as duas pontas iguais.
type Span = [f32; 2];

#[derive(Debug, Clone, PartialEq)]
pub struct RainSpec {
    pub images: Vec<String>,
    /// Beats em que começa e em que para.
    pub beats: [i64; 2],
    pub interval: f32,
    pub max: usize,
    /// `x = sorteio(0, largura - imagem) + shift`.
    pub width: f32,
    pub shift: f32,
    /// `y = altura da imagem - lift`.
    pub lift: f32,
    pub fall: Span,
    pub gravity: f32,
    pub scale: Span,
    pub spin: Span,
    /// Some abaixo daqui; começa a apagar em `fade[0]` e leva `fade[1]` px.
    pub floor: f32,
    pub fade: [f32; 2],
    /// Imagem sobre a tela enquanto chove, com a opacidade a que chega em 1 s.
    pub overlay: Option<(String, f32)>,
}

/// Corpo da função `name`.
fn body<'a>(code: &'a str, name: &str) -> Option<&'a str> {
    let at = code.find(&format!("function {name}("))?;
    block(&code[at..])
}

/// Do primeiro `{` de `s` até a chave que o fecha (sem elas).
fn block(s: &str) -> Option<&str> {
    let open = s.find('{')?;
    let mut depth = 0;
    for (i, c) in s[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(&s[open + 1..open + i]);
        }
    }
    None
}

fn first_number(s: &str) -> Option<f32> {
    let at = s.find(|c: char| c.is_ascii_digit())?;
    let at = if s[..at].ends_with('-') { at - 1 } else { at };
    let end = s[at + 1..].find(|c: char| !c.is_ascii_digit() && c != '.').map_or(s.len(), |i| at + 1 + i);
    s[at..end].parse().ok()
}

/// `x = random.float(a, b)`, `x = 50` -> faixa.
fn span(value: &str) -> Option<Span> {
    match value.split_once("random.float(") {
        Some((_, args)) => {
            let (a, b) = args.split_once(',')?;
            Some([first_number(a)?, first_number(b)?])
        }
        None => first_number(value).map(|n| [n, n]),
    }
}

/// `if (variação == 'x') { .. } else { .. }`: fica só o ramo que vale para `cx`. `None` = condição de outra coisa.
fn pick_branch(code: &str, cx: &SongContext) -> String {
    let mut out = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(at) = rest.find("if (") {
        let (before, tail) = rest.split_at(at);
        out.push_str(before);
        let head = &tail[..tail.find('{').unwrap_or(tail.len())];
        let wants = head.contains("currentVariation").then(|| head.find(['\'', '"']).and_then(|i| quoted(&head[i..]))).flatten();
        let (Some((want, _)), Some(yes), false) = (wants, block(tail), head.contains(';')) else {
            out.push_str(&tail[..4]);
            rest = &tail[4..];
            continue;
        };
        let after = &tail[tail.find('{').unwrap_or(0) + yes.len() + 2..];
        let other = after.trim_start().strip_prefix("else").and_then(|e| Some((block(e)?, e)));
        let holds = cx.variation.as_deref() == Some(want);
        out.push_str(match (holds, &other) {
            (true, _) => yes,
            (false, Some((no, _))) => no,
            (false, None) => "",
        });
        rest = match other {
            Some((no, e)) => &e[e.find('{').unwrap_or(0) + no.len() + 2..],
            None => after,
        };
    }
    out.push_str(rest);
    out
}

/// Textos de uma lista `['a', 'b']`.
fn list(s: &str) -> Vec<String> {
    let Some(mut rest) = s.split_once('[').and_then(|(_, r)| r.split_once(']')).map(|(l, _)| l) else { return Vec::new() };
    let mut out = Vec::new();
    while let Some((item, after)) = rest.find(['\'', '"']).and_then(|i| quoted(&rest[i..])) {
        out.push(item.to_owned());
        rest = after;
    }
    out
}

/// Valor da última atribuição a `name` (`name = ...;` ou `name:Tipo = ...;`) que vale para `cx`.
fn images_of(code: &str, name: &str, cx: &SongContext) -> Vec<String> {
    let mut out = Vec::new();
    // `if (variação == 'x')` numa linha só vale para a seguinte.
    let mut only: Option<bool> = None;
    for line in code.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with("if (") && line.contains("currentVariation") && line.ends_with(')') {
            let want = line.find(['\'', '"']).and_then(|i| quoted(&line[i..])).map(|(w, _)| w);
            only = Some(want.is_some() && want == cx.variation.as_deref());
            continue;
        }
        let valid = only.take().unwrap_or(true);
        let target = line.trim_start_matches("public ").trim_start_matches("var ");
        let rest = target.strip_prefix(name).filter(|r| r.starts_with([' ', ':', '=']));
        if let Some((_, value)) = rest.and_then(|r| r.split_once('=')).filter(|_| valid) {
            let l = list(value);
            if !l.is_empty() {
                out = l;
            }
        }
    }
    out
}

/// Lê a chuva do script de um cenário. `None` = ele não tem uma (ou faz de um jeito que não se reconhece).
pub fn parse(script: &str, cx: &SongContext) -> Option<RainSpec> {
    let code: String = script.lines().map(|l| l.split_once("//").map_or(l, |(c, _)| c)).collect::<Vec<_>>().join("\n");
    // A função que sorteia uma imagem e a faz cair.
    let mut found = None;
    let mut rest = code.as_str();
    while let Some(at) = rest.find("function ") {
        rest = &rest[at + 9..];
        let name = &rest[..rest.find('(')?];
        let Some(b) = body(&code, name) else { continue };
        if b.contains("Paths.image('") && b.contains("velocity.y =") && b.contains("random.int(0,") {
            found = Some((name, b));
            break;
        }
    }
    let (spawn, raw) = found?;
    let b = pick_branch(raw, cx);
    let value = |key: &str| b.split(';').find_map(|s| s.split_once('=').filter(|(l, _)| l.trim().ends_with(key)).map(|(_, v)| v.trim().to_owned()));
    let (_, art) = b.split_once("Paths.image(")?;
    let (prefix, after) = quoted(art)?;
    let chosen = after.trim_start().strip_prefix('+')?.trim_start();
    let chosen = &chosen[..chosen.find(')')?];
    // `var escolhida = LISTA[sorteio]`.
    let source = value(chosen.trim())?;
    let images: Vec<String> = images_of(&code, source.split_once('[')?.0.trim(), cx).iter().map(|n| format!("{prefix}{n}")).collect();
    if images.is_empty() {
        return None;
    }
    let x = value(".x")?;
    // `sorteio(0, FlxG.width * 2 - imagem.width) - 500`.
    let times = x.split_once("FlxG.width *").and_then(|(_, r)| first_number(r)).unwrap_or(1.0);
    let shift = x.rsplit_once(')').and_then(|(_, r)| Some(first_number(r)? * if r.contains('-') { -1.0 } else { 1.0 })).unwrap_or(0.0);
    let lift = value(".y").and_then(|y| first_number(y.rsplit_once('-')?.1)).unwrap_or(0.0);
    // A escala costuma vir de outra variável.
    let scale = value("scale.x").and_then(|v| span(&v).or_else(|| span(&value(&v)?))).unwrap_or([1.0, 1.0]);

    // O temporizador que chama a função.
    let at = code.find(&format!("{spawn}();"))?;
    let interval = code[..at].rfind(".start(").and_then(|i| first_number(&code[i + 7..])).filter(|n| *n > 0.0)?;
    let max = b.lines().find(|l| l.contains(".length >=")).and_then(|l| first_number(l.split_once(">=")?.1)).unwrap_or(100.0) as usize;

    // Quem liga e desliga: a variável da primeira condição da função.
    let flag = b.split_once("if (!")?.1;
    let flag = &flag[..flag.find(|c: char| !c.is_alphanumeric() && c != '_')?];
    let beats_code = body(&code, "onBeatHit")?;
    let mut beats = [None; 2];
    let mut overlay = None;
    for case in beats_code.split("case ").skip(1) {
        let Some(beat) = first_number(case).map(|n| n as i64) else { continue };
        for st in case.split(';').map(|s| s.rsplit([':', '\n']).next().unwrap_or("").trim()) {
            match st.split_once('=').filter(|(l, _)| l.trim() == flag).map(|(_, r)| r.trim()) {
                Some("true") => beats[0] = beats[0].or(Some(beat)),
                Some("false") => beats[1] = beats[1].or(Some(beat)),
                _ => {}
            }
            if beats[0] == Some(beat) && overlay.is_none() {
                overlay = st.strip_suffix("()").and_then(|f| overlay_of(body(&code, f)?, cx));
            }
        }
    }
    let height_times = |k: &str| code.split_once(k).and_then(|(_, r)| first_number(r));
    Some(RainSpec {
        images,
        beats: [beats[0]?, beats[1].unwrap_or(i64::MAX)],
        interval,
        max: max.clamp(1, 400),
        width: VIRTUAL_W * times,
        shift,
        lift,
        fall: value("velocity.y").and_then(|v| span(&v))?,
        gravity: value("acceleration.y").and_then(|v| first_number(&v)).unwrap_or(0.0),
        scale,
        spin: value("angularVelocity").and_then(|v| span(&v)).unwrap_or([0.0, 0.0]),
        floor: VIRTUAL_H * height_times(".y > FlxG.height *").unwrap_or(2.0),
        fade: [VIRTUAL_H - height_times("= FlxG.height -").unwrap_or(0.0), 300.0],
        overlay,
    })
}

/// Imagem que a função põe sobre a tela, escolhida pela variação, e a opacidade do `tween`.
fn overlay_of(b: &str, cx: &SongContext) -> Option<(String, f32)> {
    let (prefix, after) = quoted(b.split_once("Paths.image(")?.1)?;
    let variation = cx.variation.as_deref().unwrap_or("default");
    let name = if after.trim_start().starts_with('+') {
        let case = b.split("case ").skip(1).find(|c| quoted(c).is_some_and(|(v, _)| v == variation))?;
        quoted(case.split_once(':')?.1.trim_start())?.0
    } else {
        ""
    };
    let alpha = b.split_once("{alpha:").and_then(|(_, r)| first_number(r)).unwrap_or(1.0);
    Some((format!("{prefix}{name}"), alpha))
}

#[derive(Clone, Copy, Debug)]
struct Drop {
    tex: usize,
    pos: Vec2,
    fall: f32,
    scale: f32,
    angle: f32,
    spin: f32,
}

pub struct PropRain {
    spec: RainSpec,
    textures: Vec<Tex>,
    overlay: Option<Tex>,
    drops: Vec<Drop>,
    on: bool,
    timer: f32,
    /// 0..1: quanto da imagem sobre a tela já acendeu.
    glow: f32,
    rng: Rng,
}

impl PropRain {
    pub fn load(store: &mut dyn TextureStore, stage: &str, directory: Option<&str>, cx: &SongContext, seed: u64) -> Option<Self> {
        let spec = parse(&crate::script_entry::stage_script(stage)?, cx)?;
        let mut image = |name: &str| load_tex(store, &find_layer_image(name, directory)?).map_err(|e| eprintln!("[stage] {e}")).ok();
        let textures: Vec<Tex> = spec.images.iter().filter_map(|n| image(n)).collect();
        let overlay = spec.overlay.as_ref().and_then(|(n, _)| image(n));
        if textures.is_empty() {
            overlay.iter().for_each(|t| store.release(t.id));
            return None;
        }
        Some(Self { drops: Vec::with_capacity(spec.max), textures, overlay, spec, on: false, timer: 0.0, glow: 0.0, rng: Rng::new(seed) })
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.textures.drain(..).chain(self.overlay.take()).for_each(|t| store.release(t.id));
    }

    pub fn reset(&mut self) {
        self.drops.clear();
        (self.on, self.timer, self.glow) = (false, 0.0, 0.0);
    }

    pub fn on_beat(&mut self, beat: i64) {
        self.on = (self.spec.beats[0]..self.spec.beats[1]).contains(&beat);
    }

    fn pick(&mut self, [a, b]: Span) -> f32 {
        a + (b - a) * self.rng.next_f32()
    }

    fn spawn(&mut self) {
        if self.drops.len() >= self.spec.max || self.textures.is_empty() {
            return;
        }
        let tex = self.rng.range(0, self.textures.len() as i64 - 1) as usize;
        let t = self.textures[tex];
        let (fall, scale, spin, width, shift, lift) = (self.spec.fall, self.spec.scale, self.spec.spin, self.spec.width, self.spec.shift, self.spec.lift);
        let drop = Drop {
            tex,
            pos: vec2(self.pick([0.0, width - t.w]) + shift, t.h - lift),
            fall: self.pick(fall),
            scale: self.pick(scale),
            angle: self.pick([0.0, 360.0]),
            spin: self.pick(spin),
        };
        self.drops.push(drop);
    }

    pub fn update(&mut self, dt: f32) {
        self.timer += dt;
        // Um quadro lento não despeja tudo de uma vez.
        self.timer = self.timer.min(self.spec.interval * 4.0);
        while self.timer >= self.spec.interval {
            self.timer -= self.spec.interval;
            if self.on {
                self.spawn();
            }
        }
        self.glow = (self.glow + if self.on { dt } else { -dt }).clamp(0.0, 1.0);
        let (gravity, floor) = (self.spec.gravity, self.spec.floor);
        self.drops.retain_mut(|d| {
            d.fall += gravity * dt;
            d.pos.y += d.fall * dt;
            d.angle += d.spin * dt;
            d.pos.y <= floor
        });
    }

    /// Os que caem, por cima do cenário e dos personagens, na câmera do mundo.
    pub fn render(&self, out: &mut RenderList) {
        for d in &self.drops {
            let alpha = 1.0 - ((d.pos.y - self.spec.fade[0]) / self.spec.fade[1]).clamp(0.0, 1.0);
            let color = 0xFFFF_FF00 | (alpha * 255.0) as u32;
            if color & 0xFF == 0 {
                continue;
            }
            let t = self.textures[d.tex];
            // `scale` do Flixel: em torno do meio.
            let size = vec2(t.w, t.h) * d.scale;
            let p = d.pos + (vec2(t.w, t.h) - size) / 2.0;
            let params = SpriteParams { dest_size: Some([size.x, size.y]), rotation: d.angle.to_radians(), ..Default::default() };
            out.sprite(t, p.x, p.y, color, &params, Blend::Alpha);
        }
    }

    /// O clarão, na câmera da tela.
    pub fn render_overlay(&self, out: &mut RenderList) {
        if let (Some(t), Some((_, alpha))) = (self.overlay, &self.spec.overlay)
            && self.glow > 0.0
        {
            let a = (alpha * self.glow * 255.0) as u32;
            out.sprite(t, 0.0, 0.0, 0xFFFF_FF00 | a.min(255), &SpriteParams::default(), Blend::Additive);
        }
    }

    pub fn count(&self) -> usize {
        self.drops.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = r#"
class S extends Stage {
  var things:Array<String> = ['leaf', 'stick'];
  function onCreate(event) {
    timer = new FlxTimer();
    timer.start(0.2, function(_) {
      dropThing();
    }, 0);
    if (PlayState.instance.currentVariation == 'pico')
      things = ['shell'];
  }
  function dropThing() {
    if (!raining || paused) return;
    if (live.length >= 50) return;
    var which = things[FlxG.random.int(0, things.length - 1)];
    var t = new FlxSprite();
    var size:Int;
    t.loadGraphic(Paths.image('fall/' + which));
    if (PlayState.instance.currentVariation == 'pico')
    {
      size = FlxG.random.float(0.75, 1);
      t.y = t.height - 800;
    }
    else
    {
      size = FlxG.random.float(1, 1.5);
      t.y = t.height - 600;
    }
    t.x = FlxG.random.float(0, FlxG.width * 2 - t.width) - 500;
    t.velocity.y = FlxG.random.float(400, 700);
    t.acceleration.y = 50;
    t.scale.x = size;
    t.angularVelocity = FlxG.random.float(-300, 300);
    add(t);
  }
  function onUpdate(event) {
    if (t.y > FlxG.height * 2) { remove(t); }
    var fade = FlxG.height - 150;
  }
  function onBeatHit(event) {
    switch (event.beat) {
      case 72:
        raining = true;
        light();
      case 136:
        raining = false;
    }
  }
  function light() {
    var name = switch (PlayState.instance.currentVariation) {
      case 'default': 'warm';
      case 'pico': 'cold';
      default: null;
    };
    g = new FunkinSprite(0, 0).loadGraphic(Paths.image('fall/' + name));
    FlxTween.tween(g, {alpha: 0.5}, 1);
  }
}"#;

    fn cx(v: &str) -> SongContext {
        SongContext { song: Some("s".into()), variation: Some(v.into()) }
    }

    #[test]
    fn reads_the_rain_of_each_variation() {
        let d = parse(SCRIPT, &cx("default")).unwrap();
        assert_eq!(d.images, ["fall/leaf", "fall/stick"]);
        assert_eq!((d.beats, d.interval, d.max), ([72, 136], 0.2, 50));
        assert_eq!((d.width, d.shift, d.lift), (2560.0, -500.0, 600.0));
        assert_eq!((d.fall, d.gravity, d.scale, d.spin), ([400.0, 700.0], 50.0, [1.0, 1.5], [-300.0, 300.0]));
        assert_eq!((d.floor, d.fade[0]), (1440.0, 570.0));
        assert_eq!(d.overlay, Some(("fall/warm".into(), 0.5)));
        let p = parse(SCRIPT, &cx("pico")).unwrap();
        assert_eq!((p.images.as_slice(), p.lift, p.scale), (["fall/shell".to_string()].as_slice(), 800.0, [0.75, 1.0]));
        assert_eq!(p.overlay.map(|o| o.0).as_deref(), Some("fall/cold"));
        assert!(parse("class S extends Stage { function onBeatHit(e) {} }", &cx("default")).is_none());
    }

    #[test]
    fn rains_only_between_the_beats() {
        let mut r = PropRain {
            spec: parse(SCRIPT, &cx("default")).unwrap(),
            textures: vec![Tex { id: crate::gfx::TexId(1), w: 50.0, h: 50.0 }],
            overlay: None,
            drops: Vec::with_capacity(50),
            on: false,
            timer: 0.0,
            glow: 0.0,
            rng: Rng::new(3),
        };
        let go = |r: &mut PropRain, s: f32| (0..(s * 60.0) as u32).for_each(|_| r.update(1.0 / 60.0));
        r.on_beat(71);
        go(&mut r, 1.0);
        assert_eq!(r.count(), 0);
        r.on_beat(72);
        go(&mut r, 2.0);
        assert!((8..=11).contains(&r.count()), "{}", r.count());
        r.on_beat(136);
        go(&mut r, 8.0);
        assert_eq!((r.count(), r.glow), (0, 0.0));
    }
}
