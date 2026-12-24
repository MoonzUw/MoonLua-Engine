//! Ícones de vida dos personagens (`images/icons/icon-<id>.png`), como no FNF:
//!
//! - A imagem tem quadros de 150x150 lado a lado: 1 quadro (só normal) ou
//!   2 (normal + perdendo). `icon-face` é usado se o do personagem faltar.
//! - O jogador fica à direita do ponto de divisão da barra, espelhado; o
//!   oponente à esquerda. Os dois encostam nele sem se cobrir (no FNF cada um
//!   passa 26 px do ponto, e ícones largos ficam empilhados).
//! - "Perdendo": jogador com vida < 20%, oponente com a vida do jogador > 80%.
//! - "Bump" de escala 1.2 a cada beat, voltando a 1.
//!
//! Sem imagem nenhuma, desenha um círculo na cor do personagem.

use crate::assets;
use crate::gfx::{Blend, RenderList, SpriteParams, Tex, TextureStore};
use crate::noteskin::SkinTexture;
use crate::sparrow::{load_tex_filter, pixel_filter};
use macroquad::prelude::*;
use std::path::PathBuf;

/// Lado de um quadro de ícone.
pub const ICON_SIZE: f32 = 150.0;

/// Quantos quadros quadrados cabem na imagem (1..=3).
pub fn icon_frames(width: f32, height: f32) -> u32 {
    if height <= 0.0 { 1 } else { ((width / height).round() as u32).clamp(1, 3) }
}

/// Quadro a desenhar: 1 (perdendo) só se a imagem tiver esse quadro.
pub fn icon_frame(frames: u32, losing: bool) -> u32 {
    if losing && frames >= 2 { 1 } else { 0 }
}

/// Fração de vida do jogador (0..1) -> (jogador perdendo, oponente perdendo).
pub fn losing_state(health_percent: f32) -> (bool, bool) {
    (health_percent < 0.2, health_percent > 0.8)
}

/// Ícone de vida, genérico na textura (ver [`HealthIcon2D`]).
pub struct HealthIconOf<T> {
    pub id: String,
    texture: Option<T>,
    frames: u32,
    /// Cor do círculo de fallback.
    pub color: Color,
    pub scale: f32,
}

/// Ícone do contrato [`crate::gfx`] (os dois backends).
pub type HealthIcon2D = HealthIconOf<Tex>;

/// `icon-<id>.png`, senão `icon-face.png` (com log).
fn icon_path(id: &str) -> Option<PathBuf> {
    assets::find_image(&format!("icons/icon-{id}")).or_else(|| {
        eprintln!("[icon] sem images/icons/icon-{id}.png: usando icon-face");
        assets::find_image("icons/icon-face")
    })
}

impl<T: SkinTexture> HealthIconOf<T> {
    /// Sem textura (testes / fallback).
    pub fn placeholder(id: &str, color: Color) -> Self {
        Self { id: id.into(), texture: None, frames: 1, color, scale: 1.0 }
    }

    fn with_texture(id: &str, color: Color, tex: Option<T>) -> Self {
        let mut icon = Self::placeholder(id, color);
        if let Some(tex) = tex {
            let (w, h) = tex.size();
            icon.frames = icon_frames(w, h);
            icon.texture = Some(tex);
        }
        icon
    }

    pub fn has_texture(&self) -> bool {
        self.texture.is_some()
    }

    pub fn bump(&mut self) {
        self.scale = 1.2;
    }

    pub fn update(&mut self, dt: f32) {
        // FNF: lerp(1, scale, exp(-dt * 9)).
        self.scale = 1.0 + (self.scale - 1.0) * (-dt * 9.0).exp();
    }

    /// Canto + parâmetros do quadro centrado em `center` (`None` = sem textura: círculo).
    fn quad(&self, center: Vec2, losing: bool, flip_x: bool) -> Option<(&T, Vec2, SpriteParams)> {
        let tex = self.texture.as_ref()?;
        let size = ICON_SIZE * self.scale;
        let (tw, th) = tex.size();
        let fw = tw / self.frames as f32;
        let frame = icon_frame(self.frames, losing) as f32;
        let params =
            SpriteParams { src: Some([frame * fw, 0.0, fw, th]), dest_size: Some([size, size]), flip_x, ..Default::default() };
        Some((tex, vec2(center.x - size / 2.0, center.y - size / 2.0), params))
    }

    /// Círculos do fallback: (raio da borda preta, raio, cor).
    fn circle(&self, losing: bool) -> (f32, f32, Color) {
        let r = 40.0 * self.scale;
        let c = if losing { Color::new(self.color.r * 0.6, self.color.g * 0.6, self.color.b * 0.6, 1.0) } else { self.color };
        (r + 4.0, r, c)
    }
}

impl HealthIcon2D {
    /// `icon-<id>.png`, senão `icon-face.png`, senão círculo, no `store` do contrato.
    pub fn load_with(store: &mut dyn TextureStore, id: &str, color: Color) -> Self {
        Self::load_pixel_with(store, id, color, false)
    }

