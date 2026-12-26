//! Cartão atrás do DJ no Freeplay (`scripts/players/backcards/*.hxc`), lido **sem executar** o script: cor do cartão, textos
//! que correm, imagens que se repetem, brilho da batida e o efeito da confirmação, com os números que o script declara.
//!
//! Vale para qualquer personagem: a classe é a que chama `super("<id>")`. O que a leitura não entender fica de fora; sem
//! script, vale o cartão padrão do jogo.

use std::collections::HashMap;

use moonz_select::assets::AssetBank;
use moonz_select::engine::{RigMark, Vfs};
use moonz_select::state::data::{CardConfirm, CardDef, CardKind, CardLayer};
use moonz_select::tuning::layout::freeplay as L;
use moonz_select::view::painter::Blend;
use moonz_select::view::UiAssets;

use super::vfs::Roots;
use crate::support::eval;

/// Altura da faixa laranja (`orangeBackShit.y`), citada pelos scripts.
const BAR_Y: &str = "440";

/// Peça ainda em texto: o que o script disse de cada variável.
#[derive(Clone, Debug, Default, PartialEq)]
struct Item {
    x: f32,
    y: f32,
    color: Option<u32>,
    alpha: Option<f32>,
    blend: Option<Blend>,
    scale: Option<[f32; 2]>,
    velocity: [f32; 2],
    speed: Option<f32>,
    flip_x: bool,
    art: Option<Art>,
}

#[derive(Clone, Debug, PartialEq)]
enum Art {
    Text { index: usize, width: f32, bold: bool, size: f32 },
    Image { path: String, gap: Option<[f32; 2]> },
    /// Folha Sparrow; o prefixo vem do `addByPrefix`.
    Sheet { path: String, gap: Option<[f32; 2]>, prefix: String, fps: f32 },
    Atlas(String),
}

/// Script já lido.
#[derive(Clone, Debug, Default, PartialEq)]
struct Script {
    items: HashMap<String, Item>,
    /// Nomes na ordem dos `add(..)`.
    added: Vec<String>,
    color: Option<u32>,
    /// Peças que piscam na batida: `(nome, começa apagada)`.
    beat: Vec<(String, bool)>,
}

/// Script sem comentários de linha.
fn code_of(text: &str) -> String {
    text.lines().map(|l| l.split_once("//").map_or(l, |(c, _)| c)).collect::<Vec<_>>().join("\n")
}

/// Argumentos de `call(` em `s`, separados nas vírgulas de fora.
fn args<'a>(s: &'a str, call: &str) -> Option<Vec<&'a str>> {
    let body = &s[s.find(call)? + call.len()..];
    let (mut depth, mut start, mut out) = (0i32, 0, Vec::new());
    for (i, c) in body.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' if depth == 0 => {
                out.push(body[start..i].trim());
                return Some(out);
            }
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(body[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    None
}

fn text_in_quotes(s: &str) -> Option<String> {
    crate::script_entry::quoted(s).map(|(q, _)| q.to_owned())
}

/// Conta simples com as medidas que os cartões citam.
fn number(s: &str) -> Option<f32> {
    let s = s.replace("FreeplayState.CUTOUT_WIDTH", "0").replace("FreeplayState.DJ_POS_MULTI", "0.44");
    let s = s.replace("FlxG.width", "1280").replace("FlxG.height", "720").replace("orangeBackShit.y", BAR_Y).replace("+ -", "- ");
    eval(&s, &HashMap::new())
}

/// `0xAARRGGBB` ou `0xRRGGBB` -> `0xRRGGBBAA`.
fn color(s: &str) -> Option<u32> {
    let h = s.trim().strip_prefix("0x")?;
    let v = u32::from_str_radix(h, 16).ok()?;
    Some((v << 8) | 0xFF)
}

fn blend(s: &str) -> Option<Blend> {
    match s.trim().rsplit('.').next()? {
        "0" | "ADD" | "12" | "SCREEN" => Some(Blend::Additive),
        "9" | "MULTIPLY" => Some(Blend::Multiply),
        _ => None,
    }
}

/// Corpo da função `name` (entre chaves).
fn function<'a>(code: &'a str, name: &str) -> Option<&'a str> {
    let at = code.find(&format!("function {name}("))?;
    let open = at + code[at..].find('{')?;
    let mut depth = 0;
    for (i, c) in code[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&code[open + 1..open + i]);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

