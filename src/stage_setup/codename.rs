//! Scripts da Codename Engine: `.hx` sem classe, em que `dad`, `camHUD`, `add()` e `health` valem soltos e tudo o que é `public`
//! é de todos.
//!
//! A música é percorrida uma vez na carga, no mesmo mundo de faz de conta dos cenários do V-Slice ([`super`]): `create`,
//! `postCreate`, cada step e beat, os eventos e as notas da CPU. O que os scripts criam vira prop, e o que mudam vira [`Cue`].
//!
//! `update()` e `postUpdate()` também são acompanhados na carga, em saltos de [`TICK_MS`] com três quadros cada um. O que só se sabe
//! com alguém jogando (teclas, vida, precisão, pontos) fica para [`live`]: uma thread à parte roda essas funções com os valores
//! de verdade. As duas têm um tempo e um número de contas por chamada, e um script que passa deles é desligado sozinho.
//! Função que não existe devolve `null`, e o nome dela sai num aviso só.

pub(crate) mod nightmare;

use super::guests::Above;
use super::*;
use crate::character::{CharacterData, RenderKind};
use crate::chart::{Chart, CodenameInfo, Side, Strumline};
use crate::codename_xml::EXTRA;
use crate::gimmicks::HudNames;
use crate::modchart::ModCue;
use crate::color_adjust::ColorAdjust;
use crate::screen_fx::{Cover, FxLayer, FxPace, ScreenFx, ShaderRule, ShaderText, ShaderTraits, SpriteFx};
use crate::stage::StageData;
use super::names::Names;
use super::parse::TOP;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// Antes de tudo ([`crate::lua_runtime::BEFORE_MS`]).
use crate::lua_runtime::BEFORE_MS;

const MAX_EVENTS: usize = 60_000;
const MAX_CUES: usize = 24_000;
const MAX_PROPS: usize = 400;
/// Tempo de carga que os scripts de uma música podem gastar. Passou disso, o cenário para de mudar dali em diante.
const TIME: Duration = Duration::from_secs(6);
/// De quanto em quanto tempo um `FlxTween.num` é perguntado, e quantas vezes (os que vão e voltam não acabam nunca).
const SAMPLE_MS: f64 = 100.0;
const MAX_SAMPLES: u32 = 600;
/// Um quadro: `FlxG.signals.postUpdate.addOnce`.
const FRAME_MS: f64 = 1000.0 / 60.0;
/// De quanto em quanto tempo os `update()` são acompanhados, com que quantos quadros por vez.
const TICK_MS: f64 = FRAME_MS * FRAMES_PER_TICK as f64;
const FRAMES_PER_TICK: u32 = 3;
/// Limites deles: contas por chamada, vezes que um script pode estourá-las, tempo de carga e mudanças na música inteira.
const FRAME_BUDGET: u32 = 8_000;
const FRAME_STRIKES: u32 = 20;
const FRAME_TIME: Duration = Duration::from_millis(5500);
/// Numa máquina lenta, até quantos saltos se juntam num só: os scripts dão os mesmos quadros, e a cena é comparada menos vezes.
const MAX_STRIDE: u32 = 4;
/// Quanto os quadros podem adiantar-se ao que caberia a esta altura da música antes de os saltos se juntarem.
const SLACK: Duration = Duration::from_millis(700);
const MAX_FRAME_CUES: usize = 14_000;
/// Retângulos do tamanho da tela que não seguem a câmera, para cobrirem tudo em qualquer zoom.
const COVER: f64 = 5.0;
/// Quanto se espera por um som que chama uma função no fim, em segundos.
const SOUND_S: f64 = 2.0;

/// Distância entre dois personagens da mesma strumline.
const SPACING: f64 = 20.0;
/// O `inst.amplitude` da carga, onde nada toca: o meio-termo de uma música.
const LOUDNESS: f64 = 0.35;
/// Vezes por segundo que os blocos do `glitch1` trocam de lugar.
const GLITCHES_PER_S: f64 = 15.0;

/// O que a montagem precisa saber da música.
pub struct Input<'a> {
    pub chart: &'a Chart,
    pub stage_name: &'a str,
    pub stage: &'a StageData,
    /// `(caminho, texto)`, na ordem em que a Codename os carrega.
    pub scripts: Vec<(String, String)>,
    /// `data/global.hx`: só o `new()`, que dá os valores de fábrica das opções do mod.
    pub global: Option<String>,
    /// `importScript(caminho)`.
    pub library: &'a dyn Fn(&str) -> Option<String>,
    /// Texto de um shader do mod.
    pub shader: &'a dyn Fn(&str) -> Option<String>,
    pub character: &'a dyn Fn(&str) -> Option<CharacterData>,
    pub mechanics: bool,
    /// A câmera mira o meio de todos os da strumline, até dos transparentes (mods de antes da API 4).
    pub crowd: bool,
    /// Funções, scripts e barras que uma mecânica da engine já faz.
    pub replaced: &'a BTreeSet<String>,
    pub hud: &'a HudNames,
    /// Scripts cujos `update()` não interessam a [`live`].
    pub still: &'a BTreeSet<String>,
    /// O que o mod diz dos shaders dele.
    pub shaders: &'a BTreeMap<String, ShaderRule>,
    /// Variáveis dos scripts que uma tela do mod mudaria antes da música (o personagem escolhido).
    pub statics: &'a [(String, bool)],
    /// Scripts que perguntam teclas, e os ganchos deles que dependem disso: são da thread de [`live`].
    pub keys: &'a [(String, crate::script_keys::Keys)],
    pub own: &'a [(String, &'static str)],
    /// É o mundo daquela thread.
    pub listening: bool,
    /// Acompanha os `update()`.
    pub frames: bool,
    /// Uma tela do mod no lugar da música: quanto ela é acompanhada, e quando o jogador confirma, em ms desde que ela abre.
    pub screen: Option<(f64, Option<f64>)>,
    /// Os scripts são do NightmareVision ([`nightmare`]).
    pub night: bool,
}

#[derive(Debug, Default)]
pub struct Output {
    pub setup: StageSetup,
    pub mods: Vec<ModCue>,
    /// Quem começa em cada lugar, quando não é o primeiro da strumline.
    pub leads: [Option<String>; 3],
    /// Eventos do chart que algum script trata.
    pub handled: BTreeSet<String>,
    /// Uma linha cada, prontas para o log.
    pub warnings: Vec<String>,
    /// Ajuste de cor da câmera do jogo, da do HUD ou da tela inteira.
    pub filter: Option<(ColorAdjust, Cover)>,
    /// O shader que os scripts dão às notas de um tipo.
    pub note_fx: Vec<(String, SpriteFx)>,
    /// Ajuste de cor dos shaders de cada personagem da cena.
    pub adjust: [Option<ColorAdjust>; 3],
    /// O Game Over e a pausa que os scripts põem no lugar dos comuns ([`screen`]).
    pub over: Option<(DefeatScreen, Option<String>)>,
    pub pause: Option<DefeatScreen>,
    /// A música e o vídeo que uma tela pede, em ms desde que ela abre.
    pub music: Option<(f64, String)>,
    pub video: Option<String>,
    /// Algum `update()` depende de quem joga: [`live`].
    pub live: bool,
    /// O prop de cada objeto criado na montagem, para a thread de [`live`] falar deles.
    pub ids: Vec<(usize, usize)>,
    /// Os criados depois: cada um pelo que é, e o prop dele.
    pub later: Vec<(Twin, usize)>,
}

/// Um sprite criado no meio da música, nas duas execuções dos scripts: a imagem (ou o texto) e quantas iguais vieram antes.
pub type Twin = (String, usize);

#[derive(Default)]
pub(super) struct Kin(BTreeMap<String, usize>);

impl Kin {
    pub(super) fn name(&mut self, e: &Shown) -> Twin {
        let what = format!("{}|{}", e.prop.image, e.prop.text.as_ref().map_or("", |t| &t.text));
        let n = self.0.entry(what.clone()).or_default();
        *n += 1;
        (what, *n - 1)
    }
}

/// Um personagem que não tem lugar na cena: é um sprite que canta sozinho.
#[derive(Debug)]
struct Extra {
    global: [f32; 2],
    /// Do canto dele até o ponto que a câmera mira.
    eye: [f64; 2],
    offsets: Vec<(String, [f32; 2])>,
    atlas: bool,
    hold_ms: f64,
    /// Volta ao repouso daqui em diante.
    rest_at: f64,
    /// Quantas vezes ele trocou de folha.
    worn: u32,
}

/// Em que câmera um shader está.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lens {
    Game,
    Hud,
    /// `FlxG.game`: tudo o que há na janela.
    All,
}

/// Força e passo de cada efeito de tela, por [`Cover`].
type Effects = [[(f32, FxPace); ScreenFx::COUNT]; Cover::COUNT];

struct NumTween {
    from: f64,
    to: f64,
    start: f64,
    ms: f64,
    ease: Ease,
    ping_pong: bool,
    run: Value,
    done: Value,
    next: f64,
    left: u32,
}

/// O estado dos scripts soltos no [`World`].
#[derive(Default)]
pub(super) struct Loose {
    /// `subStateClosed.add`: o que fazer quando fecha a tela que o mod abre antes da música (a escolha de personagem dele, que aqui
    /// são as dificuldades). `opened` = um script pediu uma.
    closers: Vec<Value>,
    opened: bool,
    scripts: Vec<usize>,
    off: BTreeSet<usize>,
    members: Rc<RefCell<Vec<Value>>>,
    /// Todos os que já estiveram em cena, na ordem de desenho.
    order: Vec<usize>,
    sprites: HashMap<String, usize>,
    extras: BTreeMap<usize, Extra>,
    nums: Vec<NumTween>,
    mods: Vec<ModCue>,
    /// Último valor de cada modificador: `(nome, linha)`.
    percents: HashMap<(String, i64), f64>,
    /// Shaders ligados numa câmera ou no jogo inteiro, na ordem em que entraram.
    shaders: Vec<(usize, Lens)>,
    missing: BTreeSet<String>,
    unknown_shaders: BTreeSet<String>,
    known_shaders: BTreeMap<String, &'static str>,
    /// O efeito e o que o texto de cada shader já pedido diz.
    shaders_read: Names<(Option<ScreenFx>, ShaderTraits)>,
    /// Os que o mod põe só na câmera do HUD: aqui valem em volta das peças dele, com o cenário que está atrás.
    hud_only: BTreeSet<String>,
    /// Shaders de um sprite só que não têm equivalente: `shader em imagem`.
    lone_shaders: BTreeSet<String>,
    replaced: BTreeSet<String>,
    imports: Vec<(String, String)>,
    /// Vida que um script comparou neste evento: o dreno dele não passa daí.
    floor: Option<f64>,
    /// Dentro da nota do jogador: o que ela faz com a vida e o som é da partida.
    muted: bool,
    /// Duração das mudanças deste instante (amostras de um `FlxTween.num`).
    glide: f32,
    mechanics: bool,
    lost: Vec<String>,
    /// Peças do HUD, na ordem de [`HudPart::ALL`]: a do mod, ou a da Codename.
    hud: [usize; HudPart::COUNT],
    names: HudNames,
    /// Mudanças de um quadro: diferença pequena não conta.
    fine: bool,
    /// Vezes que cada script passou do limite num quadro.
    strikes: BTreeMap<usize, u32>,
    /// O que está rodando depende de quem joga.
    pub(super) live: bool,
    /// O zoom das câmeras que os scripts mudam está sendo levado por um tween até aqui.
    zoomed_until: f64,
    /// Alguém chamou `gameOver()`.
    over: bool,
    /// Caminho de cada script.
    pub(super) paths: BTreeMap<usize, String>,
    music: Option<(f64, String)>,
    /// Peças do HUD que um `remove()` tirou.
    off_hud: BTreeSet<usize>,
    /// Scripts que perguntam teclas; ganchos deles que só rodam com a partida andando; e se este é o mundo que a acompanha.
    keyed: Vec<String>,
    own: Vec<(String, &'static str)>,
    listening: bool,
    /// Objetos que nasceram num gancho que depende do teclado: `[do primeiro, até antes deste)`.
    pub(super) born: Vec<(usize, usize)>,
    /// Um desses ganchos rodou.
    pub(super) aloud: bool,
    /// O que esses ganchos fizeram, separado do que a carga já sabe.
    kept: (Vec<Cue>, Vec<ModCue>, bool),
    /// Só com scripts do NightmareVision.
    night: Option<Box<nightmare::Night>>,
}

impl Loose {
    /// `gameOver()` e o que o modchart recebeu agora, para [`live`].
    pub(super) fn take_live(&mut self, now: f64) -> (bool, Vec<ModCue>) {
        let lanes = self.mods.iter().filter(|m| m.at_ms >= now - 1.0).cloned().collect();
        (std::mem::take(&mut self.over), lanes)
    }
}

impl World<'_> {
    /// Quem vem antes de `id` na fila de desenho e é do cenário ou um personagem.
    pub(super) fn below(&self, id: usize, prop_of: &dyn Fn(usize) -> Option<usize>) -> Above {
        let Some(l) = &self.loose else { return Above::Nothing };
        let holds = |o: &usize| *o == id || matches!(&self.objs[*o].kind, Kind::Group(m) if m.borrow().iter().any(|v| matches!(v, Value::Obj(x) if *x == id)));
        let at = l.order.iter().position(|o| holds(o)).unwrap_or(l.order.len());
        l.order[..at].iter().rev().find_map(|o| self.seat_of(*o).map(Above::Cast).or_else(|| prop_of(*o).map(Above::Prop))).unwrap_or(Above::Nothing)
    }

    /// Larga o que está na fila sem o transformar em mudanças da cena.
    pub(super) fn clear_queue(&mut self) {
        self.faded.clear();
        self.acts.clear();
        self.tweens.clear();
        self.effects.clear();
        let l = self.free();
        l.mods.clear();
        (l.over, l.floor, l.glide, l.fine) = (false, None, 0.0, false);
    }

    /// O que os ganchos daqui mandaram para a cena vai para a fila, na ordem em que foi pedido, e a vida e os sons voltam para quem
    /// chama. O que veio dos outros ganchos sai: a carga já o sabe.
    pub(super) fn sort_ours(&mut self) -> Vec<Cue> {
        let l = self.free();
        let (live, mut all) = (l.live, std::mem::take(&mut l.kept.0));
        let others = std::mem::take(&mut self.faded);
        if live {
            all.extend(others);
        }
        let (rest, scene) = all.into_iter().partition(|c| matches!(c.change, Change::Health { .. } | Change::Sound(_)));
        self.faded = scene;
        rest
    }

    pub(super) fn keep_ours(&mut self, rest: Vec<Cue>) {
        self.free().kept.0 = rest;
    }

    /// Devolve à fila o que os ganchos do teclado fizeram.
    pub(super) fn take_kept(&mut self) {
        let l = self.free();
        let (faded, mods, over) = std::mem::take(&mut l.kept);
        l.mods.extend(mods);
        l.over |= over;
        self.faded.extend(faded);
    }

    /// A música foi para `by` ms adiante (ou para trás): o que tem hora marcada vai junto.
    pub(super) fn shift_clock(&mut self, by: f64) {
        self.timers.iter_mut().for_each(|t| t.due += by);
        for o in &mut self.objs {
            if let Kind::Sprite(s) = &mut o.kind {
                s.started += by;
            }
        }
        let l = self.free();
        l.nums.iter_mut().for_each(|n| (n.start, n.next) = (n.start + by, n.next + by));
        l.extras.values_mut().for_each(|e| e.rest_at += by);
        l.zoomed_until += by;
    }

    /// Um gancho que depende do teclado, no mundo que acompanha a partida: o que ele faz vale, e fica à parte do resto.
    fn call_aloud(&mut self, script: usize, f: &str, args: Vec<Value>) {
        let faded = std::mem::take(&mut self.faded);
        let before = self.objs.len();
        let l = self.free();
        let (mods, over, live) = (std::mem::take(&mut l.mods), std::mem::take(&mut l.over), std::mem::replace(&mut l.live, true));
        self.call_script(script, f, args);
        self.note_born(before);
        let mine = std::mem::replace(&mut self.faded, faded);
        let l = self.free();
        l.live = live;
        l.kept.0.extend(mine);
        let mine = std::mem::replace(&mut l.mods, mods);
        l.kept.1.extend(mine);
        l.kept.2 |= std::mem::replace(&mut l.over, over);
    }

    /// O que nasceu a partir de `before` é de quem aperta as teclas.
    pub(super) fn note_born(&mut self, before: usize) {
        let now = self.objs.len();
        let l = self.free();
        l.aloud = true;
        if now > before {
            match l.born.last_mut().filter(|b| b.1 == before) {
                Some(b) => b.1 = now,
                None => l.born.push((before, now)),
            }
        }
    }

    pub(super) fn free(&mut self) -> &mut Loose {
        self.loose.get_or_insert_with(Default::default)
    }

    fn plain(&mut self, fields: Vec<(&str, Value)>) -> Value {
        Value::Obj(self.object(Kind::Plain, fields))
    }

    /// Quem declara `name` entre os outros scripts: `(script, é função)`.
    fn sharer(&self, this: usize, name: &str, func: bool) -> Option<usize> {
        let l = self.loose.as_ref()?;
        let has = |id: &usize| if func { self.class_of(*id).is_some_and(|c| c.funcs.contains_key(name)) } else { self.objs[*id].fields.contains_key(name) };
        if has(&this) {
            return Some(this);
        }
        l.scripts.iter().copied().filter(|s| *s != this).find(has)
    }

    pub(super) fn loose_name(&mut self, this: usize, name: &Rc<str>) -> Value {
        let own = self.objs[this].fields.get(name).or_else(|| self.objs[self.play].fields.get(name)).cloned();
        if let Some(v) = own {
            return v;
        }
        if let Some(s) = self.sharer(this, name, false) {
            return self.field(s, name);
        }
        if let Some(id) = self.loose.as_ref().and_then(|l| l.sprites.get(&**name)) {
            return Value::Obj(*id);
        }
        if let Some(v) = self.globals.get(&**name) {
            return v.clone();
        }
        match self.sharer(this, name, true).and_then(|s| Some((s, self.class_of(s)?.funcs.get(name)?.clone()))) {
            Some((s, f)) => Value::Func(Rc::new(Closure { func: f, this: s, locals: Locals::default() })),
            None => Null,
        }
    }

    pub(super) fn loose_assign(&mut self, this: usize, name: &Rc<str>, v: Value) {
        let to = if self.objs[this].fields.contains_key(name) {
            this
        } else if let Some(s) = self.sharer(this, name, false) {
            s
        } else if self.objs[self.play].fields.contains_key(name) {
            self.play
        } else {
            this
        };
        self.objs[to].fields.insert(name.clone(), v);
    }

    /// Um script comparou a vida com `v`: o que ele tirar neste evento não a leva abaixo disso.
    pub(super) fn loose_floor(&mut self, v: &Value) {
        if let Some(n) = v.num() {
            self.free().floor = Some(n);
        }
    }

