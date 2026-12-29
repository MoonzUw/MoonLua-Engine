//! Quem é um mod, de uma versão para a outra. O id do GameBanana decide quando os dois lados o têm; depois a pasta; por último o
//! nome sem versão, pontuação nem o prefixo do jogo ([`canonical`]): `marios-madness-v2-0-1` e `Friday Night Funkin': Mario's
//! Madness` são o mesmo. O nome só vale se não houver dúvida: dois candidatos, nenhum.

use crate::assets::ModOwner;
use std::path::Path;

const MIN_NAME: usize = 3;
/// Nomes de modelo: não dizem de que mod é a pasta.
const GENERIC: [&str; 12] = ["name", "mod", "mods", "mod name", "new mod", "my mod", "template", "example", "untitled", "assets", "psych engine", "mod folder"];

fn is_number(t: &str) -> bool {
    !t.is_empty() && t.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// O nome (de `pack.json`, `meta.json` ou da pasta) sem o que muda de uma versão para outra. Vazio = não identifica ninguém.
pub fn canonical(name: &str) -> String {
    let low = name.trim().to_lowercase().replace(['\'', '’', '`', '´'], "");
    // `Mod (1)`: a cópia que o navegador ou o sistema fez.
    let low = match low.rsplit_once('(') {
        Some((head, tail)) if tail.trim_end_matches(')').trim().bytes().all(|b| b.is_ascii_digit()) && !head.trim().is_empty() => head.to_owned(),
        _ => low,
    };
    let words: Vec<&str> = low.split(|c: char| !(c.is_alphanumeric() || c == '.')).map(|w| w.trim_matches('.')).filter(|w| !w.is_empty()).collect();
    let mut words = &words[..];
    for prefix in [&["friday", "night", "funkin"][..], &["fnf"]] {
        words = words.strip_prefix(prefix).unwrap_or(words);
    }
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        let numbers = |from: usize| words[from..].iter().take_while(|w| is_number(w)).count();
        let tagged = w.strip_prefix('v').is_some_and(is_number);
        let spelled = ["v", "ver", "version", "versao", "versão"].contains(&w) && numbers(i + 1) > 0;
        // `2.0.1`, ou `2 0 1` no fim (a pasta trocou os pontos por traços). Um número só pode ser do nome: `Sonic 2`.
        let run = numbers(i);
        let bare = is_number(w) && (w.contains('.') || (run > 1 && i + run == words.len()));
        if !out.is_empty() && (tagged || spelled || bare) {
            i += usize::from(tagged || spelled);
            i += numbers(i);
            i += words[i.min(words.len())..].iter().take_while(|w| ["hotfix", "patch", "update", "release", "fix"].contains(w)).count();
            continue;
        }
        out.extend(w.split('.').filter(|p| !p.is_empty()).map(str::to_owned));
        i += 1;
    }
    let name = out.join(" ");
    if name.chars().count() < MIN_NAME || GENERIC.contains(&name.as_str()) { String::new() } else { name }
}

/// O que se sabe de um mod.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    pub gb_id: Option<u64>,
    pub folder: String,
    pub name: String,
}

impl From<&ModOwner> for Identity {
    fn from(o: &ModOwner) -> Self {
        Self { gb_id: o.gb_id, folder: o.folder.clone(), name: o.name.clone() }
    }
}

/// Quão certo é que dois registros são do mesmo mod.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    Name,
    Folder,
    GameBanana,
}

impl Identity {
    /// Do mod em `dir`, pelo que há no disco.
    pub fn of_dir(dir: &Path) -> Self {
        let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = crate::mods::name_of(dir).unwrap_or_else(|| folder.clone());
        Self { gb_id: gb_id_of(dir), folder, name }
    }

    fn names(&self) -> impl Iterator<Item = String> {
        [canonical(&self.name), canonical(&self.folder)].into_iter().filter(|n| !n.is_empty())
    }

