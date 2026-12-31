//! Preferências do jogador e recordes, salvos em JSON.
//!
//! - [`Settings`]: opções do menu Options (downscroll, ghost tapping, offset...).
//! - [`SaveData`]: recordes e semanas concluídas, por mod ([`crate::save`]).
//! - [`ModPrefs`]: ordem e ativação dos mods escolhidas no menu de mods.
//!
//! Os arquivos ficam em `$XDG_CONFIG_HOME/moonlua-engine/` (ou `~/.config/moonlua-engine/`,
//! ou `%APPDATA%\moonlua-engine\` no Windows; a pasta antiga `luaengine` ainda é lida se existir); sem pasta de configuração, ao lado do
//! executável (pasta atual). Arquivos ausentes ou inválidos viram o padrão,
//! e campos desconhecidos/ausentes são tolerados (`#[serde(default)]`).

use crate::mechanics::ActionKey;
use crate::modifiers::ModifierSet;
use crate::online::OnlineConfig;
use crate::storage;
pub use crate::save::{PlayDetails, SaveData};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::sync::atomic::{AtomicU8, Ordering};

use crate::dialogue_lang::DialogueLanguage;

pub const SETTINGS_FILE: &str = "settings.json";
pub const SAVE_FILE: &str = "scores.json";
pub const MODS_FILE: &str = "mods.json";

/// Limites do offset (ms) e da velocidade fixa.
pub const OFFSET_RANGE: (i32, i32) = (-500, 500);
pub const SPEED_RANGE: (f32, f32) = (1.0, 5.0);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "pt")]
    Portuguese,
    #[serde(rename = "en")]
    English,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::Portuguese, Self::English];

    /// Nome no próprio idioma.
    pub fn name(self) -> &'static str {
        self.pick(["PORTUGUÊS", "ENGLISH"])
    }

    pub fn next(self, delta: i32) -> Self {
        let n = Self::ALL.len() as i32;
        Self::ALL[(self as i32 + delta).rem_euclid(n) as usize]
    }

    /// `[português, inglês]`.
    pub fn pick(self, texts: [&'static str; 2]) -> &'static str {
        texts[self as usize]
    }

    /// O idioma das telas passa a ser este.
    pub fn apply(self) {
        #[cfg(not(test))]
        {
            LANGUAGE.store(self as u8, Ordering::Relaxed);
            moonz_select::lang::set_english(self == Self::English);
        }
        // Nos testes, cada thread tem o seu: um teste em inglês não muda o texto dos outros.
        #[cfg(test)]
        LANGUAGE.set(self);
    }

    /// O das telas agora ([`apply`](Self::apply)); português até alguém escolher.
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
    static LANGUAGE: std::cell::Cell<Language> = const { std::cell::Cell::new(Language::Portuguese) };
}

/// O texto no idioma das telas. Sem a versão em inglês (vazia), vale a portuguesa.
pub fn tr<'a>(pt: &'a str, en: &'a str) -> &'a str {
    match Language::current() {
        Language::English if !en.is_empty() => en,
        _ => pt,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Receptoras embaixo e notas subindo.
    pub downscroll: bool,
    /// Receptoras do jogador no centro, oponente escondido.
    pub middlescroll: bool,
    /// Apertar sem nota não conta miss.
    pub ghost_tapping: bool,
    /// Atraso das notas em ms (positivo = notas chegam depois). Compensa a
    /// latência do áudio sem mexer no relógio.
    pub offset_ms: i32,
    /// Velocidade de scroll fixa; `0` = a do chart.
    pub scroll_speed: f32,
    /// Flash vermelho no miss e piscadas dos menus.
    pub flashing_lights: bool,
    /// Zoom da câmera/HUD no beat.
    pub camera_zoom: bool,
    /// Quanto dos efeitos de nota ([`crate::note_fx`]) aparece.
    pub note_effects: crate::note_fx::Level,
    /// Transição por adesivos ([`crate::stickers`]): vazio = automática, `off` ou o id de um pacote.
    pub stickers: String,
    /// Qual tela de título ([`crate::branding`]).
    pub title_screen: crate::branding::TitleLook,
    /// Volume geral, 0..=100.
    pub volume: u8,
    pub show_fps: bool,
    pub show_memory: bool,
    pub show_build: bool,
    /// Idioma das telas: inglês até o jogador escolher outro. A chave `language` é de quando o padrão era o português e ia para o
    /// disco sem ninguém escolher: não é lida.
    #[serde(rename = "screen_language")]
    pub language: Language,
    /// Idioma das falas dos mods ([`crate::dialogue_lang`]). Inglês = a fala original.
    pub dialogue_language: DialogueLanguage,
    /// Tela cheia (F11 alterna em qualquer tela).
    pub fullscreen: bool,
    /// Teclas das mecânicas dos mods ([`crate::mechanics`]).
    #[serde(deserialize_with = "ActionKey::dodge")]
    pub dodge_key: ActionKey,
    #[serde(deserialize_with = "ActionKey::attack")]
    pub attack_key: ActionKey,
    /// Skins de personagem e de setas ([`crate::skins`]).
    pub skins: crate::skins::SkinChoice,
    /// Regras da partida que o jogador mudou.
    pub modifiers: ModifierSet,
    /// Servidor de lobby e identidade ([`crate::online`]).
    #[serde(deserialize_with = "OnlineConfig::lenient")]
    pub online: OnlineConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            downscroll: false,
            middlescroll: false,
            ghost_tapping: true,
            offset_ms: 0,
            scroll_speed: 0.0,
            flashing_lights: true,
            camera_zoom: true,
            note_effects: crate::note_fx::Level::Full,
            stickers: String::new(),
            title_screen: Default::default(),
            volume: 100,
            show_fps: false,
            show_memory: false,
            show_build: false,
            language: Language::English,
            dialogue_language: DialogueLanguage::English,
            fullscreen: true,
            dodge_key: ActionKey::Space,
            attack_key: ActionKey::LeftShift,
            skins: Default::default(),
            modifiers: ModifierSet::default(),
            online: OnlineConfig::default(),
        }
    }
}

