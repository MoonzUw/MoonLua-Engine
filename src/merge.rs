//! Pasta `_merge/` dos mods (Polymod / V-Slice): em vez de substituir um arquivo, o mod manda um remendo para ele.
//!
//! `mods/<mod>/_merge/data/characters/bf.json` remenda `data/characters/bf.json`, venha ele da base ou de outro mod.
//! O remendo é um JSON Patch (RFC 6902): `add`, `remove`, `replace`, `move`, `copy` e `test`. Como na biblioteca que
//! o Polymod usa, `path`/`from` podem ser JSON Pointer (`/animations/-`) ou JSONPath
//! (`$.animations[?(@.name=='hey')].prefix`, que pode apontar para vários lugares), `test` aceita ficar sem `value`
//! (só existência) e `"inverse": true`, e o arquivo pode ser uma lista de remendos.
//!
//! Regras (ver [`merge_json`]):
//! - Primeiro vale o override comum (o arquivo do mod de maior prioridade, senão a base); os remendos entram por cima.
//! - Remendos entram do mod de **menor** para o de **maior** prioridade ([`crate::mods::ModManager::merge_files`]):
//!   em conflito, o último a escrever é o mod do topo.
//! - Cada remendo é atômico: se uma operação falha, ele inteiro é descartado (com log) e os outros continuam.
//! - Sem `_merge/`, o documento passa intacto.
//!
//! Este módulo só mexe em JSON: não conhece personagens nem mods.

use serde_json::Value;
use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

/// Caminho já resolvido até um valor (chaves e índices como texto; o tipo do pai decide).
type Tokens = Vec<String>;

/// Por que um remendo não entrou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    why: String,
    /// Foi o `test` dele que não passou. É a condição que o mod pôs ("só se ainda não existir"), não um defeito.
    condition: bool,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.why)
    }
}

impl<T: Into<String>> From<T> for Refused {
    fn from(why: T) -> Self {
        Self { why: why.into(), condition: false }
    }
}

/// Avisa uma vez por mensagem: o mesmo arquivo é relido em cada tela que usa a música. Condição que não passou não é aviso.
fn warn(file: &str, what: &str, e: &Refused) {
    static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    if e.condition {
        return;
    }
    let line = format!("[merge] {file}: {what}{e}; ignorado");
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if seen.get_or_insert_default().insert(line.clone()) {
        eprintln!("{line}");
    }
}

/// Aplica em ordem os remendos de `files` sobre `doc`. Depois de cada arquivo, `parse` precisa aceitar o resultado;
/// senão aquele arquivo é ignorado (com log) e fica o estado anterior. Devolve o último resultado aceito, ou o erro
/// de `parse` para o próprio `doc`.
pub fn merge_json<T, E: std::fmt::Display>(doc: Value, files: &[PathBuf], parse: impl Fn(&Value) -> Result<T, E>) -> Result<T, E> {
    let mut best = parse(&doc)?;
    let mut doc = doc;
    for file in files {
        let name = file.display().to_string();
        let patched = std::fs::read_to_string(file)
            .map_err(|e| Refused::from(e.to_string()))
            .and_then(|t| crate::json::from_str::<Value>(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string().into()))
            .and_then(|patch| apply_from(&name, &doc, &patch))
            .and_then(|v| parse(&v).map(|t| (v, t)).map_err(|e| format!("resultado inválido: {e}").into()));
        match patched {
            Ok((v, t)) => (doc, best) = (v, t),
            Err(e) => warn(&name, "", &e),
        }
    }
    Ok(best)
}

/// Aplica um remendo (lista de operações, tudo ou nada) ou uma lista de remendos (cada um tudo ou nada; os que falham
/// são pulados com log).
pub fn apply(doc: &Value, patch: &Value) -> Result<Value, Refused> {
    apply_from("remendo", doc, patch)
}

