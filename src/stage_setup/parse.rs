//! Haxe dos scripts de mod virado em árvore: só o que a montagem de um cenário usa. Função que não couber aqui fica de fora
//! e as outras da classe continuam valendo.

use super::names::Names;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(Rc<str>),
    Id(Rc<str>),
    P(&'static str),
}

/// Sinais, dos mais longos para os mais curtos.
const PUNCT: [&str; 45] = [
    "...", "??=", "++", "--", "+=", "-=", "*=", "/=", "%=", "==", "!=", "<=", ">=", "&&", "||", "->", "=>", "??", "?.", "{", "}", "(", ")",
    "[", "]", ";", ",", ".", ":", "?", "=", "<", ">", "+", "-", "*", "/", "%", "!", "&", "|", "^", "~", "@", "#",
];

fn lex(src: &str) -> Vec<Tok> {
    let (b, mut i, mut out) = (src.as_bytes(), 0, Vec::new());
    while i < b.len() {
        let rest = &src[i..];
        let c = rest.chars().next().unwrap_or(' ');
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            i += rest.find("*/").map_or(rest.len(), |e| e + 2);
        } else if c == '"' || c == '\'' {
            let (mut text, mut escaped, mut len) = (String::new(), false, rest.len());
            for (k, ch) in rest.char_indices().skip(1) {
                match ch {
                    _ if escaped => {
                        text.push(if ch == 'n' { '\n' } else { ch });
                        escaped = false;
                    }
                    '\\' => escaped = true,
                    _ if ch == c => {
                        len = k + 1;
                        break;
                    }
                    _ => text.push(ch),
                }
            }
            out.push(Tok::Str(text.into()));
            i += len;
        } else if c.is_ascii_digit() || (c == '.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            if let Some(hex) = rest.strip_prefix("0x") {
                let n = hex.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(hex.len());
                out.push(Tok::Num(u64::from_str_radix(&hex[..n], 16).unwrap_or(0) as f64));
                i += 2 + n;
                continue;
            }
            // `0...5` é uma faixa, não `0.`.
            let mut n = 0;
            while n < rest.len() {
                let ch = rest.as_bytes()[n];
                let dot = ch == b'.' && rest.as_bytes().get(n + 1) != Some(&b'.') && !rest[..n].contains('.');
                if !(ch.is_ascii_digit() || dot) {
                    break;
                }
                n += 1;
            }
            out.push(Tok::Num(rest[..n].parse().unwrap_or(0.0)));
            i += n.max(1);
        } else if c.is_alphabetic() || c == '_' {
            let n = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            out.push(Tok::Id(rest[..n].into()));
            i += n;
        } else if let Some(p) = PUNCT.iter().find(|p| rest.starts_with(**p)) {
            out.push(Tok::P(p));
            i += p.len();
        } else {
            i += c.len_utf8();
        }
    }
    out
}

