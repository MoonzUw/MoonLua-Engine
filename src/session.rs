//! Onde o jogador parou (`session.json`): personagem, música, dificuldade e filtro do Select, por nome, para continuarem certos
//! quando a lista de mods muda.

use crate::settings::config_dir;
use crate::storage;
use serde::{Deserialize, Serialize};

const FILE: &str = "session.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub character: String,
    pub skin: u8,
    /// Vazio = a cápsula aleatória.
    pub song: String,
    pub difficulty: String,
    /// Posição na lista de filtros do Freeplay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<u8>,
    /// Última vez que o Select foi usado, em segundos Unix, e a versão da engine.
    pub at: u64,
    pub version: String,
}

impl Session {
    pub fn load() -> Self {
        storage::read(&config_dir().join(FILE), |t| crate::json::read(t, &FILE).ok()).unwrap_or_default()
    }

    /// Grava se algo mudou desde `old`.
    pub fn save(mut self, old: &Self) {
        (self.at, self.version) = (old.at, env!("CARGO_PKG_VERSION").into());
        if self == *old {
            return;
        }
        self.at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        storage::save(&config_dir().join(FILE), &serde_json::to_string_pretty(&self).unwrap_or_default());
    }
}