    pub(super) fn loose_health(&mut self, op: &str, v: Value) -> Value {
        if self.is_night() {
            self.night_health(op, &v);
            return v;
        }
        let live = self.loose.as_ref().is_some_and(|l| l.live);
        let by = match (op, v.num()) {
            ("+=", Some(n)) => n,
            ("-=", Some(n)) => -n,
            ("=", Some(n)) if live => n - self.number(self.play, "health"),
            // `health = 2` ao montar a música: começa com ela cheia.
            ("=", Some(n)) if self.now.is_some_and(|t| t < 0.0) => n - 1.0,
            _ => return v,
        };
        let l = self.free();
        let (floor, muted) = (l.floor.unwrap_or(0.0).clamp(0.0, 2.0) as f32, l.muted);
        if by != 0.0 && !muted && !self.updating {
            self.shout(Change::Health { by: by.clamp(-2.0, 2.0) as f32, floor });
        }
        v
    }

    fn music(&mut self, path: Option<Rc<str>>) {
        let now = self.time();
        self.free().music = path.map(|p| (now, p.trim_end_matches(".ogg").to_owned()));
    }

    /// Uma mudança que não é de nenhum sprite.
    fn shout(&mut self, change: Change) {
        if let Some(at_ms) = self.now {
            self.faded.push(Cue { at_ms, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change });
        }
    }

    pub(super) fn ask(&mut self, f: &Value, args: Vec<Value>) -> Value {
        let Value::Func(c) = f else { return Null };
        let c = c.clone();
        self.call_with(c.this, &c.func, c.locals.clone(), args)
    }

    pub(super) fn loose_call(&mut self, this: usize, name: &Rc<str>, local: Option<Value>, args: Vec<Value>) -> Value {
        if self.free().replaced.contains(&**name) {
            return Null;
        }
        let names = &self.free().names;
        if !name.is_empty() && **name == *names.margin {
            let c = args.first().and_then(rgb_of).unwrap_or_default();
            let seconds = args.get(1).and_then(Value::num).unwrap_or(1.0).clamp(0.0, 60.0) as f32;
            if let Some(at_ms) = self.now {
                self.faded.push(Cue { at_ms, seconds, ease: Ease::Linear, repeat: Repeat::Once, from: None, change: Change::Margin(c) });
            }
            return Null;
        }
        if !name.is_empty() && **name == *names.margin_pulse {
            // Sem argumento, troca.
            let on = args.first().is_none_or(Value::truth);
            self.shout(Change::MarginPulse(on));
            return Null;
        }
        if let Some(f @ Value::Func(_)) = local {
            return self.ask(&f, args);
        }
        if let Some(s) = self.sharer(this, name, true) {
            return self.call_script(s, name, args);
        }
        if self.is_night() && let Some(v) = self.night_call(name, &args) {
            return v;
        }
        let n = |i: usize| args.get(i).and_then(Value::num);
        match &**name {
            "add" => self.enter(None, args.first()),
            "openSubState" => self.free().opened = true,
            "insert" => self.enter(n(0), args.get(1)),
            "remove" => {
                if let Some(v) = args.first() {
                    let l = self.free();
                    l.members.borrow_mut().retain(|m| !m.same(v));
                    if let Value::Obj(o) = v {
                        l.off_hud.insert(*o);
                    }
                }
            }
            "lerp" => {
                if let (Some(a), Some(b), Some(k)) = (n(0), n(1), n(2)) {
                    return Num(a + (b - a) * k.clamp(0.0, 1.0));
                }
            }
            "importScript" => {
                if let Some(p) = args.first().and_then(Value::text) {
                    self.import(&p);
                }
            }
            "disableScript" => drop(self.free().off.insert(this)),
            "gameOver" => self.free().over = true,
            "trace" | "endSong" | "startCountdown" | "makeCameraPixely" => {}
            _ => {
                let f = self.loose_name(this, name);
                if matches!(f, Value::Func(_)) {
                    return self.ask(&f, args);
                }
                self.free().missing.insert(format!("{name}()"));
            }
        }
        Null
    }

    /// `add` (sem lugar) e `insert`.
    fn enter(&mut self, at: Option<f64>, what: Option<&Value>) {
        let Some(Value::Obj(id)) = what else { return };
        let id = *id;
        let l = self.free();
        l.off_hud.remove(&id);
        let mut m = l.members.borrow_mut();
        m.retain(|v| !matches!(v, Value::Obj(o) if *o == id));
        l.order.retain(|o| *o != id);
        let i = at.map_or(m.len(), |i| if i < 0.0 { 0 } else { (i as usize).min(m.len()) });
        // Na fila de desenho ele fica logo antes de quem estava naquele lugar.
        let next = if let Some(Value::Obj(o)) = m.get(i) { l.order.iter().position(|x| x == o) } else { None };
        l.order.insert(next.unwrap_or(l.order.len()), id);
        m.insert(i, Value::Obj(id));
    }

    fn import(&mut self, path: &str) {
        let name = path.trim_end_matches(".hx").to_owned();
        let l = self.free();
        if l.replaced.contains(&name) || l.scripts.len() > 64 {
            return;
        }
        let Some(src) = l.imports.iter().find(|i| i.0 == name).map(|i| i.1.clone()) else { return };
        self.load(&name, &src);
    }

    /// Lê um script e roda o que está solto nele.
    fn load(&mut self, name: &str, src: &str) {
        let (mut class, lost) = Class::parse_loose(src);
        if self.is_night() {
            nightmare::rename_hooks(&mut class);
        }
        if lost > 0 {
            self.free().lost.push(format!("{name}: {lost}"));
        }
        let vars: Vec<Rc<str>> = class.vars.iter().map(|v| v.0.clone()).collect();
        let id = self.script(class);
        for v in vars {
            self.objs[id].fields.insert(v, Null);
        }
        let l = self.free();
        l.paths.insert(id, name.to_owned());
        l.scripts.push(id);
        self.call_script(id, TOP, Vec::new());
    }

    /// `f(args)` em todos os scripts.
    pub(super) fn tell(&mut self, f: &str, args: &[Value]) {
        let l = self.free();
        let all: Vec<usize> = l.scripts.iter().copied().filter(|s| !l.off.contains(s)).collect();
        for s in all {
            if self.class_of(s).is_some_and(|c| c.funcs.contains_key(f)) {
                self.budget = self.budget.max(EVENT_BUDGET);
                let l = self.free();
                let own = l.paths.get(&s).is_some_and(|p| l.own.iter().any(|o| o.1 == f && o.0 == *p));
                match (own, l.listening) {
                    (true, true) => self.call_aloud(s, f, args.to_vec()),
                    // Na carga ninguém aperta nada: isto é da thread.
                    (true, false) => {}
                    _ => drop(self.call_script(s, f, args.to_vec())),
                }
            }
        }
    }

    pub(super) fn loose_static(&mut self, class: &str, name: &str, args: &[Value]) -> Option<Value> {
        let n = |i: usize| args.get(i).and_then(Value::num);
        let word = |i: usize| args.get(i).and_then(Value::text);
        if self.is_night() && let Some(v) = self.night_static(class, name, args) {
            return Some(v);
        }
        Some(match (class, name) {
            ("Paths", "getFrames" | "getAsepriteAtlas" | "getPackerAtlas") => library_path(args).map_or(Null, |p| Value::Sheet(p.as_str().into())),
            ("Paths", "font") => word(0).map_or(Null, Value::Str),
            ("Paths", "json" | "getPath" | "file" | "txt") => Null,
            ("CoolUtil", "fpsLerp") | ("FlxMath", "lerp") => Num(n(0)? + (n(1)? - n(0)?) * n(2)?),
            ("CoolUtil", "lerpColor") => Num(n(1)?),
            ("CoolUtil", "playMusic") => {
                self.music(word(0));
                Null
            }
            ("CoolUtil", "keyToString") => Value::Str(word(0).unwrap_or_else(|| "".into())),
            ("CoolUtil", _) => Null,
            ("FlxMath", "bound") => Num(n(0)?.max(n(1).unwrap_or(f64::MIN)).min(n(2).unwrap_or(f64::MAX))),
            ("Math", "isNaN") => Value::Bool(n(0).is_none()),
            ("FlxPoint", "get" | "weak") => self.point(n(0).unwrap_or(0.0), n(1).unwrap_or(0.0)),
            ("StringTools", "trim") => Value::Str(word(0)?.trim().into()),
            // `lpad(texto, com o quê, tamanho)`
            ("StringTools", "lpad" | "rpad") => {
                let (t, fill, size) = (word(0)?, word(1)?, n(2).unwrap_or(0.0).clamp(0.0, 200.0) as usize);
                let pad: String = fill.chars().cycle().take(if fill.is_empty() { 0 } else { size.saturating_sub(t.chars().count()) }).collect();
                Value::Str(if name == "lpad" { format!("{pad}{t}") } else { format!("{t}{pad}") }.into())
            }
            ("FlxColor", "fromRGB") => {
                let c = |i: usize, or: f64| n(i).unwrap_or(or).clamp(0.0, 255.0) as u64;
                Num((c(3, 255.0) << 24 | c(0, 0.0) << 16 | c(1, 0.0) << 8 | c(2, 0.0)) as f64)
            }
            ("FlxColor", "interpolate") => Num(n(0)?),
            ("FlxTween", "tween") => {
                self.tween(args);
                self.after_tween(args.get(2), args.get(3))
            }
            // `FlxTween.num(de, até, segundos, opções, função)`, ou a função em `onUpdate`.
            ("FlxTween", "num") => {
                let option = |w: &Self, f: &str| if let Some(Value::Obj(o)) = args.get(3) { w.field(*o, f) } else { Null };
                let run = if let Some(f @ Value::Func(_)) = args.get(4) { f.clone() } else { option(self, "onUpdate") };
                let (from, to, now) = (n(0)?, n(1)?, self.now?);
                let ms = n(2).unwrap_or(1.0).clamp(0.0, 600.0) * 1000.0;
                let ease = option(self, "ease").text().map_or(Ease::Linear, |e| Ease::parse(&e, ""));
                let ping_pong = option(self, "type").num() == Some(4.0);
                let done = option(self, "onComplete");
                let id = self.object(Kind::Timer, Vec::new());
                if matches!(run, Value::Func(_)) && self.free().nums.len() < 64 {
                    self.free().nums.push(NumTween { from, to, start: now, ms, ease, ping_pong, run, done, next: now, left: MAX_SAMPLES });
                }
                Value::Obj(id)
            }
            // `FlxTween.color(sprite, segundos, de, até, opções)`
            ("FlxTween", "color") => {
                if let (Some(Value::Obj(id)), Some(from), Some(to)) = (args.first(), n(2), n(3)) {
                    self.put(*id, "color", from);
                    let goal = self.plain(vec![("color", Num(to))]);
                    self.tween(&[args[0].clone(), goal, args[1].clone(), args.get(4).cloned().unwrap_or(Null)]);
                }
                Null
            }
            // Tremores e curvas: o sprite fica onde está.
            ("FlxTween", "shake" | "quadPath" | "circularMotion" | "linearMotion") => self.after_tween(args.get(2), args.last()),
            ("FlxTween", "cancelTweensOf" | "globalManager") => Null,
            _ => return None,
        })
    }

    /// O `onComplete` de um tween, e o objeto que o script guarda para o cancelar.
    fn after_tween(&mut self, seconds: Option<&Value>, options: Option<&Value>) -> Value {
        let id = self.object(Kind::Timer, Vec::new());
        if let Some(Value::Obj(o)) = options {
            let (run, delay) = (self.field(*o, "onComplete"), self.number(*o, "startDelay"));
            let once = !matches!(self.field(*o, "type").num(), Some(t) if t == 2.0 || t == 4.0);
            if once && matches!(run, Value::Func(_)) {
                let wait = seconds.and_then(Value::num).unwrap_or(1.0).max(0.0) + delay.max(0.0);
                self.start_timer(id, &[Num(wait), run]);
            }
        }
        Value::Obj(id)
    }

    pub(super) fn loose_create(&mut self, class: &str, args: &[Value]) -> Option<Value> {
        if self.is_night() && let Some(v) = self.night_create(class, args) {
            return Some(v);
        }
        Some(match class {
            "CustomShader" | "FunkinShader" | "FlxRuntimeShader" => {
                let name = args.first().and_then(Value::text).map_or(Null, Value::Str);
                self.plain(vec![("@shader", name)])
            }
            "FlxCamera" | "HudCamera" => Value::Obj(self.object(Kind::Camera { world: false }, vec![("alpha", Num(1.0)), ("zoom", Num(1.0)), ("visible", Value::Bool(true))])),
            "FunkinText" | "FlxTypeText" | "FlxBitmapText" => return Some(self.create("FlxText", args)),
            // Peças de HUD que o jogo desenha à sua maneira: existem para os scripts, sem imagem.
            "FlxBar" => {
                let n = |i: usize| args.get(i).and_then(Value::num);
                let id = self.sprite(n(0).unwrap_or(0.0), n(1).unwrap_or(0.0));
                self.reset_size(id, [n(3).unwrap_or(100.0), n(4).unwrap_or(10.0)]);
                if let Some(s) = self.sprite_mut(id) {
                    s.solid = Some([255; 3]);
                }
                let from = args.get(2).and_then(Value::text).unwrap_or_else(|| "".into());
                for (k, v) in [("@bar", text(&from)), ("@empty", Num(f64::from(0xFF00_5100u32))), ("@fill", Num(f64::from(0xFF00_F400u32))), ("percent", Num(0.0))] {
                    self.objs[id].fields.insert(k.into(), v);
                }
                Value::Obj(id)
            }
            // `new DropShadowShader(personagem, cor, ângulo, distância, força, limiar)`: fica o ajuste de cor, sem a luz de borda.
            "DropShadowShader" => {
                let v = self.plain(vec![("@shader", text("DropShadow")), ("distance", Num(0.0))]);
                if let (Some(Value::Obj(who)), Value::Obj(s)) = (args.first(), &v) {
                    self.objs[*who].fields.insert("shader".into(), Value::Obj(*s));
                }
                v
            }
            "HealthIcon" | "Splash" => Value::Obj(self.sprite(0.0, 0.0)),
            "Manager" => self.plain(vec![("@modchart", Value::Bool(true))]),
            _ => return None,
        })
    }

