//! Leitura de trechos de um `.hxc` sem executá-lo: funções, chamadas, argumentos e o valor escrito numa variável. Serve a
//! quem procura um formato conhecido no script ([`crate::song_fx`], [`crate::dialogue`]).

/// Um script sem comentários e as funções dele.
pub(crate) struct Script {
    pub text: String,
    /// `(nome, começo e fim do corpo em `text`)`.
    funcs: Vec<(String, usize, usize)>,
    /// Nomes dos parâmetros de cada uma.
    params: Vec<Vec<String>>,
}

/// Tira `//` e `/* */`, respeitando textos entre aspas.
fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut chars = src.chars().peekable();
    let mut quote = None;
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"' | '\'', _) => {
                quote = Some(c);
                out.push(c);
            }
            ('/', Some('/')) => {
                while chars.next_if(|c| *c != '\n').is_some() {}
            }
            ('/', Some('*')) => {
                let mut last = ' ';
                chars.next();
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

/// Posição do fecho que casa com a abertura no começo de `s` (`(`, `{` ou `[`), pulando textos entre aspas.
fn closing(s: &str) -> Option<usize> {
    let (mut depth, mut quote, mut escaped) = (0i32, None, false);
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Divide nas vírgulas de fora de parênteses, chaves e aspas.
fn split_args(s: &str) -> Vec<&str> {
    let (mut out, mut from, mut depth, mut quote) = (Vec::new(), 0, 0i32, None);
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '{' | '[') => depth += 1,
            (None, ')' | '}' | ']') => depth -= 1,
            (None, ',') if depth == 0 => {
                out.push(s[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    let last = s[from..].trim();
    if !last.is_empty() {
        out.push(last);
    }
    out
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Argumentos de cada chamada a `name` em `body` (`FlxTween.tween`, `shake`...).
pub(crate) fn calls<'a>(body: &'a str, name: &str) -> Vec<Vec<&'a str>> {
    let mut out = Vec::new();
    for (i, _) in body.match_indices(name) {
        if body[..i].chars().next_back().is_some_and(is_word) {
            continue;
        }
        let rest = &body[i + name.len()..];
        if !rest.starts_with('(') {
            continue;
        }
        if let Some(end) = closing(rest) {
            out.push(split_args(&rest[1..end]));
        }
    }
    out
}

/// Campo de um objeto `{a: 1, b: x}`.
pub(crate) fn field<'a>(object: &'a str, name: &str) -> Option<&'a str> {
    let inner = object.trim().strip_prefix('{')?.strip_suffix('}')?;
    split_args(inner).into_iter().find_map(|f| f.split_once(':').filter(|(k, _)| k.trim() == name).map(|(_, v)| v.trim()))
}

/// O último valor dado a `var` em `text`: `var x:Float = 1;` ou `x = 1;`.
fn assigned<'a>(text: &'a str, var: &str) -> Option<&'a str> {
    let mut found = None;
    for (i, _) in text.match_indices(var) {
        if text[..i].chars().next_back().is_some_and(|c| is_word(c) || c == '.') {
            continue;
        }
        let mut rest = text[i + var.len()..].trim_start();
        if let Some(kind) = rest.strip_prefix(':') {
            let kind = kind.trim_start();
            rest = kind[kind.find(['=', ';', '\n']).unwrap_or(kind.len())..].trim_start();
        }
        let Some(value) = rest.strip_prefix('=').filter(|v| !v.starts_with('=')) else { continue };
        let end = value.find(';').unwrap_or(value.len());
        found = Some(value[..end].trim());
    }
    found
}

impl Script {
    pub fn parse(src: &str) -> Self {
        let text = strip_comments(src);
        let (mut funcs, mut params) = (Vec::new(), Vec::new());
        for (i, _) in text.match_indices("function ") {
            let head = &text[i + 9..];
            let name: String = head.trim_start().chars().take_while(|c| is_word(*c)).collect();
            if name.is_empty() {
                continue;
            }
            let Some(open) = head.find('(') else { continue };
            let Some(close) = closing(&head[open..]) else { continue };
            let after = open + close + 1;
            // O tipo devolvido pode vir antes do corpo; `;` = só a declaração.
            let Some(brace) = head[after..].find(['{', ';']).filter(|b| head[after + b..].starts_with('{')) else { continue };
            let body = after + brace;
            if let Some(end) = closing(&head[body..]) {
                let args = split_args(&head[open + 1..open + close]);
                params.push(args.iter().map(|a| a.trim_start_matches('?').chars().take_while(|c| is_word(*c)).collect()).collect());
                funcs.push((name, i + 9 + body + 1, i + 9 + body + end));
            }
        }
        Self { text, funcs, params }
    }

