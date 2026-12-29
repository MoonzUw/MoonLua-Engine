//! Tudo o que o jogador fez (`scores.json`): recordes por `(mod, música, dificuldade)` e semanas concluídas.
//!
//! O mod é o id do GameBanana quando se sabe (`gb-123`), senão o nome dele sem a versão ([`crate::mod_identity`]), e nunca um caminho; o jogo é [`BASE`]. O id dado
//! uma vez fica no registro: o mesmo mod instalado de novo, à mão ou pelo downloader, encontra o que era dele. Apagar um mod só o marca
//! como `installed: false`.
//!
//! Se o chart de uma música mudou, a partida nova começa um recorde e o antigo vai para o `history` dele.
//!
//! O formato antigo (uma lista única `"<música>-<dificuldade>"`) continua a ser lido: cada recorde passa para o mod dele quando a
//! música é jogada outra vez, e até lá aparece como sempre.

use crate::assets::{self, ModOwner};
use crate::mod_identity::Identity;
use crate::settings::{config_dir, SAVE_FILE};
use crate::song::Difficulty;
use crate::storage;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// O jogo, sem mod.
pub const BASE: &str = "base";
const VERSION: u32 = 2;
const MAX_HISTORY: usize = 10;

/// O que uma partida teve além da pontuação.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayDetails {
    /// Em %, 0..=100.
    pub accuracy: f64,
    pub misses: u32,
}

/// Um recorde.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub score: i64,
    /// `None` nos recordes da época em que só a pontuação era guardada.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<PlayDetails>,
    /// Nome do rank dos resultados.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rank: Option<String>,
    /// Resumo das notas do chart em que foi feito.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chart: Option<String>,
    /// Quando, em segundos Unix.
    pub at: u64,
}

/// Uma música (ou semana) numa dificuldade.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    #[serde(flatten)]
    pub best: Record,
    /// Partidas terminadas que valiam recorde.
    pub plays: u32,
    /// Recordes feitos em versões anteriores do chart, do mais novo para o mais velho.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<Record>,
}

/// `id -> dificuldade -> recorde`.
type Table = BTreeMap<String, BTreeMap<String, Entry>>;

/// Um mod no save, instalado ou não.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ModProgress {
    pub name: String,
    /// Pasta em `mods/`, para reconhecer o mod sem o id do GameBanana.
    pub folder: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gb_id: Option<u64>,
    pub installed: bool,
    pub songs: Table,
    pub weeks: Table,
}

/// Uma partida terminada.
#[derive(Debug, Clone, Default)]
pub struct Play<'a> {
    /// Pasta da música, com a variação (`bopeebo-nene`).
    pub song: &'a str,
    pub difficulty: &'a str,
    pub score: i64,
    pub details: Option<PlayDetails>,
    pub rank: Option<String>,
    pub chart: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct SaveData {
    version: u32,
    pub mods: BTreeMap<String, ModProgress>,
    // Do formato antigo, à espera de ir para o mod certo.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    weeks: BTreeMap<String, i64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    songs: BTreeMap<String, i64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    details: BTreeMap<String, PlayDetails>,
    /// Veio do disco: cada partida é gravada na hora.
    #[serde(skip)]
    live: bool,
    /// De que mod é cada música ou semana, enquanto os mods em uso não mudam.
    #[serde(skip)]
    owners: Mutex<(u64, HashMap<(Kind, String), Option<usize>>)>,
}

impl Clone for SaveData {
    fn clone(&self) -> Self {
        Self {
            version: self.version,
            mods: self.mods.clone(),
            weeks: self.weeks.clone(),
            songs: self.songs.clone(),
            details: self.details.clone(),
            live: self.live,
            owners: Mutex::default(),
        }
    }
}