    /// Nome de pasta ou chave que não muda entre versões. `None` = o nome não serve.
    pub fn slug(&self) -> Option<String> {
        self.names().next().map(|n| n.replace(' ', "-"))
    }

    pub fn same(&self, o: &Self) -> Option<Match> {
        match (self.gb_id, o.gb_id) {
            (Some(a), Some(b)) => return (a == b).then_some(Match::GameBanana),
            _ if !self.folder.is_empty() && self.folder.eq_ignore_ascii_case(&o.folder) => return Some(Match::Folder),
            _ => {}
        }
        self.names().any(|n| o.names().any(|m| n == m)).then_some(Match::Name)
    }

    /// Qual de `all` é este mod: o mais certo. Só pelo nome, tem de ser o único.
    pub fn find<K: Clone>(&self, all: &[(K, Identity)]) -> Option<K> {
        let found: Vec<(Match, &K)> = all.iter().filter_map(|(k, i)| Some((self.same(i)?, k))).collect();
        let best = found.iter().map(|f| f.0).max()?;
        let mut of = found.iter().filter(|f| f.0 == best);
        let first = of.next()?.1;
        (best > Match::Name || of.next().is_none()).then(|| first.clone())
    }
}

/// Id no GameBanana do mod em `dir`: do downloader, ou do `meta.json` da importação.
pub fn gb_id_of(dir: &Path) -> Option<u64> {
    crate::mod_download::install::Meta::read(dir).map(|m| m.id).or_else(|| {
        let p = dir.join(crate::mod_download::import::META);
        let text = std::fs::metadata(&p).ok().filter(|m| m.is_file() && m.len() < 256 * 1024).and_then(|_| std::fs::read_to_string(&p).ok())?;
        let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        v.get("gb_id")?.as_u64().filter(|n| *n != 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(gb_id: Option<u64>, folder: &str, name: &str) -> Identity {
        Identity { gb_id, folder: folder.into(), name: name.into() }
    }

    #[test]
    fn the_version_is_not_part_of_the_name() {
        let same = [
            "marios-madness-v2-0-1", "Marios Madness v2.0.1", "Mario's Madness V2.1", "Friday Night Funkin': Mario's Madness", "FNF Marios Madness (1)",
            "Mario’s Madness 2.0", "marios_madness_version_3", "Marios Madness v2.0.1 hotfix", "friday-night-funkin-marios-madness",
        ];
        for n in same {
            assert_eq!(canonical(n), "marios madness", "{n}");
        }
        // O número que é do nome fica; o que sobra vazio não identifica ninguém.
        assert_eq!(["Sonic 2", "Vs. Tricky", "Indie Cross V-Slice Port", "Week 7 v1.2"].map(canonical), ["sonic 2", "vs tricky", "indie cross v slice port", "week 7"]);
        assert_eq!(["Friday Night Funkin'", "v2.0", "", "  ", "a", "(1)"].map(canonical), ["", "v2 0", "", "", "", ""]);
    }

    #[test]
    fn the_strongest_evidence_wins_and_doubt_loses() {
        let old = id(None, "marios-madness-v2-0-1", "Marios Madness v2.0.1");
        let new = id(Some(359554), "friday-night-funkin-marios-madness", "Friday Night Funkin': Mario's Madness");
        assert_eq!(new.same(&old), Some(Match::Name));
        assert_eq!(new.same(&id(Some(359554), "x", "y")), Some(Match::GameBanana));
        assert_eq!(new.same(&id(Some(1), &new.folder, &new.name)), None, "ids diferentes: outro mod, mesmo com o mesmo nome");
        assert_eq!(new.find(&[(1, old.clone())]), Some(1));
        let twin = id(None, "marios-madness-v1", "Marios Madness v1");
        assert_eq!(new.find(&[(1, old.clone()), (2, twin.clone())]), None);
        assert_eq!(new.find(&[(1, old), (2, twin), (3, id(None, &new.folder, "z"))]), Some(3));
        assert_eq!(id(None, "Madness-v3", "").slug().as_deref(), Some("madness"));
    }
}