    /// `true` = já resolvido.
    pub(super) fn loose_set(&mut self, id: usize, name: &Rc<str>, v: &Value) -> bool {
        if &**name == "finishCallback" && self.is_night() {
            // Pedido por quem depende da partida: o fim da pose também é dali.
            let live = self.free().live;
            self.objs[id].fields.insert("@live".into(), Value::Bool(live));
        }
        match (&self.objs[id].kind, &**name) {
            (Kind::Sprite(_) | Kind::Group(_), "camera") => {
                let all = list(vec![v.clone()]);
                self.objs[id].fields.insert("cameras".into(), all);
                true
            }
            // `FlxTypeText`: avisa quando a última letra sai.
            (Kind::Sprite(s), "completeCallback") if s.text.is_some() && matches!(v, Value::Func(_)) => {
                let letters = self.field(id, "text").text().map_or(0, |t| t.chars().count());
                let speed = self.number(id, "@typing");
                if speed > 0.0 {
                    let t = self.object(Kind::Timer, Vec::new());
                    self.start_timer(t, &[Num(letters as f64 / speed), v.clone()]);
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn loose_method(&mut self, id: usize, name: &str, args: &[Value]) -> Option<Value> {
        if self.is_night() && let Some(v) = self.night_method(id, name, args) {
            return Some(v);
        }
        let n = |i: usize| args.get(i).and_then(Value::num);
        let word = |i: usize| args.get(i).and_then(Value::text);
        let marked = |w: &Self, k: &str| w.objs[id].fields.contains_key(k);
        match &self.objs[id].kind {
            Kind::Plain if marked(self, "@modchart") => return Some(self.modchart(name, args)),
            Kind::Plain if marked(self, "@signal") => {
                if name == "add" && marked(self, "@closed") {
                    self.free().closers.extend(args.first().cloned());
                    return Some(Null);
                }
                // Uma vez, no quadro seguinte.
                if name == "addOnce" && let Some(f @ Value::Func(_)) = args.first() {
                    let t = self.object(Kind::Timer, Vec::new());
                    self.start_timer(t, &[Num(FRAME_MS / 1000.0), f.clone()]);
                }
                return Some(Null);
            }
            Kind::Plain if marked(self, "@stage") => {
                let found = word(0).and_then(|s| self.loose.as_ref()?.sprites.get(&*s).copied());
                return Some(found.filter(|_| name == "getSprite").map_or(Null, Value::Obj));
            }
            // `setAdjustColor(brilho, matiz, contraste, saturação)`
            Kind::Plain if name == "setAdjustColor" => {
                for (k, v) in ["brightness", "hue", "contrast", "saturation"].into_iter().zip(args) {
                    self.objs[id].fields.insert(k.into(), v.clone());
                }
                return Some(Null);
            }
            Kind::Controls => {
                let asked = word(0).unwrap_or_else(|| "mechanic".into());
                return Some(match name {
                    "getPressed" => Value::Bool(self.keys.control(&asked)),
                    "getJustPressed" => Value::Bool(self.keys.control(&format!("{asked}_P"))),
                    "getJustReleased" => Value::Bool(self.keys.control(&format!("{asked}_R"))),
                    _ => Null,
                });
            }
            Kind::Plain if marked(self, "@keys") => {
                let first = |k: crate::script_keys::Keys| k.first().map_or(Num(-1.0), text);
                return Some(match name {
                    "firstJustPressed" => first(self.keys.hit),
                    "firstPressed" => first(self.keys.down),
                    "firstJustReleased" => first(self.keys.up),
                    // `reset()`: aqui cada aperto já vale um quadro só.
                    _ => Null,
                });
            }
            // `e.preventAnim()`, `e.cancel()`...
            Kind::Plain if name.starts_with("prevent") || name == "cancel" => {
                self.objs[id].fields.insert(format!("@{name}").as_str().into(), Value::Bool(true));
                return Some(Null);
            }
            Kind::Plain | Kind::Camera { .. } if matches!(name, "addShader" | "removeShader" | "setFilters") => {
                let lens = match self.objs[id].kind {
                    Kind::Camera { .. } if id == self.hud_id() => Lens::Hud,
                    Kind::Camera { .. } => Lens::Game,
                    _ => Lens::All,
                };
                let l = self.free();
                match (name, args.first()) {
                    ("addShader", Some(Value::Obj(s))) if !l.shaders.contains(&(*s, lens)) => l.shaders.push((*s, lens)),
                    ("removeShader", Some(Value::Obj(s))) => l.shaders.retain(|x| *x != (*s, lens)),
                    ("setFilters", all) => {
                        l.shaders.retain(|x| x.1 != lens);
                        if let Some(Value::List(all)) = all {
                            l.shaders.extend(all.borrow().iter().filter_map(|v| if let Value::Obj(s) = v { Some((*s, lens)) } else { None }));
                        }
                    }
                    _ => {}
                }
                return Some(Null);
            }
            Kind::Camera { world } if name == "flash" => {
                let (screen, rgb) = (!*world, n(0).unwrap_or(16_777_215.0) as i64 as u32);
                let seconds = n(1).unwrap_or(1.0).clamp(0.0, 60.0) as f32;
                if let Some(at_ms) = self.now {
                    let change = Change::Fade { screen, color: [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8], clears: true };
                    self.faded.push(Cue { at_ms, seconds, ease: Ease::Linear, repeat: Repeat::Once, from: None, change });
                }
                return Some(Null);
            }
            Kind::Camera { .. } if name != "fade" => return Some(Null),
            Kind::Sound => {
                let quiet = n(1).is_some_and(|v| v <= 0.0) || self.free().muted;
                if name == "playMusic" {
                    self.music(word(0));
                }
                if name == "play" && !quiet && let Some(p) = word(0) {
                    self.shout(Change::Sound(p.trim_start_matches("sounds/").trim_end_matches(".ogg").to_owned()));
                }
                // `play(caminho, volume, repete, grupo, some no fim, ao terminar)`: a duração do som não se sabe aqui.
                if name == "play" && let Some(f @ Value::Func(_)) = args.get(5) {
                    let t = self.object(Kind::Timer, Vec::new());
                    self.start_timer(t, &[Num(SOUND_S), f.clone()]);
                }
                return Some(self.plain(Vec::new()));
            }
            Kind::Animation(_) if matches!(name, "add" | "addOnce") && matches!(args.first(), Some(Value::Func(_))) => {
                let f = &mut self.objs[id].fields;
                f.insert("finishCallback".into(), args[0].clone());
                f.insert("@once".into(), Value::Bool(name == "addOnce"));
                return Some(Null);
            }
            Kind::Animation(sprite) if name == "play" && self.seat_of(*sprite).is_some() => {
                let sprite = *sprite;
                return Some(self.pose_as(sprite, args));
            }
            Kind::Group(m) => {
                let all = m.borrow().clone();
                match name {
                    "forEach" | "forEachAlive" => {
                        for v in all {
                            self.ask(args.first()?, vec![v]);
                        }
                    }
                    "kill" | "destroy" => all.iter().for_each(|v| self.hide(v)),
                    "remove" => m.borrow_mut().retain(|v| !args.first().is_some_and(|a| a.same(v))),
                    _ => return None,
                }
                return Some(Null);
            }
            Kind::Sprite(_) => {}
            _ => return None,
        }
        // Só sprites daqui em diante.
        match name {
            "playAnim" => return Some(self.pose_as(id, args)),
            "playSingAnim" => {
                if let Some(d) = n(0) {
                    self.sing(id, d as usize, &word(1).map_or(String::new(), |s| s.to_string()));
                }
            }
            "destroy" => self.hide(&Value::Obj(id)),
            "revive" => drop(self.objs[id].fields.insert("visible".into(), Value::Bool(true))),
            "resetText" => {
                self.objs[id].fields.insert("text".into(), word(0).map_or(Null, Value::Str));
            }
            "start" => {
                let speed = n(0).filter(|d| *d > 0.0).map_or(0.0, |d| 1.0 / d);
                self.put(id, "@typing", speed);
            }
            "setFormat" => {
                if let Some(f) = word(0) {
                    self.objs[id].fields.insert("@font".into(), Value::Str(f));
                }
                return None;
            }
            "getIcon" => return Some(self.field(id, "icon")),
            "hasAnimation" => return Some(Value::Bool(self.sprite_of(id)?.anims.iter().any(|a| Some(&a.0) == word(0).as_ref()))),
            "setIcon" => {
                if let Some(i) = word(0) {
                    for f in ["icon", "curCharacter"] {
                        self.objs[id].fields.insert(f.into(), Value::Str(i.clone()));
                    }
                }
            }
            "createFilledBar" | "createGradientBar" if marked(self, "@bar") => {
                // A de degradê recebe uma lista de cores: a primeira.
                let color = |v: Option<&Value>| match v {
                    Some(Value::List(l)) => l.borrow().first().and_then(Value::num),
                    v => v.and_then(Value::num),
                };
                for (k, v) in ["@empty", "@fill"].into_iter().zip([color(args.first()), color(args.get(1))]) {
                    if let Some(c) = v {
                        self.put(id, k, c);
                    }
                }
            }
            "draw" | "setColorTransform" | "createFilledBar" | "createGradientBar" | "setRange" | "updateBar" | "cloneSprite" => {}
            _ => return None,
        }
        Some(Null)
    }

    fn hide(&mut self, v: &Value) {
        if let Value::Obj(o) = v {
            self.objs[*o].fields.insert("visible".into(), Value::Bool(false));
        }
    }

    fn seat_of(&self, id: usize) -> Option<usize> {
        self.cast.iter().position(|c| *c == Some(id))
    }

    /// `playAnim(nome, força)`: quem tem lugar na cena recebe a ordem; os outros sprites a tocam.
    fn pose_as(&mut self, id: usize, args: &[Value]) -> Value {
        let Some(anim) = args.first().and_then(Value::text) else { return Null };
        if self.seat_of(id).is_some() {
            self.pose(id, &anim);
            self.act(id, Act::Play(anim.to_string(), args.get(1).is_some_and(Value::truth)));
            return Null;
        }
        let end = self.now.unwrap_or(0.0);
        if self.sprite_of(id).is_some_and(|s| s.anims.iter().any(|a| a.0 == anim)) {
            self.animation_method(id, "play", &[Value::Str(anim), Value::Bool(true)]);
            let last = self.anim_end(id).unwrap_or(end);
            if let Some(e) = self.free().extras.get_mut(&id) {
                e.rest_at = last;
            }
        }
        Null
    }

    /// Um personagem sem lugar na cena canta.
    fn sing(&mut self, id: usize, dir: usize, suffix: &str) {
        let now = self.time();
        let base = ["singLEFT", "singDOWN", "singUP", "singRIGHT"][dir.min(3)];
        let Some(s) = self.sprite_of(id) else { return };
        let has = |n: &str| s.anims.iter().any(|a| &*a.0 == n);
        let name = [format!("{base}{suffix}"), base.to_owned()].into_iter().find(|n| has(n));
        let Some(name) = name.filter(|_| self.free().extras.contains_key(&id)) else { return };
        self.animation_method(id, "play", &[text(&name), Value::Bool(true)]);
        if let Some(e) = self.free().extras.get_mut(&id) {
            e.rest_at = now + e.hold_ms;
        }
    }

    // -------------------------------------------------------------------------------------------- modchart

    fn modchart(&mut self, name: &str, args: &[Value]) -> Value {
        let n = |i: usize| args.get(i).and_then(Value::num);
        let Some(which) = args.first().and_then(Value::text).map(|s| s.to_lowercase()) else { return Null };
        let clock = |w: &Self, beat: f64| w.field(w.play, "@bpm").num().map_or(0.0, |_| w.beat_ms(beat));
        let now = self.time();
        // `set(nome, beat, valor, linha)`, `ease(nome, beat, beats, valor, curva, linha)`, `setPercent(nome, valor, linha)`
        let (at_ms, ms, to, ease, line) = match name {
            "set" => match (n(1), n(2)) {
                (Some(b), Some(v)) => (clock(self, b), 0.0, v, Ease::Linear, n(3)),
                _ => return Null,
            },
            "ease" => match (n(1), n(2), n(3)) {
                (Some(b), Some(len), Some(v)) => {
                    let (from, end) = (clock(self, b), clock(self, b + len.max(0.0)));
                    (from, end - from, v, args.get(4).and_then(Value::text).map_or(Ease::Linear, |e| Ease::parse(&e, "")), n(5))
                }
                _ => return Null,
            },
            "setPercent" => match n(1) {
                Some(v) => (now, 0.0, v, Ease::Linear, n(2)),
                None => return Null,
            },
            "getPercent" => {
                let line = n(1).unwrap_or(0.0) as i64;
                let l = self.free();
                let known = l.percents.get(&(which.clone(), line)).or_else(|| l.percents.get(&(which.clone(), -1)));
                return Num(known.copied().unwrap_or(crate::modchart::rest_of(&which)));
            }
            _ => return Null,
        };
        let line = line.map_or(-1, |l| l as i64);
        let l = self.free();
        // O mesmo valor de novo, a cada quadro, não é uma mudança.
        let same = |v: &f64| (v - to).abs() < 0.002;
        if name == "setPercent" && l.percents.get(&(which.clone(), line)).is_some_and(same) && (line != -1 || l.percents.keys().all(|(n, i)| *n != which || *i == -1)) {
            return Null;
        }
        l.percents.insert((which.clone(), line), to);
        if line == -1 {
            l.percents.retain(|(n, i), _| *n != which || *i == -1);
        }
        let glide = f64::from(l.glide) * 1000.0;
        // Dentro de um quadro a mudança anda até o próximo, e os três quadros de um salto são uma mudança só.
        let ms = if l.fine && name == "setPercent" { glide } else { ms };
        if l.fine && name == "setPercent" && let Some(last) = l.mods.iter_mut().rev().take(24).find(|m| m.at_ms == at_ms && m.ms == ms && m.name == which && i64::from(m.line) == line) {
            last.to = to as f32;
        } else if l.mods.len() < MAX_CUES {
            // Um pedido de antes da música vale desde o começo.
            l.mods.push(ModCue { name: which, line: line as i8, at_ms: if at_ms < 0.0 { BEFORE_MS } else { at_ms }, ms, to: to as f32, ease });
        }
        Null
    }

    fn beat_ms(&self, beat: f64) -> f64 {
        let Value::List(all) = self.field(self.play, "@clock") else { return 0.0 };
        let all = all.borrow();
        // `@clock`: `[ms, step, bpm, ms, step, bpm...]`.
        let step = beat * 4.0;
        let at = |i: usize| all.get(i).and_then(Value::num).unwrap_or(0.0);
        let last = (0..all.len() / 3).rev().find(|i| at(i * 3 + 1) <= step).unwrap_or(0);
        at(last * 3) + (step - at(last * 3 + 1)) * 15_000.0 / at(last * 3 + 2).max(1.0)
    }
}

// ------------------------------------------------------------------------------------------------ foto

#[derive(Debug, Clone, PartialEq)]
struct Look {
    pos: [f32; 2],
    scale: [f32; 2],
    alpha: f32,
    angle: f32,
    tint: [u8; 3],
    plays: u32,
    text: Option<String>,
    /// Quanto uma barra está cheia.
    fill: f32,
    /// De que folha o personagem solto é.
    worn: u32,
    fx: SpriteFx,
}

/// Quem está num dos três lugares.
#[derive(Debug, Clone, PartialEq)]
struct Seat {
    pos: [f32; 2],
    alpha: f32,
    tint: [u8; 3],
    scroll: [f32; 2],
    scale: f32,
    fx: SpriteFx,
}

pub(super) struct Shown {
    pub(super) id: usize,
    pub(super) prop: SetupProp,
    look: Look,
}

pub(super) struct Stagehand {
    pub(super) entries: Vec<Shown>,
    /// Com a partida andando, outra frase não é outro prop: fica aqui, `(entrada, texto)`.
    pub(super) retexts: Option<Vec<(usize, String)>>,
    seats: [Option<Seat>; 3],
    /// Escala com que cada um nasceu.
    born: [f32; 3],
    hud: f32,
    game: bool,
    zoom: f32,
    fx: Effects,
    /// Peças do HUD: opacidade, lugar e tamanho, e onde cada uma nasceu.
    hud_parts: [([f32; 2], [f32; 2], f32); HudPart::COUNT],
    hud_home: [([f32; 2], [f32; 2]); HudPart::COUNT],
    icons: [Option<String>; 2],
    flip: bool,
    bar_colors: Option<[[u8; 3]; 2]>,
    /// `camGame.zoom` em relação ao do cenário, e o quanto a câmera olha para o lado.
    zoom_by: f32,
    look_by: [f32; 2],
    /// Strumlines com mais de um personagem: o lugar, e quem está nela.
    crowds: Vec<(usize, Vec<usize>)>,
    drift: [[f32; 2]; 3],
    /// A câmera está parada (`followLerp = 0`).
    held: bool,
    pub(super) cues: Vec<Cue>,
}

/// Quebra as linhas maiores que `letters`, entre palavras, como a caixa de um `FlxText`.
fn wrap(text: &str, letters: f32) -> String {
    let max = letters.clamp(1.0, 1000.0) as usize;
    let mut out = String::with_capacity(text.len() + 8);
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let mut used = 0;
        for word in line.split_inclusive(' ') {
            let n = word.trim_end().chars().count();
            if used > 0 && used + n > max {
                out.truncate(out.trim_end_matches(' ').len());
                out.push('\n');
                used = 0;
            }
            out.push_str(word);
            used += word.chars().count();
        }
    }
    out
}

fn pace_moved(old: &FxPace, new: &FxPace) -> bool {
    // O começo e a velocidade andam juntos: um quinto de um ponto no relógio já se vê.
    let far = (new.base - old.base).abs() > 0.02 * new.speed.abs().max(1.0);
    new.kind != old.kind || new.extra != old.extra || new.seeds != old.seeds || new.area != old.area || far || (new.speed - old.speed).abs() > 0.03 * old.speed.abs().max(0.1)
}

/// A diferença entre dois shaders de um sprite se vê?
pub(super) fn fx_moved(old: &SpriteFx, new: &SpriteFx) -> bool {
    // A chance de um bloco vai de 0,00001 a 0,15: conta a proporção.
    let least = if new.fx == ScreenFx::Blocks { new.force.max(old.force) * 0.05 } else { 0.004 };
    let on = new.force > 0.0;
    (new.fx != old.fx && (on || old.force > 0.0)) || (new.force - old.force).abs() > least || on != (old.force > 0.0) || on && (new.cells != old.cells || pace_moved(&old.pace, &new.pace))
}

fn rgb_of(v: &Value) -> Option<[u8; 3]> {
    v.num().map(|n| n as i64 as u32).map(|c| [(c >> 16) as u8, (c >> 8) as u8, c as u8])
}

impl World<'_> {
    /// A câmera própria do sprite, se ele não está na do jogo.
    fn camera_of(&self, id: usize) -> Option<usize> {
        let Value::List(v) = self.field(id, "cameras") else { return None };
        let v = v.borrow();
        v.iter().find_map(|c| if let Value::Obj(o) = c { matches!(self.objs[*o].kind, Kind::Camera { world: false }).then_some(*o) } else { None })
    }

    fn seen(&self, id: usize) -> f32 {
        if matches!(self.field(id, "exists"), Value::Bool(false)) || self.is_night() && self.night_hides(id) {
            return 0.0;
        }
        self.alpha(id) * self.field(id, "@ink").num().unwrap_or(1.0) as f32
    }

    /// Como o sprite está agora. `owner`: o grupo de que ele faz parte.
    fn look(&self, id: usize, owner: Option<usize>, on: bool) -> Look {
        let mut scale = self.pair(id, "scale").map(|v| v as f32);
        let mut pos = self.drawn(id);
        let mut alpha = if on { self.seen(id) } else { 0.0 };
        if let Some(g) = owner {
            if matches!(self.field(g, "visible"), Value::Bool(false)) {
                alpha = 0.0;
            }
        }
        if let Some(e) = self.loose.as_ref().and_then(|l| l.extras.get(&id)) {
            pos = [pos[0] + e.global[0], pos[1] + e.global[1]];
        }
        if let Some(c) = self.camera_of(id).or_else(|| self.camera_of(owner?)) {
            if c != self.hud_id() {
                if matches!(self.field(c, "visible"), Value::Bool(false)) {
                    alpha = 0.0;
                }
                alpha *= self.field(c, "alpha").num().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
                for (i, f) in ["x", "y"].into_iter().enumerate() {
                    pos[i] += self.number(c, f) as f32;
                }
                // A câmera aproxima em volta do meio da tela; `zoomFactor` diz quanto disso o sprite segue.
                let (zoom, follow) = (self.field(c, "zoom").num().unwrap_or(1.0), self.field(id, "zoomFactor").num().unwrap_or(1.0));
                let k = (1.0 + (zoom - 1.0) * follow) as f32;
                for i in 0..2 {
                    let middle = SCREEN[i] as f32 / 2.0;
                    pos[i] = middle + (pos[i] - middle) * k;
                    scale[i] *= k;
                }
            }
        } else if self.covers(id) {
            // Um pano do tamanho da tela, sem câmera: cobre em qualquer zoom.
            for i in 0..2 {
                let middle = SCREEN[i] as f32 / 2.0;
                pos[i] = middle + (pos[i] - middle) * COVER as f32;
                scale[i] *= COVER as f32;
            }
        }
        Look {
            pos,
            scale,
            alpha,
            angle: self.number(id, "angle") as f32,
            tint: rgb_of(&self.field(id, "color")).unwrap_or([255; 3]),
            plays: self.sprite_of(id).map_or(0, |s| s.plays),
            fill: self.night_cut(id).unwrap_or_else(|| (self.number(id, "percent") / 100.0).clamp(0.0, 1.0) as f32),
            fx: SpriteFx::NONE,
            worn: self.loose.as_ref().and_then(|l| l.extras.get(&id)).map_or(0, |e| e.worn),
            text: self.sprite_of(id).filter(|s| s.text.is_some()).and_then(|_| self.field(id, "text").text()).map(|t| t.to_string()),
        }
    }

    /// O ajuste de cor do shader de um sprite. Só o que ele tem desde a montagem: é aplicado à folha, na carga.
    fn adjust_of(&mut self, id: usize) -> Option<ColorAdjust> {
        let Value::Obj(s) = self.field(id, "shader") else { return None };
        let name = self.field(s, "@shader").text()?;
        match name.to_lowercase().as_str() {
            "adjustcolor" | "dropshadow" => self.adjust_with(s),
            _ => None,
        }
    }

    /// O shader que um sprite ou personagem tem agora. O que não se sabe fazer num sprite só entra no aviso.
    pub(super) fn sprite_fx(&mut self, id: usize, input: &Input) -> SpriteFx {
        let Value::Obj(s) = self.field(id, "shader") else { return SpriteFx::NONE };
        let Some(name) = self.field(s, "@shader").text() else { return SpriteFx::NONE };
        // Estes mudam a folha, na carga.
        if ["adjustcolor", "dropshadow"].contains(&name.to_lowercase().as_str()) {
            return SpriteFx::NONE;
        }
        let rate = self.clock_rate(s);
        let (effect, traits) = self.shader_read(&name, input);
        let fx = SpriteFx::of_shader(&ShaderText { name: &name, traits, rule: input.shaders.get(&*name) }, &|k| self.field(s, k).num(), rate);
        match fx {
            Some(fx) if fx.fx == ScreenFx::Split && fx.force > 0.0 => self.note_gap(&name, fx.fx, &fx.pace),
            Some(_) => {}
            // Um pano do tamanho da tela com vaga-lumes é um efeito de tela.
            None if self.covers(id) && effect == Some(ScreenFx::Fireflies) => {}
            None => {
                let what = self.sprite_of(id).map(|s| s.image.clone()).unwrap_or_default();
                self.free().lone_shaders.insert(format!("{name} em {what}"));
            }
        }
        fx.unwrap_or(SpriteFx::NONE)
    }

    /// O efeito que faz as vezes do shader `name` e o que o texto dele diz.
    fn shader_read(&mut self, name: &Rc<str>, input: &Input) -> (Option<ScreenFx>, ShaderTraits) {
        *self.free().shaders_read.entry(name.clone()).or_insert_with(|| {
            let effect = ScreenFx::of_shader(name);
            (effect, ShaderTraits::read(effect.and_then(|_| (input.shader)(name)).as_deref()))
        })
    }

    /// Anota em que a versão daqui difere do shader `name`.
    fn note_gap(&mut self, name: &str, fx: ScreenFx, pace: &FxPace) {
        let Some(gap) = fx.gap(pace) else { return };
        let known = &mut self.free().known_shaders;
        if !known.contains_key(name) {
            known.insert(name.to_owned(), gap);
        }
    }

    /// Quantos segundos o `iTime` de um shader anda por segundo da música. Um script que o sorteia troca a imagem a cada sorteio, e
    /// não ao longo do tempo: vale quantas trocas ele faz, no passo de [`GLITCHES_PER_S`].
    fn clock_rate(&mut self, shader: usize) -> f64 {
        let Some(t) = self.field(shader, "iTime").num().or_else(|| self.field(shader, "time").num()) else { return 0.0 };
        let now = self.time();
        let get = |w: &Self, k: &str| w.field(shader, k).num();
        let Some(last) = get(self, "@last") else {
            for (k, v) in [("@last", t), ("@seen", t), ("@at", now), ("@hops", 0.0), ("@set", now)] {
                self.put(shader, k, v);
            }
            return 1.0;
        };
        if t != last {
            // Para trás e para a frente na mesma janela: sorteio.
            let way = (t - last).signum();
            if get(self, "@way").is_some_and(|w| w != way) {
                self.put(shader, "@odd", 1.0);
            }
            self.put(shader, "@way", way);
            self.put(shader, "@last", t);
            self.put(shader, "@set", now);
            self.put(shader, "@hops", get(self, "@hops").unwrap_or(0.0) + 1.0);
        }
        let (at, seen) = (get(self, "@at").unwrap_or(now), get(self, "@seen").unwrap_or(t));
        if now - at >= 200.0 {
            let seconds = (now - at) / 1000.0;
            let odd = get(self, "@odd").is_some();
            // O valor de agora é de quando ele mudou, e não deste evento, que pode vir no meio de dois quadros.
            let set = get(self, "@set").filter(|s| *s - at >= 100.0).unwrap_or(now);
            let rate = if odd {
                get(self, "@hops").unwrap_or(0.0) / seconds / GLITCHES_PER_S
            } else {
                (t - seen) / (set - at) * 1000.0
            };
            let now = if odd { now } else { set };
            // A conta de trocas oscila com o step: a primeira vale enquanto as outras forem parecidas.
            let old = get(self, "@rate").filter(|o| odd && rate > 0.0 && (rate / o - 1.0).abs() < 0.5);
            self.put(shader, "@rate", old.unwrap_or(rate));
            for (k, v) in [("@seen", t), ("@at", now), ("@hops", 0.0)] {
                self.put(shader, k, v);
            }
        }
        get(self, "@rate").unwrap_or(1.0)
    }

    /// Os números de um `adjustColor`.
    fn adjust_with(&self, shader: usize) -> Option<ColorAdjust> {
        let n = |k: &str| self.number(shader, k) as f32;
        Some(ColorAdjust { brightness: n("brightness"), hue: n("hue"), contrast: n("contrast"), saturation: n("saturation") }).filter(|a| !a.is_neutral())
    }

    fn covers(&self, id: usize) -> bool {
        let solid = self.sprite_of(id).is_some_and(|s| s.solid.is_some() && s.frame[0] >= SCREEN[0] * 0.9 && s.frame[1] >= SCREEN[1] * 0.9);
        solid && self.pair(id, "scrollFactor") == [0.0; 2]
    }

    /// A barra que um `FlxBar` é.
    fn bar_of(&self, id: usize, value: f32) -> Option<Bar> {
        let from = match &*self.field(id, "@bar").text()?.to_uppercase() {
            "RIGHT_TO_LEFT" => BarFrom::Right,
            "TOP_TO_BOTTOM" => BarFrom::Top,
            "BOTTOM_TO_TOP" => BarFrom::Bottom,
            _ => BarFrom::Left,
        };
        let ink = |k: &str| {
            let c = self.number(id, k) as i64 as u32;
            [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]
        };
        Some(Bar { from, empty: ink("@empty"), fill: ink("@fill"), value })
    }

    /// Peça do HUD: lugar, tamanho e opacidade. Uma que foi para a câmera do jogo, que pode ser mais estreita, sai do mesmo canto.
    fn hud_part(&self, id: usize) -> ([f32; 2], [f32; 2], f32) {
        let mut pos = [self.number(id, "x") as f32, self.number(id, "y") as f32];
        if let (Value::List(all), Value::Obj(game)) = (self.field(id, "cameras"), self.field(self.play, "camGame"))
            && all.borrow().iter().any(|c| matches!(c, Value::Obj(o) if *o == game))
        {
            let wide = self.field(game, "width").num().filter(|v| *v > 1.0).unwrap_or(SCREEN[0]);
            pos[0] += ((SCREEN[0] - wide) / 2.0) as f32;
        }
        let gone = self.loose.as_ref().is_some_and(|l| l.hud.contains(&id) && l.off_hud.contains(&id));
        (pos, self.pair(id, "scale").map(|v| v as f32), if gone { 0.0 } else { self.seen(id) })
    }

    fn hud_id(&self) -> usize {
        if let Value::Obj(o) = self.field(self.play, "camHUD") { o } else { usize::MAX }
    }

    fn picture(&self, id: usize, z: i32, look: &Look, owner: Option<usize>) -> Option<SetupProp> {
        let mut p = self.prop(id, z)?;
        (p.pos, p.scale, p.alpha, p.angle) = (look.pos, look.scale, look.alpha, look.angle);
        p.color = Some(look.tint).filter(|t| *t != [255; 3]);
        p.bar = self.bar_of(id, look.fill);
        p.cut = self.night_cut(id);
        p.screen = self.camera_of(id).or_else(|| self.camera_of(owner?)).is_some();
        p.over_notes = p.screen;
        p.over_hud = p.screen && self.is_night() && self.camera_of(id).or_else(|| self.camera_of(owner?)) != Some(self.hud_id());
        p.flip_y = self.field(id, "flipY").truth();
        p.dance_every = self.number(id, "@dance") as f32;
        if let Some(v) = self.night_video(id) {
            (p.solid, p.video) = (None, Some(v));
        }
        if let Some(e) = self.loose.as_ref().and_then(|l| l.extras.get(&id)) {
            (p.atlas, p.anim_offsets) = (e.atlas, e.offsets.clone());
        }
        if let Some(t) = &mut p.text {
            if let Some(f) = self.field(id, "@font").text() {
                t.font = f.to_string();
            }
            (t.typing, t.since_ms) = (self.number(id, "@typing") as f32, self.time());
            t.text.truncate(t.text.char_indices().nth(400).map_or(t.text.len(), |c| c.0));
            t.text = wrap(&t.text, t.width / (t.size * 0.8).max(1.0));
            // A Codename escreve por cima de qualquer coisa: sem contorno, o branco some no claro.
            t.border = Some((1.5, [0; 3]));
        }
        Some(p)
    }

    /// `id` (um sprite ou o grupo dele) é desenhado antes de todos os personagens?
    fn is_behind_cast(&self, id: usize) -> bool {
        let Some(l) = &self.loose else { return false };
        let first = l.order.iter().position(|o| self.seat_of(*o).is_some());
        l.order.iter().position(|o| *o == id).is_some_and(|at| first.is_some_and(|f| at < f))
    }

    /// Sprites que podem aparecer, com o grupo de cada um: `(id, grupo, em cena)`.
    fn on_stage(&self) -> Vec<(usize, Option<usize>, bool)> {
        let Some(l) = &self.loose else { return Vec::new() };
        let members = l.members.borrow();
        let ids = || members.iter().filter_map(|v| if let Value::Obj(o) = v { Some(*o) } else { None });
        // Um lugar por objeto do mundo: isto roda a cada evento da música, e um conjunto custava mais que o resto.
        let mut here = vec![false; ids().max().map_or(0, |m| m + 1)];
        ids().for_each(|o| here[o] = true);
        let mut out = Vec::with_capacity(l.order.len());
        for id in &l.order {
            let on = here.get(*id).is_some_and(|h| *h);
            match &self.objs[*id].kind {
                Kind::Sprite(_) if self.seat_of(*id).is_none() => out.push((*id, None, on)),
                Kind::Group(m) => out.extend(m.borrow().iter().filter_map(|v| match v {
                    Value::Obj(o) if matches!(self.objs[*o].kind, Kind::Sprite(_)) => Some((*o, Some(*id), on)),
                    _ => None,
                })),
                _ => {}
            }
        }
        out
    }

    fn seat(&self, who: usize) -> Option<Seat> {
        let id = self.cast[who]?;
        let here = self.loose.as_ref().is_some_and(|l| l.members.borrow().iter().any(|v| matches!(v, Value::Obj(o) if *o == id)));
        // No NightmareVision os scripts veem o canto do desenho, com o ajuste do personagem somado.
        let by = if self.is_night() { self.loose.as_ref().and_then(|l| l.extras.get(&id)).map_or([0.0; 2], |e| e.global) } else { [0.0; 2] };
        Some(Seat {
            pos: [self.number(id, "x") as f32 - by[0], self.number(id, "y") as f32 - by[1]],
            alpha: if here { self.seen(id) } else { 0.0 },
            tint: rgb_of(&self.field(id, "color")).unwrap_or([255; 3]),
            scroll: self.pair(id, "scrollFactor").map(|v| v as f32),
            scale: self.pair(id, "scale")[0] as f32,
            fx: SpriteFx::NONE,
        })
    }

    /// Força e passo de cada efeito de tela pelos shaders ligados agora.
    ///
    /// O mesmo shader na câmera do jogo e na do HUD é um só por cima dos dois: torcer as duas imagens e juntá-las dá no mesmo que
    /// torcer a imagem pronta. O que soma luz é somado nas duas, como lá.
    pub(super) fn screen_effects(&mut self, input: &Input) -> Effects {
        let mut out = Effects::default();
        let mut on = self.free().shaders.clone();
        // Um sprite do tamanho da tela com um shader por cima é um efeito de tela: aqui, o pano dele e se fica atrás dos personagens.
        let mut cloths: Vec<(usize, [f32; 4], bool)> = Vec::new();
        for (id, owner, here) in self.on_stage() {
            let Value::Obj(s) = self.field(id, "shader") else { continue };
            if !here || !self.covers(id) || self.alpha(id) <= 0.0 {
                continue;
            }
            let Some(name) = self.field(s, "@shader").text() else { continue };
            if self.shader_read(&name, input).0 == Some(ScreenFx::Fireflies) {
                let [w, h] = self.sprite_of(id).map_or([0.0; 2], |s| s.frame);
                let k = self.pair(id, "scale");
                let area = [self.number(id, "x"), self.number(id, "y"), w * k[0].abs(), h * k[1].abs()].map(|v| v as f32);
                cloths.push((s, area, self.is_behind_cast(owner.unwrap_or(id))));
                on.push((s, Lens::Game));
            }
        }
        let all: Vec<usize> = on.iter().map(|o| o.0).enumerate().filter(|(i, id)| on[..*i].iter().all(|o| o.0 != *id)).map(|o| o.1).collect();
        for id in all {
            let Some(name) = self.field(id, "@shader").text() else { continue };
            // É o filtro da câmera, lido na montagem.
            if name.eq_ignore_ascii_case("adjustColor") {
                continue;
            }
            let (Some(fx), traits) = self.shader_read(&name, input) else {
                self.free().unknown_shaders.insert(name.to_string());
                continue;
            };
            let has = |l: Lens| on.contains(&(id, l));
            let light = matches!(fx, ScreenFx::Snow | ScreenFx::Fireflies);
            let rule = input.shaders.get(&*name);
            let cloth = cloths.iter().find(|c| c.0 == id);
            let behind = fx == ScreenFx::Fireflies && rule.and_then(|r| r.layer).map_or(cloth.is_some_and(|c| c.2), |l| l == FxLayer::Behind);
            // Só no HUD: a luz somada aparece na tela toda; o resto só onde há peças dele.
            let hud_only = has(Lens::Hud) && !has(Lens::Game) && !has(Lens::All);
            let world = has(Lens::Game) && (light || has(Lens::All) || !has(Lens::Hud));
            let covers = [world && !behind, has(Lens::All) || has(Lens::Hud) && (light || !hud_only), hud_only && !light, world && behind];
            let rate = self.clock_rate(id);
            let read = |k: &str| self.field(id, k).num();
            let k = fx.strength_of(&read, &traits).clamp(0.0, 1.0);
            let mut pace = fx.pace_of(&ShaderText { name: &name, traits, rule }, &read, rate);
            if fx.on_the_clock() {
                // Onde o relógio do shader estava com a música no zero.
                let clock = read("@last").map_or(0.0, |t| t - rate * read("@set").unwrap_or(0.0) / 1000.0);
                let turn = if fx == ScreenFx::Snow { -read("SPEED").unwrap_or(1.5) } else { 1.0 };
                pace.base = Some((clock * turn) as f32).filter(|b| b.is_finite()).unwrap_or(0.0);
                pace.area = cloth.map_or([0.0; 4], |c| c.1);
            }
            for (layer, _) in out.iter_mut().zip(covers).filter(|c| c.1) {
                let was = &mut layer[fx as usize];
                if fx == ScreenFx::Fireflies {
                    // Os pequenos e os grandes ao mesmo tempo.
                    *was = (k, FxPace { kind: was.1.kind | pace.kind, ..pace });
                } else if k > was.0 {
                    *was = (k, pace);
                }
            }
            if k > 0.0 {
                if hud_only && !light && fx != ScreenFx::Gray {
                    self.free().hud_only.insert(name.to_string());
                }
                self.note_gap(&name, fx, &pace);
            }
        }
        out
    }
}

impl World<'_> {
    /// Quem está numa strumline e não tem lugar na cena é um sprite que canta sozinho.
    pub(super) fn free_extras(&mut self, input: &Input, people: &[Vec<usize>], warnings: &mut Vec<String>) {
        for id in people.iter().flatten().copied().collect::<Vec<_>>() {
            if self.seat_of(id).is_some() {
                continue;
            }
            // Uma pasta de várias folhas não cabe num sprite só.
            let image = self.sprite_of(id).map(|s| s.image.clone()).unwrap_or_default();
            if image.contains(',') {
                let who = self.field(id, "curCharacter").text().unwrap_or_else(|| "".into());
                warnings.push(format!("[codename] WARN música=\"{}\" personagem=\"{who}\": extra em várias folhas ação=\"só a primeira\"", input.chart.name));
                let first = image.split(',').next().unwrap_or_default().to_owned();
                if let Some(s) = self.sprite_mut(id) {
                    s.image = first;
                }
            }
            self.as_sprite(id);
        }
    }
}

impl Stagehand {
    /// A cena como ela é antes de qualquer script: de onde cada um parte.
    pub(super) fn before(w: &mut World, input: &Input, people: &[Vec<usize>]) -> Self {
        let mut home = [([0.0; 2], [1.0; 2]); HudPart::COUNT];
        let hud_parts = [([0.0; 2], [1.0; 2], 1.0); HudPart::COUNT];
        for (h, id) in home.iter_mut().zip(w.free().hud) {
            h.0 = [w.number(id, "@x") as f32, w.number(id, "@y") as f32];
        }
        let icon = |part: HudPart| w.field(w.loose.as_ref()?.hud[part as usize], "@icon").text().map(|t| t.to_string());
        let look_icons = [icon(HudPart::Player), icon(HudPart::Opponent)];
        let mut hand = Self {
            hud_parts,
            hud_home: home,
            icons: look_icons,
            flip: false,
            bar_colors: None,
            zoom_by: 1.0,
            look_by: [0.0; 2],
            entries: Vec::new(),
            seats: Default::default(),
            born: std::array::from_fn(|i| w.cast[i].map_or(1.0, |id| w.pair(id, "scale")[0] as f32)),
            hud: 1.0,
            game: true,
            zoom: input.stage.default_zoom,
            fx: Effects::default(),
            retexts: None,
            crowds: input.chart.codename.iter().flat_map(|c| &c.lines).zip(people).filter(|(l, ids)| input.crowd && l.seat < 3 && ids.len() > 1).map(|(l, ids)| (l.seat, ids.clone())).collect(),
            drift: [[0.0; 2]; 3],
            held: false,
            cues: Vec::new(),
        };
        // De onde cada um parte: o lugar do XML, sem o que os scripts já mexeram.
        let slots = input.stage.slots.unwrap_or_default();
        let homes = [(input.stage.boyfriend, slots.boyfriend), (input.stage.opponent, slots.opponent), (input.stage.girlfriend, slots.girlfriend)];
        for (who, (pos, slot)) in homes.into_iter().enumerate() {
            let data = w.cast[who].and_then(|id| w.field(id, "curCharacter").text()).and_then(|n| (input.character)(&n));
            hand.born[who] = data.map_or(1.0, |d| d.scale) * slot.scale;
            hand.seats[who] = w.cast[who].map(|_| Seat { pos, alpha: slot.alpha, tint: [255; 3], scroll: slot.scroll, scale: hand.born[who], fx: SpriteFx::NONE });
        }
        hand
    }

