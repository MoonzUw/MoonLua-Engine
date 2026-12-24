//! Medalhas: gatilhos do `newgrounds.json`, o que já foi desbloqueado (em disco) e a lista mostrada no menu.
//!
//! Gatilhos (`medals` na configuração, sem diferenciar maiúsculas):
//!
//! | Chave | Quando |
//! |---|---|
//! | `bopeebo-hard` | terminar a música nessa dificuldade |
//! | `bopeebo` | terminar a música em qualquer dificuldade |
//! | `week:week1`, `week:week1-hard` | terminar a semana no Story Mode |
//! | `*` | terminar qualquer música |
//! | `login` | entrar na conta do Newgrounds, também com a sessão lembrada ao abrir o jogo |
//!
//! `login` é reservado: não vale para uma música com esse nome. Com `:fc` no fim (`bopeebo-hard:fc`, `week:week1:fc`, `*:fc`), só sem nenhum erro.

use super::icons::{self, IconCache, Wanted};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const LOGIN: &str = "login";
/// Nome e descrição das secretas.
const HIDDEN: &str = "???";

fn is_login(trigger: &str) -> bool {
    trigger.trim().eq_ignore_ascii_case(LOGIN)
}

/// Ids das medalhas ganhas ao entrar na conta.
pub(super) fn on_login(medals: &BTreeMap<String, u64>) -> BTreeSet<u64> {
    medals.iter().filter(|(t, _)| is_login(t)).map(|(_, m)| *m).collect()
}

/// Ids das medalhas ganhas. `id` é a música ou `week:<semana>`.
pub(super) fn earned(medals: &BTreeMap<String, u64>, id: &str, difficulty: &str, full_combo: bool) -> BTreeSet<u64> {
    let id = id.to_lowercase();
    let full = format!("{id}-{}", difficulty.to_lowercase());
    let hit = |trigger: &str| {
        let t = trigger.trim().to_lowercase();
        let (name, fc) = t.strip_suffix(":fc").map_or((t.as_str(), false), |n| (n, true));
        (full_combo || !fc) && (name == id || name == full || (name == "*" && !id.starts_with("week:")))
    };
    medals.iter().filter(|(t, _)| !is_login(t) && hit(t)).map(|(_, m)| *m).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MedalState {
    Locked,
    /// Ganha, à espera da rede ou do login.
    Sending,
    Unlocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MedalRow {
    pub id: u64,
    /// `???` numa medalha secreta ainda não desbloqueada, como a descrição.
    pub name: String,
    pub description: String,
    /// 0 = não mostrar.
    pub points: i64,
    pub state: MedalState,
    /// PNG em disco. Só nas desbloqueadas, e só depois de baixado.
    pub icon: Option<PathBuf>,
}

/// Cópia para a tela.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MedalView {
    pub rows: Vec<MedalRow>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Account {
    #[default]
    Off,
    Connecting,
    /// Login aberto no navegador.
    Waiting,
    Online(String),
}

/// Cópia da conta para o Options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountView {
    pub account: Account,
    /// Id público no site; 0 = desconhecido ou sem conta.
    pub user_id: i64,
    pub status: String,
}

/// O que fica em disco. Vale só para o mesmo app e a mesma conta.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    app_id: String,
    user: i64,
    unlocked: BTreeSet<u64>,
}

struct Medal {
    id: u64,
    name: String,
    description: String,
    points: i64,
    secret: bool,
    icon: String,
}

/// Estado compartilhado entre a thread (escreve) e a tela (copia quando `revision` muda).
pub(super) struct Board {
    saved: Saved,
    file: Option<PathBuf>,
    configured: BTreeSet<u64>,
    /// `None` = o site ainda não respondeu.
    list: Option<Vec<Medal>>,
    sending: BTreeSet<u64>,
    icons: IconCache,
    show_secret: bool,
    pub(super) account: Account,
    status: String,
    revision: u64,
}

impl Board {
    pub(super) fn new(cfg: &super::Config, file: Option<PathBuf>) -> Self {
        let app_id = cfg.app_id.trim().to_string();
        let saved = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        let saved = saved.and_then(|t| serde_json::from_str::<Saved>(&t).ok()).filter(|s| s.app_id == app_id);
        Self {
            icons: IconCache::open(file.as_ref().map(|f| f.with_file_name(icons::DIR))),
            saved: saved.unwrap_or(Saved { app_id, ..Default::default() }),
            file,
            configured: cfg.medals.values().copied().collect(),
            list: None,
            sending: BTreeSet::new(),
            show_secret: cfg.debug,
            account: Account::Off,
            status: "Voce ainda nao entrou no Newgrounds (Options).".into(),
            revision: 1,
        }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let text = serde_json::to_string_pretty(&self.saved).unwrap_or_default();
        if let Err(e) = std::fs::write(file, text) {
            eprintln!("[newgrounds] medalhas não salvas: {e}");
        }
    }

