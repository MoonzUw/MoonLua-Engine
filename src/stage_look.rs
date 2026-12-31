//! Visual que o script de um cenário declara em constantes: ajuste de cor, blend, opacidade e cor de props, filtro da câmera
//! e zoom.
//!
//! O `.hxc` **não é executado** (continua no-op em [`crate::script_entry`]). [`parse`] só lê atribuições de valores fixos nas
//! funções que montam o cenário. Tudo que depende de condição, sorteio, conta ou tempo fica de fora: na dúvida, vale o que
//! o JSON do cenário diz. Assim qualquer cenário, do jogo ou de um mod, é tratado igual.
//!
//! ```haxe
//! shader = new AdjustColorShader();  shader.hue = -26;     // ou DropShadowShader + setAdjustColor(b, h, c, s)
//! character.shader = shader;                               // em addCharacter: todos, ou o do `case CharacterType.BF`
//! getNamedProp('luz').blend = 0;                           // também alpha, color, visible e shader
//! camGame.filters = [new ShaderFilter(shader)];
//! camZoom = 0.8;                                          // ou defaultCamZoom, _data.cameraZoom
//! hideGirlfriend = true;
//! _data.characters.bf.cameraOffsets = [-100, -50];         // ou boyfriendCameraOffset
//! ```
//!
//! As três últimas linhas viram [`ScriptAction`]s ([`ScriptAction::from_assignment`]); o que ele não conhece é no-op.

use crate::color_adjust::ColorAdjust;
use crate::gfx::Blend;
use crate::script_entry::quoted;
use crate::stage_script::{ScriptAction, Target as Who};
use std::collections::HashMap;

/// O que o script muda num prop. `None` = o que o JSON disser.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PropLook {
    pub blend: Option<Blend>,
    pub alpha: Option<f32>,
    pub color: Option<[u8; 3]>,
    pub adjust: Option<ColorAdjust>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StageLook {
    /// Ajuste de cor do jogador, do oponente e do espectador.
    pub characters: [Option<ColorAdjust>; 3],
    /// Filtro da câmera do jogo: tudo menos o HUD.
    pub camera: Option<ColorAdjust>,
    pub zoom: Option<f32>,
    pub hide_girlfriend: Option<bool>,
    /// Deslocamento da câmera do jogador, do oponente e do espectador.
    pub camera_offsets: [Option<[f32; 2]>; 3],
    pub props: HashMap<String, PropLook>,
    /// Props que o script cria, além dos do JSON ([`crate::stage_motion`]).
    pub script_props: Vec<crate::stage_motion::ScriptProp>,
}

const WHO: [(&str, &str); 3] = [("BF", "getBoyfriend"), ("DAD", "getDad"), ("GF", "getGirlfriend")];

/// Funções que rodam uma vez, antes da música.
const SETUP: [&str; 5] = ["new", "buildStage", "onCreate", "addCharacter", "onCountdownStart"];

impl StageLook {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// O que cada `{` abriu.
#[derive(Clone, Copy, PartialEq)]
enum Block {
    /// Classe ou bloco solto: não muda nada.
    Plain,
    /// Função de [`SETUP`].
    Setup,
    Switch,
    /// `onUpdate`: só o movimento dos props do script.
    Update,
    /// `if` sobre a música que está tocando ([`SongContext`]): entra ou não.
    Known(bool),
    /// Condição, laço, função de tempo de jogo ou anônima: ignorado.
    Skip,
}

/// A música para a qual o cenário está sendo montado: resolve `currentVariation == 'x'` e `currentSong.id == 'x'`. O que
/// falta aqui deixa a condição sem resposta, e o bloco de fora.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SongContext {
    /// Pasta da música.
    pub song: Option<String>,
    /// `default` na música comum.
    pub variation: Option<String>,
}

