//! O texto de um script `.hxc` pronto para o [`Class::parse_full`]: sem os blocos `#if`, com os textos `'a${b}c'` virados em somas; e onde
//! está a classe que um script pede pelo nome.

use std::path::{Path, PathBuf};

use crate::assets;
use crate::hx_read::is_word;
use crate::script_entry::read_script;
use crate::stage_setup::parse::Class;

/// Mais fundo que isto não é pasta de scripts, e mais que isto não são scripts de um mod.
const DEEP: usize = 6;
const MANY: usize = 1500;

/// As plataformas e recursos que valem aqui. O que não está na lista é falso.
const TRUE_FLAGS: [&str; 3] = ["desktop", "sys", "cpp"];

/// `mobile`, `!mobile`, `(a || !b)`.
fn holds(cond: &str) -> bool {
    let cond = cond.trim().trim_start_matches('(').trim_end_matches(')');
    cond.split("||").any(|any| {
        any.split("&&").all(|one| {
            let one = one.trim().trim_matches(['(', ')']).trim();
            let (word, not) = one.strip_prefix('!').map_or((one, false), |w| (w.trim(), true));
            TRUE_FLAGS.contains(&word) != not
        })
    })
}

/// O tamanho da condição no começo de `s`.
fn condition(s: &str) -> usize {
    let start = s.len() - s.trim_start_matches([' ', '\t']).len();
    let rest = &s[start..];
    let not = rest.len() - rest.trim_start_matches('!').len();
    if rest[not..].starts_with('(') {
        let mut depth = 0;
        for (i, c) in rest.char_indices().skip(not) {
            depth += i32::from(c == '(') - i32::from(c == ')');
            if depth == 0 {
                return start + i + 1;
            }
        }
        return s.len();
    }
    start + not + rest[not..].find(|c: char| !is_word(c)).unwrap_or(rest.len() - not)
}

/// Onde acaba o texto entre aspas que abre `s`, contando o que está dentro de um `${...}`.
fn string_end(s: &str) -> usize {
    let quote = s.chars().next().unwrap_or('"');
    let mut chars = s.char_indices().skip(1).peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => drop(chars.next()),
            '$' if quote == '\'' && s[i + 1..].starts_with('{') => {
                let end = i + 1 + braces_end(&s[i + 1..]);
                while chars.peek().is_some_and(|(k, _)| *k < end) {
                    chars.next();
                }
            }
            c if c == quote => return i + 1,
            _ => {}
        }
    }
    s.len()
}

/// Onde acaba o `{...}` que abre `s`.
fn braces_end(s: &str) -> usize {
    let (mut i, mut depth) = (0, 0);
    while let Some(c) = s[i..].chars().next() {
        match c {
            '"' | '\'' => {
                i += string_end(&s[i..]);
                continue;
            }
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += c.len_utf8();
    }
    s.len()
}

/// `'a${b}c$d'` como `('a' + (b) + 'c' + d)`. Sem nada a trocar, o mesmo texto.
fn unfold(s: &str, out: &mut String) {
    let Some(inner) = s.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')).filter(|r| r.contains('$')) else {
        return out.push_str(s);
    };
    out.push_str("('");
    let mut i = 0;
    while let Some(c) = inner[i..].chars().next() {
        let rest = &inner[i + c.len_utf8()..];
        if c == '\\' {
            let next = rest.chars().next().map_or(0, char::len_utf8);
            out.push_str(&inner[i..i + 1 + next]);
            i += 1 + next;
        } else if c != '$' {
            out.push(c);
            i += c.len_utf8();
        } else if rest.starts_with('$') {
            out.push('$');
            i += 2;
        } else if rest.starts_with('{') {
            let end = braces_end(rest);
            out.push_str("' + (");
            out.push_str(&prepare(rest.get(1..end.saturating_sub(1)).unwrap_or("")));
            out.push_str(") + '");
            i += 1 + end;
        } else {
            let end = rest.find(|c: char| !is_word(c)).unwrap_or(rest.len());
            if end == 0 {
                out.push('$');
            } else {
                out.push_str(&format!("' + {} + '", &rest[..end]));
            }
            i += 1 + end;
        }
    }
    out.push_str("')");
}