    /// Compara o mundo com a última foto e anota o que mudou.
    pub(super) fn settle(&mut self, w: &mut World, input: &Input) {
        let glide = std::mem::take(&mut w.free().glide);
        let fine = std::mem::take(&mut w.free().fine);
        let night = w.is_night();
        if night {
            w.night_vanish();
            w.night_settle();
        }
        // Num quadro, menos que isto não se vê: o valor antigo fica, para as diferenças pequenas se somarem até valerem.
        let far = |a: f32, b: f32, least: f32| if fine { (a - b).abs() > least } else { a != b };
        let far2 = |a: [f32; 2], b: [f32; 2], least: f32| far(a[0], b[0], least) || far(a[1], b[1], least);
        let cue = |w: &World, id: usize, fields: &[&str], change: Change| {
            let mut c = w.cue(id, fields, None, change);
            if c.seconds == 0.0 && glide > 0.0 {
                c.seconds = glide;
            }
            c
        };
        let mut new = Vec::new();
        for (id, owner, on) in w.on_stage() {
            if night {
                w.night_axes(id);
            }
            let mut look = w.look(id, owner, on);
            look.fx = w.sprite_fx(id, input);
            let known = self.entries.iter().rposition(|e| e.id == id);
            // Outra frase é outro prop: a anterior some e a nova aparece no lugar.
            if let (Some(all), Some(i)) = (&mut self.retexts, known)
                && self.entries[i].look.text != look.text
            {
                all.extend(look.text.clone().map(|t| (i, t)));
                self.entries[i].look.text = look.text.clone();
            }
            let same = known.filter(|i| self.entries[*i].look.text == look.text && self.entries[*i].look.worn == look.worn);
            let camera = w.camera_of(id).or_else(|| w.camera_of(owner?)).filter(|c| *c != w.hud_id());
            let scale_point = if let Value::Obj(p) = w.field(id, "scale") { p } else { id };
            let zoomed = camera.filter(|c| w.tween_of(*c, &["zoom"]).is_some());
            let Some(i) = same else {
                if let Some(old) = known.filter(|i| self.entries[*i].look.alpha > 0.0) {
                    self.cues.push(cue(w, id, &[], Change::PropAlpha(old, 0.0)));
                    self.entries[old].look.alpha = 0.0;
                }
                if look.alpha == 0.0 && w.tween_of(id, &["alpha"]).is_none() || self.entries.len() + new.len() >= MAX_PROPS {
                    continue;
                }
                let Some(mut prop) = w.picture(id, 0, &look, owner) else { continue };
                let at = self.entries.len() + new.len();
                // Já entra andando: sai de onde o tween começa.
                let back = |f: &str| w.tween_of(id, &[f]).map_or(0.0, |t| (t.to - t.from) as f32);
                let start = [look.pos[0] - back("x"), look.pos[1] - back("y")];
                if start != look.pos {
                    prop.pos = start;
                    self.cues.push(cue(w, id, &["x", "y"], Change::PropPos(at, look.pos)));
                }
                if let Some(t) = w.tween_of(id, &["angle"]) {
                    prop.angle = t.from as f32;
                    self.cues.push(cue(w, id, &["angle"], Change::PropAngle(at, look.angle)));
                }
                prop.alpha = 0.0;
                let from = w.tween_of(id, &["alpha"]).map_or(0.0, |t| t.from as f32);
                if from > 0.0 {
                    self.cues.push(cue(w, id, &[], Change::PropAlpha(at, from)));
                }
                self.cues.push(cue(w, id, &["alpha"], Change::PropAlpha(at, look.alpha)));
                if prop.playing {
                    self.cues.extend(play_cue(w, at, id));
                }
                if look.fx != SpriteFx::NONE {
                    self.cues.push(cue(w, id, &[], Change::PropFx(at, look.fx)));
                }
                new.push(Shown { id, prop, look });
                continue;
            };
            let mut old = self.entries[i].look.clone();
            let mut look = look;
            // `x.alpha = 1; tween(x, {alpha: 0})`: o que o tween deixa para trás também se vê.
            if night {
                if let Some(from) = w.tween_of(id, &["alpha"]).map(|t| t.from as f32).filter(|f| (f - old.alpha).abs() > 0.004 && on && w.night_shows(id)) {
                    self.cues.push(cue(w, id, &[], Change::PropAlpha(i, from.clamp(0.0, 1.0))));
                    old.alpha = from;
                }
                if let Some(from) = w.tween_of(id, &["color"]).and_then(|t| rgb_of(&Num(t.from))).filter(|f| *f != old.tint) {
                    self.cues.push(cue(w, id, &[], Change::PropTint(i, from)));
                    old.tint = from;
                }
                let start: [f32; 2] = [("x", 0), ("y", 1)].map(|(f, k)| w.tween_of(id, &[f]).map_or(old.pos[k], |t| look.pos[k] - (t.to - t.from) as f32));
                if far2(old.pos, start, 0.3) {
                    self.cues.push(cue(w, id, &[], Change::PropPos(i, start)));
                    old.pos = start;
                }
            }
            // O sprite cresce em volta do meio: a escala leva o canto junto.
            let grows = w.tween_of(scale_point, &["x", "y"]).map(|_| scale_point);
            let by: (usize, &[&str]) = match (zoomed, grows) {
                (Some(c), _) => (c, &["zoom"]),
                (_, Some(p)) => (p, &["x", "y"]),
                _ => (id, &["x", "y"]),
            };
            let swings = |f: &[&str]| w.tween_of(id, f).is_some_and(|t| t.repeat != Repeat::Once);
            if far2(old.pos, look.pos, 0.3) || swings(&["x", "y"]) {
                self.cues.push(cue(w, by.0, by.1, Change::PropPos(i, look.pos)));
            } else {
                look.pos = old.pos;
            }
            if far2(old.scale, look.scale, 0.004) {
                // Um retângulo já nasce do tamanho dele: a mudança é a razão entre os dois.
                let born = self.entries[i].prop.scale;
                let to = if self.entries[i].prop.solid.is_some() { std::array::from_fn(|k| look.scale[k] / born[k].abs().max(0.001)) } else { look.scale };
                self.cues.push(cue(w, by.0, by.1, Change::PropScale(i, to)));
            } else {
                look.scale = old.scale;
            }
            // Sumir de vez conta sempre.
            if far(old.alpha, look.alpha, 0.006) || (look.alpha == 0.0) != (old.alpha == 0.0) || swings(&["alpha"]) {
                self.cues.push(cue(w, id, &["alpha"], Change::PropAlpha(i, look.alpha)));
            } else {
                look.alpha = old.alpha;
            }
            let cut = self.entries[i].prop.cut.is_some();
            if self.entries[i].prop.bar.is_some() || cut {
                if far(old.fill, look.fill, if cut { 0.5 } else { 0.004 }) {
                    self.cues.push(cue(w, id, &["percent"], Change::PropBar(i, look.fill)));
                } else {
                    look.fill = old.fill;
                }
            }
            if far(old.angle, look.angle, 0.1) || swings(&["angle"]) {
                self.cues.push(cue(w, id, &["angle"], Change::PropAngle(i, look.angle)));
            } else {
                look.angle = old.angle;
            }
            if old.tint != look.tint {
                self.cues.push(cue(w, id, &["color"], Change::PropTint(i, look.tint)));
            }
            if old.plays != look.plays {
                self.cues.extend(play_cue(w, i, id));
            }
            if fx_moved(&old.fx, &look.fx) {
                self.cues.push(cue(w, id, &[], Change::PropFx(i, look.fx)));
            } else {
                look.fx = old.fx;
            }
            self.entries[i].look = look;
        }
        self.entries.extend(new);
        for who in 0..3 {
            let (Some(mut new), Some(id)) = (w.seat(who), w.cast[who]) else { continue };
            new.fx = w.sprite_fx(id, input);
            if let Some(old) = self.seats[who].as_ref().filter(|_| fine) {
                for i in 0..2 {
                    if !far(old.pos[i], new.pos[i], 0.3) {
                        new.pos[i] = old.pos[i];
                    }
                }
                if !far(old.alpha, new.alpha, 0.006) && new.alpha != 0.0 {
                    new.alpha = old.alpha;
                }
            }
            if let Some(old) = self.seats[who].as_ref().filter(|old| !fx_moved(&old.fx, &new.fx)) {
                new.fx = old.fx;
            }
            let Some(mut old) = self.seats[who].replace(new.clone()) else { continue };
            if night {
                if let Some(from) = w.tween_of(id, &["alpha"]).map(|t| t.from as f32).filter(|f| (f - old.alpha).abs() > 0.004 && w.night_shows(id)) {
                    self.cues.push(cue(w, id, &[], Change::CharAlpha(who, from.clamp(0.0, 1.0))));
                    old.alpha = from;
                }
                if let Some(from) = w.tween_of(id, &["color"]).and_then(|t| rgb_of(&Num(t.from))).filter(|f| *f != old.tint) {
                    self.cues.push(cue(w, id, &[], Change::CharTint(who, from)));
                    old.tint = from;
                }
            }
            for (axis, f) in [(Aim::X, "x"), (Aim::Y, "y")] {
                let i = usize::from(axis == Aim::Y);
                if old.pos[i] != new.pos[i] || w.tween_of(id, &[f]).is_some_and(|t| t.repeat != Repeat::Once) {
                    self.cues.push(cue(w, id, &[f], Change::Move(who, axis, new.pos[i])));
                }
            }
            if old.alpha != new.alpha {
                self.cues.push(cue(w, id, &["alpha"], Change::CharAlpha(who, new.alpha)));
            }
            if old.tint != new.tint {
                self.cues.push(cue(w, id, &["color"], Change::CharTint(who, new.tint)));
            }
            if old.fx != new.fx {
                self.cues.push(cue(w, id, &[], Change::CharFx(who, new.fx)));
            }
            if old.scroll != new.scroll {
                self.cues.push(cue(w, id, &[], Change::Scroll(who, new.scroll)));
            }
            if old.scale != new.scale && self.born[who] > 0.0 {
                self.cues.push(cue(w, id, &[], Change::CharScale(who, new.scale / self.born[who])));
            }
        }
        let hud = w.hud_id();
        let shown = if matches!(w.field(hud, "visible"), Value::Bool(false)) { 0.0 } else { w.field(hud, "alpha").num().unwrap_or(1.0).clamp(0.0, 1.0) as f32 };
        if shown != self.hud {
            self.cues.push(cue(w, hud, &["alpha"], Change::Hud(shown)));
            self.hud = shown;
        }
        if let Value::Obj(game) = w.field(w.play, "camGame") {
            // O mundo some no preto; não há meio-termo.
            let on = !matches!(w.field(game, "visible"), Value::Bool(false)) && w.field(game, "alpha").num().unwrap_or(1.0) > 0.5;
            if on != self.game {
                self.cues.push(cue(w, game, &["alpha"], Change::Fade { screen: false, color: [0; 3], clears: on }));
                self.game = on;
            }
        }
        let zoom = w.field(w.play, "defaultCamZoom").num().unwrap_or(1.0).clamp(0.05, 10.0) as f32;
        if zoom != self.zoom {
            self.cues.push(cue(w, w.play, &["defaultCamZoom"], Change::Zoom(zoom)));
            // A cena leva a câmera ao zoom novo sozinha: só o que os scripts puseram a mais continua a mais.
            if let Value::Obj(g) = w.field(w.play, "camGame") {
                let now = w.field(g, "zoom").num().unwrap_or(1.0);
                // No NightmareVision, quem escreve o zoom da câmera escreve o valor final.
                if !night || (now - f64::from(self.zoom)).abs() < 0.001 {
                    w.put(g, "zoom", now + f64::from(zoom - self.zoom));
                }
            }
            self.zoom = zoom;
        }
        self.settle_hud(w, &cue);
        self.settle_camera(w, &cue);
        if let (Value::Obj(g), Some(at)) = (w.field(w.play, "camGame"), input.stage.first_look) {
            let held = w.field(g, "followLerp").num() == Some(0.0);
            if held != self.held {
                // Uma câmera mais estreita mostra o mesmo canto do mundo.
                let wide = w.field(g, "width").num().filter(|v| *v > 1.0).unwrap_or(SCREEN[0]);
                let point = [at[0] + ((wide - SCREEN[0]) / 2.0) as f32, at[1]];
                self.cues.push(cue(w, w.play, &[], Change::Camera(held.then_some(point))));
                self.held = held;
            }
        }
        for (who, ids) in &self.crowds {
            let by = w.cast[*who].map_or([0.0; 2], |lead| w.crowd(ids, lead));
            if (0..2).any(|i| (by[i] - self.drift[*who][i]).abs() > 0.5) {
                self.cues.push(cue(w, w.play, &[], Change::Crowd(*who, by)));
                self.drift[*who] = by;
            }
        }
        let fx = w.screen_effects(input);
        for (cover, f) in Cover::ALL.into_iter().flat_map(|c| ScreenFx::ALL.map(|f| (c, f))) {
            let (c, i) = (cover as usize, f as usize);
            let ((k, pace), old) = (fx[c][i], self.fx[c][i]);
            if (k - old.0).abs() > 0.004 || (k == 0.0) != (old.0 == 0.0) {
                self.cues.push(cue(w, w.play, &[], Change::Screen(cover, f, k)));
                self.fx[c][i].0 = k;
            }
            if k > 0.0 && pace_moved(&old.1, &pace) {
                self.cues.push(cue(w, w.play, &[], Change::ScreenPace(cover, f, Box::new(pace))));
                self.fx[c][i].1 = pace;
            }
        }
        self.cues.append(&mut w.faded);
        for (id, act) in std::mem::take(&mut w.acts) {
            if let Some(who) = w.seat_of(id) {
                self.cues.push(cue(w, id, &[], Change::Act(who, act)));
            }
        }
        w.free().floor = None;
        w.tweens.clear();
    }