impl PartialEq for SaveData {
    fn eq(&self, o: &Self) -> bool {
        (&self.mods, &self.weeks, &self.songs, &self.details) == (&o.mods, &o.weeks, &o.songs, &o.details)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Song,
    Week,
}

fn old_key(id: &str, difficulty: &str) -> String {
    format!("{}-{}", id.to_lowercase(), difficulty.to_lowercase())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

thread_local! {
    /// Uma música da semana em andamento foi jogada com ajuda.
    static HELPED_WEEK: Cell<bool> = const { Cell::new(false) };
}

/// Uma semana vai começar.
pub fn week_started() {
    HELPED_WEEK.set(false);
}

/// Uma música terminou com regras que a facilitam: ela não vale recorde, nem a semana de que faz parte.
pub fn played_with_help() {
    HELPED_WEEK.set(true);
}

/// De que mod é a música `id` (pasta, com a variação) ou a semana.
fn find_owner(kind: Kind, id: &str) -> Option<usize> {
    if kind == Kind::Week {
        let file = [format!("weeks/{id}.json"), format!("data/levels/{id}.json")].iter().find_map(|f| assets::find_asset(f))?;
        return assets::owner_of(&file);
    }
    let songs = assets::songs_dir();
    let dir = |name: &str| Some(assets::find_song_dir(&songs, name)).filter(|d| d.is_dir());
    if let Some(d) = dir(id) {
        return assets::owner_of(&d);
    }
    // `night-erect`: a mix `erect` de `night`, que pode ser de outro mod.
    let (folder, mix) = id.match_indices('-').rev().find_map(|(i, _)| Some((dir(&id[..i])?, &id[i + 1..])))?;
    if crate::song::mixes(&folder).iter().any(|m| m.variation.eq_ignore_ascii_case(mix)) {
        let chart = crate::song::find_song(&folder, None, Some(mix));
        return assets::owner_of(&chart.map_or(folder, |c| c.0));
    }
    assets::owner_of(&folder)
}

impl ModProgress {
    /// Os dois são o mesmo mod? O id do GameBanana decide quando os dois lados o têm.
    fn is(&self, o: &ModOwner) -> bool {
        match (self.gb_id, o.gb_id) {
            (Some(a), Some(b)) => a == b,
            _ => self.folder.eq_ignore_ascii_case(&o.folder),
        }
    }

    fn who(&self) -> Identity {
        Identity { gb_id: self.gb_id, folder: self.folder.clone(), name: self.name.clone() }
    }

    fn table(&self, kind: Kind) -> &Table {
        match kind {
            Kind::Song => &self.songs,
            Kind::Week => &self.weeks,
        }
    }
}

impl SaveData {
    /// Id de `o` no save: o que ele já tem, senão um novo.
    fn id_of(&self, o: &ModOwner) -> String {
        let same_gb = self.mods.iter().find(|(_, m)| m.gb_id.is_some() && m.gb_id == o.gb_id);
        let known = same_gb.or_else(|| self.mods.iter().find(|(id, m)| *id != BASE && m.is(o)));
        if let Some((id, _)) = known {
            return id.clone();
        }
        // Sem o do GameBanana, o nome sem a versão; se outro mod já o usa, a pasta.
        let slug = crate::mod_identity::Identity::from(o).slug().filter(|s| !self.mods.contains_key(s));
        let id = o.gb_id.map_or_else(|| slug.unwrap_or_else(|| o.folder.to_lowercase()), |n| format!("gb-{n}"));
        // Uma pasta chamada `base`, ou com o nome que outro mod já usou.
        if id == BASE || self.mods.contains_key(&id) { format!("{id}-mod-{}", self.mods.len()) } else { id }
    }

    fn owner(&self, kind: Kind, id: &str) -> Option<ModOwner> {
        #[cfg(test)]
        if let Some(of) = tests::OWNER.get() {
            return of(kind, id);
        }
        let mut cache = self.owners.lock().unwrap_or_else(PoisonError::into_inner);
        let generation = assets::mods_generation();
        if cache.0 != generation {
            *cache = (generation, HashMap::new());
        }
        let i = *cache.1.entry((kind, id.to_owned())).or_insert_with(|| find_owner(kind, id));
        assets::mod_owners().get(i?).cloned()
    }

    fn mod_id(&self, kind: Kind, id: &str) -> String {
        let Some(o) = self.owner(kind, id) else { return BASE.to_owned() };
        // Instalado com o jogo aberto, ainda sem [`sync_installed`](Self::sync_installed): o progresso antigo já aparece.
        let known = self.mods.iter().any(|(id, m)| *id != BASE && m.is(&o));
        let old = if known { None } else { self.orphans(&assets::mod_owners()).into_iter().find(|(_, i)| *i == o).map(|x| x.0) };
        old.unwrap_or_else(|| self.id_of(&o))
    }

    /// O recorde de `id` em `difficulty`, no mod a que ele pertence agora.
    fn entry(&self, kind: Kind, id: &str, difficulty: &str) -> Option<&Entry> {
        let id = id.to_lowercase();
        self.mods.get(&self.mod_id(kind, &id))?.table(kind).get(&id)?.get(&difficulty.to_lowercase())
    }

    fn score(&self, kind: Kind, id: &str, difficulty: &str) -> i64 {
        let old = if kind == Kind::Song { &self.songs } else { &self.weeks };
        self.entry(kind, id, difficulty).map(|e| e.best.score).or_else(|| old.get(&old_key(id, difficulty)).copied()).unwrap_or(0)
    }

    fn submit(&mut self, kind: Kind, p: Play) -> bool {
        let (id, difficulty) = (p.song.to_lowercase(), p.difficulty.to_lowercase());
        let owner = self.owner(kind, &id);
        let mod_id = self.mod_id(kind, &id);
        let progress = self.mods.entry(mod_id).or_default();
        progress.installed = true;
        match owner {
            Some(o) => (progress.name, progress.folder, progress.gb_id) = (o.name, o.folder, o.gb_id.or(progress.gb_id)),
            None => progress.name = "Friday Night Funkin'".into(),
        }
        let key = old_key(&id, &difficulty);
        let (table, old) = match kind {
            Kind::Song => (&mut progress.songs, self.songs.remove(&key)),
            Kind::Week => (&mut progress.weeks, self.weeks.remove(&key)),
        };
        let details = if kind == Kind::Song { self.details.remove(&key) } else { None };
        let entry = table.entry(id).or_default().entry(difficulty).or_default();
        let mut first = entry.plays == 0 && entry.best == Record::default();
        if let Some(score) = old.filter(|_| first) {
            entry.best = Record { score, details, ..Record::default() };
            first = false;
        }
        entry.plays = entry.plays.saturating_add(1);
        let play = Record { score: p.score, details: p.details, rank: p.rank, chart: p.chart, at: now() };
        // Outro chart: a pontuação de um não se compara com a do outro.
        if !first && entry.best.chart.is_some() && play.chart.is_some() && entry.best.chart != play.chart {
            entry.history.insert(0, std::mem::take(&mut entry.best));
            entry.history.truncate(MAX_HISTORY);
            first = true;
        }
        let new = first || play.score > entry.best.score;
        if new {
            entry.best = play;
        }
        if self.live {
            self.save();
        }
        new
    }

    pub fn week_score(&self, week: &str, d: Difficulty) -> i64 {
        self.score(Kind::Week, week, d.as_str())
    }

    pub fn song_score(&self, song: &str, d: Difficulty) -> i64 {
        self.score(Kind::Song, song, d.as_str())
    }

    /// Semana terminada. Guarda se for recorde; `true` = é. Uma música jogada com ajuda tira a semana do placar.
    pub fn submit_week(&mut self, week: &str, d: Difficulty, score: i64) -> bool {
        !HELPED_WEEK.take() && self.submit(Kind::Week, Play { song: week, difficulty: d.as_str(), score, ..Play::default() })
    }

    pub fn submit_song(&mut self, song: &str, d: Difficulty, score: i64) -> bool {
        self.submit_song_named(song, d.as_str(), score)
    }

    /// Recorde em qualquer dificuldade (`erect`, `insane`...).
    pub fn song_score_named(&self, song: &str, difficulty: &str) -> i64 {
        self.score(Kind::Song, song, difficulty)
    }

    pub fn submit_song_named(&mut self, song: &str, difficulty: &str, score: i64) -> bool {
        self.submit_song_play(Play { song, difficulty, score, ..Play::default() })
    }

    /// Precisão e erros do recorde de `song` em `difficulty`. `None` = sem recorde, ou recorde antigo.
    pub fn song_details(&self, song: &str, difficulty: &str) -> Option<PlayDetails> {
        match self.entry(Kind::Song, song, difficulty) {
            Some(e) => e.best.details,
            None => self.details.get(&old_key(song, difficulty)).copied(),
        }
    }

    pub fn song_rank(&self, song: &str, difficulty: &str) -> Option<&str> {
        self.entry(Kind::Song, song, difficulty)?.best.rank.as_deref()
    }

    /// Como [`submit_song_named`](Self::submit_song_named), guardando também a precisão e os erros da partida.
    pub fn submit_play(&mut self, song: &str, difficulty: &str, score: i64, details: PlayDetails) -> bool {
        self.submit_song_play(Play { song, difficulty, score, details: Some(details), ..Play::default() })
    }

    pub fn submit_song_play(&mut self, p: Play) -> bool {
        self.submit(Kind::Song, p)
    }

    /// Marca quem está em `mods/` agora. Os outros ficam arquivados, com tudo o que era deles.
    pub fn sync_installed(&mut self, present: &[ModOwner]) {
        self.adopt(present);
        let ids: Vec<String> = present.iter().map(|o| self.id_of(o)).collect();
        for (id, m) in &mut self.mods {
            let owner = ids.iter().position(|i| i == id).map(|i| &present[i]);
            m.installed = id == BASE || owner.is_some();
            if let Some(o) = owner {
                (m.folder, m.gb_id) = (o.folder.clone(), o.gb_id.or(m.gb_id));
            }
        }
    }

    /// Registros sem mod instalado que são, pelo nome, de um dos `present` (outra versão, ou a pasta mudou): o progresso deles passa
    /// para esse mod. Com qualquer dúvida, ficam arquivados como estão.
    fn adopt(&mut self, present: &[ModOwner]) {
        for (id, o) in self.orphans(present) {
            let Some(mut old) = self.mods.remove(&id) else { continue };
            eprintln!("[save] `{}` é o `{}` que já tinha progresso ({} música(s)); reunidos", o.folder, old.folder, old.songs.len());
            (old.name, old.folder, old.gb_id) = (o.name.clone(), o.folder.clone(), o.gb_id.or(old.gb_id));
            let known = self.mods.iter().find(|(id, m)| *id != BASE && m.is(&o)).map(|(id, _)| id.clone());
            match known.and_then(|k| self.mods.get_mut(&k)) {
                Some(m) => {
                    merge(&mut m.songs, old.songs);
                    merge(&mut m.weeks, old.weeks);
                }
                // A chave antiga continua: nada aponta para outro lugar.
                None => drop(self.mods.insert(id, old)),
            }
        }
    }

    /// `(id, mod)` dos registros sem mod que são, sem dúvida, de um dos `present`.
    fn orphans(&self, present: &[ModOwner]) -> Vec<(String, ModOwner)> {
        let everyone: Vec<(usize, Identity)> = present.iter().map(Identity::from).enumerate().collect();
        let claimed = |m: &ModProgress| present.iter().any(|o| m.is(o));
        let orphans: Vec<(String, Identity)> = self.mods.iter().filter(|(id, m)| *id != BASE && !claimed(m)).map(|(id, m)| (id.clone(), m.who())).collect();
        let sure = |(id, who): &(String, Identity)| {
            let i = who.find(&everyone).filter(|i| everyone[*i].1.find(&orphans).as_ref() == Some(id))?;
            Some((id.clone(), present[i].clone()))
        };
        orphans.iter().filter_map(sure).collect()
    }

    pub fn from_json(text: &str) -> Self {
        Self::read(text).unwrap_or_default()
    }

    /// `None` = nem JSON é. Um registro estragado sai sozinho, com aviso.
    fn read(text: &str) -> Option<Self> {
        let root: Map<String, Value> = crate::json::read(text, &SAVE_FILE).ok()?;
        let mut s = Self { version: VERSION, ..Self::default() };
        let part = |k: &str| root.get(k).and_then(Value::as_object);
        (s.weeks, s.songs, s.details) = (flat(part("weeks")), flat(part("songs")), flat(part("details")));
        for (id, m) in part("mods").into_iter().flatten() {
            let text = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
            let table = |k: &str| -> Table {
                let ids = m.get(k).and_then(Value::as_object).into_iter().flatten();
                ids.map(|(id, by)| (id.clone(), flat(by.as_object()))).filter(|(_, by): &(_, BTreeMap<_, _>)| !by.is_empty()).collect()
            };
            let progress = ModProgress {
                name: text("name"),
                folder: text("folder"),
                gb_id: m.get("gb_id").and_then(Value::as_u64),
                installed: m.get("installed").and_then(Value::as_bool).unwrap_or(false),
                songs: table("songs"),
                weeks: table("weeks"),
            };
            s.mods.insert(id.clone(), progress);
        }
        Some(s)
    }

    /// Veio do disco: o que se joga é gravado.
    pub fn is_live(&self) -> bool {
        self.live
    }

    pub fn load() -> Self {
        let mut s = Self { live: true, ..storage::read(&config_dir().join(SAVE_FILE), Self::read).unwrap_or_default() };
        if !s.mods.is_empty() {
            s.sync_installed(&assets::mod_owners());
        }
        s
    }

    pub fn save(&mut self) {
        self.version = VERSION;
        self.sync_installed(&assets::mod_owners());
        storage::save(&config_dir().join(SAVE_FILE), &serde_json::to_string_pretty(self).unwrap_or_default());
    }
}

/// Soma `from` a `to`. Onde os dois têm recorde, vale o de `to` se o chart mudou, senão o maior; o outro vai para o `history`.
fn merge(to: &mut Table, from: Table) {
    for (id, by) in from {
        let slot = to.entry(id).or_default();
        for (difficulty, mut old) in by {
            let Some(e) = slot.get_mut(&difficulty) else {
                slot.insert(difficulty, old);
                continue;
            };
            let same_chart = e.best.chart == old.best.chart || e.best.chart.is_none() || old.best.chart.is_none();
            if e.best == Record::default() || (same_chart && old.best.score > e.best.score) {
                std::mem::swap(&mut e.best, &mut old.best);
            }
            if old.best != Record::default() {
                e.history.push(old.best);
            }
            e.history.append(&mut old.history);
            e.history.sort_by_key(|r| std::cmp::Reverse(r.at));
            e.history.truncate(MAX_HISTORY);
            e.plays = e.plays.saturating_add(old.plays);
        }
    }
}

/// Os campos de `from` que têm sentido.
fn flat<T: DeserializeOwned>(from: Option<&Map<String, Value>>) -> BTreeMap<String, T> {
    let read = |(k, v): (&String, &Value)| match serde_json::from_value(v.clone()) {
        Ok(v) => Some((k.clone(), v)),
        Err(e) => {
            eprintln!("[save] WARN: `{k}` inválido em {SAVE_FILE} ({e}); ignorado");
            None
        }
    };
    from.into_iter().flatten().filter_map(read).collect()
}

/// Resumo das notas de um chart: muda se ele mudar.
pub fn chart_print(chart: &crate::chart::Chart) -> String {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut feed = |n: u64| n.to_le_bytes().iter().for_each(|b| h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    for n in &chart.notes {
        feed(n.time_ms.to_bits());
        feed(n.sustain_ms.to_bits());
        feed(n.direction.index() as u64 * 2 + u64::from(n.side == crate::chart::Side::Player));
    }
    format!("{h:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    type Finder = fn(Kind, &str) -> Option<ModOwner>;
    thread_local! {
        /// De quem é cada música neste teste, em vez do que estiver em `mods/` na máquina. `None` = procura no disco.
        pub(super) static OWNER: Cell<Option<Finder>> = const { Cell::new(None) };
    }

    /// Um save em que tudo é do jogo base, haja o que houver em `mods/`. Cada teste roda na sua thread.
    fn base_only(d: SaveData) -> SaveData {
        OWNER.set(Some(|_, _| None));
        d
    }

    fn owner(folder: &str, gb_id: Option<u64>) -> ModOwner {
        ModOwner { dir: format!("mods/{folder}").into(), folder: folder.into(), name: folder.into(), gb_id }
    }

    #[test]
    fn scores_keep_the_best() {
        let mut d = base_only(SaveData::default());
        assert_eq!(d.week_score("week1", Difficulty::Hard), 0);
        assert!(d.submit_week("week1", Difficulty::Hard, 1200));
        assert!(!d.submit_week("week1", Difficulty::Hard, 800));
        assert!(d.submit_week("Week1", Difficulty::Hard, 1500));
        assert_eq!((d.week_score("week1", Difficulty::Hard), d.week_score("week1", Difficulty::Easy)), (1500, 0));
        assert!(d.submit_song("bopeebo", Difficulty::Normal, 10));
        assert_eq!(d.mods[BASE].weeks["week1"]["hard"].plays, 3);
        assert_eq!(SaveData::from_json(&serde_json::to_string(&d).unwrap()), d);
    }

    #[test]
    fn a_week_that_a_mod_owns_keeps_its_best_in_that_mod() {
        let mut d = SaveData::default();
        OWNER.set(Some(|kind, id| (kind == Kind::Week && id == "week1").then(|| owner("madness", Some(359554)))));
        assert!(d.submit_week("Week1", Difficulty::Hard, 1200) && !d.submit_week("week1", Difficulty::Hard, 800));
        assert!(d.submit_week("week2", Difficulty::Hard, 5));
        assert_eq!((d.week_score("week1", Difficulty::Hard), d.mods["gb-359554"].weeks["week1"]["hard"].plays), (1200, 2));
        assert!(!d.mods[BASE].weeks.contains_key("week1") && d.mods[BASE].weeks.contains_key("week2"));
        // O mod saiu: a semana do jogo base começa do zero, sem herdar o recorde dele.
        OWNER.set(Some(|_, _| None));
        assert_eq!(d.week_score("week1", Difficulty::Hard), 0);
    }

    #[test]
    fn old_files_are_read_and_move_when_played() {
        let mut d = base_only(SaveData::from_json(
            r#"{"weeks":{"week1-hard":900},"songs":{"bopeebo-hard":500,"fresh-easy":"muito"},"details":{"bopeebo-hard":{"accuracy":91.5,"misses":2}}}"#,
        ));
        assert_eq!((d.week_score("week1", Difficulty::Hard), d.song_score("Bopeebo", Difficulty::Hard), d.song_score("fresh", Difficulty::Easy)), (900, 500, 0));
        assert_eq!(d.song_details("bopeebo", "hard"), Some(PlayDetails { accuracy: 91.5, misses: 2 }));
        assert!(!d.submit_song("bopeebo", Difficulty::Hard, 400), "o recorde antigo ainda vale");
        assert_eq!(d.song_details("bopeebo", "hard").map(|x| x.misses), Some(2));
        assert!(d.songs.is_empty() && d.mods[BASE].songs["bopeebo"]["hard"].best.score == 500);
    }

    #[test]
    fn another_chart_starts_again_and_keeps_the_old_record() {
        let mut d = base_only(SaveData::default());
        let play = |score, chart: &str| Play { song: "x", difficulty: "hard", score, chart: Some(chart.into()), ..Play::default() };
        assert!(d.submit_song_play(play(900, "a")));
        assert!(d.submit_song_play(play(100, "b")), "o primeiro no chart novo");
        let e = &d.mods[BASE].songs["x"]["hard"];
        assert_eq!((e.best.score, e.history[0].score, e.plays), (100, 900, 2));
    }

    #[test]
    fn a_removed_mod_is_archived_and_found_again() {
        let mut d = SaveData::default();
        let songs: Table = [("its-a-me".to_string(), [("normal".to_string(), Entry::default())].into())].into();
        d.mods.insert("madness".into(), ModProgress { name: "Madness".into(), folder: "Madness".into(), installed: true, songs, ..Default::default() });
        d.sync_installed(&[]);
        assert!(!d.mods["madness"].installed && d.mods["madness"].songs.len() == 1);
        // Voltou pelo downloader: a mesma pasta, agora com o id do GameBanana.
        d.sync_installed(&[owner("madness", Some(7))]);
        assert_eq!((d.mods.len(), d.mods["madness"].installed, d.mods["madness"].gb_id), (1, true, Some(7)));
        // E numa pasta com outro nome.
        assert_eq!(d.id_of(&owner("madness-2", Some(7))), "madness");
        // Outro mod que usa a mesma pasta não fica com o progresso.
        assert_ne!(d.id_of(&owner("madness", Some(8))), "madness");
        assert_eq!((d.id_of(&owner("Novo", None)), d.id_of(&owner("novo", Some(3)))), ("novo".into(), "gb-3".into()));
        assert_ne!(d.id_of(&owner("base", None)), BASE);
    }

    #[test]
    fn a_new_version_finds_the_progress_of_the_old_one() {
        let rec = |score, chart: &str| Entry { best: Record { score, chart: Some(chart.into()), at: score as u64, ..Record::default() }, plays: 1, ..Entry::default() };
        let song = |e: Entry| -> Table { [("its-a-me".to_string(), [("normal".to_string(), e)].into())].into() };
        let named = |folder: &str, name: &str, gb_id| ModOwner { name: name.into(), ..owner(folder, gb_id) };
        let old = ModProgress { name: "Marios Madness v2.0.1".into(), folder: "marios-madness-v2-0-1".into(), songs: song(rec(226_800, "a")), ..Default::default() };
        let new = named("friday-night-funkin-marios-madness", "Friday Night Funkin': Mario's Madness", Some(359_554));

        let mut d = SaveData::default();
        d.mods.insert("marios-madness-v2-0-1".into(), old.clone());
        d.sync_installed(std::slice::from_ref(&new));
        let m = &d.mods["marios-madness-v2-0-1"];
        assert_eq!((d.mods.len(), m.installed, m.gb_id, m.folder.as_str()), (1, true, Some(359_554), new.folder.as_str()));
        assert_eq!((m.songs["its-a-me"]["normal"].best.score, d.id_of(&new)), (226_800, "marios-madness-v2-0-1".into()));

        // A versão nova já tinha sido jogada: os dois se juntam e nada se perde.
        let mut d = SaveData::default();
        d.mods.insert("marios-madness-v2-0-1".into(), old.clone());
        let mine = ModProgress { name: new.name.clone(), folder: new.folder.clone(), gb_id: new.gb_id, songs: song(rec(100, "a")), ..Default::default() };
        d.mods.insert("gb-359554".into(), mine);
        d.sync_installed(std::slice::from_ref(&new));
        let e = &d.mods["gb-359554"].songs["its-a-me"]["normal"];
        assert_eq!((d.mods.len(), e.best.score, e.history[0].score, e.plays), (1, 226_800, 100, 2));

        // Duas versões instaladas: não dá para saber de qual é.
        let mut d = SaveData::default();
        d.mods.insert("velho".into(), ModProgress { folder: "Madness v1".into(), name: "Madness v1".into(), ..old });
        d.sync_installed(&[named("madness-v2", "Madness v2", None), named("madness-v3", "Madness v3", None)]);
        assert!(!d.mods["velho"].installed && d.mods["velho"].folder == "Madness v1");
        assert_eq!(d.id_of(&owner("Outro Mod v1.4", None)), "outro-mod");
    }

    #[test]
    fn a_week_with_help_is_not_a_record() {
        let mut d = SaveData::default();
        week_started();
        played_with_help();
        assert!(!d.submit_week("week1", Difficulty::Hard, 9000));
        assert_eq!(d.week_score("week1", Difficulty::Hard), 0);
        week_started();
        assert!(d.submit_week("week1", Difficulty::Hard, 100));
    }

    #[test]
    fn one_bad_entry_does_not_take_the_others() {
        let d = SaveData::from_json(
            r#"{"version":2,"mods":{"m":{"name":"M","folder":"m","installed":true,"songs":{"a":{"hard":{"score":5,"plays":1,"at":0},"easy":{"score":"x"}},"b":7}}}}"#,
        );
        assert_eq!(d.mods["m"].songs["a"].keys().collect::<Vec<_>>(), ["hard"]);
        assert!(SaveData::read(r#"{"mods":{"m":{"so"#).is_none(), "cortado: quem lê usa a cópia");
    }
}