    /// [`load_with`](Self::load_with), sem suavização para ícones em pixel art (`healthIcon.isPixel`).
    pub fn load_pixel_with(store: &mut dyn TextureStore, id: &str, color: Color, pixel: bool) -> Self {
        let tex = icon_path(id).and_then(|p| load_tex_filter(store, &p, pixel_filter(pixel)).map_err(|e| eprintln!("[icon] {e}")).ok());
        Self::with_texture(id, color, tex)
    }

    /// Desenha centrado em `center`.
    pub fn draw_2d(&self, out: &mut RenderList, center: Vec2, losing: bool, flip_x: bool) {
        match self.quad(center, losing, flip_x) {
            Some((tex, p, params)) => out.sprite(*tex, p.x, p.y, 0xFFFF_FFFF, &params, Blend::Alpha),
            None => {
                let (rb, r, c) = self.circle(losing);
                out.circle([center.x, center.y], rb, 0x0000_00FF);
                out.circle([center.x, center.y], r, crate::gfx::mq::color_u32(c));
            }
        }
    }

    /// Devolve a textura ao `store`; o ícone vira o círculo de fallback (chamar de novo não faz nada).
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        if let Some(t) = self.texture.take() {
            store.release(t.id);
        }
        self.frames = 1;
    }
}

/// Ícones do jogador e do oponente.
pub struct HealthIconsOf<T> {
    pub player: HealthIconOf<T>,
    pub opponent: HealthIconOf<T>,
}

/// Ícones do contrato.
pub type HealthIcons2D = HealthIconsOf<Tex>;

/// Centros (oponente, jogador) em volta do ponto de divisão `split` da barra: cada quadro começa nele, em qualquer
/// escala do "bump".
fn icon_centers<T>(icons: &HealthIconsOf<T>, split: f32, center_y: f32) -> (Vec2, Vec2) {
    let ps = ICON_SIZE * icons.player.scale;
    let os = ICON_SIZE * icons.opponent.scale;
    (vec2(split - os / 2.0, center_y), vec2(split + ps / 2.0, center_y))
}

impl<T: SkinTexture> HealthIconsOf<T> {
    pub fn bump(&mut self) {
        self.player.bump();
        self.opponent.bump();
    }

    pub fn update(&mut self, dt: f32) {
        self.player.update(dt);
        self.opponent.update(dt);
    }
}

impl HealthIcons2D {
    /// Desenha em volta do ponto de divisão `split` da barra (y = `center_y`).
    pub fn draw_2d(&self, out: &mut RenderList, split: f32, center_y: f32, health_percent: f32) {
        let (p_losing, o_losing) = losing_state(health_percent);
        let (oc, pc) = icon_centers(self, split, center_y);
        self.opponent.draw_2d(out, oc, o_losing, false);
        self.player.draw_2d(out, pc, p_losing, true);
    }

    /// Devolve as texturas ao `store` (os dois viram círculos).
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.player.release(store);
        self.opponent.release(store);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_losing() {
        assert_eq!(icon_frames(300.0, 150.0), 2);
        assert_eq!(icon_frames(150.0, 150.0), 1);
        assert_eq!(icon_frames(450.0, 150.0), 3);
        assert_eq!(icon_frame(2, true), 1);
        assert_eq!(icon_frame(1, true), 0);
        assert_eq!(icon_frame(2, false), 0);
        assert_eq!(losing_state(0.1), (true, false));
        assert_eq!(losing_state(0.5), (false, false));
        assert_eq!(losing_state(0.9), (false, true));
    }

    /// O ícone do jogador cobria parte do ícone do oponente (Skid e Pump).
    #[test]
    fn icons_never_cover_each_other() {
        let icon = |id: u32| {
            let tex = Tex { id: crate::gfx::TexId(id), w: 300.0, h: 150.0 };
            HealthIcon2D::with_texture("x", WHITE, Some(tex))
        };
        let mut icons = HealthIcons2D { player: icon(1), opponent: icon(2) };
        icons.bump();
        for _ in 0..30 {
            for health in [0.0, 0.1, 0.5, 0.9, 1.0] {
                let split = 400.0 + 480.0 * (1.0 - health);
                let mut out = RenderList::default();
                icons.draw_2d(&mut out, split, 650.0, health);
                let span = |id: u32| {
                    out.cmds().iter().find_map(|c| match c {
                        crate::gfx::RenderCmd::Quad { tex, pos, .. } if tex.0 == id => {
                            let xs = pos.map(|p| p[0]);
                            Some((xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max)))
                        }
                        _ => None,
                    })
                };
                let (player, opponent) = (span(1).unwrap(), span(2).unwrap());
                assert!(opponent.1 <= player.0 + 1e-3, "vida {health}: {opponent:?} cobre {player:?}");
                assert!(opponent.1 > split - 1.0 && player.0 < split + 1.0, "continuam colados no ponto de divisão");
            }
            icons.update(1.0 / 60.0);
        }
    }

    #[test]
    fn bump_decays() {
        let mut i = HealthIcon2D::placeholder("bf", WHITE);
        i.bump();
        assert_eq!(i.scale, 1.2);
        i.update(0.1);
        assert!(i.scale < 1.1 && i.scale > 1.0);
        for _ in 0..60 {
            i.update(1.0 / 60.0);
        }
        assert!((i.scale - 1.0).abs() < 1e-3);
    }
}