    /// As peças do HUD.
    fn settle_hud(&mut self, w: &mut World, cue: &dyn Fn(&World, usize, &[&str], Change) -> Cue) {
        for (i, part) in HudPart::ALL.into_iter().enumerate() {
            let id = w.free().hud[i];
            let (pos, size, alpha) = w.hud_part(id);
            let old = self.hud_parts[i];
            let near = |a: [f32; 2], b: [f32; 2], least: f32| (0..2).all(|k| (a[k] - b[k]).abs() <= least);
            if (old.2 - alpha).abs() > 0.004 {
                self.cues.push(cue(w, id, &["alpha"], Change::HudAlpha(part, alpha)));
                self.hud_parts[i].2 = alpha;
            }
            let home = self.hud_home[i];
            // Os ícones andam com a vida: só a altura deles é do script.
            let icon = matches!(part, HudPart::Player | HudPart::Opponent);
            let shift = [if icon { 0.0 } else { pos[0] - home.0[0] }, pos[1] - home.0[1]];
            if !near(old.0, shift, 0.3) {
                self.cues.push(cue(w, id, &["x", "y"], Change::HudMove(part, shift)));
                self.hud_parts[i].0 = shift;
            }
            let size = std::array::from_fn(|k| size[k] / home.1[k].abs().max(0.001));
            if !near(old.1, size, 0.01) {
                self.cues.push(cue(w, id, &["scale"], Change::HudSize(part, size)));
                self.hud_parts[i].1 = size;
            }
        }
        for (who, part) in [(PLAYER, HudPart::Player), (OPPONENT, HudPart::Opponent)] {
            let id = w.free().hud[part as usize];
            let Some(icon) = w.field(id, "curCharacter").text().map(|t| t.to_string()) else { continue };
            // O primeiro é o do personagem, que a cena já pôs.
            if self.icons[who].replace(icon.clone()).is_some_and(|old| old != icon) {
                self.cues.push(cue(w, id, &[], Change::Icon(who, icon)));
            }
        }
        let names = w.free().names.clone();
        let flip = !names.flip.is_empty() && w.field(w.play, &names.flip).truth();
        if flip != self.flip {
            self.cues.push(cue(w, w.play, &[], Change::HudFlip(flip)));
            self.flip = flip;
        }
        if let Value::List(l) = w.field(w.play, &names.colors) {
            let pair: Vec<[u8; 3]> = l.borrow().iter().filter_map(rgb_of).collect();
            if let [a, b, ..] = pair[..]
                && self.bar_colors != Some([a, b])
            {
                self.cues.push(cue(w, w.play, &[], Change::BarColors([a, b])));
                self.bar_colors = Some([a, b]);
            }
        }
    }

