//! Sprites com classe própria (`ScriptedFlxSprite.init('Classe', ...)`): projéteis e outras coisas que se mexem sozinhas. O
//! construtor e o `update` da classe rodam no mundo de faz de conta, no tempo da música, e o que eles mudam vira [`Cue`]s como
//! qualquer outra mudança do cenário: pausar para tudo, e tentar de novo recomeça do nada. Uma classe que não se acha vira um
//! sprite vazio, que não aparece.

use super::*;

/// De quanto em quanto tempo o `update` é acompanhado, e quantos passos ele dá de cada vez.
pub(super) const TICK_MS: f64 = 1000.0 / 30.0;
const SUBSTEPS: u32 = 2;
/// Longe assim do lugar onde nasceu, ninguém mais o vê.
const FAR: f64 = 5000.0;
/// Passos de todos os sprites numa volta pela música.
pub(super) const MAX_TICKS: u32 = 20_000;

impl World<'_> {
    /// Classe que responde pelas funções de `id`: a de um script ou a de um sprite.
    pub(super) fn class_of(&self, id: usize) -> Option<&Rc<Class>> {
        match &self.objs[id].kind {
            Kind::Script(c) => Some(c),
            Kind::Sprite(s) => s.class.as_ref(),
            _ => None,
        }
    }

    pub(super) fn spawn(&mut self, args: Vec<Value>) -> Option<usize> {
        let mut args = args.into_iter();
        let name = args.next()?.text()?;
        let class = match self.classes.get(&*name) {
            Some(c) => c.clone(),
            None => {
                let text = &self.library.iter().find(|(n, _)| **n == *name)?.1;
                let c = Rc::new(Class::parse(text)?);
                self.classes.insert(name.to_string(), c.clone());
                c
            }
        };
        let id = self.sprite(0.0, 0.0);
        if let Some(s) = self.sprite_mut(id) {
            s.class = Some(class.clone());
        }
        for (n, e) in &class.vars {
            let v = self.eval(id, e, &mut Locals::default());
            self.objs[id].fields.insert(n.clone(), v);
        }
        self.call_script(id, "new", args.collect());
        Some(id)
    }

    /// Quem está em cena e tem um `update`.
    pub(super) fn actors(&self) -> Vec<usize> {
        let moves = |id: &usize| self.sprite_of(*id).and_then(|s| s.class.as_ref()).is_some_and(|c| c.funcs.contains_key("update"));
        self.drawables().into_iter().map(|d| d.1).filter(moves).filter(|id| !self.is_away(*id)).collect()
    }

    /// Um sprite com classe que já foi embora: ninguém o vê, até alguém o pôr de volta no lugar.
    pub(super) fn is_away(&self, id: usize) -> bool {
        let [x, y] = self.drawn(id).map(f64::from);
        let gone = || (x - self.number(id, "x")).abs().max((y - self.number(id, "y")).abs()) >= FAR || x.abs().max(y.abs()) >= 4.0 * FAR;
        self.sprite_of(id).is_some_and(|s| s.class.is_some()) && gone()
    }

    /// Um passo de `id`. `false` = ele não precisa de outro: está apagado ou foi embora.
    pub(super) fn tick(&mut self, id: usize) -> bool {
        for _ in 0..SUBSTEPS {
            self.budget = EVENT_BUDGET;
            self.call_script(id, "update", vec![Num(TICK_MS / 1000.0 / f64::from(SUBSTEPS))]);
        }
        self.alpha(id) > 0.0 && !self.is_away(id)
    }
}

/// Trecho do `onUpdate` de um módulo que só faz sentido de quadro em quadro: leva um sprite do cenário, ou espera dois deles se
/// encostarem.
#[derive(Debug)]
pub(super) struct Region {
    module: usize,
    /// Nome do parâmetro do `onUpdate`.
    event: Rc<str>,
    body: Stmt,
    /// Sprites que ele leva. Vazio = é um encontro.
    pub leads: Vec<usize>,
}

/// `s` só com o que leva a um comando marcado por `hit`: as condições em volta e as variáveis dos blocos ficam, o resto sai.
fn prune(s: &Stmt, hit: &dyn Fn(&Expr) -> bool) -> Option<Stmt> {
    let any = |s: &Stmt| {
        let mut found = false;
        moves::each_in(s, &mut |e| found |= hit(e));
        found
    };
    match s {
        Stmt::Block(all) => {
            let kept: Vec<Stmt> = all.iter().filter_map(|s| if matches!(s, Stmt::Var(..)) { Some(s.clone()) } else { prune(s, hit) }).collect();
            kept.iter().any(|s| !matches!(s, Stmt::Var(..)) || any(s)).then_some(Stmt::Block(kept))
        }
        Stmt::If(cond, yes, no) => {
            let mut asks = false;
            moves::each_expr(cond, &mut |e| asks |= hit(e));
            if asks {
                return Some(s.clone());
            }
            let (yes, no) = (prune(yes, hit), prune(no, hit));
            (yes.is_some() || no.is_some()).then(|| Stmt::If(cond.clone(), Box::new(yes.unwrap_or(Stmt::Nop)), Box::new(no.unwrap_or(Stmt::Nop))))
        }
        s => any(s).then(|| s.clone()),
    }
}

/// Comandos demais para rodar 30 vezes por segundo.
const LONGEST_REGION: usize = 600;

