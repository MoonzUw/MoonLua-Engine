//! Contador do canto superior esquerdo: FPS, memória e versão, cada um com a sua opção. As telas de menu deixam [`AREA`] livre.

use crate::gfx::RenderList;
use crate::menu::text_outlined;
use crate::settings::Settings;
use macroquad::prelude::WHITE;
use std::fmt::Write as _;

/// Onde ele pode desenhar: `[x, y, largura, altura]`.
pub const AREA: [f32; 4] = [0.0, 0.0, 330.0, 76.0];
const LINE: f32 = 23.0;
/// De quanto em quanto tempo os números mudam, em segundos.
const EVERY: f32 = 0.5;

#[derive(Default)]
pub struct DebugOverlay {
    lines: String,
    elapsed: f32,
    frames: u32,
    /// O que estava ligado quando `lines` foi escrita.
    shown: [bool; 3],
}

impl DebugOverlay {
    /// Uma vez por frame. Só escreve de novo quando os números mudam (não aloca a cada quadro).
    pub fn update(&mut self, dt: f32, s: &Settings) {
        let want = [s.show_fps, s.show_memory, s.show_build];
        self.elapsed += dt;
        self.frames += 1;
        if want == self.shown && self.elapsed < EVERY {
            return;
        }
        let fps = if self.elapsed > 0.0 { (self.frames as f32 / self.elapsed).round() } else { 0.0 };
        (self.elapsed, self.frames, self.shown) = (0.0, 0, want);
        self.write(fps, want);
    }

    /// Como [`update`](Self::update), com o FPS medido por quem chama.
    pub fn set(&mut self, dt: f32, fps: i32, s: &Settings) {
        let want = [s.show_fps, s.show_memory, s.show_build];
        self.elapsed += dt;
        if want != self.shown || self.elapsed >= EVERY {
            (self.elapsed, self.shown) = (0.0, want);
            self.write(fps as f32, want);
        }
    }

    fn write(&mut self, fps: f32, [show_fps, memory, build]: [bool; 3]) {
        self.lines.clear();
        if show_fps {
            let _ = writeln!(self.lines, "FPS: {fps}");
        }
        if memory && let Some(mb) = used_mb() {
            let _ = writeln!(self.lines, "MEM: {mb} MB");
        }
        if build {
            let _ = writeln!(self.lines, "MoonLua v{}", crate::VERSION);
        }
    }

    pub fn render(&self, out: &mut RenderList) {
        for (i, l) in self.lines.lines().enumerate() {
            text_outlined(out, l, 10.0, 22.0 + i as f32 * LINE, 22.0, WHITE, 0.0);
        }
    }
}

/// Memória residente do processo. `None` fora do Linux.
fn used_mb() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb = text.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    Some(kb.trim().trim_end_matches("kB").trim().parse::<u64>().ok()? / 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_only_what_is_on_and_fits_its_corner() {
        let mut o = DebugOverlay::default();
        let mut s = Settings { show_fps: false, show_memory: false, show_build: false, ..Default::default() };
        o.update(0.016, &s);
        assert!(o.lines.is_empty());
        (s.show_fps, s.show_build) = (true, true);
        o.update(0.0, &s);
        assert_eq!(o.lines.lines().count(), 2, "ligar aparece na hora");
        (0..60).for_each(|_| o.update(1.0 / 60.0, &s));
        assert!(o.lines.starts_with("FPS: 60\n"), "{}", o.lines);
        assert!(22.0 + 2.0 * LINE < AREA[1] + AREA[3], "as três linhas cabem");
        assert!(o.lines.ends_with(concat!("MoonLua v", crate::version!(), "\n")), "{}", o.lines);
        s.show_memory = true;
        o.set(1.0, 144, &s);
        assert!(o.lines.starts_with("FPS: 144\n"));
        assert_eq!(o.lines.contains("MEM: "), cfg!(target_os = "linux"));
    }
}
