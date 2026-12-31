//! Skins que o jogador escolhe no menu Skins ([`crate::skins_menu`]): Boyfriend, Girlfriend, oponente e setas. Tudo sai do disco, sem rede:
//!
//! - os mods de skin do Psych Online, em `mods/<mod>/` ou `skins/<pasta>/`, como vêm ([`online`]);
//! - `data/skins.json` de um mod ativo (ou do overlay dele): `{"skins": [...]}`;
//! - `skins/<pasta>/skin.json`, ao lado de `mods/`: uma skin (ou uma lista), com os arquivos dela na mesma pasta.
//!
//! ```json
//! {"skins": [{"id": "neon", "name": "BF Neon", "slot": "bf", "character": "bf-neon", "variants": {"bf-car": "bf-neon-car"}},
//!            {"id": "setas", "slot": "notes", "strums": "noteSkins/NEON_assets"}]}
//! ```
//!
//! Quem manda: o que a música ou um mod troca vence a skin, a não ser que o jogador ligue "Forçar". Os arquivos de uma skin são
//! procurados primeiro na pasta de onde ela veio ([`crate::assets::Pin`]): outro mod com um arquivo de mesmo nome não os troca. Uma
//! skin que não abre, ou que sumiu, vira a Default, com um `[skins] WARN`.

pub mod online;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::assets::{self, Pin};
use crate::character::{Character, CharacterData};
use crate::gfx::TextureStore;
use crate::hud_theme::Strums;
use crate::mods::ModManager;
use crate::noteskin::NoteSkin2D;
use crate::settings::Settings;
use crate::song::warn_once;
use crate::stage_setup::{GIRLFRIEND, OPPONENT, PLAYER};

/// Arquivo de um mod, em `data/`.
pub const FILE: &str = "skins.json";
/// Pasta das skins soltas, relativa à raiz do jogo, e o arquivo de cada uma.
pub const DIR: &str = "skins";
pub const LOOSE: &str = "skin.json";

const MAX_BYTES: u64 = 256 * 1024;
const MAX_SKINS: usize = 256;

/// O que uma skin troca.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    #[serde(alias = "boyfriend", alias = "player")]
    Bf,
    #[serde(alias = "girlfriend")]
    Gf,
    #[serde(alias = "dad")]
    Opponent,
    #[serde(alias = "arrows")]
    Notes,
}

impl Slot {
    pub const ALL: [Self; 4] = [Self::Bf, Self::Gf, Self::Opponent, Self::Notes];

    /// Quem costuma estar no lugar: o que a skin troca quando não diz (`replaces`).
    fn usual(self) -> Option<&'static str> {
        [Some("bf"), Some("gf"), Some("dad"), None][self as usize]
    }

    /// O lugar de um personagem da cena.
    fn of(who: usize) -> Option<Self> {
        match who {
            PLAYER => Some(Self::Bf),
            OPPONENT => Some(Self::Opponent),
            GIRLFRIEND => Some(Self::Gf),
            _ => None,
        }
    }
}

/// O que o jogador escolheu (`settings.json`). Vazio = Default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkinChoice {
    pub bf: String,
    pub gf: String,
    pub opponent: String,
    pub notes: String,
    /// Vence também o que a música e os mods trocam.
    pub force: bool,
}

impl SkinChoice {
    pub fn get(&self, slot: Slot) -> &str {
        [&self.bf, &self.gf, &self.opponent, &self.notes][slot as usize]
    }

    pub fn set(&mut self, slot: Slot, key: String) {
        *self.slot_mut(slot) = key;
    }

    fn slot_mut(&mut self, slot: Slot) -> &mut String {
        match slot {
            Slot::Bf => &mut self.bf,
            Slot::Gf => &mut self.gf,
            Slot::Opponent => &mut self.opponent,
            Slot::Notes => &mut self.notes,
        }
    }
}