impl SongContext {
    /// Condição só com comparações, ligadas por `&&`. Uma falsa basta; todas precisam ser conhecidas para dar verdadeiro.
    fn holds(&self, condition: &str) -> Option<bool> {
        if condition.contains("||") {
            return None;
        }
        let terms: Vec<Option<bool>> = condition.split("&&").map(|t| self.term(t)).collect();
        if terms.contains(&Some(false)) { Some(false) } else { terms.into_iter().collect::<Option<Vec<_>>>().map(|_| true) }
    }

    fn term(&self, term: &str) -> Option<bool> {
        // `save.data.sombras`: a opção do mod, com o valor de fábrica dela.
        let (yes, option) = term.trim().strip_prefix('!').map_or((true, term.trim()), |t| (false, t));
        if let Some(field) = option.split_once(".data.").map(|s| s.1).filter(|f| is_name(f)) {
            return crate::cutscene::saved_flag(field).map(|on| on == yes);
        }
        let (same, (what, value)) = match term.split_once("==") {
            Some(v) => (true, v),
            None => (false, term.split_once("!=")?),
        };
        let (value, rest) = quoted(value.trim())?;
        let what = what.trim().trim_end_matches(".toLowerCase()");
        let now = if what.ends_with("currentVariation") {
            self.variation.as_ref()
        } else if what.ends_with("currentSong.id") {
            self.song.as_ref()
        } else {
            None
        }?;
        rest.trim().is_empty().then_some(now.eq_ignore_ascii_case(value) == same)
    }
}

/// Valores de um ajuste enquanto o script é lido. `None` = algum valor não é constante.
type Values = Option<ColorAdjust>;

#[derive(Default)]
struct Reader {
    /// Props criados pelo script e o movimento deles.
    moving: crate::stage_motion::Reader,
    shaders: HashMap<String, Values>,
    /// Ajustes feitos dentro do `case` atual.
    case_shaders: HashMap<String, Values>,
    case: Option<Option<usize>>,
    /// Um `case` do `switch` já é o do jogador: o `default` não é para ele.
    player_named: bool,
    filters: HashMap<String, String>,
    props: HashMap<String, String>,
    /// Nome do parâmetro de `addCharacter`.
    character: String,
    /// `(quem, shader)`, resolvidos no fim: o script pode dar os valores depois. Os de um `case` já vêm com o valor.
    uses: Vec<(Target, String, Option<Values>)>,
    look: StageLook,
    context: SongContext,
    /// Resposta do `if` que acabou de fechar, para o `else`.
    last_if: Option<bool>,
}

enum Target {
    Characters([bool; 3]),
    Prop(String),
    Camera,
}

/// Lê o script. Sem nada reconhecível: [`StageLook::is_empty`].
pub fn parse(script: &str) -> StageLook {
    parse_for(script, &SongContext::default())
}

/// [`parse`], entrando nos blocos que valem para a música de `context`.
pub fn parse_for(script: &str, context: &SongContext) -> StageLook {
    let mut r = Reader { context: context.clone(), ..Default::default() };
    let mut stack: Vec<Block> = Vec::new();
    // Instrução ou cabeçalho em leitura, e quantos parênteses ele deixou abertos.
    let (mut code, mut parens) = (String::new(), 0u32);
    let mut quote = None;
    for c in strip_comments(script).chars() {
        if let Some(q) = quote {
            quote = quote.filter(|_| c != q && c != '\n');
            code.push(c);
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                code.push(c);
            }
            '{' => {
                stack.push(r.block(code.trim(), &stack));
                code.clear();
                parens = 0;
            }
            '}' => {
                let closed = stack.pop();
                if closed == Some(Block::Switch) {
                    r.case_shaders.clear();
                    r.case = None;
                }
                r.last_if = if let Some(Block::Known(taken)) = closed { Some(taken) } else { None };
                code.clear();
                parens = 0;
            }
            ';' if parens == 0 => {
                r.run(code.trim(), &stack);
                code.clear();
            }
            ':' if is_label(code.trim()) => {
                if stack.last() == Some(&Block::Switch) {
                    r.enter_case(code.trim());
                }
                code.clear();
            }
            _ => {
                match c {
                    '(' => parens += 1,
                    ')' => parens = parens.saturating_sub(1),
                    _ => {}
                }
                code.push(if c.is_whitespace() { ' ' } else { c });
            }
        }
    }
    r.finish()
}

