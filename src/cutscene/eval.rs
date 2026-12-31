//! Avaliador dos scripts de uma cena: valores, objetos e as contas do Haxe que os `.hxc` usam. O que é do jogo (sprites, sons, câmera,
//! personagens) está em [`super::native`].
//!
//! Não há acesso a arquivos nem a nada do sistema além dos assets. Nome desconhecido vale `null`, com um aviso; cada chamada vinda do jogo tem um
//! número de contas, e passar dele encerra a cena.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use super::native::Cx;
use super::sprite::Sprite;
use super::{Beats, Shake, Sound};
use crate::stage_setup::names::Names;
use crate::stage_setup::parse::{Class, Expr, Func, Stmt};

/// Campo em que um objeto de script guarda o do jogo de que a classe dele herda.
pub(super) const HOST: &str = "@host";

/// Contas por chamada do jogo, chamadas uma dentro da outra e objetos de uma cena.
const BUDGET: u32 = 400_000;
const MAX_CALLS: u32 = 40;
const MAX_OBJECTS: usize = 200_000;

pub(super) type Id = usize;

#[derive(Clone)]
pub(super) enum V {
    Null,
    Num(f64),
    Bool(bool),
    Str(Rc<str>),
    List(Rc<RefCell<Vec<V>>>),
    Func(Rc<Closure>),
    Obj(Id),
    /// Um nome com maiúscula que não é de ninguém: a classe do jogo, ou `Classe.CONSTANTE`.
    Class(Rc<str>),
}

/// Uma função com quem a criou e as variáveis em volta dela.
pub(super) struct Closure {
    func: Rc<Func>,
    this: Id,
    scope: Option<Rc<Scope>>,
    bound: Vec<V>,
}

#[derive(Default)]
pub(super) struct Scope {
    vars: RefCell<Names<V>>,
    parent: Option<Rc<Scope>>,
}

impl Scope {
    fn inside(parent: &Rc<Self>) -> Rc<Self> {
        Rc::new(Self { vars: Default::default(), parent: Some(parent.clone()) })
    }

    fn get(&self, name: &str) -> Option<V> {
        self.vars.borrow().get(name).cloned().or_else(|| self.parent.as_ref()?.get(name))
    }

    /// `false` = não há essa variável aqui nem em volta.
    fn set(&self, name: &str, v: &V) -> bool {
        if let Some(old) = self.vars.borrow_mut().get_mut(name) {
            *old = v.clone();
            return true;
        }
        self.parent.as_ref().is_some_and(|p| p.set(name, v))
    }

    fn put(&self, name: &Rc<str>, v: V) {
        self.vars.borrow_mut().insert(name.clone(), v);
    }
}

pub(super) enum Kind {
    /// Um `{...}`, um ponto, ou algo do jogo que só guarda valores.
    Plain,
    /// De uma classe de script.
    Inst(Rc<Class>),
    Map(Vec<(V, V)>),
    Sprite(Box<Sprite>),
    Sound(Box<Sound>),
    /// Funções à espera; `true` = só uma vez.
    Signal(Vec<(V, bool)>),
    /// `animation`/`anim` de um sprite ou personagem, e o `curAnim` dele.
    Anim(Id),
    CurAnim(Id),
    Conductor(Box<Beats>),
    Shake(Box<Shake>),
    Timer,
    Sequence,
    /// Jogador, oponente ou espectador.
    Char(usize),
    /// Prop do cenário.
    Prop(usize),
    Stage,
    Play,
    Camera(super::sprite::Cam),
    /// `PlayState.opponentStrumline` (0) ou `playerStrumline` (1), e uma receptora dela.
    Strumline(usize),
    Strum(usize, usize),
    Controls,
    /// O que uma função da música recebe; `true` = ela o cancelou.
    Event(bool),
}

pub(super) struct Obj {
    pub kind: Kind,
    pub fields: Names<V>,
}

enum Flow {
    Next,
    Break,
    Continue,
    Return(V),
}

impl V {
    pub fn str(s: &str) -> Self {
        Self::Str(s.into())
    }