    pub fn functions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.funcs.iter().map(|(n, a, b)| (n.as_str(), &self.text[*a..*b]))
    }

    /// O que quem chama `name` passa no parâmetro `param`: `(corpo de quem chama, argumento)`.
    pub fn passed<'a>(&'a self, name: &str, param: &str) -> Vec<(&'a str, &'a str)> {
        let index = self.funcs.iter().position(|(n, ..)| n == name).and_then(|f| self.params[f].iter().position(|p| p == param));
        let Some(index) = index else { return Vec::new() };
        self.functions().flat_map(|(_, b)| calls(b, name).into_iter().filter_map(move |a| Some((b, *a.get(index)?)))).collect()
    }

    pub fn body(&self, name: &str) -> Option<&str> {
        self.functions().find(|(n, _)| *n == name).map(|(_, b)| b)
    }

    /// `from` e tudo o que ela chama, direta ou indiretamente.
    pub fn reachable<'a>(&'a self, from: &str) -> Vec<(&'a str, &'a str)> {
        let mut out: Vec<(&str, &str)> = self.functions().filter(|(n, _)| *n == from).take(1).collect();
        let mut at = 0;
        while at < out.len() {
            let body = out[at].1;
            for (n, b) in self.functions() {
                if !out.iter().any(|(o, _)| *o == n) && !calls(body, n).is_empty() {
                    out.push((n, b));
                }
            }
            at += 1;
        }
        out
    }

    /// O valor de `var` dentro de `body` ou, sem ele ali, em qualquer parte do script.
    pub fn value<'a>(&'a self, body: &'a str, var: &str) -> Option<&'a str> {
        let named = !var.is_empty() && var.chars().all(is_word);
        named.then(|| assigned(body, var).or_else(|| assigned(&self.text, var))).flatten()
    }

    /// Conta com números, os nomes de `known` e as variáveis do script.
    pub fn number(&self, body: &str, expr: &str, known: &[(&str, f32)]) -> Option<f32> {
        self.number_at(body, expr, known, 0)
    }

    fn number_at(&self, body: &str, expr: &str, known: &[(&str, f32)], depth: u32) -> Option<f32> {
        let mut env: std::collections::HashMap<String, f32> = known.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let is_name = |c: char| is_word(c) || c == '.';
        for word in expr.split(|c: char| !is_name(c)).filter(|w| w.starts_with(|c: char| c.is_alphabetic() || c == '_')) {
            if env.contains_key(word) || depth > 4 {
                continue;
            }
            let value = self.value(body, word).filter(|v| *v != expr)?;
            env.insert(word.to_owned(), self.number_at(body, value, known, depth + 1)?);
        }
        crate::support::eval(expr, &env)
    }

    /// Texto montado com aspas, variáveis e `+`. De `condição ? a : b` vale o `b`: a opção de fábrica do script.
    pub fn string(&self, body: &str, expr: &str) -> Option<String> {
        self.string_at(body, expr, 0)
    }

    fn string_at(&self, body: &str, expr: &str, depth: u32) -> Option<String> {
        if depth > 4 {
            return None;
        }
        let expr = expr.split_once('?').and_then(|(_, r)| r.rsplit_once(':')).map_or(expr, |(_, b)| b);
        let mut out = String::new();
        for part in expr.split('+').map(str::trim) {
            match crate::script_entry::quoted(part) {
                Some((s, _)) => out.push_str(s),
                None => out.push_str(&self.string_at(body, self.first_value(body, part)?, depth + 1)?),
            }
        }
        Some(out)
    }

    /// O primeiro valor dado a `var` (um `x += "-censurado"` depois não conta).
    fn first_value<'a>(&'a self, body: &'a str, var: &str) -> Option<&'a str> {
        let named = !var.is_empty() && var.chars().all(is_word);
        let decl = body.find(&format!("var {var}")).map(|i| &body[i..]);
        named.then(|| decl.and_then(|d| assigned(&d[..d.find(';').map_or(d.len(), |e| e + 1)], var)).or_else(|| self.value(body, var))).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_functions_calls_and_values() {
        let s = Script::parse(
            "class A { var f:Float = 15.0; // var f = 9;\n function a():Void { b(1, 'x,)', {y: 2, z: g(1, 2)}); }\n /* function c() {} */\n\
             override function b(n:Int) { var d:Float = K.beat / 200.0; var s:String = no ? \"-es\" : \"-en\"; go('w' + s); }\n function lone(); }",
        );
        assert_eq!(s.functions().map(|(n, _)| n).collect::<Vec<_>>(), ["a", "b"]);
        let a = s.body("a").unwrap();
        assert_eq!(calls(a, "b"), [["1", "'x,)'", "{y: 2, z: g(1, 2)}"]]);
        assert_eq!(field("{y: 2, z: g(1, 2)}", "z"), Some("g(1, 2)"));
        assert_eq!(s.reachable("a").iter().map(|(n, _)| *n).collect::<Vec<_>>(), ["a", "b"]);
        let b = s.body("b").unwrap();
        assert_eq!(s.number(b, "d", &[("K.beat", 500.0)]), Some(2.5));
        assert_eq!(s.number(b, "2 - f", &[]), Some(-13.0));
        assert_eq!(s.number(b, "2 - q", &[]), None);
        assert_eq!(s.string(b, "'w' + s").as_deref(), Some("w-en"));
        for odd in ["", "function", "function (", "function a( {", "function a() {", "'", "/*", "function é() { \"\\"] {
            assert_eq!(Script::parse(odd).functions().count(), 0, "{odd}");
        }
    }

    #[test]
    fn a_variable_that_names_itself_does_not_loop() {
        let s = Script::parse("function a() { x = x + 1; y = z; z = y; }");
        let a = s.body("a").unwrap();
        assert_eq!((s.number(a, "x", &[]), s.number(a, "y", &[]), s.string(a, "y")), (None, None, None));
    }
}
