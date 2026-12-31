//! Idioma dos diálogos dos mods ([`DialogueLanguage`], em Options > Idioma). No padrão, inglês, nada aqui muda: a fala é a do mod.
//!
//! Noutro idioma, cada arquivo de diálogo que a engine abre passa por [`localize`], e cada texto que um script escreve sozinho, por
//! [`line`]. A tradução vem, nesta ordem:
//!
//! 1. **do próprio mod**: o mesmo arquivo em `<pasta>/pt-BR/`, em `locales/pt-BR/`, ou `<arquivo>.pt-BR.json` ao lado; e os pacotes em
//!    `<mod>/translations/pt-BR/`;
//! 2. **dos pacotes** `translations/pt-BR/*.json`, na pasta de configuração do jogador e depois na do jogo ([`Pack`]);
//! 3. sem nenhuma, fica o texto do mod.
//!
//! Tudo é lido do disco ao abrir a conversa; no quadro só se consulta uma tabela. Um tradutor automático, se um dia houver, só precisa
//! gravar um pacote: a próxima conversa já o lê, e nenhum quadro espera por ele.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(not(test))]
use std::sync::atomic::{AtomicU8, Ordering};

use crate::assets;

/// Pasta dos pacotes.
pub const DIR: &str = "translations";
/// Um arquivo maior que isto não é um diálogo.
const MAX_BYTES: u64 = 4 << 20;
/// Pacotes lidos por pasta.
const MAX_PACKS: usize = 256;
/// Campos que guardam fala. O resto do JSON (nomes de animação, de som) nunca é traduzido.
const TEXT_KEYS: [&str; 6] = ["text", "dialogue", "dialog", "line", "lines", "message"];

/// O idioma das falas dos mods.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DialogueLanguage {
    /// A fala do mod, sem tocar nela.
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "pt-BR")]
    Portuguese,
}

impl DialogueLanguage {
    pub const ALL: [Self; 2] = [Self::English, Self::Portuguese];

    pub fn name(self) -> &'static str {
        match self {
            Self::English => "ENGLISH",
            Self::Portuguese => "PORTUGUÊS (BR)",
        }
    }

    pub fn next(self, delta: i32) -> Self {
        Self::ALL[(self as i32 + delta).rem_euclid(Self::ALL.len() as i32) as usize]
    }

    /// Como os arquivos dele se chamam, o preferido primeiro. Vazio = o original.
    fn tags(self) -> &'static [&'static str] {
        match self {
            Self::English => &[],
            Self::Portuguese => &["pt-BR", "pt_BR", "pt"],
        }
    }

    /// As próximas conversas são neste idioma.
    pub fn apply(self) {
        #[cfg(not(test))]
        LANGUAGE.store(self as u8, Ordering::Relaxed);
        #[cfg(test)]
        LANGUAGE.set(self);
    }

    pub fn current() -> Self {
        #[cfg(not(test))]
        return Self::ALL.get(LANGUAGE.load(Ordering::Relaxed) as usize).copied().unwrap_or_default();
        #[cfg(test)]
        LANGUAGE.get()
    }
}

#[cfg(not(test))]
static LANGUAGE: AtomicU8 = AtomicU8::new(0);
#[cfg(test)]
thread_local! {
    static LANGUAGE: std::cell::Cell<DialogueLanguage> = const { std::cell::Cell::new(DialogueLanguage::English) };
}

/// Um arquivo em `translations/<idioma>/`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Pack {
    /// Para quem lê o arquivo; a engine não usa.
    #[serde(rename = "name")]
    _name: String,
    /// Mods (pasta ou nome) a que ele se aplica. Vazio = qualquer um.
    pub mods: Vec<String>,
    /// Fala original -> traduzida, em qualquer arquivo.
    pub lines: HashMap<String, String>,
    /// O que vale só para um arquivo, pelo caminho dele no mod (`data/dialogue/x.json`).
    pub files: HashMap<String, FilePack>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilePack {
    pub lines: HashMap<String, String>,
    /// Campos a trocar no JSON depois de traduzido: objetos se juntam, e numa lista a chave é a posição (`{"dialogue": {"3": {...}}}`).
    pub patch: Value,
}

/// Os pacotes de um idioma, já com as chaves normalizadas.
#[derive(Default)]
struct Book {
    lang: DialogueLanguage,
    lines: HashMap<String, String>,
    files: HashMap<String, FilePack>,
}

thread_local! {
    static BOOK: RefCell<Rc<Book>> = RefCell::default();
}