/// Uma skin como está no arquivo.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    id: String,
    #[serde(default)]
    name: String,
    slot: Slot,
    #[serde(default)]
    character: Option<String>,
    /// Personagens do jogo e quem entra no lugar de cada um, quando não é o `character`.
    #[serde(default)]
    variants: BTreeMap<String, String>,
    /// De quem ela toma o lugar. `*` = de qualquer um.
    #[serde(default)]
    replaces: Vec<String>,
    /// As setas, como no `strums` do `hud.json`, ou um `noteStyle` do V-Slice.
    #[serde(default)]
    strums: Option<Strums>,
    #[serde(default)]
    note_style: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Look {
    Character(String),
    Strums(Strums),
    NoteStyle(String),
}

/// Uma skin pronta para usar.
#[derive(Debug, Clone, PartialEq)]
pub struct Skin {
    /// `<mods/pasta ou skins/pasta>:<id>`: dois mods podem ter o mesmo id.
    pub key: String,
    pub name: String,
    /// Nome do mod (ou da pasta) de onde veio.
    pub source: String,
    pub slot: Slot,
    look: Look,
    variants: BTreeMap<String, String>,
    /// Quem entra no lugar de qualquer personagem com este fim de nome (`-pixel`, `-car`...).
    endings: Vec<(String, String)>,
    replaces: Vec<String>,
    pin: Pin,
}

/// Uma skin (ou a Default) carregada para se olhar.
pub enum Sample {
    Character(Box<Character>),
    Arrows(Box<NoteSkin2D>),
}

impl Sample {
    pub fn release(self, store: &mut dyn TextureStore) {
        match self {
            Self::Character(mut c) => c.release(store),
            Self::Arrows(a) => a.release(store),
        }
    }
}

/// O que `skin` mostra no lugar `slot`; sem ela, o que o jogo usa ali. `None` = a arte não abre. Só para fora de uma música: a busca
/// dos arquivos é a dela por um instante.
pub fn sample(store: &mut dyn TextureStore, slot: Slot, skin: Option<&Skin>) -> Option<Sample> {
    let scope = assets::enter_song(None);
    scope.pin(skin.map(|s| s.pin.clone()).into_iter().collect());
    let look = match (skin.map(|s| &s.look), slot.usual()) {
        (Some(Look::Character(c)), _) => Some(c.as_str()),
        (None, usual) => usual,
        _ => None,
    };
    match look {
        Some(id) => {
            let mut c = Character::load_with(store, id, slot == Slot::Bf);
            if !c.has_sprite() {
                c.release(store);
                return None;
            }
            Some(Sample::Character(Box::new(c)))
        }
        None => match skin {
            Some(s) => s.arrows(store),
            None => Some(NoteSkin2D::load_with(store)),
        }
        .map(|a| Sample::Arrows(Box::new(a))),
    }
}

impl Skin {
    /// As folhas que [`sample`] vai abrir, para decodificar antes.
    pub fn images(&self) -> Vec<PathBuf> {
        let of = |s: &String| assets::IMAGE_TYPES.iter().find_map(|e| assets::find_in(&self.pin.roots, &format!("{s}.{e}")));
        self.pin.stems.iter().filter(|s| s.starts_with("images/")).filter_map(of).collect()
    }

    fn arrows(&self, store: &mut dyn TextureStore) -> Option<NoteSkin2D> {
        match &self.look {
            Look::Strums(Strums::Sheet(s)) => NoteSkin2D::load_sheet_with(store, s),
            Look::Strums(Strums::Grid { grid, scale, tail, tails }) => NoteSkin2D::load_grid_with(store, grid, *scale, *tail, tails.as_deref()),
            Look::NoteStyle(id) => NoteSkin2D::load_style_with(store, id),
            Look::Character(_) => None,
        }
    }

