//! O que os menus de um mod têm: `data/screens.json` (do mod ou do overlay dele) diz onde estão as semanas, a loja, a lista de músicas
//! e as fichas dos personagens, e o que o jogador já tem fica em [`Progress`]. Nada aqui desenha.
//!
//! Arquivo ausente: o mod não tem menu próprio na engine. Peça com defeito (um item da loja que não se lê, uma ficha sem imagem): ela
//! sai da lista com um `[hub] WARN`, e o resto continua.

use crate::mod_identity::Identity;
use crate::settings::config_dir;
use crate::storage;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const FILE: &str = "screens.json";
/// O progresso de todos os mods, na pasta de configuração.
pub const SAVE_FILE: &str = "mod-progress.json";
const MAX_FILE: u64 = 1 << 20;
const MAX_ENTRIES: usize = 200;
const MAX_MONEY: i64 = 9_999_999;

// ------------------------------------------------------------------------------------------------ data/screens.json

/// Uma imagem, ou uma animação de uma folha. `{}` no caminho é o id do que se mostra.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Art {
    pub image: String,
    pub prefix: String,
}

impl Art {
    pub fn of(&self, id: &str) -> Self {
        Self { image: self.image.replace("{}", id), prefix: self.prefix.replace("{}", id) }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct WeekRule {
    /// Nome do XML em `folder`.
    pub id: String,
    pub name: String,
    /// Já se tem desde o começo.
    pub owned: bool,
    /// Ganha ao terminar esta música.
    pub after: String,
    /// Está escondida, mas quem a acha leva.
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Weeks {
    pub folder: String,
    pub art: Art,
    pub music: String,
    pub list: Vec<WeekRule>,
}

/// O que um item da loja dá, quando o arquivo dele não diz.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Gift {
    pub weeks: Vec<String>,
    pub songs: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Shop {
    pub items: String,
    /// JSON com as falas (`shopLines.idleLines`, `buyLines`, `poorLines`).
    pub lines: String,
    /// `{}` = o nome do arquivo do item; o começo da animação sai do próprio item.
    pub art: Art,
    pub keeper: Art,
    pub bubble: String,
    pub panel: String,
    pub music: String,
    pub gifts: BTreeMap<String, Gift>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Songs {
    /// Um nome por linha.
    pub list: String,
    pub art: Art,
    pub unknown: Art,
    pub music: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Dex {
    /// Uma pasta por personagem, com `info.json` e `char.png`.
    pub folder: String,
    pub frame: String,
    pub page: String,
    pub music: String,
    /// Número da ficha -> música que a revela. Fora daqui, ela está sempre à vista.
    pub songs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct HubFile {
    pub title: String,
    /// Em `fonts/`.
    pub font: String,
    pub music: String,
    pub back: String,
    pub difficulty: String,
    /// Dinheiro de uma música com 100% de precisão.
    pub earn: f64,
    pub weeks: Option<Weeks>,
    pub shop: Option<Shop>,
    pub songs: Option<Songs>,
    pub dex: Option<Dex>,
}

impl HubFile {
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
    }

    /// As telas do mod em `root`. Um arquivo que não se lê: aviso, e o mod fica sem menu próprio.
    pub fn of_mod(root: &Path) -> Option<Self> {
        let p = crate::mods::data_file(root, &format!("data/{FILE}")).filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() <= MAX_FILE))?;
        let read = crate::assets::read_text(&p).map_err(|e| e.to_string()).and_then(|t| Self::parse(&t));
        read.map_err(|e| crate::song::warn_once(format!("[hub] WARN: {} ignorado ({e}); valem os menus da engine", p.display()))).ok()
    }

    fn rule(&self, week: &str) -> Option<&WeekRule> {
        self.weeks.as_ref()?.list.iter().find(|w| w.id == week)
    }
}

// ------------------------------------------------------------------------------------------------ conteúdo

#[derive(Debug, Clone, PartialEq)]
pub struct Week {
    pub rule: WeekRule,
    pub songs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Nome do arquivo.
    pub id: String,
    pub price: i64,
    pub prefix: String,
    pub about: String,
    pub gift: Gift,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lines {
    pub idle: Vec<String>,
    pub buy: Vec<String>,
    pub poor: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub number: u32,
    pub name: String,
    pub tagline: String,
    pub about: String,
    pub height: String,
    pub weight: String,
    /// Canto e tamanho da figura, na tela de 1280×720.
    pub at: [f32; 2],
    pub scale: f32,
    pub image: PathBuf,
    pub song: Option<String>,
}

/// Tudo o que os menus de um mod mostram.
#[derive(Debug, Clone, Default)]
pub struct Content {
    pub file: HubFile,
    pub root: PathBuf,
    pub weeks: Vec<Week>,
    pub items: Vec<Item>,
    pub lines: Lines,
    /// `(pasta, nome)`.
    pub songs: Vec<(String, String)>,
    pub entries: Vec<Entry>,
}

/// Um caminho que fica dentro do mod.
fn inside(rel: &str) -> bool {
    !rel.is_empty() && rel.split('/').all(crate::script_entry::safe_name)
}

fn read_json(path: &Path) -> Result<serde_json::Value, String> {
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_FILE) {
        return Err("não existe ou é grande demais".into());
    }
    crate::assets::read_text(path).map_err(|e| e.to_string()).and_then(|t| crate::json::from_str(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string()))
}

fn warn(what: &Path, why: &str) {
    crate::song::warn_once(format!("[hub] WARN arquivo=\"{}\" motivo=\"{why}\" ação=\"fica de fora\"", what.display()));
}

fn word(v: &serde_json::Value, k: &str) -> String {
    v.get(k).and_then(serde_json::Value::as_str).unwrap_or_default().trim().to_owned()
}

fn number(v: &serde_json::Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|n| n.as_f64().or_else(|| n.as_str()?.trim().parse().ok())).filter(|n| n.is_finite())
}

/// `10Coisa` vem depois de `9Outra`.
fn natural(name: &str) -> (u32, String) {
    let digits: String = name.chars().take_while(char::is_ascii_digit).collect();
    (digits.parse().unwrap_or(u32::MAX), name.to_lowercase())
}

/// As `<song>` de uma semana da Codename.
fn songs_of_week(xml: &str) -> Vec<String> {
    let clean = xml.split("<!--").enumerate().map(|(i, p)| if i == 0 { p } else { p.split_once("-->").map_or("", |s| s.1) }).collect::<String>();
    let songs = clean.split("<song").skip(1).filter_map(|s| Some(s.split_once('>')?.1.split_once('<')?.0.trim().to_owned()));
    songs.filter(|s| crate::script_entry::safe_name(s)).take(MAX_ENTRIES).collect()
}

impl Content {
    /// `None` = o mod em `root` não tem menus próprios, ou não sobrou nada deles.
    pub fn load(root: &Path) -> Option<Self> {
        let file = HubFile::of_mod(root)?;
        let mut c = Self { root: crate::mods::content_root(root), ..Self::default() };
        c.weeks = file.weeks.iter().flat_map(|w| w.list.iter().map(move |r| (w, r))).filter_map(|(w, r)| c.week(w, r)).collect();
        if let Some(s) = &file.shop {
            (c.items, c.lines) = (c.items_of(s), c.lines_of(s));
        }
        c.songs = file.songs.iter().flat_map(|s| c.songs_of(s)).collect();
        c.entries = file.dex.iter().flat_map(|d| c.entries_of(d)).collect();
        c.file = file;
        let empty = c.weeks.is_empty() && c.items.is_empty() && c.songs.is_empty() && c.entries.is_empty();
        if empty {
            crate::song::warn_once(format!("[hub] WARN mod=\"{}\" motivo=\"nenhuma tela de data/{FILE} tem o que mostrar\" ação=\"valem os menus da engine\"", root.display()));
        }
        (!empty).then_some(c)
    }

    /// Arquivo do mod, o do overlay primeiro.
    pub fn find(&self, rel: &str) -> Option<PathBuf> {
        inside(rel).then(|| crate::mods::data_file(&self.root, rel)).flatten()
    }

    fn week(&self, w: &Weeks, rule: &WeekRule) -> Option<Week> {
        let rel = format!("{}/{}.xml", w.folder, rule.id);
        let songs = self.find(&rel).and_then(|p| crate::assets::read_text(p).ok()).map(|t| songs_of_week(&t)).unwrap_or_default();
        if songs.is_empty() {
            warn(Path::new(&rel), "sem músicas");
            return None;
        }
        Some(Week { rule: rule.clone(), songs })
    }

    fn items_of(&self, s: &Shop) -> Vec<Item> {
        let Some(dir) = inside(&s.items).then(|| crate::assets::find_case_insensitive(&self.root, &s.items)).flatten() else { return Vec::new() };
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
        files.sort_by_key(|p| natural(&p.file_stem().unwrap_or_default().to_string_lossy()));
        files.truncate(MAX_ENTRIES);
        let read = |p: &PathBuf| {
            let id = p.file_stem()?.to_string_lossy().into_owned();
            let v = read_json(p).map_err(|e| warn(p, &e)).ok()?;
            let v = v.get("itemDetail").unwrap_or(&v);
            let Some(price) = number(v, "price").filter(|n| *n >= 0.0) else {
                warn(p, "sem preço");
                return None;
            };
            let song = word(v, "songUnlock");
            let own = Gift { songs: Some(song).filter(|s| !s.is_empty()).into_iter().collect(), ..Gift::default() };
            let gift = s.gifts.get(&id).cloned().unwrap_or(own);
            if gift == Gift::default() {
                warn(p, "não dá nada");
                return None;
            }
            Some(Item { price: (price as i64).min(MAX_MONEY), prefix: word(v, "animName"), about: word(v, "songDescription"), gift, id })
        };
        files.iter().filter_map(read).collect()
    }

    fn lines_of(&self, s: &Shop) -> Lines {
        let Some(p) = self.find(&s.lines) else { return Lines::default() };
        let v = read_json(&p).map_err(|e| warn(&p, &e)).unwrap_or_default();
        let v = v.get("shopLines").unwrap_or(&v);
        let list = |k: &str| v.get(k).and_then(|l| l.as_array()).into_iter().flatten().filter_map(|t| t.as_str()).map(|t| t.chars().take(300).collect()).take(MAX_ENTRIES).collect();
        Lines { idle: list("idleLines"), buy: list("buyLines"), poor: list("poorLines") }
    }

    fn songs_of(&self, s: &Songs) -> Vec<(String, String)> {
        let text = self.find(&s.list).and_then(|p| crate::assets::read_text(p).ok()).unwrap_or_default();
        let names = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && crate::script_entry::safe_name(l));
        names.filter(|n| self.song_dir(n).is_some()).take(MAX_ENTRIES).map(|n| (n.to_owned(), self.song_title(n))).collect()
    }

    pub fn song_dir(&self, song: &str) -> Option<PathBuf> {
        crate::script_entry::safe_name(song).then(|| crate::assets::find_case_insensitive(&self.root, &format!("songs/{song}"))).flatten().filter(|d| d.is_dir())
    }

    fn song_title(&self, song: &str) -> String {
        let named = self.song_dir(song).and_then(|d| read_json(&d.join("meta.json")).ok()).map(|v| word(&v, "displayName")).filter(|n| !n.is_empty());
        named.unwrap_or_else(|| song.replace(['-', '_'], " "))
    }

    fn entries_of(&self, d: &Dex) -> Vec<Entry> {
        let Some(dir) = inside(&d.folder).then(|| crate::assets::find_case_insensitive(&self.root, &d.folder)).flatten() else { return Vec::new() };
        let folders: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).take(MAX_ENTRIES).collect();
        let read = |p: &PathBuf| {
            let info = p.join("info.json");
            let v = read_json(&info).map_err(|e| warn(&info, &e)).ok()?;
            let v = v.get("info").unwrap_or(&v);
            let image = p.join("char.png");
            if !image.is_file() {
                warn(&image, "não existe");
                return None;
            }
            let number_of = number(v, "dex").unwrap_or(0.0).clamp(0.0, 9999.0) as u32;
            let at = |k: &str, or: f64| v.get("offset").and_then(|o| number(o, k)).unwrap_or(or).clamp(-1280.0, 1280.0) as f32;
            Some(Entry {
                number: number_of,
                name: word(v, "name"),
                tagline: word(v, "tagline"),
                about: word(v, "desc").chars().take(1200).collect(),
                height: word(v, "height"),
                weight: word(v, "weight"),
                at: [at("x", 250.0), at("y", 180.0)],
                scale: number(v, "scale").unwrap_or(3.0).clamp(0.1, 20.0) as f32,
                image,
                song: d.songs.get(&number_of.to_string()).cloned(),
            })
        };
        let mut all: Vec<Entry> = folders.iter().filter_map(read).collect();
        all.sort_by(|a, b| (a.number, &a.name).cmp(&(b.number, &b.name)));
        all
    }
}