fn is_label(code: &str) -> bool {
    code.starts_with("case ") || code == "default"
}

impl Reader {
    /// Que tipo de bloco `head` abre.
    fn block(&mut self, head: &str, stack: &[Block]) -> Block {
        if let Some((_, f)) = head.split_once("function ") {
            let word = |s: &str| s.trim_start().chars().take_while(|c| is_ident(*c)).collect::<String>();
            let name = word(f);
            if name == "addCharacter" {
                self.character = f.split_once('(').map_or_else(String::new, |a| word(a.1));
            }
            let nested = stack.iter().any(|b| *b != Block::Plain);
            return match name.as_str() {
                _ if nested => Block::Skip,
                n if SETUP.contains(&n) => Block::Setup,
                "onUpdate" => Block::Update,
                _ => Block::Skip,
            };
        }
        let last_if = self.last_if.take();
        if head == "else" {
            return last_if.map_or(Block::Skip, |taken| Block::Known(!taken));
        }
        if let Some(condition) = head.strip_prefix("if").and_then(|c| c.trim().strip_prefix('(')?.strip_suffix(')')) {
            return self.context.holds(condition).map_or(Block::Skip, Block::Known);
        }
        if head.starts_with("switch") && head.contains("charType") && stack.last() == Some(&Block::Setup) {
            self.player_named = false;
            return Block::Switch;
        }
        if head.is_empty() || head.split_whitespace().any(|w| w == "class") { Block::Plain } else { Block::Skip }
    }

    /// Só vale o que está direto numa função de montagem, ou a declaração de uma variável da classe.
    fn run(&mut self, code: &str, stack: &[Block]) {
        let class_var = stack.iter().all(|b| *b == Block::Plain) && code.contains("var ");
        let setup = stack.contains(&Block::Setup) && !stack.iter().any(|b| matches!(b, Block::Skip | Block::Known(false)));
        if class_var {
            self.moving.class_var(code);
        }
        if stack.last() == Some(&Block::Update) {
            self.moving.scroll(code);
            if !is_condition(code) {
                self.moving.update(code);
            }
        } else if (setup || class_var) && !is_condition(code) {
            if setup {
                self.moving.setup(code);
            }
            self.statement(code);
        }
    }

    /// O que um `case` muda num ajuste não vale para o seguinte.
    fn enter_case(&mut self, label: &str) {
        self.case_shaders.clear();
        let who = label.rsplit(['.', ' ']).next().unwrap_or_default();
        self.case = Some(WHO.iter().position(|w| w.0 == who));
        self.player_named |= self.case == Some(Some(0));
    }