/// O script sem comentários nem `#if`, com os textos desdobrados.
pub(super) fn prepare(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    // Por `#if` aberto: `(vale agora, algum ramo já valeu)`.
    let mut open: Vec<(bool, bool)> = Vec::new();
    let mut i = 0;
    while let Some(c) = src[i..].chars().next() {
        let rest = &src[i..];
        let on = open.iter().all(|o| o.0);
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            i += rest.find("*/").map_or(rest.len(), |e| e + 2);
        } else if c == '"' || c == '\'' {
            let end = string_end(rest);
            if on {
                unfold(&rest[..end], &mut out);
            }
            i += end;
        } else if let Some(cond) = rest.strip_prefix("#if") {
            let n = condition(cond);
            let yes = holds(&cond[..n]);
            open.push((yes, yes));
            i += 3 + n;
        } else if let Some(cond) = rest.strip_prefix("#elseif") {
            let n = condition(cond);
            if let Some(o) = open.last_mut() {
                let yes = !o.1 && holds(&cond[..n]);
                *o = (yes, o.1 || yes);
            }
            i += 7 + n;
        } else if rest.starts_with("#else") {
            if let Some(o) = open.last_mut() {
                *o = (!o.1, true);
            }
            i += 5;
        } else if rest.starts_with("#end") {
            open.pop();
            i += 4;
        } else {
            if on {
                out.push(c);
            }
            i += c.len_utf8();
        }
    }
    out
}

pub(super) fn parse(src: &str) -> Option<Class> {
    Class::parse_full(&prepare(src))
}

/// `(nome, de quem herda)` da primeira classe do script.
fn header(src: &str) -> Option<(&str, &str)> {
    let line = src.lines().find_map(|l| l.trim_start().strip_prefix("class "))?;
    let mut words = line.split(|c: char| !is_word(c)).filter(|w| !w.is_empty());
    let name = words.next()?;
    Some((name, if words.next() == Some("extends") { words.next().unwrap_or("") } else { "" }))
}

/// Todos os `.hxc` das pastas `scripts/` em uso.
fn all_scripts() -> Vec<PathBuf> {
    let mut open: Vec<(PathBuf, usize)> = assets::find_all("scripts").into_iter().map(|d| (d, 0)).collect();
    let mut out = Vec::new();
    while let Some((dir, depth)) = open.pop() {
        for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if p.is_dir() {
                if depth < DEEP {
                    open.push((p, depth + 1));
                }
            } else if out.len() < MANY && p.extension().is_some_and(|e| e == "hxc") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// O script da classe `name`, que outro script cria com `new Nome(...)`.
pub(super) fn class_text(name: &str) -> Option<String> {
    let text = |p: &Path| read_script(p).filter(|t| header(t).is_some_and(|h| h.0 == name));
    // Quase sempre o arquivo tem o nome dela, ou um parecido: mas quem manda é a classe.
    all_scripts().iter().find_map(|p| text(p))
}

/// Os textos entre aspas, sem contas, dados a `call(` (`Paths.sound('x')`).
pub(super) fn literals<'a>(src: &'a str, call: &str) -> Vec<&'a str> {
    let after = src.match_indices(call).filter_map(|(i, _)| src[i + call.len()..].trim_start().strip_prefix('('));
    after.filter_map(|r| crate::script_entry::quoted(r.trim_start())).map(|(n, _)| n).filter(|n| !n.contains('$')).collect()
}

/// O que os scripts guardam em `FlxSave` quando o jogador ainda não escolheu nada: `(nome do arquivo, campo, valor)`.
type Saved = Vec<(String, String, serde_json::Value)>;