impl Script {
    fn parse(text: &str) -> Self {
        let code = code_of(text);
        let mut out = Self::default();
        // `var bitmap = ...Paths.image('x')`: a imagem chega ao `loadGraphic` por outro nome.
        let mut images: HashMap<String, String> = HashMap::new();
        for body in ["new", "onCreate", "introDone"].iter().filter_map(|f| function(&code, f)) {
            for st in body.split(';') {
                out.statement(st.trim(), &mut images);
            }
        }
        if let Some(body) = function(&code, "beatHit") {
            let blinks: Vec<&str> = body.split(';').filter_map(|s| args(s, "cancelTweensOf(")?.first().copied()).collect();
            for name in blinks {
                let dark = body.split(';').any(|s| s.trim().strip_prefix(name).is_some_and(|r| r.replace(' ', "") == ".alpha=0"));
                out.beat.push((name.to_owned(), dark));
            }
        }
        out
    }

    fn statement(&mut self, st: &str, images: &mut HashMap<String, String>) {
        if let Some(a) = st.strip_prefix("add(").and_then(|_| args(st, "add(")) {
            if let Some(name) = a.first().filter(|n| is_name(n)) {
                self.added.push((*name).to_owned());
            }
            return;
        }
        let assign = st.split_once('=').filter(|(_, r)| !r.starts_with('='));
        if let Some((left, right)) = assign {
            let (left, right) = (left.trim().trim_start_matches("var ").trim(), right.trim());
            if is_name(left) {
                self.create(left, right, images);
                return;
            }
            if left == "pinkBack.color" {
                self.color = color(right).or(self.color);
                return;
            }
        }
        let Some((name, rest)) = st.split_once('.').filter(|(n, _)| is_name(n.trim())) else { return };
        let Some(it) = self.items.get_mut(name.trim()) else { return };
        if let Some(a) = args(rest, "setPosition(") {
            if let [x, y] = a[..] {
                (it.x, it.y) = (number(x).unwrap_or(0.0), number(y).unwrap_or(0.0));
            }
        } else if let Some(a) = args(rest, "scale.set(") {
            let v: Vec<f32> = a.iter().filter_map(|s| number(s)).collect();
            it.scale = v.first().map(|x| [*x, v.get(1).copied().unwrap_or(*x)]);
        } else if let Some(a) = args(rest, "addByPrefix(") {
            // Vale a animação `base`, ou a primeira.
            if let (Some(Art::Sheet { prefix, fps, .. }), [name, p, more @ ..]) = (&mut it.art, &a[..])
                && let Some(p) = text_in_quotes(p)
                && (prefix.is_empty() || text_in_quotes(name).as_deref() == Some("base"))
            {
                *prefix = p;
                *fps = more.first().and_then(|f| number(f)).unwrap_or(24.0);
            }
        } else if let Some((prop, value)) = assign.and_then(|_| rest.split_once('=')) {
            let (prop, value) = (prop.trim(), value.trim());
            match prop {
                "x" => it.x = number(value).unwrap_or(it.x),
                "y" => it.y = number(value).unwrap_or(it.y),
                "alpha" => it.alpha = number(value),
                "blend" => it.blend = blend(value),
                "color" | "funnyColor" => it.color = color(value),
                "speed" => it.speed = number(value),
                "flipX" => it.flip_x = value == "true",
                "velocity.x" => it.velocity[0] = number(value).unwrap_or(0.0),
                "velocity.y" => it.velocity[1] = number(value).unwrap_or(0.0),
                "frames" => {
                    let gap = match &it.art {
                        Some(Art::Image { gap, .. }) => *gap,
                        _ => None,
                    };
                    it.art = args(value, "getSparrowAtlas(")
                        .and_then(|a| text_in_quotes(a.first()?))
                        .map(|path| Art::Sheet { path, gap, prefix: String::new(), fps: 24.0 });
                }
                _ => {}
            }
        }
    }