    /// Confere os arquivos em `roots`. O erro é o que falta.
    fn build(e: Entry, owner: &str, source: &str, roots: &[PathBuf]) -> Result<Self, String> {
        if e.id.trim().is_empty() {
            return Err("sem `id`".into());
        }
        let mut stems = Vec::new();
        let look = match (e.slot, e.character, e.strums, e.note_style) {
            (Slot::Notes, None, Some(Strums::Sheet(s)), None) if !s.is_empty() => {
                note_image(roots, &s, true, &mut stems)?;
                Look::Strums(Strums::Sheet(s))
            }
            (Slot::Notes, None, Some(Strums::Grid { grid, scale, tail, tails }), None) => {
                note_image(roots, &grid, false, &mut stems)?;
                stems.push(format!("images/{}", tails.clone().unwrap_or_else(|| format!("{grid}ENDS"))));
                Look::Strums(Strums::Grid { grid, scale, tail, tails })
            }
            (Slot::Notes, None, None, Some(style)) => {
                let rel = format!("data/notestyles/{}.json", safe(&style)?);
                let v: serde_json::Value = read(roots, &rel)?;
                stems.push(format!("data/notestyles/{style}"));
                let art = v["assets"].as_object().into_iter().flatten().filter_map(|a| a.1["assetPath"].as_str());
                stems.extend(art.map(|a| format!("images/{}", crate::character::strip_library(a))));
                Look::NoteStyle(style)
            }
            (Slot::Notes, ..) => return Err("setas pedem `strums` ou `noteStyle`, e só um deles".into()),
            (_, Some(c), None, None) => {
                for id in std::iter::once(&c).chain(e.variants.values()) {
                    character_files(roots, safe(id)?, &mut stems, false)?;
                }
                Look::Character(c)
            }
            _ => return Err("um personagem pede só `character`".into()),
        };
        let replaces = if e.replaces.is_empty() { e.slot.usual().map(str::to_owned).into_iter().collect() } else { e.replaces };
        let name = if e.name.trim().is_empty() { e.id.trim().to_owned() } else { e.name.trim().to_owned() };
        let pin = Pin { roots: roots.into(), stems };
        Ok(Self { key: format!("{owner}:{}", e.id.trim()), name, source: source.to_owned(), slot: e.slot, look, variants: e.variants, endings: Vec::new(), replaces, pin })
    }

    fn variant(&self, id: &str) -> Option<&str> {
        let named = self.variants.iter().find(|v| v.0.eq_ignore_ascii_case(id));
        named.or_else(|| self.endings.iter().find(|v| id.to_lowercase().ends_with(&v.0)).map(|v| (&v.0, &v.1))).map(|v| v.1.as_str())
    }

    fn takes(&self, id: &str) -> bool {
        self.variant(id).is_some() || self.replaces.iter().any(|r| r == "*" || r.eq_ignore_ascii_case(id))
    }
}

fn safe(id: &str) -> Result<&str, String> {
    if crate::script_entry::safe_name(id) { Ok(id) } else { Err(format!("nome inválido: `{id}`")) }
}

fn read<T: serde::de::DeserializeOwned>(roots: &[PathBuf], rel: &str) -> Result<T, String> {
    let path = assets::find_in(roots, rel).ok_or_else(|| format!("falta {rel}"))?;
    let text = assets::read_text(&path).map_err(|e| e.to_string())?;
    crate::json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{rel}: {e}"))
}

fn has_image(roots: &[PathBuf], name: &str) -> bool {
    assets::IMAGE_TYPES.iter().any(|e| assets::find_in(roots, &format!("images/{name}.{e}")).is_some())
}

fn note_image(roots: &[PathBuf], name: &str, xml: bool, stems: &mut Vec<String>) -> Result<(), String> {
    if name.contains("..") || !has_image(roots, name) {
        return Err(format!("falta images/{name}.png"));
    }
    if xml && assets::find_in(roots, &format!("images/{name}.xml")).is_none() {
        return Err(format!("falta images/{name}.xml"));
    }
    stems.push(format!("images/{name}"));
    Ok(())
}

/// O JSON do personagem, as folhas e o ícone dele. `shared`: uma folha que a pasta não traz pode ser a do jogo.
fn character_files(roots: &[PathBuf], id: &str, stems: &mut Vec<String>, shared: bool) -> Result<CharacterData, String> {
    let found = ["data/characters", "characters"].map(|d| format!("{d}/{id}.json")).into_iter().find(|r| assets::find_in(roots, r).is_some());
    let rel = found.ok_or_else(|| format!("falta characters/{id}.json"))?;
    let text = read::<serde_json::Value>(roots, &rel)?.to_string();
    let data = CharacterData::from_any_str(id, &text).map_err(|e| format!("{rel}: {e}"))?;
    let sheets = data.sheets();
    let common = |s: &str| shared && (assets::IMAGE_TYPES.iter().any(|e| assets::find_common(&format!("images/{s}.{e}")).is_some()) || assets::find_common(&format!("images/{s}/Animation.json")).is_some());
    let missing = |s: &&String| !has_image(roots, s) && assets::find_in(roots, &format!("images/{s}/Animation.json")).is_none() && !common(s);
    if sheets.is_empty() || sheets.iter().any(|s| s.contains("..")) {
        return Err(format!("{rel}: sem folha"));
    }
    if let Some(s) = sheets.iter().find(missing) {
        return Err(format!("falta images/{s}.png"));
    }
    stems.extend([format!("data/characters/{id}"), format!("characters/{id}")]);
    stems.extend(sheets.iter().map(|s| format!("images/{s}")));
    let icon = if data.healthicon.is_empty() { id } else { &data.healthicon };
    stems.extend([format!("images/icons/icon-{icon}"), format!("images/icons/{icon}")]);
    Ok(data)
}