    /// `camGame.zoom` e `camGame.targetOffset`: a câmera do jogo volta sozinha ao zoom do cenário, e o que os scripts lhe dão é a
    /// diferença.
    fn settle_camera(&mut self, w: &mut World, cue: &dyn Fn(&World, usize, &[&str], Change) -> Cue) {
        let Value::Obj(game) = w.field(w.play, "camGame") else { return };
        let base = f64::from(self.zoom.max(0.05));
        let by = (w.field(game, "zoom").num().unwrap_or(base) / base).clamp(0.2, 5.0) as f32;
        let tween = w.tween_of(game, &["zoom"]).map(|t| f64::from(t.delay + t.seconds) * 1000.0);
        if let Some(ms) = tween {
            w.free().zoomed_until = w.time() + ms;
        }
        let back = by == 1.0 && self.zoom_by != 1.0;
        if (by - self.zoom_by).abs() > 0.006 || back || tween.is_some() {
            self.cues.push(cue(w, game, &["zoom"], Change::ZoomBy(by)));
            self.zoom_by = by;
        }
        if let Value::Obj(p) = w.field(game, "targetOffset") {
            let look = [w.number(p, "x") as f32, w.number(p, "y") as f32];
            if (0..2).any(|i| (look[i] - self.look_by[i]).abs() > 0.3) {
                self.cues.push(cue(w, p, &["x", "y"], Change::LookBy(look)));
                self.look_by = look;
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------ a música

fn size_of(art: &dyn Art, d: &CharacterData) -> [f64; 2] {
    let first = d.image.split(',').next().unwrap_or_default();
    let idle = d.animations.iter().find(|a| a.anim == "idle").map(|a| a.name.as_str());
    art.sheet(first, idle).or_else(|| art.sheet(first, None)).unwrap_or([300.0, 400.0]).map(f64::from)
}

impl World<'_> {
    /// Um personagem de uma strumline no lugar dele. `extra`: sem lugar na cena, vira um sprite com as animações.
    fn actor(&mut self, input: &Input, id: &str, (line, nth): (usize, usize), spot: usize) -> usize {
        let d = (input.character)(id);
        let slots = input.stage.slots.unwrap_or_default();
        let s = input.stage;
        let (home, slot) = match spot {
            PLAYER => (s.boyfriend, slots.boyfriend),
            OPPONENT => (s.opponent, slots.opponent),
            _ => (s.girlfriend, slots.girlfriend),
        };
        let o = self.sprite(f64::from(home[0]) + SPACING * nth as f64, f64::from(home[1]));
        let data = d.unwrap_or_else(|| CharacterData::generic(id));
        let scale = f64::from(data.scale * slot.scale);
        self.reset_size(o, size_of(self.art, &data));
        self.put_pair(o, "scale", [scale; 2]);
        self.put_pair(o, "scrollFactor", slot.scroll.map(f64::from));
        self.put(o, "alpha", f64::from(slot.alpha));
        let focus = self.point(0.0, 0.0);
        let f = &mut self.objs[o].fields;
        f.insert("curCharacter".into(), text(id));
        f.insert("cameraOffset".into(), focus);
        f.insert("idleSuffix".into(), text(""));
        f.insert("icon".into(), text(&data.healthicon));
        f.insert("singAnims".into(), list(["singLEFT", "singDOWN", "singUP", "singRIGHT"].map(text).to_vec()));
        let [r, g, b] = data.healthbar_colors.map(f64::from);
        f.insert("@color".into(), Num(r * 65536.0 + g * 256.0 + b));
        f.insert("antialiasing".into(), Value::Bool(!data.no_antialiasing));
        if let Some(s) = self.sprite_mut(o) {
            s.character = Some((id.to_owned(), true, false));
            s.anims = data.animations.iter().map(|a| (Rc::from(a.anim.as_str()), SetupAnim { prefix: a.name.clone(), fps: a.fps, looped: a.looped, indices: a.indices.clone() })).collect();
            (s.playing, s.image) = (Some("idle".into()), data.image.clone());
        }
        let player = input.chart.codename.as_ref().and_then(|c| c.lines.get(line)).is_some_and(|l| l.player);
        self.objs[o].fields.insert("isPlayer".into(), Value::Bool(player));
        self.objs[o].fields.insert("@flip".into(), Value::Bool(data.flip_x != player));
        let conductor = Conductor::new(input.chart);
        let size = size_of(self.art, &data);
        let extra = Extra {
            eye: std::array::from_fn(|i| f64::from(data.camera_position[i] + data.position[i]) + size[i] * f64::from(data.scale) / 2.0),
            global: data.position,
            // Já vêm multiplicados pela escala do personagem; a camada multiplica pela dela.
            offsets: data.animations.iter().map(|a| (a.anim.clone(), a.offsets.map(|v| v / data.scale.max(0.01)))).collect(),
            atlas: data.render == RenderKind::AnimateAtlas,
            hold_ms: conductor.crochet_at(0.0) / 4.0 * 1.1 * f64::from(data.sing_duration),
            rest_at: 0.0,
            worn: 0,
        };
        self.free().extras.insert(o, extra);
        if self.is_night() {
            for (f, i) in [("x", 0), ("y", 1)] {
                let at = self.number(o, f) + f64::from(data.position[i]);
                self.put(o, f, at);
            }
            if let Some(e) = self.free().extras.get_mut(&o) {
                e.eye = data.camera_position.map(f64::from);
            }
        }
        o
    }

    /// Quanto o meio dos pontos de câmera de quem está à vista em `ids` (transparente também conta) está longe do de `lead`.
    fn crowd(&self, ids: &[usize], lead: usize) -> [f32; 2] {
        let eye = |id: usize| -> [f64; 2] {
            let e = self.loose.as_ref().and_then(|l| l.extras.get(&id)).map_or([0.0; 2], |e| e.eye);
            [self.number(id, "x") + e[0], self.number(id, "y") + e[1]]
        };
        let (mut sum, mut n) = ([0.0; 2], 0.0);
        for id in ids.iter().filter(|id| !matches!(self.field(**id, "visible"), Value::Bool(false))) {
            let e = eye(*id);
            (sum, n) = ([sum[0] + e[0], sum[1] + e[1]], n + 1.0);
        }
        let own = eye(lead);
        if n == 0.0 { [0.0; 2] } else { std::array::from_fn(|i| (sum[i] / n - own[i]) as f32) }
    }

    /// `o` deixa de ser um boneco da cena (ou nunca foi) e passa a ser desenhado como sprite.
    fn as_sprite(&mut self, o: usize) {
        let flip = self.field(o, "@flip");
        self.objs[o].fields.insert("flipX".into(), flip);
        if let Some(s) = self.sprite_mut(o) {
            (s.character, s.sheet) = (None, true);
        }
    }

    /// Objetos que os scripts da Codename esperam encontrar.
    fn furnish(&mut self, input: &Input, lines: &[Strumline]) -> Vec<Vec<usize>> {
        let song = input.chart.codename.as_ref().map(|c| c.folder.clone()).unwrap_or_default();
        let clock = Conductor::new(input.chart);
        let changes = input.chart.bpm_changes.iter().flat_map(|c| [Num(c.time_ms), Num(c.step), Num(c.bpm)]).collect();
        // Cenário e personagens, na ordem do XML.
        let mut order: Vec<(i32, usize)> = Vec::new();
        for l in &input.stage.layers {
            let id = self.sprite(f64::from(l.x), f64::from(l.y));
            if let Some(crate::stage::LayerFallback::Solid { w, h, color }) = l.fallback {
                self.reset_size(id, [f64::from(w), f64::from(h)]);
                if let Some(s) = self.sprite_mut(id) {
                    s.solid = Some(color);
                }
            } else {
                self.set_graphic(id, &l.image, !l.animations.is_empty());
            }
            self.put_pair(id, "scale", l.scale.map(f64::from));
            if !l.motion.from_center {
                self.update_hitbox(id);
            }
            self.put_pair(id, "scrollFactor", l.scroll.map(f64::from));
            for (f, v) in [("alpha", l.alpha), ("angle", l.angle), ("@dance", l.dance_every)] {
                self.put(id, f, f64::from(v));
            }
            let f = &mut self.objs[id].fields;
            f.insert("flipX".into(), Value::Bool(l.flip_x));
            f.insert("flipY".into(), Value::Bool(l.flip_y));
            f.insert("antialiasing".into(), Value::Bool(!l.pixel));
            if l.color != [255; 3] {
                let [r, g, b] = l.color.map(f64::from);
                f.insert("color".into(), Num(r * 65536.0 + g * 256.0 + b));
            }
            if let Some(s) = self.sprite_mut(id) {
                s.anims = l.animations.iter().map(|a| (Rc::from(a.name.as_str()), SetupAnim { prefix: a.prefix.clone(), fps: a.frame_rate.unwrap_or(24.0), looped: a.looped, indices: a.frame_indices.clone() })).collect();
                s.playing = l.animations.first().map(|a| Rc::from(a.name.as_str()));
            }
            if !l.name.is_empty() {
                self.free().sprites.insert(l.name.clone(), id);
            }
            order.push((l.z, id));
        }
        let slots = input.stage.slots.unwrap_or_default();
        let mut cast = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            let z = [slots.boyfriend.z, slots.opponent.z, slots.girlfriend.z][l.spot.min(2)];
            let ids: Vec<usize> = l.characters.iter().take(16).enumerate().map(|(n, c)| self.actor(input, c, (i, n), l.spot)).collect();
            order.extend(ids.iter().map(|id| (z, *id)));
            cast.push(ids);
        }
        order.sort_by_key(|o| o.0);
        for (_, id) in order {
            self.enter(None, Some(&Value::Obj(id)));
        }

        let members = Value::List(self.free().members.clone());
        // Strumlines: um grupo de quatro receptoras com quem está nela.
        let mut groups = Vec::new();
        for (l, ids) in lines.iter().zip(&cast) {
            let strums: Vec<Value> = (0..4).map(|_| Value::Obj(self.sprite(0.0, 0.0))).collect();
            let who = list(ids.iter().map(|i| Value::Obj(*i)).collect());
            let cpu = Value::Bool(!l.player);
            let g = self.object(Kind::Group(Rc::new(RefCell::new(strums))), vec![("characters", who), ("cpu", cpu.clone()), ("opponentSide", cpu), ("strumScale", Num(1.0))]);
            groups.push(Value::Obj(g));
        }
        let find = |p: bool| lines.iter().position(|l| l.player == p && l.seat != EXTRA).and_then(|i| groups.get(i).cloned()).unwrap_or(Null);
        let (player, cpu) = (find(true), find(false));
        let all = Value::Obj(self.object(Kind::Group(Rc::new(RefCell::new(groups))), Vec::new()));
        let first = |i: usize| lines.iter().position(|l| l.seat == i).and_then(|k| cast[k].first()).map_or(Null, |id| Value::Obj(*id));
        let (bf, dad, gf) = (first(PLAYER), first(OPPONENT), first(GIRLFRIEND));
        let hud = self.hud_id();
        if let Some(o) = self.objs.get_mut(hud) {
            o.fields.insert("alpha".into(), Num(1.0));
            o.fields.insert("zoom".into(), Num(1.0));
        }
        let game = self.field(self.play, "camGame");
        if let Value::Obj(g) = game {
            self.objs[g].fields.insert("alpha".into(), Num(1.0));
        }
        let signal = self.plain(vec![("@signal", Null)]);
        let closed = self.plain(vec![("@signal", Null), ("@closed", Null)]);
        let stage = self.plain(vec![("@stage", Null)]);
        let of = |w: &Self, who: &Value, k: &str| if let Value::Obj(o) = who { w.field(*o, k) } else { Null };
        let face = |w: &Self, who: &Value| of(w, who, "icon");
        let icons = [face(self, &bf), face(self, &dad)];
        let colors = [of(self, &bf, "@color"), of(self, &dad, "@color")];
        let hud_parts = self.furnish_hud(input, &icons, colors);
        let inst = self.plain(vec![("volume", Num(1.0)), ("amplitude", Num(LOUDNESS))]);
        let screen = Value::Obj(hud);
        let controls = Value::Obj(self.object(Kind::Controls, Vec::new()));
        let zoom = Num(f64::from(input.stage.default_zoom));
        let fields = vec![
            ("@bpm", Num(clock.bpm_at(0.0))),
            ("@clock", list(changes)),
            ("members", members),
            ("strumLines", all),
            ("player", player.clone()),
            ("playerStrums", player),
            ("cpu", cpu.clone()),
            ("cpuStrums", cpu),
            ("boyfriend", bf.clone()),
            ("bf", bf),
            ("dad", dad),
            ("gf", gf),
            ("camera", game),
            ("camHUD", screen),
            ("stage", stage),
            ("defaultCamZoom", zoom),
            ("curSong", text(&song)),
            ("curStage", text(input.stage_name)),
            ("curStep", Num(0.0)),
            ("curBeat", Num(0.0)),
            ("curMeasure", Num(0.0)),
            ("curBeatFloat", Num(0.0)),
            ("curStepFloat", Num(0.0)),
            ("health", Num(1.0)),
            ("accuracy", Num(1.0)),
            ("misses", Num(0.0)),
            ("songScore", Num(0.0)),
            ("downscroll", Value::Bool(false)),
            ("canDie", Value::Bool(true)),
            ("game", Value::Obj(self.play)),
            ("controls", controls),
            ("camZooming", Value::Bool(true)),
            ("combo", Num(0.0)),
            ("introLength", Num(5.0)),
            ("scrollSpeed", Num(input.chart.speed)),
            ("inst", inst.clone()),
            ("vocals", inst),
            ("curCameraTarget", Num(0.0)),
            ("subStateClosed", closed),
        ];
        for (k, v) in fields {
            self.objs[self.play].fields.insert(k.into(), v);
        }
        self.objs[self.play].fields.extend(hud_parts.into_iter().map(|(k, v)| (Rc::from(k.as_str()), v)));
        if let Value::Obj(g) = self.field(self.play, "camGame") {
            self.put(g, "zoom", f64::from(input.stage.default_zoom));
            for f in ["targetOffset", "scroll"] {
                let p = self.point(0.0, 0.0);
                self.objs[g].fields.insert(f.into(), p);
            }
        }
        // `FlxG` e companhia.
        let data = self.plain(Vec::new());
        let save = self.plain(vec![("data", data)]);
        let signals = self.plain(vec![("postUpdate", signal.clone()), ("preUpdate", signal.clone()), ("gameResized", signal.clone()), ("postDraw", signal)]);
        let shaded = self.plain(Vec::new());
        let cameras = self.plain(Vec::new());
        let quiet = self.plain(Vec::new());
        let keys = self.plain(vec![("justPressed", quiet.clone()), ("pressed", quiet.clone()), ("justReleased", quiet), ("@keys", Null)]);
        if let Some(Value::Obj(g)) = self.globals.get("FlxG").cloned() {
            for (k, v) in [("save", save), ("signals", signals), ("game", shaded), ("cameras", cameras), ("keys", keys)] {
                self.objs[g].fields.insert(k.into(), v);
            }
        }
        let table = |w: &mut Self, l: &[(&str, f64)]| w.plain(l.iter().map(|(k, v)| (*k, Num(*v))).collect());
        let color = |rgb: u32| f64::from(rgb | 0xFF00_0000);
        let colors = [("BLACK", color(0)), ("WHITE", color(0xFF_FFFF)), ("RED", color(0xFF_0000)), ("GREEN", color(0x00_8000)), ("LIME", color(0x00_FF00)), ("BLUE", color(0x00_00FF)), ("YELLOW", color(0xFF_FF00)), ("PURPLE", color(0x80_0080)), ("ORANGE", color(0xFF_A500)), ("CYAN", color(0x00_FFFF)), ("GRAY", color(0x80_8080)), ("PINK", color(0xFF_C0CB)), ("TRANSPARENT", 0.0)];
        let colors = table(self, &colors);
        let tweens = table(self, &[("PERSIST", 1.0), ("LOOPING", 2.0), ("PINGPONG", 4.0), ("ONESHOT", 8.0), ("BACKWARD", 16.0)]);
        let axes = table(self, &[("X", 1.0), ("Y", 16.0), ("XY", 17.0)]);
        let blends: Vec<(&str, Value)> = ["ADD", "MULTIPLY", "SCREEN", "OVERLAY", "SUBTRACT", "NORMAL", "DARKEN", "LIGHTEN"].map(|b| (b, text(&b.to_lowercase()))).to_vec();
        let blends = self.plain(blends);
        self.globals.extend([("FlxColor", colors), ("FlxTween", tweens), ("FlxAxes", axes), ("BlendMode", blends)]);
        // Na Codename o relógio é a própria classe: `Conductor.songPosition`.
        let clock = self.field(self.play, "conductorInUse");
        if let Value::Obj(c) = clock {
            self.objs[c].fields.insert("instance".into(), clock.clone());
            self.globals.insert("Conductor", clock);
        }
        cast
    }

    /// As peças do HUD, com os nomes da Codename e os do mod. Quando o mod tem as dele, as da Codename existem mas não valem nada,
    /// como lá, onde ele as tirou da cena.
    fn furnish_hud(&mut self, input: &Input, icons: &[Value; 2], colors: [Value; 2]) -> Vec<(String, Value)> {
        let bar = f64::from(crate::render::Layout::default().health_bar_y());
        let left = (SCREEN[0] - 600.0) / 2.0;
        let n = input.hud;
        let ours: [(&str, &str, [f64; 2], [f64; 2]); HudPart::COUNT] = [
            ("healthBar", &n.bar, [left, bar], [600.0, 18.0]),
            ("healthBarBG", &n.frame, [left, bar], [601.0, 19.0]),
            ("iconP1", &n.player, [left + 300.0, bar - 65.0], [150.0; 2]),
            ("iconP2", &n.opponent, [left + 150.0, bar - 65.0], [150.0; 2]),
            ("scoreTxt", "", [left, bar + 40.0], [600.0, 20.0]),
        ];
        let mut out = Vec::new();
        let mut parts = [0; HudPart::COUNT];
        for (i, (native, own, at, size)) in ours.into_iter().enumerate() {
            for name in [native, own].into_iter().filter(|n| !n.is_empty()) {
                let id = self.sprite(at[0], at[1]);
                self.reset_size(id, size);
                self.put(id, "@x", at[0]);
                self.put(id, "@y", at[1]);
                if let Some(icon) = (i == HudPart::Player as usize).then(|| &icons[0]).or((i == HudPart::Opponent as usize).then(|| &icons[1])) {
                    self.objs[id].fields.insert("curCharacter".into(), icon.clone());
                    self.objs[id].fields.insert("icon".into(), icon.clone());
                    self.objs[id].fields.insert("@icon".into(), icon.clone());
                }
                parts[i] = id;
                out.push((name.to_owned(), Value::Obj(id)));
            }
        }
        for (name, x) in [("missesTxt", 0.0), ("accuracyTxt", 200.0)] {
            let id = self.sprite(left + x, bar + 40.0);
            out.push((name.to_owned(), Value::Obj(id)));
        }
        let [player, rival] = colors;
        let known = |n: &str| !n.is_empty();
        if known(&n.colors) {
            out.push((n.colors.clone(), list(vec![rival.clone(), player.clone()])));
        }
        if known(&n.flip) {
            out.push((n.flip.clone(), Value::Bool(false)));
        }
        for (name, v) in [(&n.player_color, player), (&n.opponent_color, rival)] {
            if known(name) {
                out.push((name.clone(), v));
            }
        }
        let l = self.free();
        (l.hud, l.names) = (parts, n.clone());
        out
    }

    /// As opções do mod, com os valores de fábrica que o `new()` do script global lhes dá.
    fn options(&mut self, input: &Input) {
        let Some(src) = &input.global else { return };
        let (class, _) = Class::parse_loose(src);
        let id = self.script(class);
        // Só durante a chamada: as funções dele falam de janelas e menus.
        self.free().scripts.push(id);
        self.call_script(id, "new", Vec::new());
        let l = self.free();
        l.scripts.retain(|s| *s != id);
        let Some(Value::Obj(g)) = self.globals.get("FlxG").cloned() else { return };
        let Value::Obj(save) = self.field(g, "save") else { return };
        let Value::Obj(data) = self.field(save, "data") else { return };
        if !self.free().mechanics {
            let off: Vec<Rc<str>> = self.objs[data].fields.keys().filter(|k| k.to_lowercase().contains("mechanic")).cloned().collect();
            for k in off {
                self.objs[data].fields.insert(k, Value::Bool(false));
            }
        }
    }

    pub(super) fn clock_at(&mut self, ms: f64, clock: &Conductor, info: Option<&CodenameInfo>) {
        let step = clock.step_at(ms.max(0.0));
        let measure = info.map_or(step / 16.0, |i| i.measure_at(step.floor()).0);
        for (k, v) in [("curStep", step.floor()), ("curBeat", (step / 4.0).floor()), ("curMeasure", measure.floor()), ("curStepFloat", step), ("curBeatFloat", step / 4.0)] {
            self.put(self.play, k, v);
        }
        if let Value::Obj(c) = self.field(self.play, "conductorInUse") {
            self.put(c, "songPosition", ms);
            self.put(c, "bpm", clock.bpm_at(ms));
            self.put(c, "crochet", clock.crochet_at(ms));
            self.put(c, "stepCrochet", clock.crochet_at(ms) / 4.0);
        }
    }

    /// Uma nota: os scripts dizem quem canta; sem ninguém a impedir, cantam todos os da linha.
    fn note_hit(&mut self, cast: &[Vec<usize>], line: usize, dir: usize, kind: Option<&str>, player: bool) {
        let Some(who) = cast.get(line) else { return };
        let who = if self.is_night() { self.night_singers(line, who) } else { who.clone() };
        let Value::Obj(lines) = self.field(self.play, "strumLines") else { return };
        let group = if let Kind::Group(m) = &self.objs[lines].kind { m.borrow().get(line).cloned().unwrap_or(Null) } else { Null };
        let kind = kind.map_or(Null, text);
        let note = self.plain(vec![("noteType", kind.clone()), ("strumLine", group), ("isSustainNote", Value::Bool(false)), ("strumID", Num(dir as f64))]);
        let first = who.first().map_or(Null, |i| Value::Obj(*i));
        let all = list(who.iter().map(|i| Value::Obj(*i)).collect());
        let e = self.object(Kind::Plain, vec![("note", note), ("noteType", kind), ("direction", Num(dir as f64)), ("player", Value::Bool(player)), ("character", first), ("characters", all), ("animSuffix", Null), ("rating", text("sick"))]);
        self.free().muted = player;
        if self.is_night() {
            // Com a partida andando, os acertos do jogador chegam dela.
            if !(player && self.free().listening) {
                let note = self.field(e, "note");
                self.tell(if player { "goodNoteHit" } else { "opponentNoteHit" }, &[note]);
            }
            // Quem está preso noutra pose não canta, e o fim dela ainda chega.
            if self.night_stops(if player { "goodNoteHitAnim" } else { "opponentNoteHitAnim" }) {
                self.free().muted = false;
                return;
            }
        } else {
            for f in [if player { "onPlayerHit" } else { "onDadHit" }, "onNoteHit"] {
                self.tell(f, &[Value::Obj(e)]);
            }
        }
        self.free().muted = false;
        let suffix = self.field(e, "animSuffix").text();
        if ["@preventAnim", "@cancel"].iter().any(|k| self.objs[e].fields.contains_key(*k)) {
            return;
        }
        for id in who {
            if let Some(seat) = self.seat_of(id) {
                // Os scripts perguntam em que pose ele está.
                let name = ["singLEFT", "singDOWN", "singUP", "singRIGHT"][dir.min(3)];
                let now = self.time();
                if let Some(s) = self.sprite_mut(id) {
                    s.playing = Some(name.into());
                }
                if let Some(e) = self.free().extras.get_mut(&id) {
                    e.rest_at = now + e.hold_ms;
                }
                if let Some(s) = suffix.as_ref().filter(|s| seat < 2 && ***s != *self.sings[seat]) {
                    self.sings[seat] = s.to_string();
                    self.act(id, Act::SingSuffix(s.to_string()));
                }
            } else if self.seen(id) > 0.0 {
                self.sing(id, dir, suffix.as_deref().unwrap_or_default());
            }
        }
    }

    /// Pergunta ao `onNoteCreation` dos scripts que shader cada tipo de nota da música recebe. Depois da música tocada: o que mais a
    /// função mude já não importa.
    fn note_shaders(&mut self, input: &Input) -> Vec<(String, SpriteFx)> {
        if !input.scripts.iter().any(|(_, s)| s.contains("note.shader")) {
            return Vec::new();
        }
        let kinds: BTreeSet<&str> = input.chart.notes.iter().filter_map(|n| n.kind.as_deref()).collect();
        let mut out = Vec::new();
        for kind in kinds.into_iter().take(64) {
            let note = self.sprite(0.0, 0.0);
            for (k, v) in [("noteType", text(kind)), ("isSustainNote", Value::Bool(false)), ("strumID", Num(0.0))] {
                self.objs[note].fields.insert(k.into(), v);
            }
            let e = self.plain(vec![("note", Value::Obj(note)), ("noteType", text(kind)), ("strumID", Num(0.0))]);
            self.tell("onNoteCreation", &[e]);
            let Value::Obj(s) = self.field(note, "shader") else { continue };
            // A música acabou: o relógio do shader diz quanto andou nela.
            let (t, end) = (self.number(s, "iTime"), self.time() / 1000.0);
            let steady = self.field(s, "@odd").num().is_none() && end > 1.0;
            let known = self.field(s, "@rate").num().is_some();
            let fx = self.sprite_fx(note, input);
            let speed = if steady && !known { fx.pace.speed * (t / end) as f32 } else { fx.pace.speed };
            if fx != SpriteFx::NONE {
                out.push((kind.to_owned(), SpriteFx { pace: FxPace { speed, ..fx.pace }, ..fx }));
            }
        }
        out
    }

    /// Eventos do chart que a própria Codename resolve e a cena não.
    fn native_event(&mut self, e: &crate::chart::SongEvent, clock: &Conductor) {
        let step_s = clock.crochet_at(e.time_ms) / 4000.0;
        let num = |k: &str| e.value.get(k).and_then(serde_json::Value::as_f64);
        let flag = |k: &str| e.value.get(k).and_then(serde_json::Value::as_bool).unwrap_or(false);
        let word = |k: &str| e.value.get(k).and_then(serde_json::Value::as_str);
        let seat = |s: Option<&str>| match s {
            Some("bf") => PLAYER,
            Some("dad") => OPPONENT,
            _ => GIRLFRIEND,
        };
        match e.kind.as_str() {
            "Camera Flash" => {
                let c = num("color").unwrap_or(0.0) as u32;
                let change = Change::Fade { screen: flag("hud"), color: [(c >> 16) as u8, (c >> 8) as u8, c as u8], clears: !flag("out") };
                let seconds = (num("steps").unwrap_or(4.0) * step_s).clamp(0.0, 60.0) as f32;
                self.faded.push(Cue { at_ms: e.time_ms, seconds, ease: Ease::Linear, repeat: Repeat::Once, from: None, change });
            }
            "Alt Animation Toggle" => {
                if let Some(id) = self.cast[seat(word("target"))] {
                    let of = |on: bool| if on { "-alt".to_owned() } else { String::new() };
                    self.act(id, Act::SingSuffix(of(flag("sing"))));
                    self.act(id, Act::IdleSuffix(of(flag("idle"))));
                }
            }
            // A cena toca a pose; aqui só os scripts ficam a saber dela.
            "PlayAnimation" => {
                if let (Some(id), Some(a)) = (self.cast[seat(word("target"))], word("anim")) {
                    self.pose(id, &a.into());
                }
            }
            _ => {}
        }
    }
}

/// O que acontece a seguir na música.
#[derive(Clone, Copy)]
pub(super) enum Next {
    Timer(usize),
    Num(usize),
    Ended(usize),
    Event,
    Step,
    Note,
    /// Só passar por aqui: alguma coisa some neste instante.
    Pause,
    Tick,
}

/// `(tempo, linha, coluna, tipo, do jogador)`.
type Hit<'a> = (f64, usize, usize, Option<&'a str>, bool);

/// Até onde os scripts já ouviram a música.
pub(super) struct Runner<'a> {
    notes: Vec<Hit<'a>>,
    note: usize,
    event: usize,
    step: i64,
    measure: Option<i64>,
    pub(super) now: f64,
    /// O próximo salto dos `update()`. Infinito = ninguém os tem, ou eles passaram do limite.
    tick: f64,
    /// Quando o jogador confirma, numa tela.
    accept: Option<f64>,
    /// Tempo que eles já gastaram e o motivo de terem parado.
    spent: Duration,
    stopped: Option<&'static str>,
    /// Saltos que vão juntos agora, e onde a música começa e acaba para essa conta.
    stride: u32,
    span: [f64; 2],
}

/// Quantos saltos juntar para os quadros caberem no tempo de carga, com `part` da música já percorrida.
fn stride_for(spent: Duration, part: f64) -> u32 {
    let due = FRAME_TIME.mul_f64(if part.is_finite() { part.clamp(0.0, 1.0) } else { 1.0 });
    match spent.saturating_sub(due) {
        over if over <= SLACK => 1,
        over if over <= SLACK * 2 => 2,
        _ => MAX_STRIDE,
    }
}

impl<'a> Runner<'a> {
    pub(super) fn new(w: &World, input: &Input<'a>) -> Self {
        let lines = input.chart.codename.as_ref().map(|c| c.lines.as_slice()).unwrap_or_default();
        let line_of = |side: Side, gf: bool| lines.iter().position(|l| l.seat == if gf { GIRLFRIEND } else if side == Side::Player { PLAYER } else { OPPONENT });
        // Notas: as do playfield e as das linhas sem lugar nele.
        let mut notes: Vec<Hit> = Vec::new();
        for n in &input.chart.notes {
            let gf = n.kind.as_deref() == Some(crate::scene::GF_SING) && n.side == Side::Opponent;
            if let Some(l) = line_of(n.side, gf) {
                notes.push((n.time_ms, l, n.direction.index(), n.kind.as_deref().filter(|_| !gf), n.side == Side::Player));
            }
        }
        for (i, l) in lines.iter().enumerate() {
            notes.extend(l.notes.iter().map(|n| (n.0, i, usize::from(n.1), n.3.as_deref(), false)));
        }
        notes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let now = w.time();
        let tick = if input.frames && w.has_frames() { now + TICK_MS } else { f64::INFINITY };
        Self { notes, note: 0, event: 0, step: 0, measure: None, now, tick, accept: input.screen.and_then(|s| Some(now + s.1?)), spent: Duration::ZERO, stopped: None, stride: 1, span: [now, input.chart.end_ms()] }
    }

