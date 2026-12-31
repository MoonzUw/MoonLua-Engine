//! `ModifierSet`: o que o jogador muda nas regras da partida (Options), e como isso chega aos scripts de um mod.
//!
//! O contrato:
//!
//! - Os campos são da engine e valem para qualquer música: [`Mechanics`], notas especiais, ganho e perda de vida, sem derrota e morte
//!   súbita. O conjunto padrão não muda nada.
//! - Um mod com níveis próprios diz, em `data/modifiers.json`, que variáveis dos módulos dele cada nível de mecânica põe, e por
//!   quanto a pontuação é multiplicada no fim:
//!
//! ```json
//! { "mechanics": { "hell": { "set": { "nivel": 0 }, "score": 1.25 }, "off": { "set": { "nivel": 2 }, "score": 0.75 } } }
//! ```
//!
//! - Uma partida facilitada não vale recorde ([`ModifierSet::ranked`]). A partida Rival usa sempre o conjunto padrão.

use crate::settings::tr;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// Nível das mecânicas de um mod.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mechanics {
    /// O mais duro que o mod tiver.
    Hell,
    #[default]
    Standard,
    /// Sem esquiva, ataque, inimigos nem arena.
    Off,
}

impl Mechanics {
    const ALL: [Self; 3] = [Self::Hell, Self::Standard, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hell => tr("INFERNO", "HELL"),
            Self::Standard => "NORMAL",
            Self::Off => tr("DESLIGADAS", "OFF"),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Hell => "hell",
            Self::Standard => "standard",
            Self::Off => "off",
        }
    }

    pub fn shift(self, delta: i32) -> Self {
        Self::ALL[(self as i32 + delta).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

/// Faixa dos multiplicadores de vida.
pub const HEALTH_RANGE: (f32, f32) = (0.0, 3.0);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModifierSet {
    #[serde(deserialize_with = "lenient")]
    pub mechanics: Mechanics,
    /// `false` = as notas de armadilha somem e as outras especiais viram comuns.
    pub special_notes: bool,
    pub health_gain: f32,
    pub health_loss: f32,
    /// A vida nunca zera.
    pub no_fail: bool,
    /// O primeiro erro mata.
    pub sudden_death: bool,
}

/// Um nível desconhecido não apaga as outras opções.
fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Mechanics, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

impl Default for ModifierSet {
    fn default() -> Self {
        Self { mechanics: Mechanics::Standard, special_notes: true, health_gain: 1.0, health_loss: 1.0, no_fail: false, sudden_death: false }
    }
}

impl ModifierSet {
    pub fn sanitized(mut self) -> Self {
        for v in [&mut self.health_gain, &mut self.health_loss] {
            *v = if v.is_finite() { v.clamp(HEALTH_RANGE.0, HEALTH_RANGE.1) } else { 1.0 };
        }
        // Os dois juntos se contradizem: vale o que não deixa ninguém preso.
        self.sudden_death &= !self.no_fail;
        self
    }

    /// Vale recorde: nada aqui facilita.
    pub fn ranked(&self) -> bool {
        !self.no_fail && self.special_notes && self.mechanics != Mechanics::Off && self.health_gain <= 1.0 && self.health_loss >= 1.0
    }

    /// Um passo de multiplicador de vida.
    pub fn step(value: f32, delta: i32) -> f32 {
        (((value + delta as f32 * 0.25) * 4.0).round() / 4.0).clamp(HEALTH_RANGE.0, HEALTH_RANGE.1)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Level {
    /// Variáveis dos módulos do mod.
    pub set: HashMap<String, serde_json::Value>,
    pub score: Option<f64>,
}

/// `data/modifiers.json` de um mod.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModLevels {
    pub mechanics: HashMap<String, Level>,
    /// Só nestas músicas a pontuação é multiplicada. Vazio = em todas.
    pub songs: Vec<String>,
    /// De onde os números saíram ([`crate::drift`]).
    pub from: Vec<crate::drift::Origin>,
}

pub const FILE: &str = "data/modifiers.json";

impl ModLevels {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[modifiers] WARN: {FILE} ignorado: {e}")).ok()
    }

    /// Do mod em `root`.
    pub fn of_mod(root: &Path) -> Self {
        let path = crate::mods::data_file(root, FILE);
        let found = path.and_then(|p| Self::parse(&std::fs::read_to_string(p).ok()?)).unwrap_or_default();
        crate::drift::check(root, FILE, &found.from);
        found
    }

    /// Variáveis que `level` põe nos módulos.
    pub fn set(&self, level: Mechanics) -> Vec<(String, serde_json::Value)> {
        let mut v: Vec<_> = self.mechanics.get(level.id()).map(|l| l.set.clone().into_iter().collect()).unwrap_or_default();
        v.sort_by(|a: &(String, _), b| a.0.cmp(&b.0));
        v
    }

    /// Multiplicador da pontuação de `song`.
    pub fn score(&self, level: Mechanics, song: &str) -> f64 {
        let here = self.songs.is_empty() || self.songs.iter().any(|s| s.eq_ignore_ascii_case(song));
        let score = self.mechanics.get(level.id()).and_then(|l| l.score).filter(|s| here && s.is_finite() && *s >= 0.0);
        score.unwrap_or(1.0).min(10.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_changes_nothing_and_only_hard_sets_rank() {
        let d = ModifierSet::default();
        assert!(d.ranked() && d.sanitized() == d);
        for easy in [
            ModifierSet { no_fail: true, ..d },
            ModifierSet { special_notes: false, ..d },
            ModifierSet { mechanics: Mechanics::Off, ..d },
            ModifierSet { health_gain: 1.25, ..d },
            ModifierSet { health_loss: 0.75, ..d },
        ] {
            assert!(!easy.ranked(), "{easy:?}");
        }
        assert!(ModifierSet { mechanics: Mechanics::Hell, health_gain: 0.5, health_loss: 2.0, sudden_death: true, ..d }.ranked());
    }

    #[test]
    fn saved_sets_are_tolerant() {
        let s: ModifierSet = serde_json::from_str(r#"{"mechanics":"xyz","health_gain":99,"health_loss":-3,"no_fail":true,"sudden_death":true,"outro":1}"#).expect("json");
        let s = s.sanitized();
        assert_eq!((s.mechanics, s.health_gain, s.health_loss, s.no_fail, s.sudden_death), (Mechanics::Standard, 3.0, 0.0, true, false));
        let hell = ModifierSet { mechanics: Mechanics::Hell, ..Default::default() };
        assert_eq!(serde_json::from_str::<ModifierSet>(&serde_json::to_string(&hell).expect("json")).expect("volta"), hell);
        assert_eq!((ModifierSet::step(1.0, 1), ModifierSet::step(0.0, -1), ModifierSet::step(3.0, 1)), (1.25, 0.0, 3.0));
        assert_eq!((Mechanics::Hell.shift(-1), Mechanics::Off.shift(1)), (Mechanics::Off, Mechanics::Hell));
    }

    #[test]
    fn a_mod_maps_the_levels_to_its_own_variables() {
        let m = ModLevels::parse(r#"{"mechanics":{"hell":{"set":{"tipo":0,"ligado":true},"score":1.25},"off":{"score":0.75}},"songs":["a"]}"#).expect("json");
        assert_eq!(m.set(Mechanics::Hell), [("ligado".to_string(), true.into()), ("tipo".to_string(), 0.into())]);
        assert!(m.set(Mechanics::Standard).is_empty());
        assert_eq!((m.score(Mechanics::Hell, "A"), m.score(Mechanics::Hell, "b"), m.score(Mechanics::Standard, "a")), (1.25, 1.0, 1.0));
        assert_eq!(ModLevels::parse("{"), None);
        assert_eq!(ModLevels::default().score(Mechanics::Off, "x"), 1.0);
    }
}