/// As skins de um arquivo. Uma entrada estragada não leva as outras.
fn from_file(path: &Path, owner: &str, source: &str, roots: &[PathBuf], out: &mut Vec<Skin>) {
    let warn = |id: &str, why: &str| warn_once(format!("[skins] WARN arquivo=\"{}\" skin=\"{id}\" motivo=\"{why}\" ação=ignorada", path.display()));
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        return warn("", "arquivo grande demais");
    }
    let text = assets::read_text(path).map_err(|e| e.to_string());
    let list = match text.and_then(|t| crate::json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())) {
        Ok(v) if v["skins"].is_array() => v["skins"].as_array().cloned().unwrap_or_default(),
        Ok(v) if v.is_object() => vec![v],
        Ok(_) => return warn("", "esperado um objeto JSON"),
        Err(e) => return warn("", &e),
    };
    for v in list {
        let id = v["id"].as_str().unwrap_or_default().to_owned();
        match serde_json::from_value::<Entry>(v).map_err(|e| e.to_string()).and_then(|e| Skin::build(e, owner, source, roots)) {
            Ok(s) if out.iter().any(|o| o.key == s.key) => warn(&id, "id repetido"),
            Ok(_) if out.len() >= MAX_SKINS => return warn(&id, "skins demais"),
            Ok(s) => out.push(s),
            Err(e) => warn(&id, &e),
        }
    }
}

/// Onde procurar os arquivos de uma pasta de `skins/`: ela, e o conteúdo dela quando o pacote veio com uma pasta por fora.
pub fn loose_roots(dir: &Path) -> Vec<PathBuf> {
    let inner = crate::mods::roots_of(dir).into_iter().filter(|r| r != dir);
    std::iter::once(dir.to_path_buf()).chain(inner).collect()
}

/// As skins soltas, em ordem alfabética, e depois as dos mods ativos, na ordem de prioridade deles. Numa pasta, as declaradas em JSON
/// vêm antes das que se acham pelos arquivos do Psych Online.
pub fn discover(mods: &ModManager) -> Vec<Skin> {
    let mut out = Vec::new();
    let loose = mods.game_root().join(DIR);
    online::warn_archives(&loose);
    for dir in assets::visible_dirs(&loose) {
        let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (owner, roots) = (format!("{DIR}/{folder}"), loose_roots(&dir));
        let file = assets::find_case_insensitive(&dir, LOOSE).filter(|p| p.is_file());
        if let Some(p) = &file {
            from_file(p, &owner, &folder, &roots, &mut out);
        }
        let name = crate::mods::name_of(&dir).unwrap_or_else(|| folder.clone());
        online::find(online::Place { dir: &dir, owner: &owner, source: &name, roots: &roots, loose: file.is_none() }, &mut out);
    }
    for m in mods.active().filter(|m| !m.global) {
        let roots = crate::mods::roots_of(&m.path);
        if let Some(p) = crate::mods::data_file(&m.path, &format!("data/{FILE}")) {
            from_file(&p, &m.id(), m.display_name(), &roots, &mut out);
        }
        online::find(online::Place { dir: &m.path, owner: &m.id(), source: m.display_name(), roots: &roots, loose: false }, &mut out);
    }
    out
}

static CATALOG: Mutex<Option<(u64, Arc<[Skin]>)>> = Mutex::new(None);