    fn create(&mut self, name: &str, right: &str, images: &mut HashMap<String, String>) {
        let image = || args(right, "Paths.image(").and_then(|a| text_in_quotes(a.first()?));
        let pos = |a: &[&str]| (a.first().and_then(|s| number(s)).unwrap_or(0.0), a.get(1).and_then(|s| number(s)).unwrap_or(0.0));
        let mut it = Item::default();
        if let Some(a) = args(right, "new BGScrollingText(") {
            (it.x, it.y) = pos(&a);
            let index = a.get(2).and_then(|t| args(t, "getFreeplayDJText(")?.first()?.parse().ok());
            let Some(index) = index else { return };
            it.art = Some(Art::Text {
                index,
                width: a.get(3).and_then(|s| number(s)).unwrap_or(640.0),
                bold: a.get(4) == Some(&"true"),
                size: a.get(5).and_then(|s| number(s)).unwrap_or(48.0),
            });
        } else if let Some(a) = args(right, "new FlxBackdrop(") {
            let space = |i: usize| a.get(i).and_then(|s| number(s)).unwrap_or(0.0);
            it.art = Some(Art::Image { path: image().unwrap_or_default(), gap: Some([space(2), space(3)]) });
        } else if let Some(a) = args(right, "createTextureAtlas(") {
            (it.x, it.y) = pos(&a);
            it.art = a.get(2).and_then(|s| text_in_quotes(s)).map(Art::Atlas);
        } else if let Some(a) = args(right, "createSparrow(") {
            (it.x, it.y) = pos(&a);
            it.art = a.get(2).and_then(|s| text_in_quotes(s)).map(|path| Art::Sheet { path, gap: None, prefix: String::new(), fps: 24.0 });
        } else if let Some(a) = args(right, "new FlxSprite(").or_else(|| args(right, "new FunkinSprite(")) {
            if a.len() >= 2 {
                (it.x, it.y) = pos(&a);
            }
            let by_name = || args(right, "loadGraphic(").and_then(|g| images.get(*g.first()?).cloned());
            it.art = image().or_else(by_name).map(|path| Art::Image { path, gap: None });
        } else {
            if let Some(p) = image() {
                images.insert(name.to_owned(), p);
            }
            return;
        }
        self.items.insert(name.to_owned(), it);
    }
}

/// Texto do script do cartão de `player`.
fn find_script(roots: &Roots, player: &str) -> Option<String> {
    let ids = [format!("super(\"{player}\")"), format!("super('{player}')")];
    roots.all().flat_map(|r| ["scripts/players/backcards", "scripts/players"].map(|d| r.join(d))).find_map(|dir| {
        let mut files: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
        files.sort();
        files.into_iter().filter(|p| p.extension().is_some_and(|x| x == "hxc")).find_map(|p| {
            let text = std::fs::read_to_string(p).ok()?;
            let code = code_of(&text);
            (code.contains("extends BackingCard") && ids.iter().any(|i| code.contains(i.as_str()))).then_some(text)
        })
    })
}