    pub fn list(items: Vec<V>) -> Self {
        Self::List(Rc::new(RefCell::new(items)))
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// `null` numa conta vale zero, como no jogo compilado.
    pub fn num(&self) -> f64 {
        match self {
            Self::Num(n) => *n,
            Self::Bool(b) => f64::from(u8::from(*b)),
            _ => 0.0,
        }
    }

    pub fn number(&self) -> Option<f64> {
        if let Self::Num(n) = self { Some(*n).filter(|n| n.is_finite()) } else { None }
    }

    pub fn truth(&self) -> bool {
        matches!(self, Self::Bool(true))
    }

    pub fn id(&self) -> Option<Id> {
        if let Self::Obj(id) = self { Some(*id) } else { None }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Str(s) | Self::Class(s) => Some(s),
            _ => None,
        }
    }

    pub fn show(&self) -> String {
        match self {
            Self::Null => "null".into(),
            Self::Num(n) => n.to_string(),
            Self::Bool(b) => b.to_string(),
            Self::Str(s) | Self::Class(s) => s.to_string(),
            Self::List(l) => l.borrow().iter().map(Self::show).collect::<Vec<_>>().join(","),
            Self::Func(_) => "#fun".into(),
            Self::Obj(_) => "#obj".into(),
        }
    }

    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Num(a), Self::Num(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Str(a) | Self::Class(a), Self::Str(b) | Self::Class(b)) => a == b,
            (Self::Obj(a), Self::Obj(b)) => a == b,
            (Self::List(a), Self::List(b)) => Rc::ptr_eq(a, b),
            (Self::Func(a), Self::Func(b)) => Rc::ptr_eq(a, b) || (Rc::ptr_eq(&a.func, &b.func) && a.this == b.this),
            _ => false,
        }
    }
}

/// O mundo dos scripts de uma cena.
#[derive(Default)]
pub(super) struct Machine {
    pub objs: Vec<Obj>,
    /// Classes dos scripts já lidas. `None` = não é de script.
    classes: HashMap<Rc<str>, Option<Rc<Class>>>,
    fuel: u32,
    calls: u32,
    /// Leitores e escritores (`get_x`) abertos: dentro deles, `x` é o valor guardado.
    accessors: Vec<(Id, Rc<str>)>,
    /// Quem segura as variáveis de uma função guardada: as duas se seguram, e só o fim da cena as separa.
    scopes: Vec<Weak<Scope>>,
    /// A cena estourou um limite.
    pub broken: Option<&'static str>,
}

impl Drop for Machine {
    fn drop(&mut self) {
        for s in self.scopes.drain(..).filter_map(|s| s.upgrade()) {
            let mut next = Some(s);
            while let Some(s) = next {
                // Tirado antes de cair: a queda de um valor pode chegar a esta mesma variável.
                let old = s.vars.try_borrow_mut().map(|mut v| std::mem::take(&mut *v));
                drop(old);
                next = s.parent.clone();
            }
        }
    }
}

impl Machine {
    pub fn add(&mut self, kind: Kind) -> Id {
        self.objs.push(Obj { kind, fields: Names::default() });
        if self.objs.len() > MAX_OBJECTS {
            self.broken = Some("objetos demais");
        }
        self.objs.len() - 1
    }

    pub fn plain(&mut self, fields: &[(&str, V)]) -> V {
        let id = self.add(Kind::Plain);
        self.objs[id].fields.extend(fields.iter().map(|(k, v)| (Rc::from(*k), v.clone())));
        V::Obj(id)
    }

    pub fn point(&mut self, x: f64, y: f64) -> V {
        self.plain(&[("x", V::Num(x)), ("y", V::Num(y))])
    }

    /// O valor guardado, sem chamar `get_x`.
    pub fn raw(&self, id: Id, name: &str) -> V {
        self.objs.get(id).and_then(|o| o.fields.get(name)).cloned().unwrap_or(V::Null)
    }

    pub fn put(&mut self, id: Id, name: &str, v: V) {
        if let Some(o) = self.objs.get_mut(id) {
            match o.fields.get_mut(name) {
                Some(old) => *old = v,
                None => drop(o.fields.insert(name.into(), v)),
            }
        }
    }