// ------------------------------------------------------------------------------------------------ progresso

/// Uma música que já se pode tocar pela lista.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unlock {
    /// Ainda não foi vista na lista.
    New,
    Open,
}

/// O que o jogador tem num mod.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    pub name: String,
    pub folder: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gb_id: Option<u64>,
    pub money: i64,
    pub songs: BTreeMap<String, Unlock>,
    pub weeks: BTreeSet<String>,
}

/// Por que uma compra não aconteceu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Owned,
    Poor,
}

impl Book {
    pub fn has_song(&self, song: &str) -> bool {
        self.songs.keys().any(|s| s.eq_ignore_ascii_case(song))
    }

    fn unlock(&mut self, song: &str) {
        if !self.has_song(song) {
            self.songs.insert(song.to_owned(), Unlock::New);
        }
    }

    pub fn owns(&self, item: &Item) -> bool {
        item.gift.songs.iter().all(|s| self.has_song(s)) && item.gift.weeks.iter().all(|w| self.weeks.contains(w))
    }

    pub fn buy(&mut self, item: &Item) -> Result<(), Refusal> {
        if self.owns(item) {
            return Err(Refusal::Owned);
        }
        if self.money < item.price {
            return Err(Refusal::Poor);
        }
        self.money -= item.price;
        item.gift.songs.iter().for_each(|s| self.unlock(s));
        self.weeks.extend(item.gift.weeks.iter().cloned());
        Ok(())
    }