/// Cartão de `player`. `texts` = `freeplayDJ.text1..3`.
pub fn load(roots: &Roots, bank: &mut AssetBank, vfs: &mut dyn Vfs, ui: &UiAssets, player: &str, texts: &[String; 3]) -> CardDef {
    let Some(text) = find_script(roots, player) else { return CardDef::default() };
    let script = Script::parse(&text);
    let has = |n: &str| script.added.iter().any(|a| a == n);
    let mut card = CardDef {
        // Sem o cartão rosa na cena, o fundo é só o que o script puser.
        color: if has("pinkBack") { script.color.unwrap_or(CardDef::default().color) } else { 0 },
        bar: has("orangeBackShit"),
        ..CardDef::default()
    };
    for name in &script.added {
        let Some(it) = script.items.get(name) else { continue };
        let confirms = name.to_lowercase().contains("confirm");
        let tint = {
            let c = it.color.unwrap_or(u32::MAX);
            let a = (it.alpha.unwrap_or(1.0).clamp(0.0, 1.0) * 255.0).round() as u32;
            (c & 0xFFFF_FF00) | a
        };
        let beat = script.beat.iter().find(|(n, _)| n == name).map(|(_, dark)| *dark);
        let scale = it.scale.unwrap_or([1.0; 2]);
        let mut tint_layer = tint;
        let kind = match &it.art {
            Some(Art::Text { index, width, bold, size }) => {
                let font = if *bold { ui.title_bold } else { ui.title };
                let Some(text) = index.checked_sub(1).and_then(|i| texts.get(i)).filter(|t| !t.is_empty()) else { continue };
                let step = vfs.text_width(font, *size, text) + L::SCROLL_TEXT_GAP;
                CardKind::Text { font, size: *size, text: text.as_str().into(), step, speed: it.speed.unwrap_or(1.0), width: *width }
            }
            Some(Art::Image { path, gap }) => {
                let Some(frame) = bank.image(vfs, path) else { continue };
                if let Some(dark) = beat {
                    tint_layer = u32::MAX;
                    CardKind::Beat { frame, dark }
                } else {
                    CardKind::Image { frame, scale, velocity: it.velocity, gap: *gap, flip_x: it.flip_x }
                }
            }
            Some(Art::Sheet { path, gap, prefix, fps }) => {
                let Some(anim) = bank.try_anim(vfs, &[(path, prefix)]) else { continue };
                if confirms {
                    card.confirm = Some(CardConfirm::Frames { anim, x: it.x, y: it.y, scale: scale[0], fps: *fps });
                    continue;
                }
                let Some(frame) = bank.frames(anim).first().copied() else { continue };
                CardKind::Image { frame, scale, velocity: it.velocity, gap: *gap, flip_x: it.flip_x }
            }
            Some(Art::Atlas(path)) => {
                if confirms && let Some(rig) = bank.rig(vfs, path, &[""], RigMark::None) {
                    card.confirm = Some(CardConfirm::Rig { rig, x: it.x, y: it.y });
                }
                continue;
            }
            None => continue,
        };
        card.layers.push(CardLayer { kind, x: it.x, y: it.y, color: tint_layer, blend: it.blend.unwrap_or(Blend::Alpha) });
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: &str = r#"
class CoolCard extends BackingCard {
  public override function new() {
    super("cool");
    var player = PlayerRegistry.instance.fetchEntry(this.currentCharacter);
    a = new BGScrollingText(0, orangeBackShit.y + 10, player.getFreeplayDJText(2), FlxG.width / 2, true, 43);
  }
  public override function onCreate(event:ScriptEvent):Void {
    add(pinkBack);
    a.funnyColor = 0xFFFFF383;
    a.speed = -3.8;
    add(a);
    loop = new FlxBackdrop(Paths.image('x/loop'), 0x01, 20);
    loop.setPosition(0, 406);
    loop.velocity.x = -110;
    loop.blend = 9;
    // add(nada);
    add(loop);
    glow = new FlxSprite((FreeplayState.CUTOUT_WIDTH * FreeplayState.DJ_POS_MULTI) + -300, 330).loadGraphic(Paths.image('x/glow'));
    add(glow);
    coolConfirm = FunkinSprite.createSparrow(-400, -60, "x/confirm");
    coolConfirm.animation.addByPrefix('confirm', "go", 18, true);
    add(coolConfirm);
  }
  public override function introDone():Void { pinkBack.color = 0xFF98A2F3; }
  public override function beatHit():Void {
    FlxTween.cancelTweensOf(glow);
    glow.alpha = 0;
    FlxTween.tween(glow, {alpha: 1}, 18 / 24);
  }
}"#;

    #[test]
    fn reads_what_the_script_declares() {
        let s = Script::parse(CARD);
        assert_eq!(s.color, Some(0x98A2_F3FF));
        assert_eq!(s.added, ["pinkBack", "a", "loop", "glow", "coolConfirm"]);
        let a = &s.items["a"];
        assert_eq!((a.y, a.color, a.speed), (450.0, Some(0xFFF3_83FF), Some(-3.8)));
        assert_eq!(a.art, Some(Art::Text { index: 2, width: 640.0, bold: true, size: 43.0 }));
        let l = &s.items["loop"];
        assert_eq!((l.y, l.velocity, l.blend), (406.0, [-110.0, 0.0], Some(Blend::Multiply)));
        assert_eq!(l.art, Some(Art::Image { path: "x/loop".into(), gap: Some([20.0, 0.0]) }));
        assert_eq!((s.items["glow"].x, s.items["glow"].y), (-300.0, 330.0));
        assert_eq!(s.beat, [("glow".to_owned(), true)]);
        assert_eq!(s.items["coolConfirm"].art, Some(Art::Sheet { path: "x/confirm".into(), gap: None, prefix: "go".into(), fps: 18.0 }));
    }
}