    fn statement(&mut self, line: &str) {
        // `rim.setAdjustColor(brilho, matiz, contraste, saturação);`
        if let Some((var, args)) = line.split_once(".setAdjustColor(") {
            let v: Vec<Option<f32>> = args.trim_end_matches(')').split(',').map(number).collect();
            let values = match v.as_slice() {
                &[Some(brightness), Some(hue), Some(contrast), Some(saturation)] => Some(ColorAdjust { brightness, hue, contrast, saturation }),
                _ => None,
            };
            if self.value_of(var).is_some() {
                self.set(var, values);
            }
            return;
        }
        let Some((target, value)) = line.split_once(" = ") else { return };
        let (target, value) = (target.trim(), value.trim());
        let name = target.split(':').next().and_then(|t| t.split_whitespace().last()).unwrap_or_default();
        match ScriptAction::from_assignment(name, value) {
            ScriptAction::CameraZoom(z) => self.look.zoom = Some(z),
            ScriptAction::HideGirlfriend(h) => self.look.hide_girlfriend = Some(h),
            ScriptAction::CameraOffset { target, offset } => {
                let who = match target {
                    Who::Boyfriend => 0,
                    Who::Opponent => 1,
                    Who::Girlfriend => 2,
                };
                self.look.camera_offsets[who] = Some(offset);
            }
            _ => {}
        }
        if is_name(name) {
            self.variable(name, value);
            return;
        }
        let Some((owner, field)) = target.rsplit_once('.') else { return };
        match field {
            "shader" => self.shader_use(owner, value),
            "filters" if owner == "camera" || owner.ends_with("camGame") || owner == "FlxG.camera" => {
                let inner = value.trim_start_matches('[').trim_end_matches(']').trim();
                let shader = self.filters.get(inner).cloned().or_else(|| filter_of(inner));
                if let Some(s) = shader.filter(|_| !inner.contains(',')) {
                    self.uses.push((Target::Camera, s, None));
                }
            }
            "blend" | "alpha" | "color" | "visible" => {
                let Some(prop) = self.prop_of(owner) else { return };
                let p = self.look.props.entry(prop).or_default();
                match field {
                    "blend" => p.blend = blend_number(value).or(p.blend),
                    "color" => p.color = hex(value).or(p.color),
                    "alpha" => p.alpha = number(value).map(|a| a.clamp(0.0, 1.0)).or(p.alpha),
                    _ if value == "false" => p.alpha = Some(0.0),
                    _ => {}
                }
            }
            "brightness" | "hue" | "contrast" | "saturation" => {
                let Some(old) = self.value_of(owner) else { return };
                let new = old.zip(number(value)).map(|(mut a, n)| {
                    match field {
                        "brightness" => a.brightness = n,
                        "hue" => a.hue = n,
                        "contrast" => a.contrast = n,
                        _ => a.saturation = n,
                    }
                    a
                });
                self.set(owner, new);
            }
            _ => {}
        }
    }

    fn variable(&mut self, name: &str, value: &str) {
        if value.starts_with("new AdjustColorShader(") || value.starts_with("new DropShadowShader(") {
            self.set(name, Some(ColorAdjust::default()));
        } else if let Some(shader) = filter_of(value) {
            self.filters.insert(name.into(), shader);
        } else if let Some(prop) = named_prop(value) {
            self.props.insert(name.into(), prop.into());
        }
    }

    fn shader_use(&mut self, owner: &str, shader: &str) {
        if !is_name(shader) || shader == "null" {
            return;
        }
        let target = if !self.character.is_empty() && owner == self.character {
            match self.case {
                None => Target::Characters([true; 3]),
                Some(Some(who)) => Target::Characters(std::array::from_fn(|i| i == who)),
                // `default: character.shader = x;` depois de DAD e GF é o jogador.
                Some(None) if !self.player_named => Target::Characters([true, false, false]),
                Some(None) => return,
            }
        } else if let Some(who) = WHO.iter().position(|w| owner.ends_with(&format!("{}()", w.1))) {
            Target::Characters(std::array::from_fn(|i| i == who))
        } else if let Some(p) = self.prop_of(owner) {
            Target::Prop(p)
        } else {
            return;
        };
        let now = self.case_shaders.get(shader).copied();
        self.uses.push((target, shader.into(), now));
    }

    fn prop_of(&self, owner: &str) -> Option<String> {
        named_prop(owner).map(str::to_owned).or_else(|| self.props.get(owner).cloned())
    }

    fn value_of(&self, shader: &str) -> Option<Values> {
        self.case_shaders.get(shader).or_else(|| self.shaders.get(shader)).copied()
    }

    fn set(&mut self, shader: &str, v: Values) {
        let map = if self.case.is_some() { &mut self.case_shaders } else { &mut self.shaders };
        map.insert(shader.into(), v);
    }