impl World<'_> {
    /// Os trechos dos módulos que levam sprites do cenário ou esperam um encontro (`a.overlaps(b)`).
    pub(super) fn regions(&self, modules: &[usize]) -> Vec<Region> {
        let mut out: Vec<Region> = Vec::new();
        for m in modules {
            let Some(f) = self.class_of(*m).and_then(|c| c.funcs.get("onUpdate")) else { continue };
            let Stmt::Block(all) = &f.body else { continue };
            let lead = |e: &Expr| -> Option<usize> {
                let Expr::Assign(_, to, _) = e else { return None };
                let Expr::Field(of, axis) = &**to else { return None };
                let Expr::Call(get, args) = &**of else { return None };
                let by_name = matches!(&**get, Expr::Field(_, n) if &**n == "scriptGet") && matches!(&**axis, "x" | "y" | "alpha");
                let (true, Some(Expr::Str(name))) = (by_name, args.first()) else { return None };
                if let Value::Obj(id) = self.field(self.stage, name) { self.sprite_of(id).map(|_| id) } else { None }
            };
            let meets = |e: &Expr| matches!(e, Expr::Call(f, args) if args.len() == 1 && matches!(&**f, Expr::Field(_, n) if &**n == "overlaps"));
            // As variáveis declaradas antes, no corpo da função, continuam valendo no trecho.
            let mut vars: Vec<Stmt> = Vec::new();
            for s in all {
                if matches!(s, Stmt::Var(..)) {
                    vars.push(s.clone());
                }
                for contact in [false, true] {
                    let Some(body) = prune(s, &|e| if contact { meets(e) } else { lead(e).is_some() }) else { continue };
                    let body = Stmt::Block(vars.iter().cloned().chain([body]).collect());
                    let (mut leads, mut size) = (Vec::new(), 0);
                    moves::each_in(&body, &mut |e| {
                        size += 1;
                        leads.extend(lead(e).filter(|_| !contact));
                    });
                    leads.sort_unstable();
                    leads.dedup();
                    if size <= LONGEST_REGION {
                        let event = f.params.first().cloned().unwrap_or_else(|| "event".into());
                        out.push(Region { module: *m, event, body, leads });
                    }
                }
            }
        }
        out
    }

    /// Algum sprite que um trecho leva está em cena?
    pub(super) fn leads(&self, regions: &[Region]) -> bool {
        regions.iter().flat_map(|r| &r.leads).any(|id| self.alpha(*id) > 0.0)
    }

    /// Um passo dos trechos: os que levam alguém em cena e, com alguém no ar, os encontros. `true` = ainda há quem levar.
    pub(super) fn run_regions(&mut self, regions: &[Region], awake: &[usize]) -> bool {
        for r in regions {
            let on = if r.leads.is_empty() { !awake.is_empty() } else { r.leads.iter().any(|id| self.alpha(*id) > 0.0) };
            if !on {
                continue;
            }
            for _ in 0..if r.leads.is_empty() { 1 } else { SUBSTEPS } {
                self.budget = EVENT_BUDGET;
                let elapsed = Num(TICK_MS / 1000.0 / if r.leads.is_empty() { 1.0 } else { f64::from(SUBSTEPS) });
                let event = Value::Obj(self.object(Kind::Plain, vec![("elapsed", elapsed)]));
                let mut l: Locals = Locals::from_iter([(r.event.clone(), event)]);
                self.stmt(r.module, &r.body, &mut l, &mut Null);
            }
        }
        self.leads(regions)
    }

    /// Os retângulos de dois sprites se encostam? O tamanho é o da caixa, como no Flixel.
    pub(super) fn overlap(&self, a: usize, b: usize) -> bool {
        let span = |id: usize, at: &str, size: &str| (self.number(id, at), self.number(id, at) + self.number(id, size));
        let cross = |at: &str, size: &str| {
            let (a, b) = (span(a, at, size), span(b, at, size));
            a.0 < b.1 && b.0 < a.1
        };
        cross("x", "width") && cross("y", "height")
    }
}

/// Transforma as mudanças de posição de um passo em andar de verdade: elas saem do lugar de antes e levam o passo inteiro. Quem
/// segue reto vira uma só. `launched`: quando um evento pôs cada um no lugar; ninguém começa a
/// andar antes disso.
pub(super) fn smooth(cues: &mut Vec<Cue>, from: usize, before: &Shot, moved: &[usize], launched: &HashMap<usize, f64>) {
    let mut i = from;
    while i < cues.len() {
        let c = &mut cues[i];
        let Change::PropPos(p, to) = c.change else {
            i += 1;
            continue;
        };
        let Some(old) = before.props.get(p).filter(|_| moved.contains(&p) && c.seconds == 0.0).map(|b| b.0) else {
            i += 1;
            continue;
        };
        let start = (c.at_ms - TICK_MS).max(launched.get(&p).copied().unwrap_or(f64::MIN)).min(c.at_ms);
        (c.at_ms, c.seconds, c.from) = (start, ((c.at_ms - start) / 1000.0) as f32, Some(old));
        let (at, step) = (c.at_ms, [to[0] - old[0], to[1] - old[1]]);
        let last = cues[..from].iter_mut().rev().take(32).find(|c| matches!(c.change, Change::PropPos(q, _) if q == p));
        let straight = last.is_some_and(|l| {
            let (Some(a), Change::PropPos(_, b)) = (l.from, &mut l.change) else { return false };
            let ticks = (f64::from(l.seconds) * 1000.0 / TICK_MS).round();
            let same = (0..2).all(|k| (f64::from(b[k] - a[k]) / ticks - f64::from(step[k])).abs() < 0.05);
            if ticks < 0.5 || !same || *b != old || (l.at_ms + f64::from(l.seconds) * 1000.0 - at).abs() > 1.0 {
                return false;
            }
            (*b, l.seconds) = (to, l.seconds + (TICK_MS / 1000.0) as f32);
            true
        });
        if straight {
            cues.remove(i);
        } else {
            i += 1;
        }
    }
}