    /// Uma música chegou ao fim com `accuracy` de precisão (0 a 1). Devolve o que ela rendeu.
    pub fn finish(&mut self, rules: &HubFile, song: &str, accuracy: f64) -> i64 {
        let earned = (rules.earn * accuracy.clamp(0.0, 1.0)).clamp(0.0, MAX_MONEY as f64) as i64;
        self.money = (self.money + earned).clamp(0, MAX_MONEY);
        self.unlock(song);
        let won = rules.weeks.iter().flat_map(|w| &w.list).filter(|w| !w.after.is_empty() && w.after.eq_ignore_ascii_case(song)).map(|w| w.id.clone());
        self.weeks.extend(won);
        earned
    }

    /// A semana escondida foi achada.
    pub fn found(&mut self, rules: &HubFile, week: &str) {
        if rules.rule(week).is_some_and(|w| w.hidden) {
            self.weeks.insert(week.to_owned());
        }
    }

    fn who(&self) -> Identity {
        Identity { gb_id: self.gb_id, folder: self.folder.clone(), name: self.name.clone() }
    }
}

/// O progresso de todos os mods com menu próprio.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    mods: BTreeMap<String, Book>,
}

impl Progress {
    /// Um registro estragado sai sozinho. `None` = nem JSON é.
    fn parse(text: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        let read = |(k, v): (&String, &serde_json::Value)| {
            let mut b: Book = serde_json::from_value(v.clone()).map_err(|e| eprintln!("[hub] WARN: `{k}` inválido em {SAVE_FILE} ({e}); ignorado")).ok()?;
            b.money = b.money.clamp(0, MAX_MONEY);
            Some((k.clone(), b))
        };
        Some(Self { mods: v.get("mods")?.as_object()?.iter().filter_map(read).collect() })
    }