/// As skins de agora. Relidas quando os mods mudam ([`refresh`] = quando se quer).
pub fn catalog() -> Arc<[Skin]> {
    let now = assets::mods_generation();
    if let Some((at, list)) = CATALOG.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
        && *at == now
    {
        return list.clone();
    }
    let list: Arc<[Skin]> = discover(&assets::installed_mods()).into();
    *CATALOG.lock().unwrap_or_else(PoisonError::into_inner) = Some((now, list.clone()));
    list
}

/// Esquece a lista: uma skin copiada com o jogo aberto já aparece.
pub fn refresh() {
    assets::clear_listing_cache();
    *CATALOG.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// As skins de uma partida.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Worn {
    skins: [Option<Skin>; 4],
    force: bool,
}

impl Worn {
    pub fn of(settings: &Settings) -> Self {
        let choice = &settings.skins;
        if Slot::ALL.iter().all(|s| choice.get(*s).is_empty()) {
            return Self::default();
        }
        Self::pick(choice, &catalog())
    }

    fn pick(choice: &SkinChoice, list: &[Skin]) -> Self {
        let skins = Slot::ALL.map(|slot| {
            let key = Some(choice.get(slot)).filter(|k| !k.is_empty())?;
            let skin = list.iter().find(|s| s.slot == slot && s.key == key);
            if skin.is_none() {
                warn_once(format!("[skins] WARN skin=\"{key}\" motivo=\"não existe mais ou o mod dela está desligado\" ação=\"vale a Default\""));
            }
            skin.cloned()
        });
        Self { skins, force: choice.force }
    }

    fn skin(&self, slot: Slot) -> Option<&Skin> {
        self.skins[slot as usize].as_ref()
    }

    /// Onde procurar os arquivos das skins desta partida.
    pub fn pins(&self) -> Vec<Pin> {
        self.skins.iter().flatten().map(|s| s.pin.clone()).collect()
    }

    /// Quem entra no lugar de `id`, se a skin vale para ele.
    pub fn wear(&self, who: usize, id: &str) -> Option<String> {
        let skin = self.skin(Slot::of(who)?)?;
        let id = id.trim();
        // A GF como oponente (Tutorial) está no lugar dela, e não no do oponente.
        if crate::chart::is_nobody(id) || (who == OPPONENT && id.to_lowercase().starts_with("gf")) || !(self.force || skin.takes(id)) {
            return None;
        }
        if !self.force
            && let Some(by) = character_override(id, skin)
        {
            keeps(skin, &format!("o personagem `{id}`"), &by);
            return None;
        }
        match &skin.look {
            Look::Character(c) => Some(skin.variant(id).unwrap_or(c).to_owned()),
            _ => None,
        }
    }

    /// As setas da skin. `own`: a música já tem as dela. `None` = ficam as que estavam.
    pub fn strums(&self, store: &mut dyn TextureStore, own: bool) -> Option<NoteSkin2D> {
        let skin = self.skin(Slot::Notes)?;
        if !self.force {
            if own {
                keeps(skin, "as setas", "a música");
                return None;
            }
            if let Some(by) = NOTE_FILES.iter().find_map(|f| changed_by(&format!("images/{f}"), skin)) {
                keeps(skin, "as setas", &by);
                return None;
            }
        }
        skin.arrows(store)
    }
}

/// As imagens das setas comuns.
pub const NOTE_FILES: [&str; 4] = ["notes.png", "noteStrumline.png", "NOTE_assets.png", "NOTE_hold_assets.png"];

fn keeps(skin: &Skin, what: &str, by: &str) {
    warn_once(format!("[skins] skin=\"{}\" motivo=\"{by} já troca {what}\" ação=\"fica o que ele pede; Forçar, no menu Skins, vence\"", skin.key));
}

/// O mod que traz `rel`, sem contar a própria skin.
fn changed_by(rel: &str, skin: &Skin) -> Option<String> {
    let path = assets::find_unpinned(rel).filter(|p| !skin.pin.roots.iter().any(|r| p.starts_with(r)))?;
    Some(format!("o mod {}", assets::mod_owners().get(assets::owner_of(&path)?)?.name))
}

