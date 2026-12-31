//! Esquivas e ataques que os módulos de um mod pedem, lidos do próprio script.
//!
//! O script diz quando aceita a tecla: um `if (condição && FlxG.keys.anyJustPressed(...)) { ... }` no `onUpdate`. A música é
//! percorrida algumas vezes ([`Habit`]): numa ninguém aperta nada, noutra a esquiva é apertada assim que a janela abre, noutra o
//! ataque é usado uma vez. O que sai diferente entre elas é o resultado de esquivar, de não esquivar e de atacar. Nada aqui
//! conhece o nome de um mod, de uma música ou de uma função dele.

use super::parse::{Expr, Stmt};
use super::*;

/// Tecla que o script pergunta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Dodge,
    Attack,
    Accept,
    Down,
}

impl Key {
    /// Pelo nome da opção em que o mod guarda a tecla, ou pela própria tecla.
    pub(super) fn named(name: &str) -> Option<Self> {
        let n = name.to_lowercase();
        if n.contains("dodge") || n == "space" {
            Some(Self::Dodge)
        } else if n.contains("attack") {
            Some(Self::Attack)
        } else if n == "enter" || n == "accept" {
            Some(Self::Accept)
        } else {
            (n == "down").then_some(Self::Down)
        }
    }
}

/// O que um script faz com o jogo.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Soma na vida (0 a 2).
    Health(f32),
    /// Zera a vida.
    Kill,
    /// Caminho relativo (`sounds/x.ogg`) e volume.
    Sound(String, f32),
    Music(String),
    /// Força e segundos.
    Shake(f32, f32),
    /// Pose do jogador ou sprite do cenário.
    Look(Change),
}

/// Um efeito e o tempo dele, em ms.
#[derive(Debug, Clone, PartialEq)]
pub struct Timed {
    pub ms: f64,
    pub effect: Effect,
}

/// Janela em que a esquiva vale. Os tempos dos efeitos são da música, menos os de `press`, que contam do aperto.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Window {
    pub open_ms: f64,
    pub close_ms: f64,
    /// Os efeitos de `always` começam isto antes de ela abrir.
    pub lead_ms: f64,
    /// Avisos e sons que acontecem de qualquer jeito.
    pub always: Vec<Timed>,
    pub press: Vec<Timed>,
    /// Quem apertou, e quem não apertou.
    pub safe: Vec<Timed>,
    pub fail: Vec<Timed>,
}

impl Window {
    /// Apertar é o certo? `false` = é uma armadilha: só quem aperta se machuca.
    pub fn wants_press(&self) -> bool {
        hurt(&self.fail) >= hurt(&self.press) + hurt(&self.safe)
    }
}

/// Vida que uma lista tira.
fn hurt(list: &[Timed]) -> f32 {
    list.iter().map(|t| match t.effect { Effect::Health(h) => -h, Effect::Kill => 2.0, _ => 0.0 }).sum()
}

/// Ataque do jogador.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Strike {
    /// Trechos da música em que ele pode ser usado.
    pub open: Vec<[f64; 2]>,
    pub cooldown_ms: f64,
    /// Tempos contados do aperto.
    pub effects: Vec<Timed>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Moves {
    /// Em ordem de tempo.
    pub windows: Vec<Window>,
    pub strike: Option<Strike>,
}

/// O que o jogador de mentira faz numa volta pela música. O número é o do [`Trigger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Habit {
    /// Não aperta nada.
    Idle,
    /// Aperta assim que o gatilho abre, sempre.
    Always(usize),
    /// Aperta uma vez só.
    Once(usize),
}

/// Um `if` do `onUpdate` que espera uma tecla.
#[derive(Debug, Clone)]
pub(super) struct Trigger {
    /// O módulo dono dele.
    pub this: usize,
    pub key: Key,
    /// Condições em volta, e se cada uma tem de valer ou não.
    guards: Vec<(Expr, bool)>,
    cond: Expr,
    body: Stmt,
}

/// Uma janela mais comprida que isto não é uma esquiva: é uma tecla que sempre funciona.
const LONGEST_WINDOW: f64 = 10_000.0;
/// Até quanto depois de a janela fechar ainda é resultado dela, e quanto dura um ataque.
const AFTERMATH: f64 = 2000.0;
const MAX_WINDOWS: usize = 200;