    /// Um JSON em valores do script.
    pub fn json(&mut self, v: &serde_json::Value) -> V {
        use serde_json::Value;
        match v {
            Value::Null => V::Null,
            Value::Bool(b) => V::Bool(*b),
            Value::Number(n) => V::Num(n.as_f64().unwrap_or(0.0)),
            Value::String(s) => V::str(s),
            Value::Array(a) => V::list(a.iter().map(|v| self.json(v)).collect()),
            Value::Object(o) => {
                let fields: Vec<(Rc<str>, V)> = o.iter().map(|(k, v)| (Rc::from(k.as_str()), self.json(v))).collect();
                let id = self.add(Kind::Plain);
                self.objs[id].fields.extend(fields);
                V::Obj(id)
            }
        }
    }

    fn class_of(&self, id: Id) -> Option<&Rc<Class>> {
        if let Kind::Inst(c) = &self.objs.get(id)?.kind { Some(c) } else { None }
    }

    pub fn script_func(&self, id: Id, name: &str) -> Option<Rc<Func>> {
        self.class_of(id)?.funcs.get(name).cloned()
    }

    fn class(&mut self, name: &str) -> Option<Rc<Class>> {
        if let Some(c) = self.classes.get(name) {
            return c.clone();
        }
        let class = super::source::class_text(name).and_then(|t| super::source::parse(&t)).map(Rc::new);
        self.classes.insert(name.into(), class.clone());
        class
    }

    /// `new Nome(args)` de uma classe de script.
    pub fn instance(&mut self, class: Rc<Class>, args: Vec<V>, cx: &mut Cx) -> Id {
        let id = self.add(Kind::Inst(class.clone()));
        let scope = Rc::new(Scope::default());
        for (name, value) in &class.vars {
            let v = self.eval(id, value, &scope, cx);
            self.put(id, name, v);
        }
        if let Some(new) = class.funcs.get("new") {
            self.run(id, &new.clone(), None, args, cx);
        }
        id
    }

    // -------------------------------------------------------------------------------------------- chamadas

    /// Uma chamada vinda do jogo, com contas novas. Script sem a função = nada.
    pub fn event(&mut self, id: Id, name: &str, args: Vec<V>, cx: &mut Cx) -> V {
        self.refuel();
        match self.script_func(id, name) {
            Some(f) => self.run(id, &f, None, args, cx),
            None => V::Null,
        }
    }

    /// Uma função guardada, chamada pelo jogo.
    pub fn callback(&mut self, f: &V, args: Vec<V>, cx: &mut Cx) -> V {
        self.refuel();
        self.call(f, args, cx)
    }

    pub fn refuel(&mut self) {
        self.fuel = BUDGET;
    }

    pub fn call(&mut self, f: &V, args: Vec<V>, cx: &mut Cx) -> V {
        let V::Func(c) = f else { return V::Null };
        let c = c.clone();
        let args = if c.bound.is_empty() { args } else { c.bound.iter().cloned().chain(args).collect() };
        self.run(c.this, &c.func, c.scope.as_ref(), args, cx)
    }

    fn run(&mut self, this: Id, f: &Func, outer: Option<&Rc<Scope>>, args: Vec<V>, cx: &mut Cx) -> V {
        if self.calls >= MAX_CALLS {
            self.broken = Some("chamadas demais, uma dentro da outra");
            return V::Null;
        }
        self.calls += 1;
        let scope = outer.map_or_else(Default::default, Scope::inside);
        let mut args = args.into_iter();
        for (i, name) in f.params.iter().enumerate() {
            let given = args.next().filter(|v| !v.is_null());
            let v = match (given, f.defaults.get(i)) {
                (Some(v), _) => v,
                (None, Some(Some(d))) => self.eval(this, d, &scope, cx),
                _ => V::Null,
            };
            scope.put(name, v);
        }
        // `() -> conta`: a conta é o que a função devolve.
        let out = match &f.body {
            Stmt::Expr(e) => self.eval(this, e, &scope, cx),
            body => match self.stmt(this, body, &scope, cx) {
                Flow::Return(v) => v,
                _ => V::Null,
            },
        };
        self.calls -= 1;
        out
    }

