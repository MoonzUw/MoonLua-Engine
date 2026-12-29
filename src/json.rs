//! JSON dos mods como a Psych e a comunidade o escrevem: vírgula sobrando, comentários, aspas simples, chave sem aspas, quebra de
//! linha dentro de um texto e campo repetido. Um arquivo certo passa direto pelo `serde_json`; o torto é aceito com um `WARN`, e só
//! o que nem assim tem sentido é recusado, com o erro do original.

use serde::de::{DeserializeOwned, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::cell::RefCell;
use std::fmt;

/// Lê `text` como `T`. `what` = o arquivo, para o aviso.
pub fn read<T: DeserializeOwned>(text: &str, what: &dyn fmt::Display) -> Result<T, serde_json::Error> {
    let text = text.trim_start_matches('\u{feff}').trim_end_matches(|c: char| c == '\0' || c.is_whitespace());
    let error = match serde_json::from_str(text) {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    let Some((value, repeated)) = lax(text) else { return Err(error) };
    let Ok(v) = serde_json::from_value(value) else { return Err(error) };
    let why = if repeated.is_empty() { error.to_string() } else { format!("campo repetido: {}", repeated.join(", ")) };
    crate::song::warn_once(format!("[json] WARN: {what}: {why}; aceito assim mesmo"));
    Ok(v)
}

/// Como [`read`], para quem não tem o nome do arquivo: o aviso mostra o começo do texto.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, serde_json::Error> {
    struct Start<'a>(&'a str);
    impl fmt::Display for Start<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("`")?;
            self.0.split_whitespace().take(6).try_for_each(|w| write!(f, "{} ", w.chars().take(24).collect::<String>()))?;
            f.write_str("...`")
        }
    }
    read(text, &Start(text))
}

/// O valor do texto consertado e os campos repetidos. `None` = não é JSON nem com boa vontade.
fn lax(text: &str) -> Option<(Value, Vec<String>)> {
    REPEATED.with_borrow_mut(Vec::clear);
    let parse = |t: &str| Keep.deserialize(&mut serde_json::Deserializer::from_str(t)).ok();
    // Sobra depois do último `}`: o jogo base cortava ao ler, então ninguém notava.
    let v = parse(text).or_else(|| parse(&clean(text))).filter(|v| v.is_object() || v.is_array())?;
    let mut repeated = REPEATED.with_borrow_mut(std::mem::take);
    repeated.sort();
    repeated.dedup();
    Some((v, repeated))
}