/// Sem espaços nas pontas nem repetidos: é assim que as falas se comparam.
fn key(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `new` com os espaços das pontas de `old`: um pedaço de frase começa com o espaço que o separa do anterior.
fn padded(old: &str, new: &str) -> String {
    let start = &old[..old.len() - old.trim_start().len()];
    let end = &old[old.trim_end().len()..];
    format!("{start}{}{end}", new.trim())
}

/// O texto de um arquivo pequeno. `None` = não existe, é grande demais ou não é texto.
fn text_of(path: &Path) -> Option<String> {
    let small = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES);
    small.then(|| assets::read_text(path).ok()).flatten()
}

fn packs_in(dir: &Path) -> Vec<Pack> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| crate::compat::has_ext(p, "json")).collect();
    files.sort();
    files.truncate(MAX_PACKS);
    files
        .iter()
        .filter_map(|p| {
            crate::json::read(&text_of(p)?, &p.display()).map_err(|e| crate::song::warn_once(format!("[tradução] WARN arquivo=\"{}\" motivo=\"{e}\" ação=ignorado", p.display()))).ok()
        })
        .collect()
}

impl Book {
    /// `dirs`: a primeira que traduz uma fala vence.
    fn read(lang: DialogueLanguage, dirs: &[PathBuf], present: &dyn Fn(&str) -> bool) -> Self {
        let mut book = Self { lang, ..Default::default() };
        let keyed = |all: HashMap<String, String>| all.into_iter().filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty()).map(|(k, v)| (key(&k), v));
        for pack in dirs.iter().flat_map(|d| lang.tags().iter().flat_map(|t| packs_in(&d.join(DIR).join(t)))) {
            if !pack.mods.is_empty() && !pack.mods.iter().any(|m| present(m)) {
                continue;
            }
            for (k, v) in keyed(pack.lines) {
                book.lines.entry(k).or_insert(v);
            }
            for (rel, f) in pack.files {
                let own = book.files.entry(rel.trim_start_matches('/').to_lowercase()).or_default();
                for (k, v) in keyed(f.lines) {
                    own.lines.entry(k).or_insert(v);
                }
                if own.patch.is_null() {
                    own.patch = f.patch;
                }
            }
        }
        book
    }

    fn find(&self, own: Option<&FilePack>, text: &str) -> Option<String> {
        let k = key(text);
        let found = own.and_then(|f| f.lines.get(&k)).or_else(|| self.lines.get(&k))?;
        Some(padded(text, found))
    }
}

/// Lê os pacotes outra vez: chamado ao abrir uma conversa, para o que mudou no disco valer sem fechar o jogo.
pub fn refresh() {
    let lang = DialogueLanguage::current();
    let book = if lang.tags().is_empty() {
        Book::default()
    } else {
        let owners = assets::mod_owners();
        let mods = assets::mods();
        let here = std::iter::once(crate::settings::config_dir()).chain([PathBuf::from(".")]);
        let dirs: Vec<PathBuf> = mods.active().map(|m| m.path.clone()).chain(here).collect();
        let present = |name: &str| owners.iter().any(|o| [&o.folder, &o.name].iter().any(|n| n.eq_ignore_ascii_case(name.trim())));
        Book::read(lang, &dirs, &present)
    };
    BOOK.set(Rc::new(book));
}

fn book() -> Rc<Book> {
    if BOOK.with_borrow(|b| b.lang != DialogueLanguage::current()) {
        refresh();
    }
    BOOK.with_borrow(Rc::clone)
}

/// A fala `text` no idioma escolhido. `None` = não há tradução, ou ele é o original.
pub fn line(text: &str) -> Option<String> {
    if DialogueLanguage::current().tags().is_empty() || text.trim().is_empty() {
        return None;
    }
    book().find(None, text)
}

/// O arquivo que o próprio mod traz para `path` (`rel` dentro dele) num dos `tags`.
fn native(path: &Path, rel: &str, tags: &[&str]) -> Option<PathBuf> {
    let (dir, name) = (path.parent()?, path.file_name()?.to_str()?);
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    // A raiz do mod: o caminho sem `rel`.
    let root = path.ancestors().nth(Path::new(rel).components().count())?;
    // `data/dialogue/<idioma>/pasta/x.json`, com a pasta dos diálogos inteira copiada.
    let deep = rel.split('/').position(|p| p.eq_ignore_ascii_case("dialogue")).map(|i| {
        let all: Vec<&str> = rel.split('/').collect();
        (all[..=i].join("/"), all[i + 1..].join("/"))
    });
    let mut wanted = Vec::new();
    for tag in tags {
        wanted.push((dir, format!("{tag}/{name}")));
        if let Some((a, b)) = &deep {
            wanted.push((root, format!("{a}/{tag}/{b}")));
        }
        wanted.push((root, format!("locales/{tag}/{rel}")));
        wanted.extend(['.', '-', '_'].map(|sep| (dir, format!("{stem}{sep}{tag}.{ext}"))));
    }
    wanted.into_iter().find_map(|(base, rel)| assets::find_case_insensitive(base, &rel)).filter(|p| p.is_file() && p != path)
}