    // -------------------------------------------------------------------------------------------- comandos

    fn block(&mut self, this: Id, all: &[Stmt], l: &Rc<Scope>, cx: &mut Cx) -> Flow {
        let l = Scope::inside(l);
        for s in all {
            match self.stmt(this, s, &l, cx) {
                Flow::Next => {}
                other => return other,
            }
        }
        Flow::Next
    }

    fn stmt(&mut self, this: Id, s: &Stmt, l: &Rc<Scope>, cx: &mut Cx) -> Flow {
        if self.spend() {
            return Flow::Return(V::Null);
        }
        match s {
            Stmt::Nop => {}
            Stmt::Expr(e) => drop(self.eval(this, e, l, cx)),
            Stmt::Var(name, e) => {
                // A função pode chamar a si mesma pelo nome.
                l.put(name, V::Null);
                let v = self.eval(this, e, l, cx);
                l.put(name, v);
            }
            Stmt::Block(all) => return self.block(this, all, l, cx),
            Stmt::If(cond, yes, no) => {
                let branch = if self.eval(this, cond, l, cx).truth() { yes } else { no };
                return self.stmt(this, branch, l, cx);
            }
            Stmt::For(name, over, body) => {
                let items = match over {
                    Expr::Binary("...", a, b) => {
                        let (a, b) = (self.eval(this, a, l, cx).num() as i64, self.eval(this, b, l, cx).num() as i64);
                        (a..b.min(a.saturating_add(100_000))).map(|i| V::Num(i as f64)).collect()
                    }
                    e => match self.eval(this, e, l, cx) {
                        V::List(all) => all.borrow().clone(),
                        V::Obj(id) => match self.objs.get(id).map(|o| &o.kind) {
                            Some(Kind::Map(all)) => all.iter().map(|p| p.1.clone()).collect(),
                            _ => Vec::new(),
                        },
                        _ => Vec::new(),
                    },
                };
                for item in items {
                    let l = Scope::inside(l);
                    l.put(name, item);
                    match self.stmt(this, body, &l, cx) {
                        Flow::Break => break,
                        Flow::Next | Flow::Continue => {}
                        r => return r,
                    }
                }
            }
            Stmt::While(cond, body) => {
                while self.broken.is_none() && self.eval(this, cond, l, cx).truth() {
                    match self.stmt(this, body, l, cx) {
                        Flow::Break => break,
                        Flow::Next | Flow::Continue => {}
                        r => return r,
                    }
                }
            }
            Stmt::Switch(on, cases) => {
                let on = self.eval(this, on, l, cx);
                for (values, body) in cases {
                    let hit = values.is_empty() || values.iter().any(|v| matches!(v, Expr::Name(n) if &**n == "_") || self.eval(this, v, l, cx).same(&on));
                    if hit {
                        return self.block(this, body, l, cx);
                    }
                }
            }
            Stmt::Return(e) => return Flow::Return(self.eval(this, e, l, cx)),
            Stmt::Break => return Flow::Break,
            Stmt::Continue => return Flow::Continue,
        }
        Flow::Next
    }

    /// Gasta uma conta. `true` = acabaram.
    fn spend(&mut self) -> bool {
        self.fuel = self.fuel.saturating_sub(1);
        if self.fuel == 0 && self.broken.is_none() {
            self.broken = Some("contas demais numa chamada");
        }
        self.broken.is_some()
    }

    // -------------------------------------------------------------------------------------------- contas

    fn function(&mut self, this: Id, func: &Rc<Func>, scope: Option<&Rc<Scope>>) -> V {
        if let Some(s) = scope {
            self.scopes.push(Rc::downgrade(s));
        }
        V::Func(Rc::new(Closure { func: func.clone(), this, scope: scope.cloned(), bound: Vec::new() }))
    }