impl Settings {
    /// Volume linear 0..=1.
    pub fn volume_linear(&self) -> f32 {
        let volume = HANDED.with_borrow(|h| h.as_ref().filter(|h| h.before.volume != h.after.volume).map_or(self.volume, |h| h.after.volume));
        volume.min(100) as f32 / 100.0
    }

    /// Velocidade efetiva para um chart.
    pub fn speed_for(&self, chart_speed: f64) -> f64 {
        if self.scroll_speed > 0.0 { self.scroll_speed as f64 } else { chart_speed }
    }

    /// Corrige valores fora da faixa (arquivo editado à mão).
    pub fn sanitized(mut self) -> Self {
        self.offset_ms = self.offset_ms.clamp(OFFSET_RANGE.0, OFFSET_RANGE.1);
        if !(self.scroll_speed.is_finite() && self.scroll_speed >= SPEED_RANGE.0) {
            self.scroll_speed = 0.0;
        }
        self.scroll_speed = self.scroll_speed.min(SPEED_RANGE.1);
        self.volume = self.volume.min(100);
        self.modifiers = self.modifiers.sanitized();
        if self.dodge_key == self.attack_key {
            self.attack_key = self.dodge_key.next(1, self.dodge_key);
        }
        self
    }

    pub fn from_json(text: &str) -> Self {
        Self::read(text).unwrap_or_default()
    }

    /// `None` = o arquivo não é JSON. Um campo estragado volta ao padrão dele sem levar os outros junto.
    fn read(text: &str) -> Option<Self> {
        let text = text.trim_start_matches('\u{feff}');
        if let Ok(s) = serde_json::from_str::<Self>(text) {
            return Some(s.sanitized());
        }
        let file: serde_json::Map<String, serde_json::Value> = crate::json::read(text, &SETTINGS_FILE).ok()?;
        let mut good = serde_json::Map::new();
        for (k, v) in file {
            good.insert(k.clone(), v);
            if serde_json::from_value::<Self>(good.clone().into()).is_err() {
                good.remove(&k);
                eprintln!("[settings] WARN: `{k}` inválido em {SETTINGS_FILE}; usando o padrão dele");
            }
        }
        serde_json::from_value::<Self>(good.into()).ok().map(Self::sanitized)
    }