    fn finish(mut self) -> StageLook {
        for (target, shader, now) in std::mem::take(&mut self.uses) {
            let value = now.or_else(|| self.shaders.get(&shader).copied()).flatten().filter(|a| !a.is_neutral());
            let Some(value) = value else { continue };
            match target {
                Target::Camera => self.look.camera = Some(value),
                Target::Prop(p) => self.look.props.entry(p).or_default().adjust = Some(value),
                Target::Characters(who) => {
                    let slots = self.look.characters.iter_mut().zip(who);
                    slots.filter(|(_, w)| *w).for_each(|(c, _)| *c = Some(value));
                }
            }
        }
        self.look.script_props = std::mem::take(&mut self.moving).finish();
        self.look.props.retain(|_, p| *p != PropLook::default());
        self.look
    }
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_ident)
}

fn is_condition(code: &str) -> bool {
    let word: String = code.trim_start_matches(['}', ' ']).chars().take_while(|c| is_ident(*c)).collect();
    matches!(word.as_str(), "if" | "else" | "for" | "while" | "do" | "try" | "catch" | "return")
}

/// Tira `//` e `/* */`, respeitando textos entre aspas.
fn strip_comments(script: &str) -> String {
    let (mut out, mut quote) = (String::with_capacity(script.len()), None);
    let mut rest = script;
    while let Some(c) = rest.chars().next() {
        if quote.is_none() && rest.starts_with("//") {
            rest = rest.find('\n').map_or("", |i| &rest[i..]);
            continue;
        }
        if quote.is_none() && rest.starts_with("/*") {
            rest = rest.find("*/").map_or("", |i| &rest[i + 2..]);
            continue;
        }
        match (c, quote) {
            // Texto sem fecho não engole o resto do script.
            (_, Some(q)) if c == q || c == '\n' => quote = None,
            ('\'' | '"', None) => quote = Some(c),
            _ => {}
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn number(s: &str) -> Option<f32> {
    s.trim().parse().ok().filter(|n: &f32| n.is_finite())
}

/// `0xFFRRGGBB` / `0xRRGGBB`.
pub(crate) fn hex(s: &str) -> Option<[u8; 3]> {
    let v = u32::from_str_radix(s.trim().strip_prefix("0x")?, 16).ok()?;
    let [_, r, g, b] = v.to_be_bytes();
    Some([r, g, b])
}

/// Número do `openfl.display.BlendMode`, que é como os scripts escrevem o blend.
pub(crate) fn blend_number(s: &str) -> Option<Blend> {
    const NAMES: [&str; 15] = [
        "add", "alpha", "darken", "difference", "erase", "hardlight", "invert", "layer", "lighten", "multiply", "normal",
        "overlay", "screen", "shader", "subtract",
    ];
    let name = match s.trim().parse::<usize>() {
        Ok(n) => *NAMES.get(n)?,
        Err(_) => quoted(s.trim())?.0,
    };
    Blend::from_name(name)
}

/// `getNamedProp('x')` (com ou sem dono antes) -> `x`.
fn named_prop(s: &str) -> Option<&str> {
    let (_, args) = s.split_once("getNamedProp(")?;
    let (name, rest) = quoted(args.trim_start())?;
    (rest.trim() == ")").then_some(name)
}

/// `new ShaderFilter(x)` -> `x`.
fn filter_of(s: &str) -> Option<String> {
    let inner = s.strip_prefix("new ShaderFilter(")?.strip_suffix(')')?.trim();
    is_name(inner).then(|| inner.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adj(brightness: f32, hue: f32, contrast: f32, saturation: f32) -> Option<ColorAdjust> {
        Some(ColorAdjust { brightness, hue, contrast, saturation })
    }

    const PER_CHARACTER: &str = r#"
class ErectStage extends Stage
{
  var shBf:AdjustColorShader;
  var shDad:AdjustColorShader;
  function buildStage()
  {
    super.buildStage(); /* shBf.hue = 99;
    shBf.brightness = 99; */
    shBf = new AdjustColorShader();
    shDad = new AdjustColorShader();
    shBf.brightness = -23; shBf.hue = 12;
    // shBf.contrast = 50;
    shDad.saturation = 7;
    getNamedProp('light').blend = 0;
    var tint = getNamedProp("tint");
    tint.blend = 11;
    tint.alpha = 0.35;
    tint.color = 0xFFc6bfde;
    camZoom = 0.8;
  }
  override function addCharacter(character:BaseCharacter, charType:CharacterType):Void {
    super.addCharacter(character, charType);
    switch (charType)
    {
      case CharacterType.BF:
        character.shader = shBf;
      case CharacterType.DAD:
        character.shader = shDad;
      default:
        character.shader = shBf;
    }
  }
}"#;

    #[test]
    fn reads_props_zoom_and_one_shader_per_character() {
        let l = parse(PER_CHARACTER);
        assert_eq!(l.characters, [adj(-23.0, 12.0, 0.0, 0.0), adj(0.0, 0.0, 0.0, 7.0), None]);
        assert_eq!((l.zoom, l.camera), (Some(0.8), None));
        assert_eq!(l.props["light"], PropLook { blend: Some(Blend::Additive), ..Default::default() });
        let tint = PropLook { blend: Blend::from_name("overlay"), alpha: Some(0.35), color: Some([0xC6, 0xBF, 0xDE]), adjust: None };
        assert_eq!((l.props["tint"].clone(), l.props.len()), (tint, 2));
    }

    #[test]
    fn the_default_case_is_the_player_when_no_case_names_him() {
        let l = parse(
            r#"class S extends Stage { override function addCharacter(c:BaseCharacter, charType:CharacterType):Void {
            var a = new AdjustColorShader(); a.hue = -10; var b = new AdjustColorShader(); b.hue = -20;
            switch (charType) { case CharacterType.DAD: c.shader = a; case CharacterType.GF: c.shader = a; default: c.shader = b; } } }"#,
        );
        assert_eq!(l.characters, [adj(0.0, -20.0, 0.0, 0.0), adj(0.0, -10.0, 0.0, 0.0), adj(0.0, -10.0, 0.0, 0.0)]);
    }

    #[test]
    fn rim_shader_changes_inside_a_case_stay_there() {
        let l = parse(
            r#"class S extends Stage { override function addCharacter(char:BaseCharacter, charType:CharacterType):Void {
            var rim = new DropShadowShader();
            rim.setAdjustColor(-66, -10, 24, -23);
            switch (charType) {
              case CharacterType.BF:
                char.shader = rim;
                if (char.characterId == 'x') { rim.setAdjustColor(1, 1, 1, 1); } else rim.hue = 3;
                char.animation.onFrameChange.add(function() { if (a != null) { rim.brightness = 5; } });
              case CharacterType.GF:
                rim.setAdjustColor(-42, -10, 5, -25);
                char.shader = rim;
              case CharacterType.DAD:
                char.shader = rim;
            } } }"#,
        );
        let base = adj(-66.0, -10.0, 24.0, -23.0);
        assert_eq!(l.characters, [base, base, adj(-42.0, -10.0, 5.0, -25.0)]);
    }

    #[test]
    fn camera_filter_and_values_set_after_the_use() {
        let l = parse(
            r#"class S { var f:ShaderFilter; var c = new AdjustColorShader();
            function addCharacter(character, charType) { character.shader = c; }
            function onCreate(e) { c.hue = -30; f = new ShaderFilter(c); getNamedProp('car').shader = c; }
            override function onCountdownStart(event):Void { PlayState.instance.camGame.filters = [f]; }
            override function onGameOver(event):Void { PlayState.instance.camGame.filters = []; c.hue = 0; } }"#,
        );
        let c = adj(0.0, -30.0, 0.0, 0.0);
        assert_eq!((l.camera, l.characters, l.props["car"].adjust), (c, [c; 3], c));
    }

    #[test]
    fn simple_flags_from_hxc_and_hx() {
        let l = parse(
            "class S extends Stage { override function onCreate(e) { PlayState.instance.defaultCamZoom = 0.65; hideGirlfriend = true;
            // hideGirlfriend = false;
            this._data.characters.dad.cameraOffsets = [150, -100]; spawnGhost = true; } }",
        );
        assert_eq!((l.zoom, l.hide_girlfriend, l.camera_offsets), (Some(0.65), Some(true), [None, Some([150.0, -100.0]), None]));
        // Psych (`.hx`): sem classe.
        let l = parse("var x = 1;\nfunction onCreate() { game.boyfriendCameraOffset = [-10, 20]; hide_girlfriend = false; }");
        assert_eq!((l.zoom, l.hide_girlfriend, l.camera_offsets), (None, Some(false), [Some([-10.0, 20.0]), None, None]));
    }

    #[test]
    fn whatever_is_not_constant_is_left_to_the_json() {
        let body = |b: &str| parse(&format!("class S {{ function buildStage() {{ var s = new AdjustColorShader(); {b} }} }}"));
        for b in [
            "s.hue = FlxG.random.int(0, 9); getBoyfriend().shader = s;",
            "s.hue = pico ? 4 : 5; getBoyfriend().shader = s;",
            "getBoyfriend().shader = s;",
            "s.hue = 4; getBoyfriend().shader = null;",
            "s.hue = 4; if (x) getBoyfriend().shader = s;",
            "s.hue = 4; if (x) { getBoyfriend().shader = s; }",
            "s.hue = 4; for (i in 0...3) { getNamedProp('a' + i).shader = s; }",
            "getNamedProp('a').blend = 13; getNamedProp('a').alpha = x;",
            "getNamedProp('a').blend = 99; other.blend = 0;",
            "camZoom = 0; camZoom = 400;",
            "defaultCamZoom = z; hideGirlfriend = isPixel; this._data.characters.bf.cameraOffsets = [x, 2];",
            "if (song == 'x') { this._data.cameraZoom = 0.65; hideGirlfriend = true; } else { hideGirlfriend = false; }",
            "rain = new RuntimeRainShader(); getBoyfriend().shader = rain;",
        ] {
            assert!(body(b).is_empty(), "{b}: {:?}", body(b));
        }
        // Fora das funções de montagem não conta; script quebrado não derruba nada.
        assert!(parse("class S { function onBeatHit(e) { getNamedProp('a').alpha = 0; } }").is_empty());
        for bad in ["", "}}}}", "{{{{", "case :", "function (", "'", "/*", "class S { function new() { x = \"", "\u{feff}ção = é;"] {
            assert!(parse(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn conditions_about_the_song_are_answered() {
        let script = "class S { function buildStage() { super.buildStage();
            if (PlayState.instance.currentSong.id != 'a-lyrics') { getNamedProp('sign').alpha = 0; } else { getNamedProp('sign').alpha = 0.5; }
            if (PlayState.instance.currentVariation == 'pico' && PlayState.instance.currentSong.id == 'a') { getNamedProp('cross').alpha = 0; }
            if (PlayState.instance.currentVariation == 'pico' && FlxG.random.bool(5)) { getNamedProp('lucky').alpha = 0; } } }";
        let alpha = |song: &str, variation: &str, prop: &str| {
            let l = parse_for(script, &SongContext { song: Some(song.into()), variation: Some(variation.into()) });
            l.props.get(prop).and_then(|p| p.alpha)
        };
        assert_eq!((alpha("a", "default", "sign"), alpha("a-lyrics", "default", "sign")), (Some(0.0), Some(0.5)));
        assert_eq!((alpha("a", "pico", "cross"), alpha("a", "erect", "cross")), (Some(0.0), None));
        assert_eq!(alpha("a", "pico", "lucky"), None, "sorteio continua fora");
        assert!(parse(script).is_empty(), "sem saber a música, vale o JSON");
    }
}
