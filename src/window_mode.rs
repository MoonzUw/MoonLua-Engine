//! Tela cheia do jogo em macroquad: aplica [`Settings::fullscreen`](crate::settings::Settings::fullscreen) na janela.
//! O host wgpu tem a própria janela (winit) e faz o mesmo em `wgpu_host`.

use macroquad::input::get_keys_down;
use macroquad::miniquad::window;
use std::time::{Duration, Instant};

/// Tamanho da janela fora da tela cheia.
pub const WINDOWED: (u32, u32) = (1280, 720);
/// Espera máxima pelas teclas (o Alt de um Alt+Tab pode ficar marcado como apertado para sempre).
const KEY_WAIT: Duration = Duration::from_millis(500);

/// Modo em que a janela está. A janela nasce com `Conf::fullscreen` igual ao `on` daqui.
pub struct WindowMode {
    on: bool,
    /// Quando a troca foi pedida, enquanto espera soltarem as teclas.
    asked: Option<Instant>,
}

impl WindowMode {
    pub fn new(on: bool) -> Self {
        Self { on, asked: None }
    }

    /// Chame 1×/frame: só mexe na janela quando a preferência mudou.
    pub fn sync(&mut self, want: bool) {
        // A pausa da partida também a muda.
        let want = crate::settings::wanted_fullscreen(want);
        if want == self.on {
            self.asked = None;
            return;
        }
        // No X11 a troca remonta a janela: uma tecla ainda apertada perderia o soltar e o próximo aperto dela
        // seria ignorado.
        if self.asked.get_or_insert_with(Instant::now).elapsed() < KEY_WAIT && !get_keys_down().is_empty() {
            return;
        }
        self.asked = None;
        // Lido antes da troca: em tela cheia, é o tamanho do monitor.
        let screen = window::screen_size();
        window::set_fullscreen(want);
        if !want {
            // O miniquad deixaria a janela do tamanho do monitor, com a barra de título por cima.
            let (x, y, w, h) = windowed_rect(screen);
            window::set_window_size(w, h);
            window::set_window_position(x, y);
        }
        self.on = want;
    }
}

/// `(x, y, largura, altura)` da janela centrada; num monitor pequeno ela encolhe mantendo 16:9.
fn windowed_rect((sw, sh): (f32, f32)) -> (u32, u32, u32, u32) {
    let (w, h) = (WINDOWED.0 as f32, WINDOWED.1 as f32);
    let k = (sw * 0.9 / w).min(sh * 0.9 / h).clamp(0.1, 1.0);
    let (w, h) = (w * k, h * k);
    (((sw - w) / 2.0).max(0.0) as u32, ((sh - h) / 2.0).max(0.0) as u32, w as u32, h as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_fullscreen_centers_a_window_that_fits() {
        assert_eq!(windowed_rect((1920.0, 1080.0)), (320, 180, 1280, 720));
        for screen in [(1366.0, 768.0), (1280.0, 720.0), (800.0, 600.0)] {
            let (x, y, w, h) = windowed_rect(screen);
            assert!((x + w) as f32 <= screen.0 && (y + h) as f32 <= screen.1, "{screen:?}");
        }
    }
}