    /// As opções salvas; ilegíveis, as da cópia de segurança ([`storage`]); sem nada, o padrão.
    pub fn load() -> Self {
        let s: Self = storage::read(&config_dir().join(SETTINGS_FILE), Self::read).unwrap_or_default();
        s.language.apply();
        s.dialogue_language.apply();
        // O processo filho do host wgpu só tem uma música: a outra tela não é dele.
        if std::env::var_os("MOONLUA_WGPU_HOST").is_none_or(|v| v.is_empty() || v == "0") {
            crate::stickers::configure(&s.stickers);
            s.title_screen.apply();
        }
        s
    }

    pub fn save(&self) {
        let newest = handed(self);
        let _ = write_file(SETTINGS_FILE, &serde_json::to_string_pretty(newest.as_ref().unwrap_or(self)).unwrap_or_default());
    }
}

/// Opções mudadas na pausa de uma partida do macroquad.
///
/// O laço de lá tem a cópia dele e só a empresta para leitura. O que muda durante a música fica aqui, e quem está na biblioteca lê por cima
/// da cópia velha ([`handed`]) até uma tela que a recebe para mudar a pôr em dia ([`catch_up`]). No `wgpu-backend` o host recebe as
/// opções novas direto ([`crate::play::PlayState::take_settings`]), e isto fica vazio. Tudo corre na thread da janela.
struct Handed {
    before: Settings,
    after: Settings,
    /// A tela cheia que o laço pediu por último: o F11 mexe na cópia dele.
    asked: Option<bool>,
}

thread_local! {
    static HANDED: std::cell::RefCell<Option<Handed>> = const { std::cell::RefCell::new(None) };
}

/// Deixa `after` no lugar de `before`, a cópia que ninguém daqui pode mudar.
pub fn hand_over(before: &Settings, after: &Settings) {
    HANDED.with_borrow_mut(|h| {
        let asked = h.as_ref().and_then(|h| h.asked);
        *h = Some(Handed { before: before.clone(), after: after.clone(), asked });
    });
}

/// `mine` com o que mudou na pausa por cima. `None` = nada mudou.
pub fn handed(mine: &Settings) -> Option<Settings> {
    HANDED.with_borrow(|h| h.as_ref().map(|h| h.over(mine)))
}

/// Põe `mine` em dia. Daqui em diante ela é a que vale. `true` = tinha o que mudar.
pub fn catch_up(mine: &mut Settings) -> bool {
    let Some(h) = HANDED.take() else { return false };
    *mine = h.over(mine);
    true
}

/// As luzes piscantes que valem, quando a cópia do laço diz `mine`.
pub fn flashing_lights(mine: bool) -> bool {
    HANDED.with_borrow(|h| h.as_ref().filter(|h| h.before.flashing_lights != h.after.flashing_lights).map_or(mine, |h| h.after.flashing_lights))
}

/// A tela cheia que a janela deve ter, quando o laço pede `asked`.
pub fn wanted_fullscreen(asked: bool) -> bool {
    HANDED.with_borrow_mut(|h| {
        let Some(h) = h else { return asked };
        if h.asked.replace(asked).is_some_and(|old| old != asked) {
            // F11: troca o que está na tela, e não o que a cópia velha diz.
            h.after.fullscreen = !h.after.fullscreen;
        }
        h.after.fullscreen
    })
}

impl Handed {
    fn over(&self, mine: &Settings) -> Settings {
        let fields = |s: &Settings| serde_json::to_value(s).ok().and_then(|v| if let serde_json::Value::Object(m) = v { Some(m) } else { None }).unwrap_or_default();
        let (before, after, mut out) = (fields(&self.before), fields(&self.after), fields(mine));
        for (k, v) in after.into_iter().filter(|(k, v)| before.get(k) != Some(v)) {
            out.insert(k, v);
        }
        let mut s = serde_json::from_value(out.into()).unwrap_or_else(|_| mine.clone());
        s.fullscreen = self.after.fullscreen;
        s
    }
}

const OPENINGS_FILE: &str = "openings.json";