/// Uma volta inteira pela música.
pub(super) struct Take {
    pub cues: Vec<Cue>,
    pub effects: Vec<(f64, Effect)>,
    /// Por gatilho: quando abriu e fechou.
    pub open: Vec<Vec<[f64; 2]>>,
    /// Efeitos e mudanças na hora de cada aperto.
    pub presses: Vec<(f64, Vec<Timed>)>,
    pub cooldown_ms: f64,
}

/// `sounds/x.ogg`, com a biblioteca fora: `find_asset` olha todas.
pub(super) fn sound_path(kind: &str, path: &str) -> String {
    let name = path.rsplit_once(':').map_or(path, |p| p.1);
    format!("{}/{name}.ogg", if kind == "music" { "music" } else { "sounds" })
}

impl World<'_> {
    /// Anota um pedido ao jogo, com a música andando.
    pub(super) fn note(&mut self, e: Effect) {
        if let Some(now) = self.now.filter(|_| !self.updating && self.effects.len() < 20_000) {
            self.effects.push((now, e));
        }
    }

    /// Tecla de um `anyJustPressed(opções[NOME])` ou `anyJustPressed([TECLA])`.
    pub(super) fn key_of(&mut self, this: usize, arg: &Expr, l: &mut Locals) -> Option<Key> {
        match arg {
            Expr::Index(_, name) => Key::named(&self.eval(this, name, l).text()?),
            Expr::Array(items) => items.iter().find_map(|i| self.key_of(this, i, l)),
            Expr::Str(s) => Key::named(s),
            Expr::Field(_, name) => Key::named(name),
            _ => None,
        }
    }

    /// Os gatilhos do `onUpdate` de um módulo.
    pub(super) fn triggers(&mut self, this: usize) -> Vec<Trigger> {
        let Kind::Script(class) = &self.objs[this].kind else { return Vec::new() };
        let Some(f) = class.funcs.get("onUpdate").cloned() else { return Vec::new() };
        let mut found = Vec::new();
        walk(&f.body, &mut Vec::new(), &mut found);
        let mut out = Vec::new();
        for (guards, cond, body) in found {
            let mut asked = Vec::new();
            each_expr(&cond, &mut |e| {
                if let Expr::Call(f, args) = e
                    && matches!(&**f, Expr::Field(_, n) if &**n == "anyJustPressed")
                {
                    asked.extend(args.first().cloned());
                }
            });
            let key = asked.iter().find_map(|a| self.key_of(this, a, &mut Locals::default()));
            if let Some(key) = key.filter(|k| matches!(k, Key::Dodge | Key::Attack)) {
                out.push(Trigger { this, key, guards, cond, body });
            }
        }
        out
    }

    /// O script aceitaria a tecla agora?
    pub(super) fn is_open(&mut self, t: &Trigger) -> bool {
        let before = self.pressed.replace(t.key);
        let mut l = Locals::default();
        let open = t.guards.iter().all(|(g, want)| self.eval(t.this, g, &mut l).truth() == *want) && self.eval(t.this, &t.cond, &mut l).truth();
        self.pressed = before;
        open
    }

    pub(super) fn press(&mut self, t: &Trigger) {
        let before = self.pressed.replace(t.key);
        self.stmt(t.this, &t.body, &mut Locals::default(), &mut Null);
        self.pressed = before;
    }

    /// Quanto o gatilho espera depois de usado: a condição pede `x == 0`, o corpo põe `x = N` e o `onUpdate` tira 1 a cada
    /// `> y + MS`.
    pub(super) fn cooldown_of(&self, t: &Trigger) -> f64 {
        let mut counters: Vec<Rc<str>> = Vec::new();
        for e in t.guards.iter().map(|g| &g.0).chain([&t.cond]) {
            each_expr(e, &mut |e| {
                if let Expr::Binary("==", a, b) = e
                    && let (Expr::Name(n), Expr::Num(0.0)) = (&**a, &**b)
                {
                    counters.push(n.clone());
                }
            });
        }
        let Kind::Script(class) = &self.objs[t.this].kind else { return 0.0 };
        let Some(update) = class.funcs.get("onUpdate") else { return 0.0 };
        counters.iter().map(|n| self.number(t.this, n).max(0.0) * tick_of(&update.body, n).unwrap_or(1000.0)).fold(0.0, f64::max)
    }
}

/// `if`s que perguntam uma tecla, com as condições em volta deles.
type Found = (Vec<(Expr, bool)>, Expr, Stmt);