/// [`apply`] com o nome do arquivo para o log.
fn apply_from(file: &str, doc: &Value, patch: &Value) -> Result<Value, Refused> {
    let items = patch.as_array().ok_or("esperada uma lista de operações (JSON Patch)")?;
    if !items.iter().any(Value::is_array) {
        return apply_ops(doc, items);
    }
    let batch: Option<Vec<&Vec<Value>>> = items.iter().map(Value::as_array).collect();
    let mut cur = doc.clone();
    for (i, ops) in batch.ok_or("operações soltas misturadas com listas de operações")?.into_iter().enumerate() {
        match apply_ops(&cur, ops) {
            Ok(v) => cur = v,
            Err(e) => warn(file, &format!("remendo {i} da lista: "), &e),
        }
    }
    Ok(cur)
}

fn apply_ops(doc: &Value, ops: &[Value]) -> Result<Value, Refused> {
    let mut out = doc.clone();
    for (i, op) in ops.iter().enumerate() {
        apply_op(&mut out, op).map_err(|e| Refused { why: format!("operação {i}: {e}"), ..e })?;
    }
    Ok(out)
}

fn apply_op(doc: &mut Value, op: &Value) -> Result<(), Refused> {
    let text = |k: &str| op.get(k).and_then(Value::as_str).ok_or_else(|| format!("falta `{k}`"));
    let value = || op.get("value").ok_or("falta `value`");
    let kind = text("op")?;
    let targets = resolve(doc, text("path")?)?;
    match kind {
        "add" => Ok(targets.iter().try_for_each(|t| add(doc, t, value()?.clone()))?),
        // De trás para a frente: remover um item de lista não desloca os alvos que faltam.
        "remove" => Ok(targets.iter().rev().try_for_each(|t| remove(doc, t).map(drop))?),
        "replace" => Ok(targets.iter().try_for_each(|t| replace(doc, t, value()?.clone()))?),
        "move" | "copy" => {
            for from in resolve(doc, text("from")?)? {
                let v = if kind == "move" { remove(doc, &from)? } else { get(doc, &from).cloned().ok_or_else(|| missing(&from))? };
                targets.iter().try_for_each(|t| add(doc, t, v.clone()))?;
            }
            Ok(())
        }
        "test" => {
            let inverse = op.get("inverse").and_then(Value::as_bool).unwrap_or(false);
            let want = op.get("value");
            for t in &targets {
                let ok = match (get(doc, t), want) {
                    (Some(have), Some(want)) => same(have, want) != inverse,
                    (found, None) => found.is_some() != inverse,
                    (None, Some(_)) => false,
                };
                if !ok {
                    return Err(Refused { why: format!("`test` falhou em /{}", t.join("/")), condition: true });
                }
            }
            Ok(())
        }
        other => Err(format!("operação `{other}` desconhecida").into()),
    }
}

fn missing(t: &[String]) -> String {
    format!("/{} não existe", t.join("/"))
}

/// Índice de lista sem sinal nem zeros à esquerda (RFC 6901).
fn index(token: &str) -> Option<usize> {
    let ok = token == "0" || (!token.starts_with('0') && !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| token.parse().ok()).flatten()
}

fn child<'a>(v: &'a Value, token: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(token),
        Value::Array(a) => a.get(index(token)?),
        _ => None,
    }
}

fn get<'a>(doc: &'a Value, t: &[String]) -> Option<&'a Value> {
    t.iter().try_fold(doc, |v, k| child(v, k))
}

fn get_mut<'a>(doc: &'a mut Value, t: &[String]) -> Option<&'a mut Value> {
    t.iter().try_fold(doc, |v, k| match v {
        Value::Object(m) => m.get_mut(k),
        Value::Array(a) => a.get_mut(index(k)?),
        _ => None,
    })
}

/// Pai (que precisa existir) e último passo de `t`.
fn parent<'a, 't>(doc: &'a mut Value, t: &'t [String]) -> Result<(&'a mut Value, &'t str), String> {
    let (last, up) = t.split_last().ok_or("a raiz não pode ser removida")?;
    Ok((get_mut(doc, up).ok_or_else(|| missing(up))?, last))
}

/// Cria ou troca a chave de um objeto; insere numa lista (`-` = fim).
fn add(doc: &mut Value, t: &[String], value: Value) -> Result<(), String> {
    if t.is_empty() {
        *doc = value;
        return Ok(());
    }
    match parent(doc, t)? {
        (Value::Object(m), k) => {
            m.insert(k.to_string(), value);
        }
        (Value::Array(a), "-") => a.push(value),
        (Value::Array(a), k) => {
            let i = index(k).filter(|i| *i <= a.len()).ok_or_else(|| missing(t))?;
            a.insert(i, value);
        }
        _ => return Err(missing(t)),
    }
    Ok(())
}