/// O vídeo de abertura `path` já passou nesta instalação?
pub fn opening_seen(path: &Path) -> bool {
    let seen: Vec<String> = read_file(OPENINGS_FILE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    seen.iter().any(|s| *s == opening_key(path))
}

/// Anota que ele passou. Apagar o `openings.json` o mostra de novo.
pub fn mark_opening(path: &Path) {
    let mut seen: Vec<String> = read_file(OPENINGS_FILE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    if !opening_seen(path) {
        seen.push(opening_key(path));
        write_file(OPENINGS_FILE, &serde_json::to_string_pretty(&seen).unwrap_or_default());
    }
}

fn opening_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").trim_start_matches("./").to_string()
}

/// Um mod em [`ModPrefs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModPref {
    /// [`crate::mods::ModInfo::id`] (`mods/<pasta>`, `content/<pasta>` ou `mods` para a pasta global).
    pub id: String,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
}

fn enabled_default() -> bool {
    true
}

/// Escolhas do menu de mods (`mods.json`), da maior para a menor prioridade. Para os mods citados aqui valem mais
/// que o `modsList.txt`/`mods/pack.json`; os outros seguem a regra normal de [`crate::mods`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModPrefs {
    pub mods: Vec<ModPref>,
}

impl ModPrefs {
    pub fn from_json(text: &str) -> Self {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default()
    }

    pub fn load() -> Self {
        read_file(MODS_FILE).map(|t| Self::from_json(&t)).unwrap_or_default()
    }

    /// `false` = não deu para gravar (o motivo já saiu no log).
    pub fn save(&self) -> bool {
        write_file(MODS_FILE, &serde_json::to_string_pretty(self).unwrap_or_default())
    }
}

/// Pasta de configuração da engine (sem criar).
pub fn config_dir() -> PathBuf {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = env("MOONLUA_CONFIG_DIR").or_else(|| env("LUAENGINE_CONFIG_DIR")) {
        return dir;
    }
    let base = if cfg!(windows) {
        env("APPDATA")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    };
    let Some(base) = base else { return PathBuf::from(".") };
    let dir = base.join("moonlua-engine");
    // Saves da época em que a engine se chamava LuaEngine continuam valendo.
    let legacy = base.join("luaengine");
    if !dir.exists() && legacy.is_dir() {
        return legacy;
    }
    dir
}

fn read_file(name: &str) -> Option<String> {
    storage::read(&config_dir().join(name), |t| serde_json::from_str::<serde::de::IgnoredAny>(t.trim_start_matches('\u{feff}')).ok().map(|_| t.to_owned()))
}