    pub fn load() -> Self {
        storage::read(&config_dir().join(SAVE_FILE), Self::parse).unwrap_or_default()
    }

    /// `false` = não gravou (o motivo vai para o log).
    pub fn save(&self) -> bool {
        let text = serde_json::to_string_pretty(&serde_json::json!({"version": 1, "mods": self.mods})).unwrap_or_default();
        storage::save(&config_dir().join(SAVE_FILE), &text)
    }

    /// O registro de `who`, reconhecido também noutra versão ou pasta. Novo: com o que o mod dá no começo e as músicas de `played`, as
    /// que o jogador já terminou antes de os menus existirem.
    pub fn book(&mut self, who: &Identity, rules: &HubFile, played: impl FnOnce() -> Vec<String>) -> &mut Book {
        let known: Vec<(String, Identity)> = self.mods.iter().map(|(k, b)| (k.clone(), b.who())).collect();
        let (key, fresh) = match who.find(&known) {
            Some(k) => (k, false),
            None => {
                let key = who.gb_id.map(|n| format!("gb-{n}")).or_else(|| who.slug()).unwrap_or_else(|| who.folder.clone());
                let fresh = !self.mods.contains_key(&key);
                (key, fresh)
            }
        };
        let b = self.mods.entry(key).or_default();
        (b.name, b.folder, b.gb_id) = (who.name.clone(), who.folder.clone(), who.gb_id.or(b.gb_id));
        if fresh {
            for s in played() {
                b.finish(&HubFile { earn: 0.0, ..rules.clone() }, &s, 0.0);
                b.songs.insert(s, Unlock::Open);
            }
        }
        // Também num registro antigo: uma versão nova do mod pode dar mais.
        b.weeks.extend(rules.weeks.iter().flat_map(|w| &w.list).filter(|w| w.owned).map(|w| w.id.clone()));
        b
    }
}