fn remove(doc: &mut Value, t: &[String]) -> Result<Value, String> {
    match parent(doc, t)? {
        (Value::Object(m), k) => m.remove(k),
        (Value::Array(a), k) => index(k).filter(|i| *i < a.len()).map(|i| a.remove(i)),
        _ => None,
    }
    .ok_or_else(|| missing(t))
}

/// Troca o valor. Chave que falta num objeto é criada, como faz a biblioteca do Polymod (o RFC recusaria).
fn replace(doc: &mut Value, t: &[String], value: Value) -> Result<(), String> {
    if let Some(slot) = get_mut(doc, t) {
        *slot = value;
        return Ok(());
    }
    match parent(doc, t)? {
        (Value::Object(m), k) => {
            m.insert(k.to_string(), value);
            Ok(())
        }
        _ => Err(missing(t)),
    }
}

/// Igualdade do JSON: `1` e `1.0` são o mesmo número.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

// ---------------------------------------------------------------- caminhos

/// Alvos de um caminho: um para JSON Pointer (pode ainda não existir), zero ou mais existentes para JSONPath (`$...`).
fn resolve(doc: &Value, path: &str) -> Result<Vec<Tokens>, String> {
    if path.starts_with('$') {
        return json_path(doc, path);
    }
    if path.is_empty() {
        return Ok(vec![Vec::new()]);
    }
    let rest = path.strip_prefix('/').ok_or_else(|| format!("caminho `{path}` não começa com `/` nem `$`"))?;
    Ok(vec![rest.split('/').map(|t| t.replace("~1", "/").replace("~0", "~")).collect()])
}

/// Chaves/índices dos filhos de `v`, em ordem.
fn child_tokens(v: &Value) -> Vec<String> {
    match v {
        Value::Object(m) => m.keys().cloned().collect(),
        Value::Array(a) => (0..a.len()).map(|i| i.to_string()).collect(),
        _ => Vec::new(),
    }
}

/// `t` e todos os descendentes.
fn descend(doc: &Value, t: &Tokens, out: &mut Vec<Tokens>) {
    out.push(t.clone());
    for k in get(doc, t).map(child_tokens).unwrap_or_default() {
        let mut next = t.clone();
        next.push(k);
        descend(doc, &next, out);
    }
}

/// JSONPath: `.nome`, `['nome']`, `[n]`, `[-n]`, `*`, `..` e filtros `[?(...)]`. O resto é erro (remendo recusado).
fn json_path(doc: &Value, path: &str) -> Result<Vec<Tokens>, String> {
    let bad = || format!("JSONPath `{path}` não suportado");
    let mut rest = path.strip_prefix('$').ok_or_else(bad)?;
    let mut nodes: Vec<Tokens> = vec![Vec::new()];
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("..") {
            let mut all = Vec::new();
            nodes.iter().for_each(|n| descend(doc, n, &mut all));
            nodes = all;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('.') {
            rest = r;
        } else if !rest.starts_with('[') {
            return Err(bad());
        }
        let (step, r) = next_step(rest).ok_or_else(bad)?;
        rest = r;
        let mut next: Vec<Tokens> = Vec::new();
        for n in &nodes {
            let Some(v) = get(doc, n) else { continue };
            for k in select(v, &step)? {
                let mut t = n.clone();
                t.push(k);
                if !next.contains(&t) {
                    next.push(t);
                }
            }
        }
        nodes = next;
    }
    Ok(nodes)
}