    fn eval(&mut self, this: Id, e: &Expr, l: &Rc<Scope>, cx: &mut Cx) -> V {
        if self.spend() {
            return V::Null;
        }
        match e {
            Expr::Null => V::Null,
            Expr::Num(n) => V::Num(*n),
            Expr::Bool(b) => V::Bool(*b),
            Expr::Str(s) => V::Str(s.clone()),
            Expr::Name(n) => self.name(this, n, l, cx),
            Expr::Field(o, n) => {
                let o = self.eval(this, o, l, cx);
                self.get(&o, n, cx)
            }
            Expr::Index(o, i) => {
                let (o, i) = (self.eval(this, o, l, cx), self.eval(this, i, l, cx));
                match &o {
                    V::List(all) => i.number().filter(|i| *i >= 0.0).and_then(|i| all.borrow().get(i as usize).cloned()).unwrap_or(V::Null),
                    V::Obj(id) => match self.objs.get(*id).map(|o| &o.kind) {
                        Some(Kind::Map(all)) => all.iter().find(|p| p.0.same(&i)).map_or(V::Null, |p| p.1.clone()),
                        _ => i.text().map_or(V::Null, |n| self.raw(*id, n)),
                    },
                    _ => V::Null,
                }
            }
            Expr::Call(f, args) => self.call_expr(this, f, args, l, cx),
            Expr::New(name, args) => {
                let args: Vec<V> = args.iter().map(|a| self.eval(this, a, l, cx)).collect();
                match self.class(name) {
                    Some(class) => V::Obj(self.instance(class, args, cx)),
                    None => self.create(name, &args, cx),
                }
            }
            Expr::Array(items) if items.first().is_some_and(|i| matches!(i, Expr::Pair(..))) => {
                let mut all = Vec::with_capacity(items.len());
                for i in items {
                    if let Expr::Pair(k, v) = i {
                        all.push((self.eval(this, k, l, cx), self.eval(this, v, l, cx)));
                    }
                }
                V::Obj(self.add(Kind::Map(all)))
            }
            Expr::Array(items) => V::list(items.iter().map(|i| self.eval(this, i, l, cx)).collect()),
            Expr::Pair(_, v) => self.eval(this, v, l, cx),
            Expr::Object(items) => {
                let id = self.add(Kind::Plain);
                for (k, v) in items {
                    let v = self.eval(this, v, l, cx);
                    self.objs[id].fields.insert(k.clone(), v);
                }
                V::Obj(id)
            }
            Expr::Unary(op, a) => {
                let a = self.eval(this, a, l, cx);
                match *op {
                    "!" => V::Bool(!a.truth()),
                    "~" => V::Num(!(a.num() as i64) as f64),
                    _ => V::Num(-a.num()),
                }
            }
            Expr::Binary(op, a, b) => {
                let a = self.eval(this, a, l, cx);
                match *op {
                    "&&" => return V::Bool(a.truth() && self.eval(this, b, l, cx).truth()),
                    "||" => return V::Bool(a.truth() || self.eval(this, b, l, cx).truth()),
                    "??" if !a.is_null() => return a,
                    "is" => return V::Bool(if let Expr::Name(kind) = &**b { self.is(&a, kind) } else { false }),
                    _ => {}
                }
                let b = self.eval(this, b, l, cx);
                binary(op, &a, &b)
            }
            Expr::Ternary(c, a, b) => {
                let branch = if self.eval(this, c, l, cx).truth() { a } else { b };
                self.eval(this, branch, l, cx)
            }
            Expr::Assign(op, target, value) => {
                if *op == "=" {
                    let v = self.eval(this, value, l, cx);
                    self.assign(this, target, v.clone(), l, cx);
                    return v;
                }
                let old = self.eval(this, target, l, cx);
                if *op == "??=" && !old.is_null() {
                    return old;
                }
                let by = self.eval(this, value, l, cx);
                let v = if *op == "??=" { by } else { binary(op.trim_end_matches('='), &old, &by) };
                self.assign(this, target, v.clone(), l, cx);
                v
            }
            Expr::Func(f) => self.function(this, f, Some(l)),
        }
    }