thread_local! {
    static REPEATED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `Value` em que um campo repetido fica com o último valor que não é `null`.
#[derive(Clone, Copy)]
struct Keep;

impl<'de> DeserializeSeed<'de> for Keep {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Keep {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Number::from_f64(v).map_or(Value::Null, Value::Number))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = a.next_element_seed(Keep)? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some(k) = a.next_key::<String>()? {
            let v = a.next_value_seed(Keep)?;
            if out.contains_key(&k) {
                REPEATED.with_borrow_mut(|r| r.push(k.clone()));
                if v.is_null() {
                    continue;
                }
            }
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }
}

/// O mesmo JSON sem comentários nem vírgulas sobrando, com todos os textos entre aspas duplas.
fn clean(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    // Próximo caractere que não é espaço nem comentário.
    let skip = |mut i: usize| {
        loop {
            match (c.get(i), c.get(i + 1)) {
                (Some(a), _) if a.is_whitespace() => i += 1,
                (Some('/'), Some('/')) => i += c[i..].iter().take_while(|x| **x != '\n').count(),
                (Some('/'), Some('*')) => {
                    let end = c[i + 2..].windows(2).position(|w| w == ['*', '/']);
                    i = end.map_or(c.len(), |e| i + e + 4);
                }
                _ => return i,
            }
        }
    };
    let mut i = 0;
    while i < c.len() {
        let next = skip(i);
        if next > i {
            out.push(if c[i..next].contains(&'\n') { '\n' } else { ' ' });
            i = next;
            continue;
        }
        match c[i] {
            q @ ('"' | '\'') => {
                out.push('"');
                i += 1;
                while let Some(&x) = c.get(i).filter(|x| **x != q) {
                    match x {
                        '\\' => {
                            i += 1;
                            match c.get(i) {
                                Some('\'') => out.push('\''),
                                Some(e @ ('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u')) => out.extend(['\\', *e]),
                                Some(e) => out.extend(['\\', '\\', *e]),
                                None => {}
                            }
                        }
                        '"' => out.push_str("\\\""),
                        '\n' => out.push_str("\\n"),
                        '\r' => {}
                        '\t' => out.push_str("\\t"),
                        x if x.is_control() => {}
                        x => out.push(x),
                    }
                    i += 1;
                }
                out.push('"');
                i += 1;
            }
            ',' => {
                // Só fica a que separa duas coisas.
                i += 1;
                let after = c.get(skip(i));
                if after.is_some_and(|a| !matches!(a, '}' | ']' | ',')) && !out.trim_end().ends_with(['{', '[']) {
                    out.push(',');
                }
            }
            x if x.is_alphabetic() || matches!(x, '_' | '$') => {
                let end = i + c[i..].iter().take_while(|x| x.is_alphanumeric() || matches!(x, '_' | '$' | '-')).count();
                let word: String = c[i..end].iter().collect();
                match word.as_str() {
                    _ if c.get(skip(end)) == Some(&':') => out.extend(["\"", &word, "\""]),
                    "NaN" | "Infinity" | "undefined" => out.push_str("null"),
                    _ => out.push_str(&word),
                }
                i = end;
            }
            x => {
                out.push(x);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok(text: &str) -> Value {
        read(text, &"teste").unwrap_or_else(|e| panic!("{e}: {text}"))
    }

    #[test]
    fn the_silly_billy_pack_is_accepted() {
        let pack = "{\r\n\t\"name\": \"Silly Billy\",\r\n\t\"description\": \"a, b\\n\\nLOOK\",\r\n\t\"restart\":false,\r\n\t\"color\": [170, 0, 255],\r\n}\r\n";
        assert_eq!(ok(pack), json!({"name": "Silly Billy", "description": "a, b\n\nLOOK", "restart": false, "color": [170, 0, 255]}));
    }

    #[test]
    fn comments_quotes_and_loose_keys() {
        assert_eq!(ok("{ // um\n 'a': \"http://x//y /* não */\", /* dois\n */ b: [1,2,,], $c: undefined, \"d\": 'diz \"oi\"', }"),
            json!({"a": "http://x//y /* não */", "b": [1, 2], "$c": null, "d": "diz \"oi\""}));
        assert_eq!(ok("{\"a\": \"linha 1\nlinha 2\", \"p\": \"C:\\mods\"}"), json!({"a": "linha 1\nlinha 2", "p": "C:\\mods"}));
        assert_eq!(ok("[1, 2,]"), json!([1, 2]));
        assert_eq!(ok("{\"a\":1}\0\0"), json!({"a": 1}));
    }

    #[test]
    fn a_repeated_field_keeps_the_last_value_that_says_something() {
        #[derive(serde::Deserialize, Debug, PartialEq)]
        #[serde(rename_all = "camelCase")]
        struct Song {
            gf_version: Option<String>,
            bpm: f64,
        }
        let read = |t: &str| super::read::<Song>(t, &"teste").expect("lido");
        assert_eq!(read(r#"{"gfVersion":"gf","bpm":1,"gfVersion":null}"#).gf_version.as_deref(), Some("gf"));
        assert_eq!(read(r#"{"gfVersion":"gf","bpm":1,"gfVersion":"nene"}"#).gf_version.as_deref(), Some("nene"));
    }

    #[test]
    fn nonsense_is_still_refused_with_the_original_error() {
        for t in ["", "{", "oi", "{\"a\" 1}", "{\"a\": [1, 2}", "// só um comentário"] {
            assert!(read::<Value>(t, &"teste").is_err(), "{t}");
        }
        assert!(read::<Value>("{\"a\": 1,, \"b\" 2}", &"x").unwrap_err().to_string().contains("line 1"));
        let deep = "[".repeat(5000);
        assert!(read::<Value>(&deep, &"x").is_err());
    }
}