enum Step<'a> {
    Name(&'a str),
    Index(i64),
    All,
    Filter(&'a str),
}

/// Lê `nome`, `*` ou `[...]` do começo de `s`; devolve o passo e o que sobra.
fn next_step(s: &str) -> Option<(Step<'_>, &str)> {
    let Some(inner) = s.strip_prefix('[') else {
        let end = s.find(['.', '[']).unwrap_or(s.len());
        let (name, rest) = s.split_at(end);
        return match name {
            "" => None,
            "*" => Some((Step::All, rest)),
            _ if name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') => Some((Step::Name(name), rest)),
            _ => None,
        };
    };
    let end = outside_quotes(inner, |depth, c| depth == 0 && c == ']')?;
    let (body, rest) = (inner[..end].trim(), &inner[end + 1..]);
    let step = if body == "*" {
        Step::All
    } else if let Some(f) = body.strip_prefix('?') {
        Step::Filter(f)
    } else if let Some(name) = unquote(body) {
        Step::Name(name)
    } else {
        Step::Index(body.parse().ok()?)
    };
    Some((step, rest))
}

/// Posição do primeiro caractere fora de aspas em que `hit(profundidade de colchetes/parênteses, c)` vale.
fn outside_quotes(s: &str, hit: impl Fn(usize, char) -> bool) -> Option<usize> {
    let (mut quote, mut depth) = (None, 0usize);
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if hit(depth, c) => return Some(i),
            None => match c {
                '\'' | '"' => quote = Some(c),
                '[' | '(' => depth += 1,
                ']' | ')' => depth = depth.saturating_sub(1),
                _ => {}
            },
        }
    }
    None
}

/// Conteúdo de `'x'` / `"x"` (sem escapes).
fn unquote(s: &str) -> Option<&str> {
    ['\'', '"'].iter().find_map(|q| s.strip_prefix(*q)?.strip_suffix(*q)).filter(|t| !t.contains(['\'', '"', '\\']))
}

fn select(v: &Value, step: &Step) -> Result<Vec<String>, String> {
    Ok(match step {
        Step::All => child_tokens(v),
        Step::Name(n) => v.as_object().and_then(|m| m.contains_key(*n).then(|| n.to_string())).into_iter().collect(),
        Step::Index(i) => v
            .as_array()
            .and_then(|a| if *i < 0 { a.len().checked_sub(i.unsigned_abs() as usize) } else { Some(*i as usize).filter(|i| *i < a.len()) })
            .map(|i| i.to_string())
            .into_iter()
            .collect(),
        Step::Filter(f) => {
            let mut out = Vec::new();
            for k in child_tokens(v) {
                if child(v, &k).map_or(Ok(false), |c| filter(c, f))? {
                    out.push(k);
                }
            }
            out
        }
    })
}

/// Divide `s` no operador de dois caracteres `op` fora de aspas e parênteses.
fn split_op<'a>(s: &'a str, op: &str) -> Vec<&'a str> {
    let (mut out, mut rest) = (Vec::new(), s);
    let mut from = 0;
    while let Some(i) = outside_quotes(&rest[from..], |d, c| d == 0 && op.starts_with(c)).map(|i| i + from) {
        if rest[i..].starts_with(op) {
            out.push(&rest[..i]);
            rest = &rest[i + op.len()..];
            from = 0;
        } else {
            from = i + 1;
        }
    }
    out.push(rest);
    out
}