    /// `x is Tipo`.
    pub fn is(&self, v: &V, kind: &str) -> bool {
        match (v, kind) {
            (V::List(_), "Array") | (V::Str(_), "String") | (V::Bool(_), "Bool") | (V::Num(_), "Float" | "Int") => true,
            (V::Obj(id), k) => match self.objs.get(*id).map(|o| &o.kind) {
                Some(Kind::Map(_)) => k.ends_with("Map"),
                Some(Kind::Char(_)) => matches!(k, "Bopper" | "BaseCharacter" | "FlxSprite" | "StageProp"),
                Some(Kind::Prop(_)) => matches!(k, "Bopper" | "StageProp" | "FlxSprite"),
                Some(Kind::Sprite(_)) => matches!(k, "FunkinSprite" | "FlxSprite" | "FlxObject"),
                _ => false,
            },
            _ => false,
        }
    }

    fn name(&mut self, this: Id, n: &Rc<str>, l: &Rc<Scope>, cx: &mut Cx) -> V {
        if let Some(v) = l.get(n) {
            return v;
        }
        match &**n {
            "this" | "super" => return V::Obj(this),
            _ => {}
        }
        let v = self.member(this, n, cx);
        match v {
            Some(v) => v,
            None if n.chars().next().is_some_and(char::is_uppercase) => V::Class(n.clone()),
            None => V::Null,
        }
    }

    /// Variável, leitor (`get_x`) ou função de um objeto de script.
    fn member(&mut self, id: Id, name: &str, cx: &mut Cx) -> Option<V> {
        let class = self.class_of(id)?.clone();
        let busy = self.accessors.iter().any(|a| a.0 == id && *a.1 == *name);
        if !busy && let Some(f) = class.funcs.get(format!("get_{name}").as_str()) {
            self.accessors.push((id, name.into()));
            let v = self.run(id, f, None, Vec::new(), cx);
            self.accessors.pop();
            return Some(v);
        }
        if let Some(v) = self.objs[id].fields.get(name) {
            return Some(v.clone());
        }
        let f = class.funcs.get(name)?.clone();
        Some(self.function(id, &f, None))
    }

    /// `o.name`.
    pub fn get(&mut self, o: &V, name: &str, cx: &mut Cx) -> V {
        match o {
            V::Obj(id) => {
                if let Some(v) = self.member(*id, name, cx) {
                    return v;
                }
                self.native_get(*id, name, cx)
            }
            V::Str(s) if name == "length" => V::Num(s.chars().count() as f64),
            V::List(all) if name == "length" => V::Num(all.borrow().len() as f64),
            V::Class(c) => self.static_get(c, name, cx),
            _ => V::Null,
        }
    }

    /// `o.name = v`.
    pub fn set(&mut self, id: Id, name: &str, v: V, cx: &mut Cx) {
        if let Some(class) = self.class_of(id) {
            let busy = self.accessors.iter().any(|a| a.0 == id && *a.1 == *name);
            if let Some(f) = class.funcs.get(format!("set_{name}").as_str()).filter(|_| !busy).cloned() {
                self.accessors.push((id, name.into()));
                self.run(id, &f, None, vec![v], cx);
                self.accessors.pop();
                return;
            }
            return self.put(id, name, v);
        }
        self.native_set(id, name, v, cx);
    }