fn write_file(name: &str, text: &str) -> bool {
    storage::save(&config_dir().join(name), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_defaults() {
        let s = Settings { downscroll: true, offset_ms: 35, scroll_speed: 2.5, volume: 40, ..Default::default() };
        let back = Settings::from_json(&serde_json::to_string(&s).unwrap());
        assert_eq!(back, s);
        // Campos ausentes usam o padrão; lixo vira padrão.
        let partial = Settings::from_json(r#"{"downscroll": true, "campo_novo": 1}"#);
        assert!(partial.downscroll && partial.ghost_tapping && partial.volume == 100 && partial.fullscreen);
        assert_eq!(Settings::from_json("nada"), Settings::default());
        // Inglês até alguém escolher; o `pt` que ia para o disco sozinho não é uma escolha.
        assert_eq!(Settings::from_json(r#"{"language": "pt"}"#).language, Language::English);
        // Um campo estragado não leva os outros.
        let one = Settings::from_json(r#"{"downscroll": true, "volume": "alto", "screen_language": "klingon", "offset_ms": 40, "flashing_lights": false,}"#);
        assert_eq!(one, Settings { downscroll: true, offset_ms: 40, flashing_lights: false, ..Default::default() });
        let all = Settings { language: Language::Portuguese, flashing_lights: false, offset_ms: -35, volume: 30, show_fps: true, show_memory: true, show_build: true, ..Default::default() };
        assert_eq!(Settings::from_json(&serde_json::to_string_pretty(&all).unwrap()), all);
    }

    #[test]
    fn what_changes_in_the_pause_reaches_the_copy_nobody_could_change() {
        let mut mine = Settings { fullscreen: false, volume: 80, ..Settings::default() };
        assert!(handed(&mine).is_none() && !catch_up(&mut mine) && wanted_fullscreen(true));
        let new = Settings { offset_ms: 12, volume: 30, downscroll: true, ..mine.clone() };
        hand_over(&mine, &new);
        assert_eq!((handed(&mine), mine.volume_linear(), new.volume_linear()), (Some(new.clone()), 0.3, 0.3));
        // F11 no laço: a cópia dele muda, e a janela acompanha.
        assert!(!wanted_fullscreen(false) && wanted_fullscreen(true) && wanted_fullscreen(true));
        mine.fullscreen = true;
        assert!(catch_up(&mut mine));
        assert_eq!(mine, Settings { fullscreen: true, ..new });
        assert!(handed(&mine).is_none() && !catch_up(&mut mine));
        // Ligada na pausa, com a cópia velha desligada: o F11 seguinte desliga.
        let old = Settings { fullscreen: false, ..Settings::default() };
        hand_over(&old, &Settings { fullscreen: true, ..old.clone() });
        assert!(wanted_fullscreen(false) && !wanted_fullscreen(true) && wanted_fullscreen(false));
        catch_up(&mut mine);
    }

    #[test]
    fn a_bad_key_keeps_the_other_options() {
        let keys = |t: &str| {
            let s = Settings::from_json(t);
            assert!(s.downscroll, "{t}");
            (s.dodge_key, s.attack_key)
        };
        assert_eq!(keys(r#"{"downscroll": true}"#), (ActionKey::Space, ActionKey::LeftShift));
        assert_eq!(keys(r#"{"downscroll": true, "dodge_key": "q", "attack_key": 7}"#), (ActionKey::Q, ActionKey::LeftShift));
        assert_eq!(keys(r#"{"downscroll": true, "dodge_key": "e", "attack_key": "e"}"#), (ActionKey::E, ActionKey::F));
    }

    #[test]
    fn settings_are_sanitized() {
        let s = Settings::from_json(r#"{"offset_ms": 9000, "scroll_speed": 0.2, "volume": 250}"#);
        assert_eq!((s.offset_ms, s.scroll_speed, s.volume), (500, 0.0, 100));
        assert_eq!(Settings::from_json(r#"{"scroll_speed": 9.0}"#).scroll_speed, 5.0);
        assert_eq!(s.speed_for(1.8), 1.8);
        assert_eq!(Settings { scroll_speed: 3.0, ..Default::default() }.speed_for(1.8), 3.0);
    }

    #[test]
    fn mod_prefs_roundtrip_and_tolerance() {
        let p = ModPrefs { mods: vec![ModPref { id: "mods/B".into(), enabled: false }, ModPref { id: "mods/A".into(), enabled: true }] };
        assert_eq!(ModPrefs::from_json(&serde_json::to_string(&p).unwrap()), p);
        assert!(ModPrefs::from_json(r#"{"mods":[{"id":"mods/A"}],"novo":1}"#).mods[0].enabled);
        assert_eq!(ModPrefs::from_json("lixo"), ModPrefs::default());
    }

    #[test]
    fn details_follow_the_record_and_old_saves_still_load() {
        let old = SaveData::from_json(r#"{"weeks":{},"songs":{"a-hard":50}}"#);
        assert_eq!((old.song_score_named("a", "hard"), old.song_details("a", "hard")), (50, None));
        let mut d = SaveData::default();
        let (good, bad) = (PlayDetails { accuracy: 97.5, misses: 1 }, PlayDetails { accuracy: 60.0, misses: 20 });
        assert!(d.submit_play("a-erect", "nightmare", 100, good));
        assert!(!d.submit_play("a-erect", "nightmare", 90, bad));
        assert!(d.submit_play("a-erect", "erect", 90, bad));
        assert_eq!((d.song_details("a-erect", "nightmare"), d.song_details("a-erect", "erect")), (Some(good), Some(bad)));
        assert_eq!(SaveData::from_json(&serde_json::to_string(&d).unwrap()), d);
        // Recorde novo sem detalhes não fica com os do antigo.
        assert!(d.submit_song_named("a-erect", "erect", 95));
        assert_eq!(d.song_details("a-erect", "erect"), None);
    }
}