    /// Começa em `to`: o que é de antes não toca de novo.
    pub(super) fn skip_to(&mut self, input: &Input, clock: &Conductor, to: f64) {
        self.note = self.notes.partition_point(|n| n.0 < to);
        self.event = input.chart.events.partition_point(|e| e.time_ms < to);
        self.step = clock.step_at(to.max(0.0)).ceil() as i64;
    }

    /// Empate: temporizador, tween, animação, evento, step, nota, quadro.
    pub(super) fn next(&self, w: &World, input: &Input, clock: &Conductor) -> Option<(f64, Next)> {
        let mut next: (f64, Option<Next>) = (f64::INFINITY, None);
        let mut offer = |at: f64, what: Next| {
            if at < next.0 {
                next = (at, Some(what));
            }
        };
        for (i, t) in w.timers.iter().enumerate() {
            offer(t.due, Next::Timer(i));
        }
        if let Some(l) = &w.loose {
            for (i, t) in l.nums.iter().enumerate() {
                offer(t.next, Next::Num(i));
            }
        }
        // No NightmareVision quem tem lugar na cena também avisa quando uma pose acaba.
        let cast = w.cast.iter().flatten().copied().filter(|_| w.is_night());
        for id in w.on_stage().into_iter().map(|s| s.0).chain(cast) {
            // Quase nenhum está no meio de uma animação que acaba: só a esses se pergunta quem espera por ela.
            let Some(at) = w.anim_end(id) else { continue };
            if matches!(w.field(id, "animation"), Value::Obj(a) if matches!(w.field(a, "finishCallback"), Value::Func(_))) {
                offer(at, Next::Ended(id));
            }
        }
        if let Some(e) = input.chart.events.get(self.event) {
            offer(e.time_ms.max(0.0), Next::Event);
        }
        offer(clock.ms_at_step(self.step as f64), Next::Step);
        if let Some(n) = self.notes.get(self.note) {
            offer(n.0, Next::Note);
        }
        if let Some(at) = w.next_vanish() {
            offer(at, Next::Pause);
        }
        offer(self.tick, Next::Tick);
        Some((next.0, next.1?))
    }

    pub(super) fn fire(&mut self, w: &mut World, input: &Input, cast: &[Vec<usize>], clock: &Conductor, at: f64, what: Next) {
        self.now = self.now.max(at);
        let now = self.now;
        w.now = Some(now);
        w.budget = EVENT_BUDGET;
        w.clock_at(now, clock, input.chart.codename.as_ref());
        if w.is_night() {
            // Cada instante tem os dados dele: um sorteio a mais num dos dois mundos, o da carga ou o da partida, não muda os seguintes.
            w.rng = Rng::new(((at * 8.0).round() as i64 as u64 ^ 0x9E37_79B9).wrapping_mul(0xBF58_476D_1CE4_E5B9));
            // Os scripts perguntam em que pose cada um está, e a resposta não pode depender de haver quadros.
            w.settle_poses();
        }
        match what {
            Next::Timer(i) => {
                let t = &mut w.timers[i];
                let (run, id, live) = (t.run.clone(), t.id, t.live);
                t.due += t.every.max(1.0);
                t.left = t.left.map(|n| n - 1);
                if t.left == Some(0) {
                    w.timers.remove(i);
                }
                w.free().live |= live;
                w.call_value(&run, vec![Value::Obj(id)]);
            }
            Next::Num(i) => {
                let t = &mut w.free().nums[i];
                let k = if t.ms > 0.0 { (now - t.start) / t.ms } else { 1.0 };
                let over = !t.ping_pong && k >= 1.0 || t.left == 0;
                // O valor de agora, para onde se vai até a próxima pergunta.
                let ahead = (if t.ms > 0.0 { SAMPLE_MS.min(t.ms) } else { 0.0 }).min(if t.ping_pong { SAMPLE_MS } else { (t.start + t.ms - now).max(0.0) });
                let at = if t.ms > 0.0 { (now + ahead - t.start) / t.ms } else { 1.0 };
                let shape = if t.ping_pong { 1.0 - (at.rem_euclid(2.0) - 1.0).abs() } else { at.min(1.0) };
                let v = t.from + (t.to - t.from) * f64::from(t.ease.apply(shape as f32));
                let run = t.run.clone();
                t.left = t.left.saturating_sub(1);
                t.next = now + ahead.max(1.0);
                let done = if over { Some(w.free().nums.remove(i).done) } else { None };
                w.free().glide = (ahead / 1000.0) as f32;
                w.call_value(&run, vec![Num(v)]);
                if let Some(d) = done {
                    w.call_value(&d, Vec::new());
                }
            }
            Next::Ended(id) => {
                let name = w.sprite_mut(id).and_then(|s| {
                    s.ended = true;
                    s.playing.clone()
                });
                if let Value::Obj(a) = w.field(id, "animation") {
                    let call = w.field(a, "finishCallback");
                    let live = w.field(a, "@live").truth();
                    w.free().live |= live;
                    if w.field(a, "@once").truth() {
                        w.objs[a].fields.insert("finishCallback".into(), Null);
                    }
                    w.call_value(&call, vec![name.map_or(Null, Value::Str)]);
                }
            }
            Next::Event => {
                let Some(e) = input.chart.events.get(self.event) else { return };
                self.event += 1;
                w.native_event(e, clock);
                let name = e.value.get("psych").and_then(serde_json::Value::as_str).unwrap_or(&e.kind);
                if w.is_night() {
                    w.night_event(name, e);
                    return;
                }
                let params: Vec<Value> = e.value.get("params").and_then(serde_json::Value::as_array).into_iter().flatten().map(from_json).collect();
                if name == "HScript Call" {
                    // `[função, argumentos separados por vírgula]`
                    let f = params.first().and_then(Value::text);
                    let given = params.get(1).and_then(Value::text).unwrap_or_else(|| "".into());
                    let args: Vec<Value> = given.split(',').map(|a| text(a.trim())).collect();
                    if let Some(f) = f.filter(|f| !w.free().replaced.contains(&**f)) {
                        let known = w.free().scripts.clone().into_iter().find(|s| w.class_of(*s).is_some_and(|c| c.funcs.contains_key(&*f)));
                        match known {
                            Some(s) => drop(w.call_script(s, &f, args)),
                            None => drop(w.free().missing.insert(format!("{f}()"))),
                        }
                    }
                } else {
                    let inner = w.plain(vec![("name", text(name)), ("time", Num(e.time_ms)), ("params", list(params))]);
                    let outer = w.plain(vec![("event", inner)]);
                    w.tell("onEvent", &[outer]);
                }
            }
            Next::Step => {
                let step = self.step;
                w.tell("stepHit", &[Num(step as f64)]);
                if step % 4 == 0 {
                    w.tell("beatHit", &[Num((step / 4) as f64)]);
                }
                let measure = input.chart.codename.as_ref().map_or(0.0, |c| c.measure_at(step as f64).0).floor() as i64;
                if self.measure != Some(measure) {
                    self.measure = Some(measure);
                    if w.is_night() {
                        w.night_section(measure);
                    }
                    w.tell("measureHit", &[Num(measure as f64)]);
                }
                if w.is_night() {
                    w.night_rest(self.tick.is_infinite());
                } else if step % 4 == 0 {
                    let mut idle: Vec<usize> = w.free().extras.iter().filter(|(_, e)| e.rest_at <= now).map(|e| *e.0).collect();
                    idle.retain(|id| w.seat_of(*id).is_none());
                    for id in idle {
                        let name = format!("idle{}", w.field(id, "idleSuffix").text().unwrap_or_else(|| "".into()));
                        if w.seen(id) > 0.0 && w.sprite_of(id).is_some_and(|s| s.anims.iter().any(|a| *a.0 == *name)) {
                            w.animation_method(id, "play", &[text(&name), Value::Bool(true)]);
                        }
                    }
                }
                self.step += 1;
            }
            Next::Note => {
                let Some(&(_, line, dir, kind, player)) = self.notes.get(self.note) else { return };
                self.note += 1;
                w.note_hit(cast, line, dir, kind, player);
            }
            // Sem ninguém a olhar a cena, é aqui que quem devia sumir some; senão a música não passaria deste instante.
            Next::Pause => w.night_vanish(),
            Next::Tick => {
                if self.accept.is_some_and(|at| now >= at) {
                    self.accept = None;
                    w.pressed = Some(Key::Accept);
                }
                self.tick_frames(w);
                w.pressed = None;
            }
        }
    }

    /// Três quadros de `update()` e `postUpdate()` em todos os scripts, com o relógio parado neste instante.
    fn tick_frames(&mut self, w: &mut World) {
        // Uma tela dura segundos: só uma música precisa de se poupar.
        let part = (self.now - self.span[0]) / (self.span[1] - self.span[0]).max(1.0);
        self.stride = if self.accept.is_none() && !w.free().listening { stride_for(self.spent, part) } else { 1 };
        let step = TICK_MS * f64::from(self.stride);
        self.tick += step;
        let started = Instant::now();
        w.settle_poses();
        // Vida e sons de um quadro dependem da partida: são de [`live`].
        w.free().muted = true;
        for _ in 0..FRAMES_PER_TICK * self.stride {
            w.frame(FRAME_MS / 1000.0, &|_| true);
            w.zoom_back();
        }
        w.free().muted = false;
        // De um salto para o outro só vale a última ordem a cada personagem.
        let mut seen = Vec::new();
        w.acts.reverse();
        w.acts.retain(|a| !seen.contains(&a.0) && { seen.push(a.0); true });
        w.acts.reverse();
        let l = w.free();
        (l.fine, l.glide) = (true, (step / 1000.0) as f32);
        self.spent += started.elapsed();
        if self.spent > FRAME_TIME {
            self.stop_frames("tempo de carga esgotado");
        }
    }

    fn stop_frames(&mut self, why: &'static str) {
        (self.tick, self.stopped) = (f64::INFINITY, Some(why));
    }
}

impl World<'_> {
    fn has_frames(&self) -> bool {
        self.loose.as_ref().is_some_and(|l| l.scripts.iter().any(|s| self.class_of(*s).is_some_and(|c| ["update", "postUpdate"].iter().any(|f| c.funcs.contains_key(*f)))))
    }

    /// Um quadro dos scripts que `wanted` aceita. Quem passa do limite de contas vezes demais é desligado.
    pub(super) fn frame(&mut self, dt: f64, wanted: &dyn Fn(usize) -> bool) {
        let l = self.free();
        let all: Vec<usize> = l.scripts.iter().copied().filter(|s| !l.off.contains(s) && wanted(*s)).collect();
        for f in ["update", "postUpdate"] {
            for s in &all {
                if !self.class_of(*s).is_some_and(|c| c.funcs.contains_key(f)) || self.free().strikes.get(s).is_some_and(|n| *n >= FRAME_STRIKES) {
                    continue;
                }
                let l = self.free();
                // Um quadro que depende da partida: na carga ninguém joga.
                if !l.listening && l.paths.get(s).is_some_and(|p| l.own.iter().any(|o| o.1 == f && o.0 == *p)) {
                    continue;
                }
                self.budget = FRAME_BUDGET;
                let l = self.free();
                // As setas de quem ouve o teclado são da thread: duas fontes brigariam pela mesma coluna.
                let keyed = !l.listening && l.paths.get(s).is_some_and(|p| l.keyed.contains(p));
                let ears = l.listening;
                let before = l.mods.len();
                let objects = self.objs.len();
                self.call_script(*s, f, vec![Num(dt)]);
                if keyed {
                    self.free().mods.truncate(before);
                }
                if keyed || ears {
                    self.note_born(objects);
                }
                if self.budget == 0 {
                    *self.free().strikes.entry(*s).or_default() += 1;
                }
            }
        }
        self.budget = EVENT_BUDGET;
    }

    /// Quem tem lugar na cena e já segurou a pose o bastante volta ao repouso.
    fn settle_poses(&mut self) {
        let now = self.time();
        for id in self.cast.into_iter().flatten() {
            let rested = self.loose.as_ref().and_then(|l| l.extras.get(&id)).is_some_and(|e| e.rest_at <= now);
            if rested && let Some(s) = self.sprite_mut(id).filter(|s| s.playing.as_deref().is_some_and(|p| p.starts_with("sing"))) {
                s.playing = Some("idle".into());
            }
        }
    }

    /// `camGame.zoom` volta 5% por quadro ao zoom do cenário, se nenhum tween o leva e o script não desligou isso.
    fn zoom_back(&mut self) {
        let Value::Obj(game) = self.field(self.play, "camGame") else { return };
        if self.free().zoomed_until > self.time() || self.tween_of(game, &["zoom"]).is_some() || matches!(self.field(self.play, "camZooming"), Value::Bool(false)) {
            return;
        }
        let (Some(home), Some(now)) = (self.field(self.play, "defaultCamZoom").num(), self.field(game, "zoom").num()) else { return };
        let next = now + (home - now) * 0.05;
        self.put(game, "zoom", if (next - home).abs() < 0.002 { home } else { next });
    }
}

