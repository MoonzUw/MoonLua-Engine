//! Números copiados de um script para um JSON da engine: o JSON diz de que função cada um saiu e o resumo dela. Se o autor mudar a
//! função, o log avisa que os números podem estar velhos. Espaço, comentário e linha em branco não contam como mudança.
//!
//! ```json
//! "from": [{ "file": "Modulo.hxc", "function": "startAttack", "hash": "9f3c..." }]
//! ```
//!
//! `cargo run --example check_mod_data -- mods/<mod>` confere tudo de uma vez; com `--update`, regrava os resumos.

use crate::compat::fnv64;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Origin {
    /// Relativo à raiz do mod.
    pub file: String,
    /// Vazio = o arquivo inteiro.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub function: String,
    pub hash: String,
}

/// O que há de diferente numa origem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drift {
    /// O script ou a função não existe mais.
    Gone,
    /// Mudou: o resumo de agora.
    Changed(String),
}

/// O código sem comentários nem espaços.
fn squeeze(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut it = src.chars().peekable();
    let mut quote = None;
    while let Some(c) = it.next() {
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                out.extend(it.next());
            } else if c == q {
                quote = None;
            }
        } else if c == '/' && it.peek() == Some(&'/') {
            for c in it.by_ref() {
                if c == '\n' {
                    break;
                }
            }
        } else if c == '/' && it.peek() == Some(&'*') {
            it.next();
            let mut last = ' ';
            for c in it.by_ref() {
                if last == '*' && c == '/' {
                    break;
                }
                last = c;
            }
        } else if !c.is_whitespace() {
            quote = matches!(c, '"' | '\'').then_some(c);
            out.push(c);
        }
    }
    out
}

/// Resumo de uma função de `src` (ou dele inteiro).
pub fn hash_of(src: &str, function: &str) -> Option<String> {
    let body = if function.is_empty() { squeeze(src) } else { squeeze(crate::hx_read::Script::parse(src).body(function)?) };
    Some(format!("{:016x}", fnv64(body.as_bytes())))
}

fn read(root: &Path, file: &str) -> Option<String> {
    let safe = !file.is_empty() && file.split(['/', '\\']).all(|p| crate::script_entry::safe_name(p));
    let path: PathBuf = safe.then(|| crate::assets::find_case_insensitive(root, file))??;
    std::fs::read(path).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// `None` = igual ao de quando os números foram copiados.
pub fn drift_of(root: &Path, o: &Origin) -> Option<Drift> {
    match read(root, &o.file).and_then(|src| hash_of(&src, &o.function)) {
        None => Some(Drift::Gone),
        Some(now) if now != o.hash => Some(Drift::Changed(now)),
        Some(_) => None,
    }
}

/// Avisa, uma vez por execução, das origens de `what` que mudaram. Devolve quantas.
pub fn check(root: &Path, what: &str, from: &[Origin]) -> usize {
    let mut n = 0;
    for o in from {
        let Some(d) = drift_of(root, o) else { continue };
        n += 1;
        let at = if o.function.is_empty() { o.file.clone() } else { format!("{} ({})", o.file, o.function) };
        let why = if d == Drift::Gone { "não existe mais" } else { "mudou" };
        crate::song::warn_once(format!("[drift] WARN: {what}: {at} {why} no mod; os números copiados dele podem estar velhos"));
    }
    n
}

/// O mod em `root` tem isto? Procura nas pastas dele mesmo, sem depender de ele estar ligado no menu de mods, e só depois no que o
/// jogo está usando (a arte comum, que um mod pode aproveitar).
pub fn mod_has(root: &Path, a: crate::encounter::Asset) -> bool {
    use crate::encounter::Asset;
    let roots = crate::mods::roots_of(root);
    let find = |kind: &str, name: &str, ext: &[&str]| -> Option<PathBuf> {
        // `shared:cup/x`: a biblioteca é uma das raízes.
        let name = name.rsplit(':').next().unwrap_or(name);
        ext.iter().find_map(|e| crate::assets::find_in(&roots, &format!("{kind}/{name}.{e}"))).filter(|p| p.is_file())
    };
    let image = |i: &str| find("images", i, &["png", "webp", "jpg", "jpeg"]).or_else(|| crate::stage::find_layer_image(i, None));
    match a {
        Asset::Image(i) => image(i).is_some(),
        Asset::Clip(i, prefix) => {
            let atlas = |p: PathBuf| ["xml", "txt"].iter().find_map(|e| crate::sparrow::SparrowAtlas::from_file(p.with_extension(e)).ok());
            image(i).and_then(atlas).is_some_and(|x| !x.frames_with_prefix(prefix).is_empty())
        }
        Asset::Sound(s) => find("sounds", s, &["ogg"]).is_some() || crate::assets::find_sound(s.rsplit(':').next().unwrap_or(s)).is_some(),
    }
}

/// Um arquivo da engine para um mod e o que há de errado com ele.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    pub path: PathBuf,
    /// Relativo à raiz do mod.
    pub rel: String,
    pub problems: Vec<String>,
    /// `(resumo antigo, de agora)` do que mudou.
    pub changed: Vec<(Origin, String)>,
}