/// As músicas do mod `who` que já têm uma partida terminada no save da engine.
pub fn played_songs(who: &Identity) -> Vec<String> {
    let save = crate::settings::SaveData::load();
    let known: Vec<(String, Identity)> = save.mods.iter().map(|(k, m)| (k.clone(), Identity { gb_id: m.gb_id, folder: m.folder.clone(), name: m.name.clone() })).collect();
    who.find(&known).and_then(|k| save.mods.get(&k)).map(|m| m.songs.keys().cloned().collect()).unwrap_or_default()
}

/// Uma música do mod dono de `song_dir` acabou: o dinheiro e o que ela abre são gravados. `None` = o mod não tem menu próprio.
pub fn song_finished(song_dir: &Path, accuracy: f64) -> Option<i64> {
    let owner = crate::assets::owner_of(song_dir)?;
    let of = crate::assets::mod_owners().get(owner)?.clone();
    let rules = HubFile::of_mod(&of.dir)?;
    let song = song_dir.file_name()?.to_string_lossy().into_owned();
    let who = Identity::from(&of);
    let mut all = Progress::load();
    let earned = all.book(&who, &rules, || played_songs(&who)).finish(&rules, &song, accuracy);
    all.save();
    eprintln!("[hub] mod=\"{}\" música=\"{song}\" ganhou={earned}", of.folder);
    Some(earned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> HubFile {
        HubFile::parse(
            r#"{"title": "Teste", "earn": 270, "weeks": {"folder": "data/weeks", "list": [
                {"id": "Um", "owned": true}, {"id": "Dois", "after": "fim"}, {"id": "Tres", "hidden": true}]}}"#,
        )
        .expect("arquivo")
    }

    fn who(gb_id: Option<u64>, folder: &str) -> Identity {
        Identity { gb_id, folder: folder.into(), name: folder.into() }
    }

    #[test]
    fn songs_pay_open_and_give_the_next_week() {
        let (rules, mut b) = (rules(), Book::default());
        assert_eq!(b.finish(&rules, "Fim", 0.5), 135);
        assert_eq!((b.money, b.songs.get("Fim"), b.weeks.contains("Dois")), (135, Some(&Unlock::New), true));
        b.songs.insert("Fim".into(), Unlock::Open);
        assert_eq!((b.finish(&rules, "fim", 9.0), b.songs.len(), b.songs["Fim"]), (270, 1, Unlock::Open), "tocar de novo só paga");
        b.found(&rules, "Um");
        assert!(!b.weeks.contains("Um"));
        b.found(&rules, "Tres");
        assert!(b.weeks.contains("Tres"));
        b.money = MAX_MONEY;
        b.finish(&rules, "x", f64::NAN);
        assert_eq!(b.money, MAX_MONEY);
    }

    #[test]
    fn buying_costs_once_and_never_goes_below_zero() {
        let item = |price: i64, songs: &[&str]| Item { id: "i".into(), price, prefix: String::new(), about: String::new(), gift: Gift { songs: songs.iter().map(|s| s.to_string()).collect(), weeks: vec![] } };
        let mut b = Book { money: 300, ..Book::default() };
        let one = item(300, &["a", "b"]);
        assert_eq!((b.buy(&one), b.money), (Ok(()), 0));
        assert_eq!(b.buy(&one), Err(Refusal::Owned));
        assert_eq!((b.buy(&item(1, &["c"])), b.money, b.has_song("c")), (Err(Refusal::Poor), 0, false));
        // Quem já abriu uma das duas tocando ainda compra a outra.
        assert_eq!(b.buy(&item(0, &["a", "d"])), Ok(()));
    }

    #[test]
    fn a_new_version_of_the_mod_finds_its_book() {
        let mut all = Progress::default();
        let rules = rules();
        all.book(&who(Some(7), "mod-v1"), &rules, || vec!["fim".into()]).money = 50;
        let b = all.book(&who(Some(7), "mod-v2"), &rules, || panic!("já existe"));
        assert_eq!((b.money, b.songs["fim"], b.weeks.iter().map(String::as_str).collect::<Vec<_>>()), (50, Unlock::Open, vec!["Dois", "Um"]));
        assert_eq!(all.book(&who(None, "outro"), &rules, Vec::new).money, 0);
        // Ida e volta pelo disco; um registro estragado não leva os outros.
        let mut v = serde_json::json!({"version": 1, "mods": all.mods});
        assert_eq!(Progress::parse(&v.to_string()).as_ref(), Some(&all));
        v["mods"]["gb-7"]["money"] = "muito".into();
        assert_eq!(Progress::parse(&v.to_string()).map(|p| p.mods.len()), Some(1));
        assert_eq!(Progress::parse("{ cortado"), None);
    }

    #[test]
    fn weeks_and_names_are_read_like_the_engine_that_made_them() {
        assert_eq!(songs_of_week("<week name=\"a\"><!-- <song>velha</song> --><song>um</song>\n<song hide=\"true\">dois-tres</song><song>../fora</song></week>"), ["um", "dois-tres"]);
        let mut n = ["10b", "9a", "1c", "sem"];
        n.sort_by_key(|s| natural(s));
        assert_eq!(n, ["1c", "9a", "10b", "sem"]);
        assert!(HubFile::parse(r#"{"desconhecido": 1}"#).is_err() && !inside("../a") && !inside("") && inside("data/shop"));
    }
}