fn walk(s: &Stmt, guards: &mut Vec<(Expr, bool)>, out: &mut Vec<Found>) {
    match s {
        Stmt::Block(all) => all.iter().for_each(|s| walk(s, guards, out)),
        Stmt::If(cond, yes, no) => {
            let mut asks = false;
            each_expr(cond, &mut |e| asks |= matches!(e, Expr::Field(_, n) if &**n == "anyJustPressed"));
            if asks {
                out.push((guards.clone(), cond.clone(), (**yes).clone()));
                return;
            }
            for (branch, want) in [(yes, true), (no, false)] {
                guards.push((cond.clone(), want));
                walk(branch, guards, out);
                guards.pop();
            }
        }
        _ => {}
    }
}

/// `e` e tudo dentro dela, menos o corpo de funções.
pub(super) fn each_expr(e: &Expr, f: &mut impl FnMut(&Expr)) {
    f(e);
    match e {
        Expr::Field(a, _) | Expr::Unary(_, a) => each_expr(a, f),
        Expr::Index(a, b) | Expr::Binary(_, a, b) | Expr::Assign(_, a, b) => {
            each_expr(a, f);
            each_expr(b, f);
        }
        Expr::Ternary(a, b, c) => [a, b, c].into_iter().for_each(|e| each_expr(e, f)),
        Expr::Call(a, args) => {
            each_expr(a, f);
            args.iter().for_each(|e| each_expr(e, f));
        }
        Expr::New(_, args) | Expr::Array(args) => args.iter().for_each(|e| each_expr(e, f)),
        Expr::Object(items) => items.iter().for_each(|(_, e)| each_expr(e, f)),
        _ => {}
    }
}

/// Todas as contas de um comando.
pub(super) fn each_in(s: &Stmt, f: &mut impl FnMut(&Expr)) {
    match s {
        Stmt::Expr(e) | Stmt::Var(_, e) | Stmt::Return(e) => each_expr(e, f),
        Stmt::Block(all) => all.iter().for_each(|s| each_in(s, f)),
        Stmt::If(e, a, b) => {
            each_expr(e, f);
            each_in(a, f);
            each_in(b, f);
        }
        Stmt::For(_, e, b) | Stmt::While(e, b) => {
            each_expr(e, f);
            each_in(b, f);
        }
        Stmt::Switch(e, cases) => {
            each_expr(e, f);
            cases.iter().flat_map(|c| &c.1).for_each(|s| each_in(s, f));
        }
        Stmt::Nop | Stmt::Break | Stmt::Continue => {}
    }
}

/// O `MS` de um `if (tempo > y + MS) { ...; n--; }`.
fn tick_of(s: &Stmt, n: &str) -> Option<f64> {
    match s {
        Stmt::Block(all) => all.iter().find_map(|s| tick_of(s, n)),
        Stmt::If(cond, yes, no) => {
            if let Some(ms) = tick_of(yes, n).or_else(|| tick_of(no, n)) {
                return Some(ms);
            }
            let mut counts = false;
            each_in(yes, &mut |e| counts |= matches!(e, Expr::Assign("-=", t, _) if matches!(&**t, Expr::Name(x) if &**x == n)));
            let mut ms = None;
            each_expr(cond, &mut |e| {
                if let Expr::Binary("+", _, b) = e
                    && let Expr::Num(v) = &**b
                {
                    ms = Some(*v);
                }
            });
            ms.filter(|ms| counts && *ms > 0.0)
        }
        _ => None,
    }
}

/// O que `a` tem e `b` não, no trecho `span`.
fn only_in(a: &[Timed], b: &[Timed], span: [f64; 2]) -> Vec<Timed> {
    let mut rest: Vec<&Timed> = b.iter().collect();
    let mut out = Vec::new();
    for t in a.iter().filter(|t| (span[0]..=span[1]).contains(&t.ms)) {
        match rest.iter().position(|r| (r.ms - t.ms).abs() < 0.5 && r.effect == t.effect) {
            Some(i) => drop(rest.swap_remove(i)),
            None => out.push(t.clone()),
        }
    }
    out
}