    fn assign(&mut self, this: Id, target: &Expr, v: V, l: &Rc<Scope>, cx: &mut Cx) {
        match target {
            Expr::Name(n) => {
                if !l.set(n, &v) {
                    self.set(this, n, v, cx);
                }
            }
            Expr::Field(o, n) => {
                if let V::Obj(id) = self.eval(this, o, l, cx) {
                    self.set(id, n, v, cx);
                }
            }
            Expr::Index(o, i) => {
                let (o, i) = (self.eval(this, o, l, cx), self.eval(this, i, l, cx));
                match o {
                    V::List(all) => {
                        if let Some(place) = i.number().filter(|i| *i >= 0.0).map(|i| i as usize) {
                            let mut all = all.borrow_mut();
                            if place < all.len() {
                                all[place] = v;
                            } else if place < 10_000 {
                                all.resize(place, V::Null);
                                all.push(v);
                            }
                        }
                    }
                    V::Obj(id) => {
                        if let Some(Kind::Map(all)) = self.objs.get_mut(id).map(|o| &mut o.kind) {
                            map_set(all, i, v);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn call_expr(&mut self, this: Id, f: &Expr, args: &[Expr], l: &Rc<Scope>, cx: &mut Cx) -> V {
        // O que as classes do jogo fazem no `super` já é feito pela engine.
        if matches!(f, Expr::Name(n) if matches!(&**n, "super" | "trace")) || matches!(f, Expr::Field(o, _) if matches!(&**o, Expr::Name(n) if &**n == "super")) {
            return V::Null;
        }
        let Expr::Field(o, name) = f else {
            let name = if let Expr::Name(n) = f { Some(n) } else { None };
            let f = self.eval(this, f, l, cx);
            if f.is_null() {
                // `getNamedProp(...)` no script do cenário: é o cenário do jogo que responde.
                let host = name.and_then(|n| Some((n, self.raw(this, HOST).id()?)));
                let Some((n, host)) = host else { return V::Null };
                let args = args.iter().map(|a| self.eval(this, a, l, cx)).collect();
                return self.native_method(host, n, args, cx);
            }
            let args = args.iter().map(|a| self.eval(this, a, l, cx)).collect();
            return self.call(&f, args, cx);
        };
        let o = self.eval(this, o, l, cx);
        // `x?.f(conta)`: sem `x`, nem a conta é feita.
        if o.is_null() {
            return V::Null;
        }
        let args: Vec<V> = args.iter().map(|a| self.eval(this, a, l, cx)).collect();
        self.method(&o, name, args, cx)
    }

    /// `o.name(args)`.
    pub fn method(&mut self, o: &V, name: &str, args: Vec<V>, cx: &mut Cx) -> V {
        match o {
            V::Obj(id) => {
                if let Some(f) = self.script_func(*id, name) {
                    let out = self.run(*id, &f, None, args, cx);
                    if name == "destroy" {
                        cx.stage.updated.retain(|u| u != id);
                    }
                    return out;
                }
                let own = self.raw(*id, name);
                if matches!(own, V::Func(_)) {
                    return self.call(&own, args, cx);
                }
                self.native_method(*id, name, args, cx)
            }
            V::Class(c) => self.static_call(&c.clone(), name, args, cx),
            V::List(all) => self.list_method(all, name, args, cx),
            V::Str(s) => text_method(s, name, &args),
            V::Func(c) if name == "bind" => {
                let bound = c.bound.iter().cloned().chain(args).collect();
                V::Func(Rc::new(Closure { func: c.func.clone(), this: c.this, scope: c.scope.clone(), bound }))
            }
            _ => V::Null,
        }
    }

    fn list_method(&mut self, all: &Rc<RefCell<Vec<V>>>, name: &str, mut args: Vec<V>, cx: &mut Cx) -> V {
        let first = if args.is_empty() { V::Null } else { args.remove(0) };
        let place = |v: &V| all.borrow().iter().position(|x| x.same(v));
        match name {
            "push" => {
                all.borrow_mut().push(first);
                V::Num(all.borrow().len() as f64)
            }
            "pop" => all.borrow_mut().pop().unwrap_or(V::Null),
            "shift" => {
                let mut all = all.borrow_mut();
                if all.is_empty() { V::Null } else { all.remove(0) }
            }
            "insert" => {
                let mut all = all.borrow_mut();
                let at = (first.num().max(0.0) as usize).min(all.len());
                all.insert(at, args.pop().unwrap_or(V::Null));
                V::Null
            }
            "remove" => {
                let at = place(&first);
                at.map(|i| all.borrow_mut().remove(i));
                V::Bool(at.is_some())
            }
            "copy" => V::list(all.borrow().clone()),
            "contains" => V::Bool(place(&first).is_some()),
            "indexOf" => V::Num(place(&first).map_or(-1.0, |i| i as f64)),
            "concat" => {
                let mut out = all.borrow().clone();
                if let V::List(more) = first {
                    out.extend(more.borrow().iter().cloned());
                }
                V::list(out)
            }
            "join" => V::str(&all.borrow().iter().map(V::show).collect::<Vec<_>>().join(first.text().unwrap_or(","))),
            "map" | "filter" => {
                let items = all.borrow().clone();
                let mut out = Vec::new();
                for i in items {
                    let r = self.call(&first, vec![i.clone()], cx);
                    match name {
                        "map" => out.push(r),
                        _ if r.truth() => out.push(i),
                        _ => {}
                    }
                }
                V::list(out)
            }
            _ => V::Null,
        }
    }
}

pub(super) fn map_set(all: &mut Vec<(V, V)>, k: V, v: V) {
    match all.iter_mut().find(|p| p.0.same(&k)) {
        Some(p) => p.1 = v,
        None => all.push((k, v)),
    }
}

fn binary(op: &str, a: &V, b: &V) -> V {
    let either_text = matches!(a, V::Str(_)) || matches!(b, V::Str(_));
    match op {
        "+" if either_text => V::str(&format!("{}{}", a.show(), b.show())),
        "+" => V::Num(a.num() + b.num()),
        "-" => V::Num(a.num() - b.num()),
        "*" => V::Num(a.num() * b.num()),
        "/" => V::Num(a.num() / b.num()),
        "%" => V::Num(a.num() % b.num()),
        "==" => V::Bool(a.same(b)),
        "!=" => V::Bool(!a.same(b)),
        "<" => V::Bool(a.num() < b.num()),
        "<=" => V::Bool(a.num() <= b.num()),
        ">" => V::Bool(a.num() > b.num()),
        ">=" => V::Bool(a.num() >= b.num()),
        "|" => V::Num((a.num() as i64 | b.num() as i64) as f64),
        "&" => V::Num((a.num() as i64 & b.num() as i64) as f64),
        "^" => V::Num((a.num() as i64 ^ b.num() as i64) as f64),
        "??" => b.clone(),
        _ => V::Null,
    }
}

/// Métodos de um texto, e os do `StringTools` com ele na frente.
pub(super) fn text_method(s: &str, name: &str, args: &[V]) -> V {
    let arg = |i: usize| args.get(i).and_then(V::text).unwrap_or("");
    let num = |i: usize| args.get(i).and_then(V::number);
    match name {
        "startsWith" => V::Bool(s.starts_with(arg(0))),
        "endsWith" => V::Bool(s.ends_with(arg(0))),
        "contains" => V::Bool(s.contains(arg(0))),
        "replace" => V::str(&if arg(0).is_empty() { s.to_owned() } else { s.replace(arg(0), arg(1)) }),
        "trim" => V::str(s.trim()),
        "toUpperCase" => V::str(&s.to_uppercase()),
        "toLowerCase" => V::str(&s.to_lowercase()),
        "indexOf" => V::Num(s.find(arg(0)).map_or(-1.0, |i| s[..i].chars().count() as f64)),
        "split" if arg(0).is_empty() => V::list(s.chars().map(|c| V::str(c.encode_utf8(&mut [0; 4]))).collect()),
        "split" => V::list(s.split(arg(0)).map(V::str).collect()),
        "charAt" => V::str(&s.chars().skip(num(0).unwrap_or(0.0).max(0.0) as usize).take(1).collect::<String>()),
        "substr" => V::str(&s.chars().skip(num(0).unwrap_or(0.0).max(0.0) as usize).take(num(1).map_or(usize::MAX, |n| n.max(0.0) as usize)).collect::<String>()),
        "substring" => {
            let (a, b) = (num(0).unwrap_or(0.0).max(0.0) as usize, num(1).map_or(usize::MAX, |n| n.max(0.0) as usize));
            V::str(&s.chars().skip(a).take(b.saturating_sub(a)).collect::<String>())
        }
        "toString" => V::str(s),
        _ => V::Null,
    }
}