/// `save.data.sombras ??= true;`, com o nome dado em `save.bind('nome', ...)`.
fn defaults_in(text: &str) -> Saved {
    let name = text.split_once(".bind(").and_then(|(_, r)| crate::script_entry::quoted(r.trim_start())).map_or("", |q| q.0);
    let found = text.match_indices(".data.").filter_map(|(i, m)| {
        let (field, value) = text[i + m.len()..].split_once(';')?.0.split_once("??=")?;
        let (field, value) = (field.trim(), value.trim());
        let value = match value {
            "true" => true.into(),
            "false" => false.into(),
            v => match crate::script_entry::quoted(v) {
                Some((s, "")) => s.into(),
                _ => v.parse::<f64>().ok()?.into(),
            },
        };
        (!field.is_empty() && field.chars().all(is_word)).then(|| (name.to_owned(), field.to_owned(), value))
    });
    found.collect()
}

/// As opções que os mods em uso guardam, com o valor de fábrica delas.
pub(crate) fn saved() -> std::rc::Rc<Saved> {
    thread_local! {
        static SAVED: std::cell::RefCell<Option<(u64, std::rc::Rc<Saved>)>> = const { std::cell::RefCell::new(None) };
    }
    let now = assets::mods_generation();
    SAVED.with_borrow_mut(|s| {
        if s.as_ref().is_none_or(|s| s.0 != now) {
            let texts = all_scripts();
            let all = texts.iter().filter_map(|p| read_script(p)).filter(|t| t.contains("??=")).flat_map(|t| defaults_in(&t)).collect();
            *s = Some((now, std::rc::Rc::new(all)));
        }
        s.as_ref().map(|s| s.1.clone()).unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_and_strings_are_resolved_before_the_parser() {
        let flat = |s: &str| prepare(s).split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(flat("x = #if mobile 'a' #else 'b' #end;"), "x = 'b' ;");
        assert_eq!(flat("if (a #if (TOQUE || mobile) || (b && c) #end) d();"), "if (a ) d();");
        assert_eq!(flat("#if !mobile a(); #elseif desktop b(); #else c(); #end d();"), "a(); d();");
        assert_eq!(flat("p('x/$id-$i'); // 'nada'\nq(\"$$\");"), "p(('x/' + id + '-' + i + '')); q(\"$$\");");
        assert_eq!(flat("p('T${d.s ?? ''}');"), "p(('T' + (d.s ?? '') + ''));");
        assert_eq!(flat("p('R$$ ${f('}')}');"), "p(('R$ ' + (f('}')) + ''));");
        // Nada disto pode derrubar o jogo.
        for bad in ["'${", "'$", "#if", "#end #else", "'\\", "\"", "#if (", "'${'", "/*"] {
            prepare(bad);
        }
    }

    #[test]
    fn saved_options_start_with_the_value_the_mod_gives_them() {
        let t = "save.bind(\"Opcoes\", 'x'); save.data.a ??= true; save.data.b ??= 'Off'; save.data.c ??= 2; save.data.d ??= conta(); save.data.e = 1;";
        let v = |f: &str, v: serde_json::Value| ("Opcoes".to_owned(), f.to_owned(), v);
        assert_eq!(defaults_in(t), [v("a", true.into()), v("b", "Off".into()), v("c", 2.0.into())]);
        assert!(defaults_in(".data.").is_empty());
    }

    #[test]
    fn the_class_header_says_who_it_is() {
        assert_eq!(header("package a;\n class Fala extends FlxTypedSpriteGroup<X>\n{"), Some(("Fala", "FlxTypedSpriteGroup")));
        assert_eq!(header("class Fala {"), Some(("Fala", "")));
        assert_eq!(header("typedef X = {}"), None);
        assert_eq!(literals("a(Paths.sound('x/y')); b(Paths.sound('z$i')); Paths.sound(n)", "Paths.sound"), ["x/y"]);
    }
}