/// Uma tabela `{"original": "tradução"}`, e não um diálogo inteiro.
fn table(v: &Value) -> Option<HashMap<String, String>> {
    let all = v.as_object()?;
    let pairs: HashMap<_, _> = all.iter().filter_map(|(k, v)| Some((key(k), v.as_str()?.to_owned()))).collect();
    (!pairs.is_empty() && pairs.len() == all.len()).then_some(pairs)
}

/// Troca as falas de `v`. `spoken`: o campo em que ele está guarda fala.
fn translate(v: &mut Value, spoken: bool, find: &dyn Fn(&str) -> Option<String>) {
    match v {
        Value::String(s) if spoken => {
            if let Some(new) = find(s) {
                *s = new;
            }
        }
        Value::Array(all) => all.iter_mut().for_each(|v| translate(v, spoken, find)),
        Value::Object(all) => all.iter_mut().for_each(|(k, v)| translate(v, TEXT_KEYS.iter().any(|t| k.eq_ignore_ascii_case(t)), find)),
        _ => {}
    }
}

fn merge(into: &mut Value, patch: &Value) {
    let Value::Object(fields) = patch else {
        if !patch.is_null() {
            *into = patch.clone();
        }
        return;
    };
    if let Value::Array(all) = into {
        for (k, v) in fields {
            if let Some(slot) = k.parse::<usize>().ok().and_then(|i| all.get_mut(i)) {
                merge(slot, v);
            }
        }
        return;
    }
    if !into.is_object() {
        *into = Value::Object(Default::default());
    }
    if let Value::Object(own) = into {
        for (k, v) in fields {
            merge(own.entry(k.clone()).or_insert(Value::Null), v);
        }
    }
}

/// O texto do arquivo de diálogo `path` no idioma escolhido. `rel`: o caminho dele dentro do mod. O que não se traduz, ou não se
/// entende, volta como veio.
pub fn localize<'a>(rel: &str, path: &Path, text: &'a str) -> Cow<'a, str> {
    let tags = DialogueLanguage::current().tags();
    if tags.is_empty() {
        return Cow::Borrowed(text);
    }
    let book = book();
    let read = |p: &Path| {
        let own = text_of(p)?;
        crate::json::read::<Value>(&own, &p.display()).map_err(|e| crate::song::warn_once(format!("[tradução] WARN arquivo=\"{}\" motivo=\"{e}\" ação=ignorado", p.display()))).ok()
    };
    let native = native(path, rel, tags).and_then(|p| read(&p));
    let (mut json, own_table) = match native {
        Some(v) => match table(&v) {
            Some(t) => (None, t),
            None => (Some(v), HashMap::new()),
        },
        None => (None, HashMap::new()),
    };
    let whole = json.is_some();
    if json.is_none() {
        json = crate::json::read(text, &path.display()).ok();
    }
    let Some(mut json) = json else { return Cow::Borrowed(text) };
    let own = book.files.get(&rel.to_lowercase());
    let before = json.clone();
    translate(&mut json, false, &|s| own_table.get(&key(s)).map(|t| padded(s, t)).or_else(|| book.find(own, s)));
    // Os ajustes do pacote são para a fala dele, e não para um arquivo que o mod já trouxe pronto.
    if let Some(f) = own.filter(|_| !whole) {
        merge(&mut json, &f.patch);
    }
    if !whole && json == before {
        return Cow::Borrowed(text);
    }
    Cow::Owned(json.to_string())
}