/// Confere todos os arquivos da engine (`encounters.json`, `notekinds.json`, `modifiers.json`) do mod em `root`, os do overlay
/// incluídos. `has(nome da música ou do cenário, o que as regras pedem)` procura a arte e os sons.
pub fn check_mod(root: &Path, has: &dyn Fn(crate::encounter::Asset) -> bool) -> Vec<Checked> {
    let mut found: Vec<(PathBuf, String)> = Vec::new();
    for base in crate::mods::overlay_of(root).into_iter().chain([root.to_path_buf()]) {
        let mut push = |rel: String| {
            let p = base.join(&rel);
            // O do overlay esconde o do mod.
            if p.is_file() && !found.iter().any(|f| f.1 == rel) {
                found.push((p, rel));
            }
        };
        for d in crate::compat::entries(&base.join("data/songs")) {
            push(format!("data/songs/{}/encounters.json", d.file_name().unwrap_or_default().to_string_lossy()));
        }
        for f in crate::compat::entries(&base.join("data/stages")) {
            let name = crate::compat::lower(&f);
            if name.ends_with(".encounters.json") {
                push(format!("data/stages/{}", f.file_name().unwrap_or_default().to_string_lossy()));
            }
        }
        push(format!("data/{}", crate::note_kinds::FILE));
        push(crate::modifiers::FILE.into());
    }
    let check = |(path, rel): (PathBuf, String)| {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let (mut problems, mut from) = (Vec::new(), Vec::new());
        if rel == crate::modifiers::FILE {
            match crate::modifiers::ModLevels::parse(&text) {
                Some(m) => from = m.from,
                None => problems.push("JSON inválido".to_string()),
            }
        } else if rel.ends_with(crate::note_kinds::FILE) {
            match crate::note_kinds::KindsFile::parse(&text) {
                Some(k) => {
                    let images = k.stain.iter().flat_map(|s| &s.images);
                    problems.extend(images.filter(|i| !has(crate::encounter::Asset::Image(i))).map(|i| format!("falta imagem {i}")));
                    from = k.from;
                }
                None => problems.push("JSON inválido".to_string()),
            }
        } else {
            for level in [crate::modifiers::Mechanics::Standard, crate::modifiers::Mechanics::Hell] {
                // A dificuldade não importa aqui: as regras de todas são conferidas.
                match crate::encounter::Rules::parse_any(&text, level) {
                    Some(r) => {
                        problems.extend(r.missing(has).into_iter().map(|m| format!("falta {m}")));
                        from = r.from;
                    }
                    None => problems.push(format!("JSON inválido ({})", level.id())),
                }
            }
        }
        problems.sort();
        problems.dedup();
        let mut changed = Vec::new();
        for o in from {
            match drift_of(root, &o) {
                Some(Drift::Changed(now)) => changed.push((o, now)),
                Some(Drift::Gone) => problems.push(format!("{} {}: não existe mais no mod", o.file, o.function)),
                None => {}
            }
        }
        Checked { path, rel, problems, changed }
    };
    found.into_iter().map(check).collect()
}