#[derive(Debug, Clone)]
pub enum Expr {
    Null,
    Num(f64),
    Bool(bool),
    Str(Rc<str>),
    Name(Rc<str>),
    Field(Box<Expr>, Rc<str>),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    New(Rc<str>, Vec<Expr>),
    Array(Vec<Expr>),
    Object(Vec<(Rc<str>, Expr)>),
    Unary(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    /// `=`, `+=`... `++`/`--` viram `+= 1`.
    Assign(&'static str, Box<Expr>, Box<Expr>),
    /// `chave => valor` de um mapa. Só o interpretador das cenas ([`crate::cutscene`]) a pede.
    Pair(Box<Expr>, Box<Expr>),
    /// Função anônima: quem a recebe (temporizador, fim de animação) decide quando roda.
    Func(Rc<Func>),
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Nop,
    Expr(Expr),
    Var(Rc<str>, Expr),
    Block(Vec<Stmt>),
    If(Expr, Box<Stmt>, Box<Stmt>),
    For(Rc<str>, Expr, Box<Stmt>),
    /// Quem avalia limita as voltas.
    While(Expr, Box<Stmt>),
    /// Cada caso: valores e corpo. Sem valores = `default`.
    Switch(Expr, Vec<(Vec<Expr>, Vec<Stmt>)>),
    Return(Expr),
    Break,
    Continue,
}

#[derive(Debug)]
pub struct Func {
    pub params: Vec<Rc<str>>,
    /// Valor de cada parâmetro que não vier (`?tipo:String = 'x'`).
    pub defaults: Vec<Option<Expr>>,
    pub body: Stmt,
}

/// A primeira classe do arquivo.
#[derive(Debug, Default)]
pub struct Class {
    pub vars: Vec<(Rc<str>, Expr)>,
    pub funcs: Names<Rc<Func>>,
}

/// Mais fundo que isto não é script de verdade.
const MAX_DEPTH: u32 = 120;

struct Parser {
    t: Vec<Tok>,
    i: usize,
    depth: u32,
    /// Guarda as chaves dos mapas e entende `x is Tipo`.
    full: bool,
}

impl Class {
    pub fn parse(src: &str) -> Option<Self> {
        Self::read(src, false)
    }

    /// [`parse`](Self::parse) com as chaves dos mapas (`Expr::Pair`) e `x is Tipo` (`Expr::Binary("is", ..)`).
    pub fn parse_full(src: &str) -> Option<Self> {
        Self::read(src, true)
    }

    fn read(src: &str, full: bool) -> Option<Self> {
        let mut p = Parser { t: lex(src), i: 0, depth: 0, full };
        p.i = p.t.iter().position(|t| matches!(t, Tok::Id(s) if &**s == "class"))?;
        while !p.eat("{") {
            p.next()?;
        }
        let mut class = Self::default();
        while p.i < p.t.len() && !p.eat("}") {
            let Some(Tok::Id(word)) = p.next() else { continue };
            let start = p.i;
            match &*word {
                "var" | "final" => match p.var() {
                    Some((name, value)) => class.vars.push((name, value)),
                    None => {
                        p.i = start;
                        p.skip_statement();
                    }
                },
                "function" => {
                    let name = p.ident();
                    match p.function() {
                        Some(f) => {
                            if let Some(name) = name {
                                class.funcs.insert(name, Rc::new(f));
                            }
                        }
                        None => {
                            p.i = start;
                            p.skip_function();
                        }
                    }
                }
                _ => {}
            }
        }
        Some(class)
    }
}

/// Nome da função que guarda as instruções soltas de um script sem classe.
pub const TOP: &str = "@topo";

/// Tira os blocos `#if ... #end`: vale o `#else` (o jogo não é nenhuma das plataformas que os scripts perguntam).
fn without_conditions(src: &str) -> String {
    let (mut out, mut off, mut depth) = (String::with_capacity(src.len()), 0u32, 0u32);
    for line in src.lines() {
        let t = line.trim_start();
        if t.starts_with("#if") {
            depth += 1;
            off = if off == 0 { depth } else { off };
            // `#if x ... #end` numa linha só.
            if t.contains("#end") {
                off = if off == depth { 0 } else { off };
                depth -= 1;
            }
        } else if t.starts_with("#else") && !t.starts_with("#elseif") {
            if off == depth {
                off = 0;
            }
        } else if t.starts_with("#end") {
            if off == depth {
                off = 0;
            }
            depth = depth.saturating_sub(1);
        } else if off == 0 && !t.starts_with("#elseif") {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

impl Class {
    /// Um script sem classe (HScript da Codename): as variáveis e funções soltas viram as da classe, e o resto, em ordem, o corpo
    /// de [`TOP`]. As variáveis entram também nele, na ordem em que aparecem: uma pode depender da outra. O que não se entende é
    /// pulado, e o número disso volta junto.
    pub fn parse_loose(src: &str) -> (Self, usize) {
        let mut p = Parser { t: lex(&without_conditions(src)), i: 0, depth: 0, full: false };
        let (mut class, mut top, mut lost) = (Self::default(), Vec::new(), 0);
        while p.i < p.t.len() {
            let start = p.i;
            let word = if let Some(Tok::Id(w)) = p.t.get(p.i) { w.clone() } else { "".into() };
            match &*word {
                "public" | "private" | "static" | "inline" | "override" => p.i += 1,
                "import" | "using" | "package" => {
                    // Muitos scripts esquecem o ponto e vírgula: a linha acaba no próximo `import` ou palavra solta.
                    p.i += 1;
                    while let Some(Tok::Id(_)) = p.t.get(p.i) {
                        p.i += 1;
                        if !(p.eat(".") || p.eat_word("as") || p.eat_word("in")) {
                            break;
                        }
                        p.eat("*");
                    }
                    p.eat(";");
                }
                "var" | "final" => {
                    p.i += 1;
                    match p.var() {
                        Some((name, value)) => {
                            class.vars.push((name.clone(), Expr::Null));
                            top.push(Stmt::Expr(Expr::Assign("=", Box::new(Expr::Name(name)), Box::new(value))));
                        }
                        None => {
                            lost += 1;
                            p.i = start;
                            p.skip_statement();
                        }
                    }
                }
                "function" => {
                    p.i += 1;
                    let name = p.ident();
                    match p.function() {
                        Some(f) => drop(name.map(|n| class.funcs.insert(n, Rc::new(f)))),
                        None => {
                            lost += 1;
                            p.i = start;
                            p.skip_function();
                        }
                    }
                }
                _ => match p.stmt() {
                    Some(s) if p.i > start => top.push(s),
                    _ => {
                        lost += 1;
                        p.i = start + 1;
                        if !matches!(p.t.get(start), Some(Tok::P(_))) {
                            p.skip_statement();
                        }
                    }
                },
            }
        }
        class.funcs.insert(TOP.into(), Rc::new(Func { params: Vec::new(), defaults: Vec::new(), body: Stmt::Block(top) }));
        (class, lost)
    }
}

impl Parser {
    fn next(&mut self) -> Option<Tok> {
        let t = self.t.get(self.i).cloned();
        self.i += 1;
        t
    }

    fn at(&self, p: &str) -> bool {
        matches!(self.t.get(self.i), Some(Tok::P(q)) if *q == p)
    }

    fn at_word(&self, w: &str) -> bool {
        matches!(self.t.get(self.i), Some(Tok::Id(q)) if &**q == w)
    }

    fn eat(&mut self, p: &str) -> bool {
        let found = self.at(p);
        self.i += usize::from(found);
        found
    }

    fn eat_word(&mut self, w: &str) -> bool {
        let found = self.at_word(w);
        self.i += usize::from(found);
        found
    }

    fn need(&mut self, p: &str) -> Option<()> {
        self.eat(p).then_some(())
    }

    fn ident(&mut self) -> Option<Rc<str>> {
        let Some(Tok::Id(s)) = self.t.get(self.i) else { return None };
        let s = s.clone();
        self.i += 1;
        Some(s)
    }

    /// Depois da abertura `{`, `(`, `[` ou `<` já lida: até o fecho dela.
    fn skip_balanced(&mut self) {
        let mut depth = 1;
        while depth > 0 {
            match self.next() {
                Some(Tok::P("{" | "(" | "[")) => depth += 1,
                Some(Tok::P("}" | ")" | "]")) => depth -= 1,
                None => return,
                _ => {}
            }
        }
    }

    fn skip_statement(&mut self) {
        loop {
            match self.next() {
                Some(Tok::P("{" | "(" | "[")) => self.skip_balanced(),
                Some(Tok::P(";")) | None => return,
                _ => {}
            }
        }
    }

    fn skip_function(&mut self) {
        loop {
            match self.next() {
                Some(Tok::P("(")) => self.skip_balanced(),
                // Só as chaves contam: um parêntese a mais num corpo quebrado não leva as funções seguintes junto.
                Some(Tok::P("{")) => {
                    let mut depth = 1;
                    while depth > 0 {
                        match self.next() {
                            Some(Tok::P("{")) => depth += 1,
                            Some(Tok::P("}")) => depth -= 1,
                            None => return,
                            _ => {}
                        }
                    }
                    return;
                }
                Some(Tok::P(";")) | None => return,
                _ => {}
            }
        }
    }

    /// `:Tipo<X>`, se houver.
    fn kind(&mut self) {
        if !self.eat(":") {
            return;
        }
        loop {
            self.eat("?");
            if self.eat("{") || self.eat("(") {
                self.skip_balanced();
            } else {
                while self.ident().is_some() && self.eat(".") {}
            }
            if self.eat("<") {
                let mut depth = 1;
                while depth > 0 {
                    match self.next() {
                        Some(Tok::P("<")) => depth += 1,
                        Some(Tok::P(">")) => depth -= 1,
                        None => return,
                        _ => {}
                    }
                }
            }
            if !self.eat("->") {
                return;
            }
        }
    }

    /// Depois de `var`.
    fn var(&mut self) -> Option<(Rc<str>, Expr)> {
        let name = self.ident()?;
        if self.eat("(") {
            self.skip_balanced(); // `var x(get, set)`
        }
        self.kind();
        let value = if self.eat("=") { self.expr()? } else { Expr::Null };
        self.eat(";");
        Some((name, value))
    }

    /// Depois do nome: parâmetros, tipo e corpo.
    fn function(&mut self) -> Option<Func> {
        self.need("(")?;
        let (mut params, mut defaults) = (Vec::new(), Vec::new());
        while !self.eat(")") {
            self.eat("?");
            params.push(self.ident()?);
            self.kind();
            defaults.push(if self.eat("=") { Some(self.expr()?) } else { None });
            self.eat(",");
        }
        self.kind();
        let body = if self.eat(";") { Stmt::Nop } else { self.stmt()? };
        Some(Func { params, defaults, body })
    }

    fn block(&mut self) -> Option<Vec<Stmt>> {
        let mut out = Vec::new();
        while !self.eat("}") {
            out.push(self.stmt()?);
        }
        Some(out)
    }

    fn stmt(&mut self) -> Option<Stmt> {
        self.depth += 1;
        let s = if self.depth > MAX_DEPTH { None } else { self.stmt_inner() };
        self.depth -= 1;
        s
    }

    fn stmt_inner(&mut self) -> Option<Stmt> {
        if self.eat(";") {
            return Some(Stmt::Nop);
        }
        if self.eat("{") {
            return self.block().map(Stmt::Block);
        }
        if self.eat_word("var") || self.eat_word("final") {
            return self.var().map(|(n, v)| Stmt::Var(n, v));
        }
        // `function nome(...) {...}` dentro de outra: uma variável dali, com ela dentro.
        if self.at_word("function") && matches!(self.t.get(self.i + 1), Some(Tok::Id(_))) {
            self.i += 1;
            let name = self.ident()?;
            return Some(Stmt::Var(name, Expr::Func(Rc::new(self.function()?))));
        }
        if self.eat_word("if") {
            self.need("(")?;
            let cond = self.expr()?;
            self.need(")")?;
            let yes = self.stmt()?;
            let no = if self.eat_word("else") { self.stmt()? } else { Stmt::Nop };
            return Some(Stmt::If(cond, Box::new(yes), Box::new(no)));
        }
        if self.eat_word("for") {
            self.need("(")?;
            let name = self.ident()?;
            let value = if self.eat("=>") { Some(self.ident()?) } else { None };
            if !self.eat_word("in") {
                return None;
            }
            let over = self.expr()?;
            self.need(")")?;
            let body = self.stmt()?;
            let Some(value) = value else { return Some(Stmt::For(name, over, Box::new(body))) };
            // `for (i => v in lista)`: a lista numa variável, e uma volta por posição.
            let all: Rc<str> = "@lista".into();
            let of = |e: Expr| Box::new(e);
            let item = Expr::Index(of(Expr::Name(all.clone())), of(Expr::Name(name.clone())));
            let range = Expr::Binary("...", of(Expr::Num(0.0)), of(Expr::Field(of(Expr::Name(all.clone())), "length".into())));
            let turn = Stmt::Block(vec![Stmt::Var(value, item), body]);
            return Some(Stmt::Block(vec![Stmt::Var(all, over), Stmt::For(name, range, Box::new(turn))]));
        }
        if self.eat_word("while") {
            self.need("(")?;
            let cond = self.expr()?;
            self.need(")")?;
            return Some(Stmt::While(cond, Box::new(self.stmt()?)));
        }
        if self.eat_word("switch") {
            return self.switch();
        }
        if self.eat_word("return") {
            let v = if self.at(";") || self.at("}") { Expr::Null } else { self.expr()? };
            self.eat(";");
            return Some(Stmt::Return(v));
        }
        if self.eat_word("break") {
            self.eat(";");
            return Some(Stmt::Break);
        }
        if self.eat_word("continue") {
            self.eat(";");
            return Some(Stmt::Continue);
        }
        if self.eat_word("try") {
            let body = self.stmt()?;
            while self.eat_word("catch") {
                if self.eat("(") {
                    self.skip_balanced();
                }
                self.stmt()?;
            }
            return Some(body);
        }
        let e = self.expr()?;
        self.eat(";");
        Some(Stmt::Expr(e))
    }

    fn switch(&mut self) -> Option<Stmt> {
        let on = self.expr()?;
        self.need("{")?;
        let mut cases = Vec::new();
        while !self.eat("}") {
            let mut values = Vec::new();
            let case = self.eat_word("case");
            // `case default:` é um erro comum dos mods que o hscript aceita.
            if case && !self.at_word("default") {
                loop {
                    // `case 'a' | 'b'` lê os dois lados do `|`.
                    let mut e = self.expr()?;
                    while let Expr::Binary("|", a, b) = e {
                        values.push(*b);
                        e = *a;
                    }
                    values.push(e);
                    if !self.eat(",") {
                        break;
                    }
                }
            } else if !self.eat_word("default") {
                return None;
            }
            self.need(":")?;
            let mut body = Vec::new();
            while !(self.at("}") || self.at_word("case") || self.at_word("default")) {
                body.push(self.stmt()?);
            }
            cases.push((values, body));
        }
        Some(Stmt::Switch(on, cases))
    }

    fn expr(&mut self) -> Option<Expr> {
        self.depth += 1;
        let e = if self.depth > MAX_DEPTH { None } else { self.assign() };
        self.depth -= 1;
        e
    }

    fn assign(&mut self) -> Option<Expr> {
        let left = self.ternary()?;
        for op in ["=", "+=", "-=", "*=", "/=", "%=", "??="] {
            if self.eat(op) {
                let static_op = PUNCT.iter().find(|p| **p == op)?;
                return Some(Expr::Assign(static_op, Box::new(left), Box::new(self.expr()?)));
            }
        }
        Some(left)
    }

    fn ternary(&mut self) -> Option<Expr> {
        let cond = self.binary(0)?;
        if !self.eat("?") {
            return Some(cond);
        }
        let yes = self.expr()?;
        self.need(":")?;
        Some(Expr::Ternary(Box::new(cond), Box::new(yes), Box::new(self.expr()?)))
    }

    fn binary(&mut self, level: usize) -> Option<Expr> {
        const LEVELS: [&[&str]; 8] =
            [&["??"], &["||"], &["&&"], &["..."], &["==", "!=", "<=", ">=", "<", ">"], &["|", "&", "^"], &["+", "-"], &["*", "/", "%"]];
        let Some(ops) = LEVELS.get(level) else { return self.unary() };
        let mut left = self.binary(level + 1)?;
        loop {
            if self.full && ops.contains(&"==") && self.eat_word("is") {
                left = Expr::Binary("is", Box::new(left), Box::new(self.postfix()?));
                continue;
            }
            let Some(op) = ops.iter().find(|op| self.at(op)) else { return Some(left) };
            self.i += 1;
            left = Expr::Binary(op, Box::new(left), Box::new(self.binary(level + 1)?));
        }
    }

    fn unary(&mut self) -> Option<Expr> {
        for op in ["!", "-", "~"] {
            if self.eat(op) {
                self.depth += 1;
                let e = if self.depth > MAX_DEPTH { None } else { self.unary() };
                self.depth -= 1;
                return Some(Expr::Unary(if op == "!" { "!" } else if op == "-" { "-" } else { "~" }, Box::new(e?)));
            }
        }
        for (op, plain) in [("++", "+="), ("--", "-=")] {
            if self.eat(op) {
                return Some(Expr::Assign(plain, Box::new(self.unary()?), Box::new(Expr::Num(1.0))));
            }
        }
        self.postfix()
    }

    fn args(&mut self) -> Option<Vec<Expr>> {
        let mut out = Vec::new();
        while !self.eat(")") {
            out.push(self.expr()?);
            if !self.at(")") {
                self.need(",")?;
            }
        }
        Some(out)
    }

    fn postfix(&mut self) -> Option<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.eat(".") || self.eat("?.") {
                e = Expr::Field(Box::new(e), self.ident()?);
            } else if self.eat("[") {
                let i = self.expr()?;
                self.need("]")?;
                e = Expr::Index(Box::new(e), Box::new(i));
            } else if self.eat("(") {
                e = Expr::Call(Box::new(e), self.args()?);
            } else if self.eat("++") {
                e = Expr::Assign("+=", Box::new(e), Box::new(Expr::Num(1.0)));
            } else if self.eat("--") {
                e = Expr::Assign("-=", Box::new(e), Box::new(Expr::Num(1.0)));
            } else {
                return Some(e);
            }
        }
    }

    /// Corpo de `(...) -> corpo`.
    fn arrow(&mut self, params: Vec<Rc<str>>) -> Option<Expr> {
        Some(Expr::Func(Rc::new(Func { params, defaults: Vec::new(), body: self.stmt()? })))
    }

    fn primary(&mut self) -> Option<Expr> {
        match self.next()? {
            Tok::Num(n) => Some(Expr::Num(n)),
            Tok::Str(s) => Some(Expr::Str(s)),
            Tok::P("(") => {
                if self.eat(")") {
                    self.need("->")?; // `() -> ...`
                    return self.arrow(Vec::new());
                }
                self.eat("?"); // `(?x) -> ...`
                let e = self.expr()?;
                self.kind(); // `(x : Tipo)`
                if self.eat(",") {
                    // `(a, b) -> ...`
                    let Expr::Name(first) = e else { return None };
                    let mut params = vec![first];
                    while !self.eat(")") {
                        self.eat("?");
                        params.push(self.ident()?);
                        self.kind();
                        self.eat(",");
                    }
                    self.need("->")?;
                    return self.arrow(params);
                }
                self.need(")")?;
                if self.eat("->") {
                    let params = if let Expr::Name(n) = e { vec![n] } else { Vec::new() };
                    return self.arrow(params);
                }
                Some(e)
            }
            Tok::P("[") => {
                let mut out = Vec::new();
                while !self.eat("]") {
                    let e = self.expr()?;
                    out.push(match (self.eat("=>"), self.full) {
                        (true, true) => Expr::Pair(Box::new(e), Box::new(self.expr()?)),
                        (true, false) => self.expr()?,
                        (false, _) => e,
                    });
                    // Uma vírgula esquecida entre dois textos: o hscript também a deixa passar.
                    if !self.at("]") && !matches!(self.t.get(self.i), Some(Tok::Str(_))) {
                        self.need(",")?;
                    }
                }
                Some(Expr::Array(out))
            }
            Tok::P("{") => {
                let mut out = Vec::new();
                while !self.eat("}") {
                    let key = match self.next()? {
                        Tok::Id(s) | Tok::Str(s) => s,
                        _ => return None,
                    };
                    self.need(":")?;
                    out.push((key, self.expr()?));
                    self.eat(",");
                }
                Some(Expr::Object(out))
            }
            Tok::Id(word) => match &*word {
                "null" => Some(Expr::Null),
                "true" => Some(Expr::Bool(true)),
                "false" => Some(Expr::Bool(false)),
                "function" => {
                    let _ = self.ident();
                    Some(Expr::Func(Rc::new(self.function()?)))
                }
                "cast" | "untyped" => {
                    if self.eat("(") {
                        let e = self.expr()?;
                        if self.eat(",") {
                            self.i -= 1;
                            while !self.at(")") {
                                self.next()?;
                            }
                        }
                        self.need(")")?;
                        return Some(e);
                    }
                    self.unary()
                }
                "new" => {
                    let mut name = self.ident()?;
                    while self.eat(".") {
                        name = self.ident()?;
                    }
                    if self.at("<") {
                        self.i -= 1; // `kind` espera o `:`
                        self.t[self.i] = Tok::P(":");
                        self.kind();
                    }
                    self.need("(")?;
                    Some(Expr::New(name, self.args()?))
                }
                "if" | "switch" | "for" | "while" | "else" | "case" | "default" => None,
                _ if self.eat("->") => self.arrow(vec![word]),
                _ => Some(Expr::Name(word)),
            },
            Tok::P(_) => None,
        }
    }
}

/// Os `N` de `event.<field> == N` em qualquer função da classe, em ordem.
pub fn moments(src: &str, field: &str) -> Vec<i64> {
    let t = lex(src);
    let mut out: Vec<i64> = t
        .windows(4)
        .filter_map(|w| match w {
            [Tok::P("."), Tok::Id(f), Tok::P("=="), Tok::Num(n)] if &**f == field => Some(*n as i64),
            _ => None,
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Os `N` de `event.<field> % N`.
pub fn every(src: &str, field: &str) -> Vec<i64> {
    let t = lex(src);
    let found = t.windows(4).filter_map(|w| match w {
        [Tok::P("."), Tok::Id(f), Tok::P("%"), Tok::Num(n)] if &**f == field && *n >= 1.0 => Some(*n as i64),
        _ => None,
    });
    let mut out: Vec<i64> = found.collect();
    out.sort_unstable();
    out.dedup();
    out
}