/// O que o jogador vê, ouve e sente numa volta: os pedidos ao jogo, as poses dele e os sprites do cenário.
fn seen(t: &Take) -> Vec<Timed> {
    let looks = t.cues.iter().filter(|c| match &c.change {
        Change::Act(who, Act::Play(..)) => *who == PLAYER || *who == OPPONENT,
        Change::Character(who, _) => *who == PLAYER,
        Change::PropAlpha(..) | Change::PropPlay(..) => true,
        _ => false,
    });
    let mut out: Vec<Timed> = looks.map(|c| Timed { ms: c.at_ms, effect: Effect::Look(c.change.clone()) }).collect();
    out.extend(t.effects.iter().map(|(ms, effect)| Timed { ms: *ms, effect: effect.clone() }));
    out.sort_by(|a, b| a.ms.total_cmp(&b.ms));
    out
}

/// Alguma vez abre e fecha a tempo de ser uma esquiva?
pub(super) fn has_windows(open: &[[f64; 2]]) -> bool {
    open.iter().any(|w| w[1] > w[0] && w[1] - w[0] <= LONGEST_WINDOW)
}

/// Janelas do gatilho `k`, comparando ninguém apertar com apertar sempre.
pub(super) fn windows_of(k: usize, idle: &Take, hit: &Take) -> Vec<Window> {
    let (a, b) = (seen(idle), seen(hit));
    let spans = idle.open[k].iter().filter(|w| w[1] > w[0] && w[1] - w[0] <= LONGEST_WINDOW).take(MAX_WINDOWS);
    let mut out: Vec<Window> = Vec::new();
    for (i, &[open_ms, close_ms]) in spans.clone().enumerate() {
        // O que vem depois da janela é dela até a próxima abrir.
        let end = spans.clone().nth(i + 1).map_or(f64::MAX, |n| n[0] - 1.0).min(close_ms + AFTERMATH);
        let span = [open_ms, end];
        let press = hit.presses.iter().find(|p| (p.0 - open_ms).abs() < 0.5).map(|p| p.1.clone()).unwrap_or_default();
        // O que já foi contado no aperto não conta outra vez.
        let at_press: Vec<Timed> = press.iter().map(|t| Timed { ms: t.ms + open_ms, effect: t.effect.clone() }).collect();
        let fail = only_in(&a, &b, span);
        let safe = only_in(&only_in(&b, &a, span), &at_press, span);
        let sounds: Vec<Timed> = a.iter().filter(|t| matches!(t.effect, Effect::Sound(..) | Effect::Shake(..))).cloned().collect();
        let always = only_in(&sounds, &fail, span);
        let w = Window { open_ms, close_ms, lead_ms: 0.0, always, press, safe, fail };
        if hurt(&w.fail) != hurt(&w.safe) + hurt(&w.press) {
            out.push(w);
        }
    }
    out
}

/// O ataque do gatilho `k`, se ele muda a vida.
pub(super) fn strike_of(k: usize, idle: &Take, used: &Take) -> Option<Strike> {
    let (at, press) = used.presses.first()?;
    let (a, b) = (seen(idle), seen(used));
    let span = [*at, at + AFTERMATH];
    let mut effects = press.clone();
    let late = only_in(&b, &a, span).into_iter().map(|t| Timed { ms: t.ms - at, effect: t.effect });
    let known = effects.clone();
    effects.extend(only_in(&late.collect::<Vec<_>>(), &known, [0.0, AFTERMATH]));
    effects.sort_by(|a, b| a.ms.total_cmp(&b.ms));
    let open = idle.open[k].iter().copied().filter(|w| w[1] > 0.0).collect();
    (hurt(&effects) != 0.0).then_some(Strike { open, cooldown_ms: used.cooldown_ms, effects })
}

/// As poses do jogador que só saem de um erro não ficam na música de todos.
pub(super) fn without_failures(cues: &mut Vec<Cue>, moves: &Moves) {
    for t in moves.windows.iter().flat_map(|w| &w.fail) {
        let Effect::Look(change) = &t.effect else { continue };
        if let Some(i) = cues.iter().position(|c| (c.at_ms - t.ms).abs() < 0.5 && c.change == *change) {
            cues.remove(i);
        }
    }
}

/// Índices dos props nos efeitos, para acompanhar a reordenação deles.
pub(super) fn looks(moves: &mut Moves) -> impl Iterator<Item = &mut Vec<Timed>> {
    let w = moves.windows.iter_mut().flat_map(|w| [&mut w.always, &mut w.press, &mut w.safe, &mut w.fail]);
    w.chain(moves.strike.as_mut().map(|s| &mut s.effects))
}