/// As falas de um diálogo, como estão no arquivo: o ponto de partida de um pacote (`examples/dialogue_pack.rs`).
pub fn spoken(text: &str) -> Vec<String> {
    let Ok(mut v) = crate::json::from_str::<Value>(text) else { return Vec::new() };
    let all = RefCell::new(Vec::new());
    translate(&mut v, false, &|s| {
        let k = key(s);
        let mut all = all.borrow_mut();
        // Reticências sozinhas não se traduzem.
        if k.chars().any(char::is_alphanumeric) && !all.contains(&k) {
            all.push(k);
        }
        None
    });
    all.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("moonlua-dl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (rel, text) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        root
    }

    const REL: &str = "data/dialogue/bate-papo/um.json";
    const TALK: &str = r#"{"dialogue":[{"speaker":"Hello.","talkSuffix":"Hello.","textData":{"size":60},"text":["Hello.", " How are you?"]},{"text":["Bye"]}]}"#;

    fn texts(json: &str) -> Vec<String> {
        let v: Value = serde_json::from_str(json).unwrap();
        v["dialogue"].as_array().unwrap().iter().flat_map(|e| e["text"].as_array().unwrap()).map(|t| t.as_str().unwrap().to_owned()).collect()
    }

    fn with_book(root: &Path, present: &dyn Fn(&str) -> bool) {
        DialogueLanguage::Portuguese.apply();
        BOOK.set(Rc::new(Book::read(DialogueLanguage::Portuguese, &[root.to_path_buf()], present)));
    }

    #[test]
    fn english_never_touches_the_mod() {
        let pack = r#"{"lines":{"Hello.":"Olá."}}"#;
        let root = tmp("en", &[(REL, TALK), ("translations/pt-BR/a.json", pack), ("data/dialogue/bate-papo/pt-BR/um.json", r#"{"dialogue":[]}"#)]);
        DialogueLanguage::English.apply();
        assert!(matches!(localize(REL, &root.join(REL), TALK), Cow::Borrowed(t) if t == TALK));
        assert_eq!(line("Hello."), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_pack_translates_only_speech_and_the_rest_stays() {
        let pack = r#"{"lines":{"Hello.":"Olá.","how  are you?":"x","How are you?":"Tudo bem?"},
            "files":{"data/dialogue/bate-papo/um.json":{"lines":{"Hello.":"Oi."},"patch":{"dialogue":{"0":{"textData":{"size":40}},"9":{"a":1}}}}}}"#;
        let root = tmp("pack", &[(REL, TALK), ("translations/pt-BR/a.json", pack), ("translations/pt-BR/z.json", "{quebrado")]);
        with_book(&root, &|_| false);
        let out = localize(REL, &root.join(REL), TALK).into_owned();
        assert_eq!(texts(&out), ["Oi.", " Tudo bem?", "Bye"], "o do arquivo vence, o espaço fica, e o que falta é o original");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!((&v["dialogue"][0]["speaker"], &v["dialogue"][0]["talkSuffix"], &v["dialogue"][0]["textData"]["size"]), (&"Hello.".into(), &"Hello.".into(), &40.into()));
        assert_eq!((line(" Hello. "), line("Nada")), (Some(" Olá. ".into()), None));
        // O que não é JSON volta como veio.
        assert_eq!(localize("x.txt", &root.join("x.txt"), "Hello."), "Hello.");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_mods_own_translation_comes_first() {
        let pack = r#"{"lines":{"Hello.":"PACOTE","Bye":"Tchau"},"files":{"data/dialogue/bate-papo/um.json":{"patch":{"dialogue":{"0":{"textData":{"size":1}}}}}}}"#;
        let whole = r#"{"dialogue":[{"text":["Do mod"]},{"text":["Bye"]}]}"#;
        for place in ["data/dialogue/bate-papo/pt-BR/um.json", "data/dialogue/pt_br/bate-papo/um.json", "locales/pt/data/dialogue/bate-papo/um.json", "data/dialogue/bate-papo/um-pt.json"] {
            let root = tmp("own", &[(REL, TALK), ("translations/pt-BR/a.json", pack), (place, whole)]);
            with_book(&root, &|_| false);
            let out = localize(REL, &root.join(REL), TALK).into_owned();
            assert_eq!(texts(&out), ["Do mod", "Tchau"], "{place}");
            assert!(!out.contains("textData"), "o ajuste do pacote não é para o arquivo do mod");
            let _ = std::fs::remove_dir_all(root);
        }
        // Uma tabela ao lado: vale fala por fala, e o resto vem do pacote.
        let root = tmp("table", &[(REL, TALK), ("translations/pt-BR/a.json", pack), ("data/dialogue/bate-papo/um.pt-BR.json", r#"{"Hello.":"Da tabela"}"#)]);
        with_book(&root, &|_| false);
        assert_eq!(texts(&localize(REL, &root.join(REL), TALK)), ["Da tabela", " How are you?", "Tchau"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pack_for_one_mod_stays_out_of_the_others() {
        let root = tmp("who", &[("translations/pt/a.json", r#"{"mods":["Meu Mod"],"lines":{"Hello.":"Olá."}}"#)]);
        with_book(&root, &|_| false);
        assert_eq!(line("Hello."), None);
        with_book(&root, &|m| m == "Meu Mod");
        assert_eq!(line("Hello."), Some("Olá.".into()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn lists_what_there_is_to_translate() {
        assert_eq!(spoken(TALK), ["Hello.", "How are you?", "Bye"]);
        assert!(spoken("...").is_empty() && spoken(r#"{"text":["... "]}"#).is_empty());
    }
}