/// `(expr)`, `a && b`, `a || b`, `@.x`, `!@.x` e `@.x <op> literal`.
fn filter(item: &Value, expr: &str) -> Result<bool, String> {
    let expr = expr.trim();
    if let Some(inner) = expr.strip_prefix('(') {
        if outside_quotes(inner, |d, c| d == 0 && c == ')') == Some(inner.len().saturating_sub(1)) {
            return filter(item, &inner[..inner.len() - 1]);
        }
    }
    for (op, stop) in [("||", true), ("&&", false)] {
        let parts = split_op(expr, op);
        if parts.len() > 1 {
            // Avalia todas: um termo inválido é erro mesmo que os outros já decidam.
            let vals = parts.into_iter().map(|p| filter(item, p)).collect::<Result<Vec<bool>, _>>()?;
            return Ok(vals.contains(&stop) == stop);
        }
    }
    if let Some(e) = expr.strip_prefix('!') {
        return filter(item, e).map(|b| !b);
    }
    let bad = || format!("filtro `{expr}` não suportado");
    let path = expr.strip_prefix('@').ok_or_else(bad)?;
    let end = outside_quotes(path, |d, c| d == 0 && "=!<>".contains(c)).unwrap_or(path.len());
    let (path, cmp) = (path[..end].trim(), path[end..].trim());
    let found = json_path(item, &format!("${path}"))?;
    let have = found.first().and_then(|t| get(item, t));
    if cmp.is_empty() {
        return Ok(have.is_some());
    }
    let op = ["==", "!=", "<=", ">=", "<", ">"].into_iter().find(|o| cmp.starts_with(o)).ok_or_else(bad)?;
    let lit = cmp[op.len()..].trim();
    let want = match unquote(lit) {
        Some(s) => Value::from(s),
        None => serde_json::from_str(lit).map_err(|_| bad())?,
    };
    let eq = have.is_some_and(|h| same(h, &want));
    let ord = have.and_then(|h| match (h, &want) {
        (Value::String(a), Value::String(b)) => Some(a.as_str().cmp(b.as_str())),
        _ => h.as_f64()?.partial_cmp(&want.as_f64()?),
    });
    Ok(match op {
        "==" => eq,
        "!=" => !eq,
        "<=" => ord.is_some_and(|o| o.is_le()),
        ">=" => ord.is_some_and(|o| o.is_ge()),
        "<" => ord.is_some_and(|o| o.is_lt()),
        _ => ord.is_some_and(|o| o.is_gt()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok(doc: Value, patch: Value) -> Value {
        apply(&doc, &patch).unwrap_or_else(|e| panic!("{patch}: {e}"))
    }

    #[test]
    fn json_patch_operations() {
        let doc = json!({"a": [1, 2], "b": {"c": 3}});
        assert_eq!(ok(doc.clone(), json!([{"op": "add", "path": "/a/-", "value": 9}])), json!({"a": [1, 2, 9], "b": {"c": 3}}));
        assert_eq!(ok(doc.clone(), json!([{"op": "add", "path": "/a/0", "value": 9}]))["a"], json!([9, 1, 2]));
        assert_eq!(ok(doc.clone(), json!([{"op": "add", "path": "/b/c", "value": 4}]))["b"], json!({"c": 4}));
        assert_eq!(ok(doc.clone(), json!([{"op": "remove", "path": "/a/0"}]))["a"], json!([2]));
        assert_eq!(ok(doc.clone(), json!([{"op": "replace", "path": "/a/1", "value": 7}]))["a"], json!([1, 7]));
        assert_eq!(ok(doc.clone(), json!([{"op": "move", "from": "/b/c", "path": "/d"}])), json!({"a": [1, 2], "b": {}, "d": 3}));
        assert_eq!(ok(doc.clone(), json!([{"op": "copy", "from": "/a/0", "path": "/a/-"}]))["a"], json!([1, 2, 1]));
        assert_eq!(ok(doc.clone(), json!([{"op": "test", "path": "/b/c", "value": 3.0}])), doc);
        assert_eq!(ok(doc.clone(), json!([{"op": "test", "path": "/z", "inverse": true}])), doc);
        // `~1` = `/`, `~0` = `~`.
        assert_eq!(ok(json!({"x/y~z": 1}), json!([{"op": "remove", "path": "/x~1y~0z"}])), json!({}));
        assert_eq!(ok(doc.clone(), json!([])), doc);
    }

    #[test]
    fn a_failed_operation_drops_the_whole_patch() {
        let doc = json!({"a": [1], "v": "1"});
        for bad in [
            json!({"op": "test", "path": "/v", "value": "2"}),
            json!({"op": "test", "path": "/v", "value": "1", "inverse": true}),
            json!({"op": "test", "path": "/z"}),
            json!({"op": "remove", "path": "/z"}),
            json!({"op": "remove", "path": ""}),
            json!({"op": "add", "path": "/a/5", "value": 1}),
            json!({"op": "add", "path": "/a/01", "value": 1}),
            json!({"op": "add", "path": "/z/y", "value": 1}),
            json!({"op": "add", "path": "/k"}),
            json!({"op": "add", "path": "k", "value": 1}),
            json!({"op": "nope", "path": "/v"}),
            json!({"op": "remove", "path": "$.a[1:2]"}),
            json!(3),
        ] {
            let good = json!({"op": "add", "path": "/a/-", "value": 2});
            assert!(apply(&doc, &json!([good, bad])).is_err(), "{bad}");
            // Numa lista de remendos, só o ruim cai.
            assert_eq!(ok(doc.clone(), json!([[good, bad], [good]]))["a"], json!([1, 2]), "{bad}");
        }
        assert!(apply(&doc, &json!({"a": 1})).is_err());
        assert!(apply(&doc, &json!([[], {"op": "test", "path": "/v"}])).is_err());
    }

    #[test]
    fn an_unmet_condition_is_not_a_defect() {
        // O jeito dos mods criarem uma lista só se ela faltar; a música que já a tem recusa o primeiro remendo, calada.
        let patch = json!([[{"op": "test", "path": "/l", "inverse": true}, {"op": "add", "path": "/l", "value": []}], [{"op": "add", "path": "/l/-", "value": "gf"}]]);
        assert_eq!(ok(json!({}), patch.clone()), json!({"l": ["gf"]}));
        assert_eq!(ok(json!({"l": ["pico"]}), patch.clone()), json!({"l": ["pico", "gf"]}));
        let refused = |p: Value| apply(&json!({"l": []}), &p).unwrap_err();
        assert!(refused(patch[0].clone()).condition);
        assert!(!refused(json!([{"op": "add", "path": "/m/-", "value": 1}])).condition);
    }

    #[test]
    fn json_path_targets() {
        let doc = json!({"s": 1, "l": [{"n": "a", "k": 1}, {"n": "b c]", "k": 2}, {"n": "d", "k": 3, "f": true}]});
        let at = |p: &str| json_path(&doc, p).unwrap_or_else(|e| panic!("{e}")).iter().map(|t| t.join("/")).collect::<Vec<_>>();
        assert_eq!(at("$"), [""]);
        assert_eq!(at("$.l[1].n"), ["l/1/n"]);
        assert_eq!(at("$['l'][-1]['n']"), ["l/2/n"]);
        assert_eq!(at("$.l[*].k"), ["l/0/k", "l/1/k", "l/2/k"]);
        assert_eq!(at("$..n"), ["l/0/n", "l/1/n", "l/2/n"]);
        assert_eq!(at("$.l[?(@.n=='b c]')].k"), ["l/1/k"]);
        assert_eq!(at("$.l[?(@.k > 1 && @.n != 'd')]"), ["l/1"]);
        assert_eq!(at("$.l[?((@.k <= 1) || @.f)]"), ["l/0", "l/2"]);
        assert_eq!(at("$.l[?(!@.f)]"), ["l/0", "l/1"]);
        assert!(at("$.l[?(@.n == 'zzz')]").is_empty() && at("$.zzz.y").is_empty());
        for bad in ["$l", "$.", "$.l[", "$.l[?(n)]", "$.l[?(@.n ~ 1)]", "$.l[x]"] {
            assert!(json_path(&doc, bad).is_err(), "{bad}");
        }
        // Remover vários itens da mesma lista não desloca os outros alvos.
        assert_eq!(ok(doc.clone(), json!([{"op": "remove", "path": "$.l[?(@.k < 3)]"}]))["l"], json!([{"n": "d", "k": 3, "f": true}]));
    }

    #[test]
    fn files_apply_in_order_and_bad_ones_are_skipped() {
        let dir = std::env::temp_dir().join(format!("moonlua-merge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |n: &str, t: &str| {
            std::fs::write(dir.join(n), t).unwrap();
            dir.join(n)
        };
        let files = [
            file("1.json", r#"[{"op": "replace", "path": "/x", "value": 1}, {"op": "add", "path": "/l/-", "value": "low"}]"#),
            file("2.json", "isto não é JSON"),
            file("3.json", r#"[{"op": "replace", "path": "/x", "value": "texto"}]"#), // o `parse` recusa
            file("4.json", "\u{feff}[{\"op\": \"replace\", \"path\": \"/x\", \"value\": 4}]"),
            dir.join("sumiu.json"),
        ];
        let parse = |v: &Value| v["x"].as_i64().map(|x| (x, v["l"].clone())).ok_or("x não é número");
        let doc = json!({"x": 0, "l": []});
        assert_eq!(merge_json(doc.clone(), &files, parse), Ok((4, json!(["low"]))));
        assert_eq!(merge_json(doc, &[], parse), Ok((0, json!([]))));
        assert_eq!(merge_json(json!({}), &files, parse), Err("x não é número"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
