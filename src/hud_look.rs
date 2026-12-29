//! As peças do HUD da engine em que os scripts de um mod mexem: a barra de vida, a moldura dela, os dois ícones e o placar. Os
//! scripts as tratam como sprites (`iconBF.alpha = 0`, `customHealthBar.x = 136`); aqui fica só a diferença para o lugar comum.

use crate::stage_setup::{mix, mix_color, pack, Change, HudPart};

/// Opacidade, deslocamento e tamanho de uma peça.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartLook {
    pub alpha: f32,
    pub shift: [f32; 2],
    pub size: [f32; 2],
}

const PLAIN: PartLook = PartLook { alpha: 1.0, shift: [0.0; 2], size: [1.0; 2] };

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HudLook {
    parts: [PartLook; HudPart::COUNT],
    /// O jogador fica à esquerda na barra.
    pub flip: bool,
    /// Cores da barra, da esquerda para a direita. `None` = as da engine.
    pub colors: Option<[[u8; 3]; 2]>,
    /// Cor das margens da janela. `None` = preto, como sempre.
    pub margin: Option<[u8; 3]>,
    /// A moldura da barra é uma imagem do mod: a borda preta não aparece.
    pub framed: bool,
    /// A luz das margens está parada.
    pub still: bool,
}

impl Default for HudLook {
    fn default() -> Self {
        Self { parts: [PLAIN; HudPart::COUNT], flip: false, colors: None, margin: None, framed: false, still: false }
    }
}

impl HudLook {
    pub fn reset(&mut self) {
        *self = Self { framed: self.framed, ..Self::default() };
    }

    pub fn part(&self, p: HudPart) -> PartLook {
        self.parts[p as usize]
    }

    /// O que é na hora, e de onde sai o que leva tempo ([`crate::stage_setup::Target::start`]).
    pub fn start(&mut self, change: &Change) -> Option<[f32; 2]> {
        match change {
            Change::HudAlpha(p, _) => Some([self.part(*p).alpha, 0.0]),
            Change::HudMove(p, _) => Some(self.part(*p).shift),
            Change::HudSize(p, _) => Some(self.part(*p).size),
            Change::Margin(_) => Some([pack(self.margin.unwrap_or_default()), 0.0]),
            Change::HudFlip(on) => {
                self.flip = *on;
                None
            }
            Change::BarColors(c) => {
                self.colors = Some(*c);
                None
            }
            Change::MarginPulse(on) => {
                self.still = !on;
                None
            }
            _ => None,
        }
    }

    /// A cor das margens agora: a luz vai e volta devagar, como na janela do mod.
    pub fn margin_at(&self, song_ms: f64) -> Option<[u8; 3]> {
        let c = self.margin?;
        let k = if self.still { 0.4 } else { 0.05 + 0.65 * (1.0 - ((song_ms / 5000.0).rem_euclid(2.0) - 1.0).abs()) as f32 };
        Some(c.map(|v| (f32::from(v) * k) as u8))
    }

    pub fn set(&mut self, change: &Change, from: [f32; 2], k: f32) {
        let pair = |to: &[f32; 2]| std::array::from_fn(|i| mix(from[i], to[i], k));
        match change {
            Change::HudAlpha(p, a) => self.parts[*p as usize].alpha = mix(from[0], *a, k),
            Change::HudMove(p, to) => self.parts[*p as usize].shift = pair(to),
            Change::HudSize(p, to) => self.parts[*p as usize].size = pair(to),
            Change::Margin(c) => self.margin = Some(mix_color(from[0], *c, k)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_change_on_their_own_and_go_back_at_a_restart() {
        let mut l = HudLook::default();
        let c = Change::HudAlpha(HudPart::Player, 0.0);
        let from = l.start(&c).unwrap();
        l.set(&c, from, 0.5);
        assert_eq!((l.part(HudPart::Player).alpha, l.part(HudPart::Opponent).alpha), (0.5, 1.0));
        let m = Change::Margin([200, 100, 0]);
        let from = l.start(&m).unwrap();
        l.set(&m, from, 0.5);
        assert_eq!(l.margin, Some([100, 50, 0]));
        assert!(l.start(&Change::HudFlip(true)).is_none() && l.flip);
        l.reset();
        assert_eq!(l, HudLook::default());
    }
}