/// O mod que troca o JSON ou uma folha de `id`.
fn character_override(id: &str, skin: &Skin) -> Option<String> {
    let files = [format!("data/characters/{id}.json"), format!("characters/{id}.json"), format!("data/characters/{id}.xml")];
    if let Some(by) = files.iter().find_map(|f| changed_by(f, skin)) {
        return Some(by);
    }
    let own = files[..2].iter().find_map(|f| assets::read_text(assets::find_unpinned(f)?).ok()).and_then(|t| CharacterData::from_any_str(id, &t).ok());
    let sheets = own.or_else(|| CharacterData::builtin(id)).map(|d| d.sheets()).unwrap_or_default();
    sheets.iter().flat_map(|s| [format!("images/{s}.png"), format!("images/{s}/Animation.json")]).find_map(|f| changed_by(&f, skin))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::testing::Tmp;

    const NEON: &str = r#"{"image":"characters/neon","healthicon":"neon","animations":[{"anim":"idle","name":"i","offsets":[0,0]}]}"#;

    fn sample(tag: &str) -> Tmp {
        Tmp::new(
            &format!("skins-{tag}"),
            &[
                ("mods/A/data/skins.json", r#"{"skins":[{"id":"neon","name":"BF Neon","slot":"bf","character":"neon","variants":{"bf-car":"neon"}},
                    {"id":"quebrada","slot":"bf","character":"nao-existe"}, {"id":"x","slot":"chapeu"}, {"id":"campo","slot":"bf","character":"neon","cor":1},
                    {"id":"neon","slot":"gf","character":"neon"}, 7]}"#),
                ("mods/A/characters/neon.json", NEON),
                ("mods/A/images/characters/neon.png", "x"),
                ("mods/B/data/skins.json", "{ não"),
                ("mods/off/data/skins.json", r#"{"skins":[{"id":"n","slot":"notes","strums":"N"}]}"#),
                ("mods/off/images/N.png", "x"),
                ("mods/off/images/N.xml", "x"),
                ("modsList.txt", "off|0\n"),
                ("skins/setas/skin.json", r#"{"id":"s","slot":"notes","strums":"minhas/S"}"#),
                ("skins/setas/images/minhas/S.png", "x"),
                ("skins/setas/images/minhas/S.xml", "x"),
                ("skins/vazia/leia.txt", ""),
            ],
        )
    }

    #[test]
    fn finds_loose_and_mod_skins_and_drops_only_the_broken_ones() {
        let t = sample("acha");
        let list = discover(&ModManager::discover(&t.0));
        assert_eq!(list.iter().map(|s| (s.key.as_str(), s.name.as_str(), s.slot)).collect::<Vec<_>>(), [("skins/setas:s", "s", Slot::Notes), ("mods/A:neon", "BF Neon", Slot::Bf)]);
        assert!(discover(&ModManager::discover(t.0.join("nada"))).is_empty());
    }

    #[test]
    fn a_missing_skin_is_the_default_and_the_choice_is_kept() {
        let mut c = SkinChoice::default();
        c.set(Slot::Bf, "mods/A:neon".into());
        // O mod saiu: a escolha fica guardada, e a partida usa a Default.
        let w = Worn::pick(&c, &[]);
        assert!(w.wear(PLAYER, "bf").is_none() && w.pins().is_empty() && c.get(Slot::Bf) == "mods/A:neon");
    }

    #[test]
    fn it_takes_only_the_places_it_says_unless_forced() {
        let t = sample("veste");
        let list = discover(&ModManager::discover(&t.0));
        let mut c = SkinChoice { bf: "mods/A:neon".into(), ..Default::default() };
        let w = Worn::pick(&c, &list);
        assert_eq!([w.wear(PLAYER, "bf"), w.wear(PLAYER, "bf-car"), w.wear(PLAYER, "bf-pixel")], [Some("neon".into()), Some("neon".into()), None]);
        assert!(w.wear(GIRLFRIEND, "bf").is_none() && w.wear(OPPONENT, "bf").is_none());
        c.force = true;
        let w = Worn::pick(&c, &list);
        assert_eq!([w.wear(PLAYER, "bf-pixel"), w.wear(PLAYER, "none"), w.wear(PLAYER, "")], [Some("neon".into()), None, None]);
    }
}