fn play_out(w: &mut World, input: &Input, cast: &[Vec<usize>], hand: &mut Stagehand, clock: &Conductor, warnings: &mut Vec<String>) -> Option<f64> {
    let end = input.screen.map_or(input.chart.end_ms() + 4000.0, |s| w.time() + s.0);
    let started = Instant::now();
    let mut run = Runner::new(w, input);
    let mut framed = 0;
    let mut stopped = Some(run.now);
    for _ in 0..MAX_EVENTS {
        // O tempo dos quadros tem o limite dele.
        if started.elapsed() > TIME + run.spent || hand.cues.len() > MAX_CUES {
            stopped = Some(run.now);
            break;
        }
        let Some((at, what)) = run.next(w, input, clock).filter(|n| n.0 <= end) else {
            stopped = None;
            break;
        };
        run.fire(w, input, cast, clock, at, what);
        let before = hand.cues.len();
        let settling = Instant::now();
        hand.settle(w, input);
        if matches!(what, Next::Tick) {
            // Ver o que um quadro mudou custa mais do que ele: conta no tempo dos quadros, e não no do resto da música.
            run.spent += settling.elapsed();
            framed += hand.cues.len() - before;
            if framed > MAX_FRAME_CUES {
                run.stop_frames("mudanças demais");
            }
        }
        stopped = Some(run.now);
    }
    if let Some(why) = run.stopped {
        warnings.push(format!("[codename] WARN música=\"{}\" hook=\"update/postUpdate\" t={:.1}s motivo=\"{why}\" ação=\"os quadros param aí; o resto da música segue\"", input.chart.name, run.now / 1000.0));
    }
    for (s, n) in w.free().strikes.clone().into_iter().filter(|s| s.1 >= FRAME_STRIKES) {
        let name = w.free().paths.get(&s).cloned().unwrap_or_default();
        warnings.push(format!("[codename] WARN música=\"{}\" script=\"{name}\" hook=\"update/postUpdate\" motivo=\"{n} quadros passaram de {FRAME_BUDGET} contas\" ação=desligado", input.chart.name));
    }
    stopped
}

/// O mundo com os scripts lidos e a montagem feita, pronto para ouvir a música.
pub(super) struct Set<'a> {
    pub(super) w: World<'a>,
    pub(super) clock: Conductor,
    pub(super) people: Vec<Vec<usize>>,
    leads: [Option<String>; 3],
    pub(super) start_ms: f64,
}

pub(super) fn assemble<'a>(input: &Input, art: &'a dyn Art) -> Option<Set<'a>> {
    let info = input.chart.codename.as_ref()?;
    let clock = Conductor::new(input.chart);
    let start_ms = -LEAD_BEATS * clock.crochet_at(0.0);
    let cast = Cast { title: input.chart.name.clone(), song: info.folder.clone(), bpm: input.chart.bpm_changes.clone(), ..Cast::default() };
    let mut w = World::new(art, None, input.stage_name, input.stage.default_zoom, &cast);
    let keyed = input.keys.iter().map(|k| k.0.clone()).collect();
    w.loose = Some(Box::new(Loose { replaced: input.replaced.clone(), mechanics: input.mechanics, keyed, own: input.own.to_vec(), listening: input.listening, ..Default::default() }));
    w.now = Some(start_ms);
    if input.night {
        let people = nightmare::people_of(input);
        w.free().night = Some(Box::new(nightmare::Night::of(people)));
    }
    let people = w.furnish(input, &info.lines);
    w.options(input);
    // `importScript` dentro de um script: os textos têm de estar à mão.
    let mut asked: Vec<String> = Vec::new();
    for (_, src) in &input.scripts {
        for (i, _) in src.match_indices("importScript(") {
            let path = src[i..].split(['"', '\'']).nth(1).unwrap_or_default().trim_end_matches(".hx").to_owned();
            if !path.is_empty() && !asked.contains(&path) {
                asked.push(path);
            }
        }
    }
    let imports = asked.into_iter().filter_map(|p| Some((p.clone(), (input.library)(&p)?))).collect();
    w.free().imports = imports;

    // Quem tem lugar na cena: por enquanto o primeiro de cada linha. As poses pedidas ao montar já são dele.
    for (l, ids) in info.lines.iter().zip(&people) {
        if l.seat < 3 {
            w.cast[l.seat] = ids.first().copied();
        }
    }
    if input.night {
        w.night_furnish(input);
    }
    for (path, src) in input.scripts.iter().filter(|(p, _)| !input.replaced.contains(p.trim_end_matches(".hx"))) {
        w.budget = BUDGET;
        w.load(path, src);
    }
    for (name, on) in input.statics {
        // Já declarada por um script: é lá que ela muda.
        let to = w.free().scripts.clone().into_iter().find(|s| w.objs[*s].fields.contains_key(name.as_str())).unwrap_or(w.play);
        w.objs[to].fields.insert(name.as_str().into(), Value::Bool(*on));
    }
    w.budget = BUDGET;
    if input.night {
        for f in ["onLoad", "create", "onAddSpriteGroups"] {
            w.tell(f, &[]);
        }
    } else {
        w.tell("create", &[]);
    }
    // O mod monta as cores da barra antes dos scripts da música: com o jogador já à esquerda, elas nascem trocadas.
    if w.field(w.play, &input.hud.flip).truth() && let Value::List(l) = w.field(w.play, &input.hud.colors) {
        l.borrow_mut().reverse();
    }
    w.tell("postCreate", &[]);
    if w.free().opened {
        for f in std::mem::take(&mut w.free().closers) {
            w.ask(&f, Vec::new());
        }
    }
    // As barras que uma mecânica da engine já desenha.
    for name in input.replaced {
        let owner = w.free().scripts.clone().into_iter().find_map(|s| if let Value::Obj(o) = w.field(s, name) { Some(o) } else { None });
        if let Some(o) = owner.filter(|o| w.objs[*o].fields.contains_key("@bar")) {
            w.objs[o].fields.insert("exists".into(), Value::Bool(false));
        }
    }
    // O primeiro nasce apagado e há outro à vista na mesma linha: é o outro que o jogo põe no lugar.
    let mut leads: [Option<String>; 3] = Default::default();
    for (l, ids) in info.lines.iter().zip(&people).filter(|(l, _)| l.seat < 3) {
        let seen = |w: &World, id: usize| w.seat_of(id).and_then(|s| w.seat(s)).map_or_else(|| w.seen(id), |s| s.alpha) > 0.0;
        if ids.first().is_some_and(|f| !seen(&w, *f))
            && let Some(k) = ids.iter().position(|id| seen(&w, *id))
        {
            w.cast[l.seat] = Some(ids[k]);
            leads[l.seat] = l.characters.get(k).cloned();
        }
    }
    Some(Set { w, clock, people, leads, start_ms })
}

/// O começo da música: no NightmareVision, a contagem antes dela, e ela só no zero. `seen` olha a cena depois de cada chamada.
pub(super) fn open_song(w: &mut World, input: &Input, clock: &Conductor, start_ms: f64, seen: &mut dyn FnMut(&mut World)) {
    if input.night {
        for tick in 0..=4 {
            let at = f64::from(tick - 4) * clock.crochet_at(0.0);
            w.now = Some(at.max(start_ms + 1.0));
            w.budget = EVENT_BUDGET;
            w.tell("onCountdownTick", &[Num(f64::from(tick))]);
            seen(w);
        }
        w.now = Some(0.0);
    }
    w.tell("onSongStart", &[]);
    seen(w);
}

/// Percorre a música e devolve o cenário inteiro: as camadas do XML e o que os scripts põem, tiram e mudam.
pub fn run(input: &Input, art: &dyn Art) -> Option<Output> {
    let Set { mut w, clock, people, leads, start_ms } = assemble(input, art)?;
    let montage = w.objs.len();
    let mut warnings = Vec::new();
    w.free_extras(input, &people, &mut warnings);
    let montaged: Vec<usize> = w.on_stage().iter().map(|s| s.0).collect();
    let adjusts: HashMap<usize, ColorAdjust> = montaged.into_iter().filter_map(|id| Some((id, w.adjust_of(id)?))).collect();
    let on_camera = w.free().shaders.clone();
    let filter = on_camera.into_iter().filter(|s| w.field(s.0, "@shader").text().is_some_and(|n| n.eq_ignore_ascii_case("adjustColor"))).collect::<Vec<_>>();
    let filter = filter.iter().find_map(|s| {
        let has = |l: Lens| filter.contains(&(s.0, l));
        let cover = if has(Lens::All) || has(Lens::Game) && has(Lens::Hud) { Cover::All } else if has(Lens::Hud) { Cover::Hud } else { Cover::World };
        Some((w.adjust_with(s.0)?, cover))
    });
    let seat_adjust = std::array::from_fn(|who| w.cast[who].and_then(|id| w.adjust_of(id)));
    let mut hand = Stagehand::before(&mut w, input, &people);
    hand.settle(&mut w, input);
    open_song(&mut w, input, &clock, start_ms, &mut |w| hand.settle(w, input));
    let stopped = play_out(&mut w, input, &people, &mut hand, &clock, &mut warnings);
    let live = input.scripts.iter().any(|(p, t)| (super::live::wants(t) || input.keys.iter().any(|k| k.0 == *p)) && !input.replaced.contains(p) && !input.still.contains(p));

    let note_fx = w.note_shaders(input);
    let video = w.objs.iter().find_map(|o| if matches!(o.kind, Kind::Video) { o.fields.get("source")?.text() } else { None }).map(|v| v.to_string());
    let l = w.loose.take()?;
    if let Some(ms) = stopped {
        warnings.push(format!("[codename] WARN música=\"{}\": os scripts são pesados demais para montar a música inteira; o cenário para de mudar em {:.0} s", input.chart.name, ms / 1000.0));
    }
    let join = |s: &BTreeSet<String>| s.iter().take(12).cloned().collect::<Vec<_>>().join(", ");
    if !l.unknown_shaders.is_empty() {
        warnings.push(format!("[shader] WARN música=\"{}\" shaders=\"{}\" ação=\"sem o efeito\"", input.chart.name, join(&l.unknown_shaders)));
    }
    let mut near: Vec<String> = l.known_shaders.iter().map(|(n, gap)| format!("{n}: {gap}")).collect();
    near.extend(l.hud_only.iter().map(|n| format!("{n}: no mod só o HUD, aqui também o cenário logo atrás das peças")));
    if !near.is_empty() {
        warnings.push(format!("[shader] música=\"{}\" aproximados=\"{}\"", input.chart.name, near.join("; ")));
    }
    if !l.lone_shaders.is_empty() {
        warnings.push(format!("[shader] WARN música=\"{}\" shaders de um sprite só=\"{}\" ação=\"o sprite aparece sem o efeito\"", input.chart.name, join(&l.lone_shaders)));
    }
    if let Some(n) = &l.night {
        warnings.extend(nightmare::report(n, &input.chart.name, input.stage_name));
    }
    if !l.missing.is_empty() {
        warnings.push(format!("[codename] WARN música=\"{}\" sem_suporte=\"{}\" ação=\"ignorado\"", input.chart.name, join(&l.missing)));
    }
    if !l.lost.is_empty() {
        warnings.push(format!("[codename] WARN música=\"{}\" trechos que não se leem: {}", input.chart.name, l.lost.join("; ")));
    }

    // Altura de cada um pela fila de desenho.
    let mut rank: HashMap<usize, i32> = HashMap::new();
    let mut inner = 0;
    for (i, id) in l.order.iter().enumerate() {
        rank.insert(*id, i as i32 + inner);
        if let Kind::Group(m) = &w.objs[*id].kind {
            for v in m.borrow().iter() {
                // Um que só aparece no meio da música continua no lugar dele dentro do grupo.
                inner += i32::from(input.night);
                if let Value::Obj(o) = v {
                    rank.insert(*o, i as i32 + inner);
                }
            }
        }
    }
    let whole = std::array::from_fn(|who| w.cast[who].and_then(|id| rank.get(&id).copied()).unwrap_or(0));
    let mut cues = hand.cues;
    // O que muda na montagem já vale antes do primeiro quadro.
    for c in cues.iter_mut().filter(|c| c.at_ms <= start_ms + 1.0 && c.seconds == 0.0) {
        c.at_ms = BEFORE_MS;
    }
    // Um cenário que nasce aceso não precisa de uma mudança para aparecer.
    let mut entries = hand.entries;
    let mut kept: Vec<Cue> = Vec::with_capacity(cues.len());
    for c in cues {
        match &c.change {
            Change::PropAlpha(i, a) if c.at_ms == BEFORE_MS && entries[*i].prop.alpha == 0.0 && *a > 0.0 => entries[*i].prop.alpha = *a,
            Change::PropPlay(..) if c.at_ms == BEFORE_MS => {}
            _ => kept.push(c),
        }
    }
    kept.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
    // O que um gancho do teclado cria aparece pela thread que o ouve ([`live`]), e não duas vezes.
    let ours = |id: usize| !l.born.iter().any(|b| (b.0..b.1).contains(&id));
    let mut order: Vec<usize> = (0..entries.len()).filter(|i| ours(entries[*i].id)).filter(|i| entries[*i].prop.alpha > 0.0 || kept.iter().any(|c| matches!(c.change, Change::PropAlpha(j, a) if j == *i && a > 0.0))).collect();
    for e in &mut entries {
        e.prop.adjust = adjusts.get(&e.id).copied();
        e.prop.z = rank.get(&e.id).copied().unwrap_or(0);
    }
    order.sort_by_key(|i| entries[*i].prop.z);
    let slots: HashMap<usize, usize> = order.iter().enumerate().map(|(new, old)| (*old, new)).collect();
    kept.retain_mut(|c| match c.change.prop_mut() {
        Some(i) => slots.get(i).map(|n| *i = *n).is_some(),
        None => true,
    });
    let props = order.iter().map(|i| entries[*i].prop.clone()).collect();
    let mentions = |name: &str| input.scripts.iter().any(|(_, s)| s.contains("onEvent") && (s.contains(&format!("'{name}'")) || s.contains(&format!("\"{name}\""))));
    let handled = input.chart.events.iter().map(|e| e.kind.clone()).filter(|k| matches!(k.as_str(), "HScript Call" | "Camera Flash" | "Alt Animation Toggle" | "Time Signature Change") || mentions(k) || input.night && *k == nightmare::CAMERA_ZOOM).collect();
    let mut swaps = l.night.map(|n| n.swaps).unwrap_or_default();
    // As trocas pedidas num gancho que a carga não roda: não se sabe quando, mas o personagem tem de estar à mão.
    for (path, text) in input.scripts.iter().filter(|(p, _)| input.own.iter().any(|o| o.0 == *p)) {
        for (who, id) in nightmare::loads_of(text) {
            if !swaps.iter().any(|s| s.id.eq_ignore_ascii_case(&id) && s.who == who) && (input.character)(&id).is_some() {
                swaps.push(Swap { who: who.into(), id, at_ms: crate::cast_plan::ANY_TIME, script: path.clone() });
            }
        }
    }
    let setup = StageSetup { zoom: input.stage.default_zoom, props, cues: kept, start_ms, swaps, whole: Some(whole), ..Default::default() };
    // Só quem já existia na montagem: dali em diante as duas execuções podem criar coisas em ordens diferentes.
    let ids = order.iter().enumerate().filter(|(_, old)| entries[**old].id < montage).map(|(new, old)| (entries[*old].id, new)).collect();
    let mut kin = Kin::default();
    let later: Vec<(Twin, usize)> = entries.iter().enumerate().filter(|(_, e)| e.id >= montage && ours(e.id)).map(|(i, e)| (kin.name(e), i)).filter_map(|(k, i)| Some((k, *slots.get(&i)?))).collect();
    Some(Output { later, setup, mods: l.mods, leads, handled, warnings, filter, adjust: seat_adjust, note_fx, over: None, pause: None, music: l.music, video, live, ids })
}


/// Tempo de uma tela que é acompanhado antes de alguém confirmar, e depois.
const SCREEN_MS: f64 = 12_000.0;
const LEAVING_MS: f64 = 3_000.0;

/// Uma tela do mod feita por um script solto (`GameOverSubstate.script`, `PauseSubState.script`): os sprites, os sons e o que eles
/// fazem. O script pergunta de que música vem, e a resposta é a de `input`. `accepts`: alguém confirma, e o que muda aí vira a saída.
/// Devolve também o vídeo que ela toca. `None` = não sobrou nada para mostrar.
pub fn screen(input: &Input, name: &str, text: &str, accepts: bool, art: &dyn Art) -> Option<(DefeatScreen, Option<String>)> {
    let mut chart = input.chart.clone();
    chart.notes.clear();
    chart.events.clear();
    if let Some(c) = &mut chart.codename {
        c.lines.clear();
        c.measures.clear();
    }
    let mut stage = input.stage.clone();
    stage.layers.clear();
    stage.first_look = None;
    let total = SCREEN_MS + if accepts { LEAVING_MS } else { 0.0 };
    let out = run(
        &Input {
            chart: &chart,
            stage: &stage,
            stage_name: input.stage_name,
            scripts: vec![(name.to_owned(), text.to_owned())],
            global: input.global.clone(),
            keys: &[],
            own: &[],
            listening: false,
            library: input.library,
            shader: input.shader,
            character: input.character,
            mechanics: input.mechanics,
            crowd: false,
            replaced: input.replaced,
            hud: input.hud,
            still: input.still,
            shaders: input.shaders,
            statics: input.statics,
            frames: true,
            screen: Some((total, accepts.then_some(SCREEN_MS))),
            night: false,
        },
        art,
    )?;
    let start = out.setup.start_ms;
    let since = |ms: f64| if ms == BEFORE_MS { 0.0 } else { (ms - start).max(0.0) };
    let mut props = out.setup.props;
    // Tudo numa tela é da câmera da tela.
    for p in &mut props {
        (p.screen, p.over_notes, p.scroll) = (true, false, [1.0, 1.0]);
        if let Some(t) = &mut p.text {
            t.since_ms = since(t.since_ms);
        }
    }
    let (mut cues, mut sounds, mut choice) = (Vec::new(), Vec::new(), Choice { fade: 2.7, ..Default::default() });
    for mut c in out.setup.cues {
        c.at_ms = since(c.at_ms);
        let leaving = accepts && c.at_ms >= SCREEN_MS;
        if leaving {
            c.at_ms -= SCREEN_MS;
        }
        match &c.change {
            Change::Sound(s) if leaving => choice.sounds.push((format!("sounds/{s}.ogg"), 1.0)),
            Change::Sound(s) => sounds.push((c.at_ms, format!("sounds/{s}.ogg"), 1.0)),
            Change::PropPos(..) | Change::PropAlpha(..) | Change::PropPlay(..) | Change::PropAngle(..) | Change::PropTint(..) | Change::PropScale(..) => {
                if leaving { choice.cues.push(c) } else { cues.push(c) }
            }
            _ => {}
        }
    }
    let music = out.music.map(|(ms, p)| (since(ms), format!("{p}.ogg")));
    if props.is_empty() && sounds.is_empty() && music.is_none() && out.video.is_none() {
        return None;
    }
    let shown = DefeatScreen { name: name.to_owned(), props, cues, sounds, music, accept_ms: 300.0, choices: if accepts { vec![choice] } else { Vec::new() }, ..Default::default() };
    Some((shown, out.video))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_machine_compares_the_scene_less_often_and_catches_up() {
        let ms = Duration::from_millis;
        assert_eq!(stride_for(Duration::ZERO, 0.0), 1);
        assert_eq!(stride_for(SLACK, 0.0), 1, "o começo é sempre mais caro");
        assert_eq!(stride_for(SLACK + ms(1), 0.0), 2);
        assert_eq!(stride_for(SLACK * 3, 0.0), MAX_STRIDE);
        // O mesmo gasto, mais adiante na música, já cabe: volta ao passo fino.
        assert_eq!(stride_for(SLACK * 3, 0.5), 1);
        assert_eq!((stride_for(FRAME_TIME, 1.0), stride_for(FRAME_TIME, 7.0), stride_for(ms(1), f64::NAN)), (1, 1, 1));
    }
}
