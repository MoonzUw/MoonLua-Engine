//! Anéis no lugar da vida (`Mario Sing And Game Rythm 9`): cada nota de anel dá um; um erro leva metade deles e deixa o jogador
//! intocável por um tempo; errar sem nenhum é o fim. A vida comum não anda enquanto eles valem.

use serde::Deserialize;

/// `"rings"` de `data/eventhooks.json`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct RingRules {
    pub stages: Vec<String>,
    /// Tipo de nota que dá um anel.
    pub note: String,
    pub hit_sound: String,
    pub loss_sound: String,
    /// O que o jogador faz ao perder anéis.
    pub anim: String,
    /// Tempo sem poder perder outros.
    pub safe_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blow {
    /// Ainda intocável.
    Safe,
    /// Perdeu anéis.
    Lost,
    /// Não tinha nenhum.
    Over,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rings {
    pub count: u32,
    safe_until: f64,
}

impl Default for Rings {
    fn default() -> Self {
        Self { count: 0, safe_until: f64::MIN }
    }
}

impl Rings {
    pub const MAX: u32 = 999;

    pub fn gain(&mut self) {
        self.count = (self.count + 1).min(Self::MAX);
    }

    /// Um erro em `now` (ms da música). `all` = apertar sem nota, que leva todos.
    pub fn blow(&mut self, now: f64, safe_ms: f64, all: bool) -> Blow {
        if now < self.safe_until {
            return Blow::Safe;
        }
        if self.count == 0 {
            return Blow::Over;
        }
        self.count = if self.count > 5 && !all { self.count / 2 } else { 0 };
        self.safe_until = now + safe_ms.clamp(0.0, 30_000.0);
        Blow::Lost
    }

    /// Opacidade do jogador: pisca enquanto está intocável.
    pub fn blink(&self, now: f64) -> f32 {
        if now < self.safe_until && (now / 100.0).rem_euclid(2.0) < 1.0 { 0.25 } else { 1.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blow_takes_half_then_all_then_the_game() {
        let mut r = Rings::default();
        (0..9).for_each(|_| r.gain());
        assert_eq!((r.blow(1000.0, 3000.0, false), r.count), (Blow::Lost, 4));
        assert_eq!((r.blow(3999.0, 3000.0, false), r.count), (Blow::Safe, 4), "intocável");
        assert!(r.blink(1000.0) < 1.0 && r.blink(4000.0) == 1.0);
        assert_eq!((r.blow(4000.0, 3000.0, false), r.count), (Blow::Lost, 0), "cinco ou menos: todos");
        assert_eq!(r.blow(8000.0, 3000.0, false), Blow::Over);
        (0..20).for_each(|_| r.gain());
        assert_eq!((r.blow(9000.0, 3000.0, true), r.count), (Blow::Lost, 0));
        assert_eq!(Rings::default().blow(0.0, 3000.0, false), Blow::Over);
    }
}
