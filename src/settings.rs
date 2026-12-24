//! Preferências do jogador e recordes, salvos em JSON.
//!
//! - [`Settings`]: opções do menu Options (downscroll, ghost tapping, offset...).
//! - [`SaveData`]: recordes por semana e por música, separados por dificuldade.
//! - [`ModPrefs`]: ordem e ativação dos mods escolhidas no menu de mods.
//!
//! Os arquivos ficam em `$XDG_CONFIG_HOME/moonlua-engine/` (ou `~/.config/moonlua-engine/`,
//! ou `%APPDATA%\moonlua-engine\` no Windows; a pasta antiga `luaengine` ainda é lida se existir); sem pasta de configuração, ao lado do
//! executável (pasta atual). Arquivos ausentes ou inválidos viram o padrão,
//! e campos desconhecidos/ausentes são tolerados (`#[serde(default)]`).

use crate::online::OnlineConfig;
use crate::song::Difficulty;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SETTINGS_FILE: &str = "settings.json";
pub const SAVE_FILE: &str = "scores.json";
pub const MODS_FILE: &str = "mods.json";

/// Limites do offset (ms) e da velocidade fixa.
pub const OFFSET_RANGE: (i32, i32) = (-500, 500);
pub const SPEED_RANGE: (f32, f32) = (1.0, 5.0);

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
    /// Volume geral, 0..=100.
    pub volume: u8,
    pub show_fps: bool,
    /// Tela cheia (F11 alterna em qualquer tela).
    pub fullscreen: bool,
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
            volume: 100,
            show_fps: false,
            fullscreen: true,
            online: OnlineConfig::default(),
        }
    }
}

impl Settings {
    /// Volume linear 0..=1.
    pub fn volume_linear(&self) -> f32 {
        self.volume.min(100) as f32 / 100.0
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
        self
    }

    pub fn from_json(text: &str) -> Self {
        serde_json::from_str::<Settings>(text.trim_start_matches('\u{feff}')).unwrap_or_default().sanitized()
    }

    pub fn load() -> Self {
        read_file(SETTINGS_FILE).map(|t| Self::from_json(&t)).unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = write_file(SETTINGS_FILE, &serde_json::to_string_pretty(self).unwrap_or_default());
    }
}

/// Recordes: `"<id>-<dificuldade>"` -> pontuação.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SaveData {
    pub weeks: BTreeMap<String, i64>,
    pub songs: BTreeMap<String, i64>,
    /// Precisão e erros da partida de cada recorde de `songs`, com a mesma chave. Recordes antigos não têm.
    pub details: BTreeMap<String, PlayDetails>,
}

/// O que uma partida teve além da pontuação.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayDetails {
    /// Em %, 0..=100.
    pub accuracy: f64,
    pub misses: u32,
}

fn score_key(id: &str, difficulty: Difficulty) -> String {
    named_key(id, difficulty.as_str())
}

fn named_key(id: &str, difficulty: &str) -> String {
    format!("{}-{}", id.to_lowercase(), difficulty.to_lowercase())
}

impl SaveData {
    pub fn week_score(&self, week: &str, d: Difficulty) -> i64 {
        self.weeks.get(&score_key(week, d)).copied().unwrap_or(0)
    }

    pub fn song_score(&self, song: &str, d: Difficulty) -> i64 {
        self.songs.get(&score_key(song, d)).copied().unwrap_or(0)
    }

    /// Guarda se for recorde; retorna `true` quando mudou.
    pub fn submit_week(&mut self, week: &str, d: Difficulty, score: i64) -> bool {
        submit(&mut self.weeks, score_key(week, d), score)
    }

    pub fn submit_song(&mut self, song: &str, d: Difficulty, score: i64) -> bool {
        submit(&mut self.songs, score_key(song, d), score)
    }

    /// Recorde numa dificuldade fora de Easy/Normal/Hard (`erect`, `insane`...).
    pub fn song_score_named(&self, song: &str, difficulty: &str) -> i64 {
        self.songs.get(&named_key(song, difficulty)).copied().unwrap_or(0)
    }

    pub fn submit_song_named(&mut self, song: &str, difficulty: &str, score: i64) -> bool {
        let key = named_key(song, difficulty);
        let new = submit(&mut self.songs, key.clone(), score);
        if new {
            // Os detalhes são do recorde anterior.
            self.details.remove(&key);
        }
        new
    }

    /// Precisão e erros do recorde de `song` em `difficulty` (qualquer nome). `None` = sem recorde, ou recorde antigo.
    pub fn song_details(&self, song: &str, difficulty: &str) -> Option<PlayDetails> {
        self.details.get(&named_key(song, difficulty)).copied()
    }

    /// Como [`submit_song_named`](Self::submit_song_named), guardando também a precisão e os erros da partida.
    pub fn submit_play(&mut self, song: &str, difficulty: &str, score: i64, details: PlayDetails) -> bool {
        let new = self.submit_song_named(song, difficulty, score);
        if new {
            self.details.insert(named_key(song, difficulty), details);
        }
        new
    }

    pub fn from_json(text: &str) -> Self {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default()
    }

    pub fn load() -> Self {
        read_file(SAVE_FILE).map(|t| Self::from_json(&t)).unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = write_file(SAVE_FILE, &serde_json::to_string_pretty(self).unwrap_or_default());
    }
}

fn submit(map: &mut BTreeMap<String, i64>, key: String, score: i64) -> bool {
    let best = map.entry(key).or_insert(i64::MIN);
    if score > *best {
        *best = score;
        true
    } else {
        false
    }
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
    std::fs::read_to_string(config_dir().join(name)).ok()
}

fn write_file(name: &str, text: &str) -> bool {
    let dir = config_dir();
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| write_atomic(&dir.join(name), text)) {
        eprintln!("[settings] não foi possível salvar {}: {e}", dir.join(name).display());
        return false;
    }
    true
}

/// Escreve num `.tmp` e renomeia, para não deixar o arquivo pela metade.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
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
        let old = SaveData::from_json(r#"{"weeks":{},"songs":{"a:hard":50}}"#);
        assert_eq!((old.songs["a:hard"], old.song_details("a", "hard")), (50, None));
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

    #[test]
    fn scores_keep_the_best() {
        let mut d = SaveData::default();
        assert_eq!(d.week_score("week1", Difficulty::Hard), 0);
        assert!(d.submit_week("week1", Difficulty::Hard, 1200));
        assert!(!d.submit_week("week1", Difficulty::Hard, 800));
        assert!(d.submit_week("Week1", Difficulty::Hard, 1500));
        assert_eq!(d.week_score("week1", Difficulty::Hard), 1500);
        assert_eq!(d.week_score("week1", Difficulty::Easy), 0);
        assert!(d.submit_song("bopeebo", Difficulty::Normal, 10));
        let back = SaveData::from_json(&serde_json::to_string(&d).unwrap());
        assert_eq!(back, d);
    }
}