    pub(super) fn has(&self, id: u64) -> bool {
        self.saved.unlocked.contains(&id)
    }

    pub(super) fn set_status(&mut self, status: impl Into<String>) {
        self.status = status.into();
        self.revision += 1;
    }

    pub(super) fn set_account(&mut self, account: Account, status: impl Into<String>) {
        self.account = account;
        self.set_status(status);
    }

    /// Saída da conta: apaga o arquivo e a lista. O próximo login lê tudo do site.
    pub(super) fn clear(&mut self) {
        self.saved = Saved { app_id: std::mem::take(&mut self.saved.app_id), ..Default::default() };
        self.list = None;
        self.sending.clear();
        self.revision += 1;
        if let Some(f) = &self.file
            && let Err(e) = std::fs::remove_file(f)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("[newgrounds] medalhas locais não apagadas: {e}");
        }
    }

    pub(super) fn account_view(&self, seen: &mut u64) -> Option<AccountView> {
        if *seen == self.revision {
            return None;
        }
        *seen = self.revision;
        let user_id = if matches!(self.account, Account::Online(_)) { self.saved.user } else { 0 };
        Some(AccountView { account: self.account.clone(), user_id, status: self.status.clone() })
    }

    /// Outra conta: o que a anterior desbloqueou não vale.
    pub(super) fn set_user(&mut self, user: i64) {
        if self.saved.user != user {
            self.saved.user = user;
            self.saved.unlocked.clear();
            self.save();
            self.revision += 1;
        }
    }

    pub(super) fn set_sending(&mut self, id: u64, on: bool) {
        if if on { self.sending.insert(id) } else { self.sending.remove(&id) } {
            self.revision += 1;
        }
    }

    pub(super) fn unlocked(&mut self, id: u64) {
        self.sending.remove(&id);
        self.saved.unlocked.insert(id);
        self.save();
        self.revision += 1;
    }

    /// Resposta de `Medal.getList` com sessão: para as medalhas da lista, o site manda.
    pub(super) fn sync(&mut self, data: &Value) {
        let text = |v: &Value| v.as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).collect::<String>();
        let mut list = Vec::new();
        for m in data["medals"].as_array().map(Vec::as_slice).unwrap_or_default() {
            let Some(id) = m["id"].as_u64() else { continue };
            match m["unlocked"].as_bool() {
                Some(true) => drop(self.saved.unlocked.insert(id)),
                Some(false) => drop(self.saved.unlocked.remove(&id)),
                None => {}
            }
            list.push(Medal {
                id,
                name: text(&m["name"]),
                description: text(&m["description"]),
                points: m["value"].as_i64().unwrap_or(0),
                secret: m["secret"].as_bool().unwrap_or(false),
                icon: text(&m["icon"]),
            });
        }
        self.list = Some(list);
        self.save();
        self.revision += 1;
    }

    /// Ícones que faltam no disco, já reservados. Os das secretas só depois de desbloqueadas.
    pub(super) fn wanted_icons(&mut self) -> Vec<Wanted> {
        let (icons, unlocked) = (&mut self.icons, &self.saved.unlocked);
        let known = self.list.iter().flatten().filter(|m| !m.secret || unlocked.contains(&m.id));
        known.filter_map(|m| icons.want(m.id, &m.icon)).collect()
    }

    pub(super) fn icon_done(&mut self, w: &Wanted, ok: bool) {
        self.icons.done(w, ok);
        self.revision += 1;
    }

    /// `None` = nada mudou desde `seen`.
    pub(super) fn view(&self, seen: &mut u64) -> Option<MedalView> {
        if *seen == self.revision {
            return None;
        }
        *seen = self.revision;
        let state = |id: u64| match () {
            _ if self.has(id) => MedalState::Unlocked,
            _ if self.sending.contains(&id) => MedalState::Sending,
            _ => MedalState::Locked,
        };
        let known = self.list.as_deref().unwrap_or_default();
        let row = |id: u64, name: String, description: String, points: i64| {
            let state = state(id);
            let icon = self.icons.get(id).filter(|_| state == MedalState::Unlocked).map(Into::into);
            MedalRow { id, name, description, points, state, icon }
        };
        let mut rows: Vec<MedalRow> = known
            .iter()
            .map(|m| {
                if m.secret && !self.has(m.id) && !self.show_secret {
                    row(m.id, HIDDEN.into(), HIDDEN.into(), 0)
                } else {
                    row(m.id, m.name.clone(), m.description.clone(), m.points)
                }
            })
            .collect();
        // Ids da configuração que o site não listou.
        let why = if self.list.is_some() { "Este ID nao existe no projeto do Newgrounds." } else { "Sem detalhes do site ainda." };
        let missing = self.configured.iter().filter(|id| known.iter().all(|m| m.id != **id));
        rows.extend(missing.map(|&id| row(id, format!("Medalha {id}"), why.into(), 0)));
        Some(MedalView { rows, status: self.status.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::newgrounds::Config;
    use serde_json::json;

    fn config(debug: bool) -> Config {
        Config { app_id: "1:a".into(), debug, medals: BTreeMap::from([("*".into(), 9)]), ..Default::default() }
    }

    #[test]
    fn triggers_match_song_difficulty_week_and_full_combo() {
        let keys = ["bopeebo", "Bopeebo-Hard", "bopeebo-hard:fc", "week:week1", "week:week1-hard:fc", "*", "*:fc"];
        let m: BTreeMap<String, u64> = keys.iter().zip(1..).map(|(k, i)| (k.to_string(), i)).collect();
        let got = |id: &str, d: &str, fc| earned(&m, id, d, fc).into_iter().collect::<Vec<_>>();
        assert_eq!(got("Bopeebo", "hard", false), [1, 2, 6]);
        assert_eq!(got("bopeebo", "hard", true), [1, 2, 3, 6, 7]);
        assert_eq!(got("bopeebo", "easy", true), [1, 6, 7]);
        assert_eq!(got("week:week1", "hard", true), [4, 5]);
        assert_eq!(got("week:week2", "hard", true), [0u64; 0]);
    }

    #[test]
    fn the_site_wins_over_the_local_list() {
        let mut b = Board::new(&config(false), None);
        b.unlocked(1);
        b.unlocked(50);
        b.sync(&json!({"medals":[{"id":1,"name":"A","unlocked":false,"value":5},{"id":2,"name":"B","unlocked":true},{"name":"sem id"}]}));
        assert!(!b.has(1) && b.has(2) && b.has(50));
        let v = b.view(&mut 0).expect("mudou");
        assert_eq!(v.rows.iter().map(|r| (r.id, r.state)).collect::<Vec<_>>(), [(1, MedalState::Locked), (2, MedalState::Unlocked), (9, MedalState::Locked)]);
        assert!(v.rows[2].description.contains("nao existe"));
    }

    #[test]
    fn view_only_when_something_changed() {
        let (mut b, mut seen) = (Board::new(&config(false), None), 0);
        assert!(b.view(&mut seen).is_some() && b.view(&mut seen).is_none());
        b.set_sending(9, true);
        assert_eq!(b.view(&mut seen).expect("mudou").rows[0].state, MedalState::Sending);
        b.set_sending(9, true);
        assert!(b.view(&mut seen).is_none());
    }

    #[test]
    fn secret_medals_are_hidden_until_unlocked_except_in_debug() {
        let texts = |debug, unlocked: bool, sending| {
            let mut b = Board::new(&config(debug), None);
            b.sync(&json!({"medals":[{"id":1,"name":"A","description":"B","value":5,"secret":true,"unlocked":unlocked}]}));
            b.set_sending(1, sending);
            let r = b.view(&mut 0).expect("mudou").rows.swap_remove(0);
            (r.name, r.description, r.points)
        };
        let [hidden, shown] = [("???".to_string(), "???".to_string(), 0), ("A".to_string(), "B".to_string(), 5)];
        assert_eq!([texts(false, false, false), texts(false, false, true)], [hidden.clone(), hidden]);
        assert_eq!([texts(false, true, false), texts(true, false, false)], [shown.clone(), shown]);
    }

    #[test]
    fn login_is_its_own_trigger() {
        let m = BTreeMap::from([(" Login ".to_string(), 1), ("*".to_string(), 2), ("login-hard".to_string(), 3)]);
        assert_eq!(on_login(&m), BTreeSet::from([1]));
        assert_eq!(earned(&m, "login", "hard", true), BTreeSet::from([2, 3]));
    }

    #[test]
    fn saved_medals_belong_to_one_app_and_one_account() {
        let file = std::env::temp_dir().join(format!("moonlua-ng-medals-{}.json", std::process::id()));
        let open = |cfg: &Config| Board::new(cfg, Some(file.clone()));
        let mut b = open(&config(false));
        b.set_user(7);
        b.unlocked(1);
        assert!(open(&config(false)).has(1));
        assert!(!open(&Config { app_id: "2:b".into(), ..Default::default() }).has(1));
        let mut b = open(&config(false));
        b.set_user(7);
        assert!(b.has(1));
        b.set_user(8);
        assert!(!b.has(1) && !open(&config(false)).has(1));
        let _ = std::fs::remove_file(file);
    }
}