/// Regrava os resumos que mudaram em `c`.
pub fn update(c: &Checked) -> std::io::Result<()> {
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&c.path)?)?;
    for o in v.get_mut("from").and_then(serde_json::Value::as_array_mut).into_iter().flatten() {
        let same = |a: &str, b: &str| o.get(a).and_then(serde_json::Value::as_str).unwrap_or_default() == b;
        if let Some((_, now)) = c.changed.iter().find(|(old, _)| same("file", &old.file) && same("function", &old.function)) {
            o["hash"] = now.as_str().into();
        }
    }
    std::fs::write(&c.path, format!("{v:#}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::Tmp;

    const SRC: &str = "class A extends Module {\n  function hit() {\n    // vida\n    life -= 0.4; /* x */ play('a // b');\n  }\n  function other() { x = 1; }\n}";

    #[test]
    fn only_a_real_change_counts() {
        let h = hash_of(SRC, "hit").expect("função");
        let spaced = SRC.replace("life -= 0.4;", "life   -=\n 0.4;").replace("// vida", "// outra coisa");
        assert_eq!(hash_of(&spaced, "hit"), Some(h.clone()));
        assert_eq!(hash_of(&SRC.replace("x = 1", "x = 2"), "hit"), Some(h.clone()), "outra função");
        assert_ne!(hash_of(&SRC.replace("0.4", "0.5"), "hit"), Some(h.clone()));
        assert_ne!(hash_of(&SRC.replace("a // b", "a // c"), "hit"), Some(h), "dentro de um texto conta");
        assert_eq!(hash_of(SRC, "nada"), None);
    }

    #[test]
    fn a_whole_mod_is_checked_with_its_overlay() {
        let h = hash_of(SRC, "hit").expect("função");
        let enc = |hash: &str| format!(r#"{{"stain":{{"images":["existe","falta"]}},"runners":[{{"image":"existe","clips":{{"left":{{"prefix":"sem"}}}},"steps":[[9,3]]}}],"from":[{{"file":"Mod.hxc","function":"hit","hash":"{hash}"}}]}}"#);
        let t = Tmp::new("confere", &[
            ("mods/m/Mod.hxc", SRC),
            ("mods/m/data/songs/a/encounters.json", "{quebrado"),
            ("mods/.overlay/m/data/songs/a/encounters.json", &enc("velho")),
            ("mods/m/data/songs/b/encounters.json", &enc(&h)),
            ("mods/m/data/notekinds.json", r#"{"kinds":{"x":{"nada":1}}}"#),
        ]);
        let has = |a: crate::encounter::Asset| matches!(a, crate::encounter::Asset::Image("existe"));
        let all = check_mod(&t.0.join("mods/m"), &has);
        assert_eq!(all.iter().map(|c| c.rel.as_str()).collect::<Vec<_>>(), ["data/songs/a/encounters.json", "data/songs/b/encounters.json", "data/notekinds.json"]);
        assert!(all[0].path.starts_with(t.0.join("mods/.overlay")), "o do overlay vence");
        assert_eq!(all[1].problems, ["falta animação `sem` de existe", "falta imagem falta", "falta trecho de steps ao contrário: [9.0, 3.0]"]);
        assert_eq!((all[0].changed.len(), all[1].changed.len(), all[2].problems.len()), (1, 0, 1));
        update(&all[0]).expect("regravar");
        assert!(check_mod(&t.0.join("mods/m"), &has)[0].changed.is_empty());
    }

    #[test]
    fn a_disabled_mod_still_has_its_own_files() {
        use crate::encounter::Asset;
        let sheet = r#"<TextureAtlas imagePath="Tiro.png"><SubTexture name="bala0000" x="0" y="0" width="1" height="1"/></TextureAtlas>"#;
        // Fora da pasta do jogo: nenhuma busca global o encontraria.
        let t = Tmp::new("desligado", &[
            ("mods/m/images/bendy/Damage01.png", ""),
            ("mods/m/images/cup/Tiro.png", ""),
            ("mods/m/images/cup/Tiro.xml", sheet),
            ("mods/m/shared/images/bonus/Fisher.png", ""),
            ("mods/m/sounds/bendy/butcherSounds/Hurt01.ogg", ""),
            ("mods/m/shared/sounds/cup/parry.ogg", ""),
            ("mods/.overlay/m/images/meu.png", ""),
        ]);
        let has = |a: Asset| mod_has(&t.0.join("mods/m"), a);
        for i in ["bendy/Damage01", "BENDY/damage01", "shared:bonus/Fisher", "bonus/Fisher", "meu"] {
            assert!(has(Asset::Image(i)), "{i}");
        }
        assert!(has(Asset::Clip("cup/Tiro", "bala")) && !has(Asset::Clip("cup/Tiro", "outra")));
        assert!(has(Asset::Sound("bendy/butcherSounds/Hurt01")) && has(Asset::Sound("cup/parry")) && has(Asset::Sound("shared:cup/parry")));
        assert!(!has(Asset::Image("bendy/Damage02-nao-existe")) && !has(Asset::Sound("nada-disso")));
    }

    #[test]
    fn a_changed_or_missing_script_is_reported() {
        let t = Tmp::new("drift", &[("Mod.hxc", SRC)]);
        let o = |f: &str, file: &str| Origin { file: file.into(), function: f.into(), hash: hash_of(SRC, "hit").expect("função") };
        assert_eq!(check(&t.0, "x", &[o("hit", "Mod.hxc")]), 0);
        assert_eq!(drift_of(&t.0, &o("nada", "Mod.hxc")), Some(Drift::Gone));
        assert_eq!(drift_of(&t.0, &o("hit", "../Mod.hxc")), Some(Drift::Gone));
        std::fs::write(t.0.join("Mod.hxc"), SRC.replace("0.4", "0.9")).expect("mudar");
        assert!(matches!(drift_of(&t.0, &o("hit", "Mod.hxc")), Some(Drift::Changed(_))));
        assert_eq!(check(&t.0, "x", &[o("hit", "Mod.hxc")]), 1);
    }
}
