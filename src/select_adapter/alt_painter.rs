//! Backend alternativo do `moonz_select` (esqueleto, só com `--features alt-backend`).
//!
//! Hoje é um backend "nulo": consome o `DrawList` como o [`MqPainter`](super::painter::MqPainter)
//! faria, mas em vez de falar com a GPU só contabiliza o que seria enviado (comandos por tipo,
//! trocas de estado que quebrariam o lote, bytes de texto, área coberta). Serve para:
//!
//! * provar que o contrato `view::Painter` basta para um segundo backend (wgpu/GLES/...);
//! * medir o custo do lado CPU (`submit` + `present`) isolado do macroquad;
//! * ser o ponto de partida do backend real: cada `TODO(alt-backend)` marca onde entra a GPU.
//!
//! Regras mantidas: sem panic, sem alocação por frame depois de criado, nada de shader extra.

use moonz_select::engine::Rect;
use moonz_select::ids::{FontId, TextureId};
use moonz_select::view::painter::{Blend, DrawCmd, DrawList, Painter};

/// Estado de pipeline que, se mudar entre dois comandos, força um novo lote (draw call).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BatchKey {
    /// Retângulo sólido (textura branca 1×1 no backend real).
    Solid,
    Sprite { tex: TextureId, blend: Blend },
    Text { font: FontId },
}

/// Números de um frame. Tudo `Copy`: zerar/copiar não aloca.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AltFrameStats {
    pub rects: u32,
    pub sprites: u32,
    pub sprites_rotated: u32,
    pub texts: u32,
    pub text_bytes: u32,
    /// Lotes (≈ draw calls) que o backend real emitiria.
    pub batches: u32,
    pub additive: u32,
    pub multiply: u32,
    /// Comandos ignorados por geometria inválida (NaN, tamanho zero, textura NONE).
    pub skipped: u32,
    /// Área total coberta em pixels lógicos (overdraw: pode passar de 1280×720).
    pub covered_px: f64,
    /// Comandos que o `DrawList` já descartou por culling.
    pub culled: u32,
}

impl AltFrameStats {
    /// Overdraw médio em relação à tela lógica do frame (`0.0` se a tela for inválida).
    pub fn overdraw(&self, screen_w: f32, screen_h: f32) -> f64 {
        let area = f64::from(screen_w) * f64::from(screen_h);
        if area > 0.0 { self.covered_px / area } else { 0.0 }
    }
}

/// Backend alternativo (stub). Ciclo por frame: `submit(&list)` → `present()`.
#[derive(Debug, Default)]
pub struct AltPainter {
    /// Frame em montagem (zerado em `present`).
    pending: AltFrameStats,
    /// Último frame apresentado.
    last: AltFrameStats,
    last_key: Option<BatchKey>,
    screen: (f32, f32),
    frames: u64,
    /// `submit` chamado mais de uma vez antes do `present` (o contrato pede 1×/frame).
    extra_submits: u64,
    submitted: bool,
}

impl AltPainter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fecha o frame: no backend real aqui entram flush do lote final + swapchain present.
    /// Devolve as estatísticas do frame apresentado.
    pub fn present(&mut self) -> AltFrameStats {
        // TODO(alt-backend): flush do lote corrente, end render pass, queue.submit + surface.present().
        self.last = self.pending;
        self.pending = AltFrameStats::default();
        self.last_key = None;
        self.submitted = false;
        self.frames = self.frames.wrapping_add(1);
        self.last
    }

    pub fn last_stats(&self) -> AltFrameStats {
        self.last
    }

    pub fn frames_presented(&self) -> u64 {
        self.frames
    }

    pub fn extra_submits(&self) -> u64 {
        self.extra_submits
    }

    /// Tamanho lógico da última lista recebida.
    pub fn screen(&self) -> (f32, f32) {
        self.screen
    }

    #[inline]
    fn touch(&mut self, key: BatchKey) {
        if self.last_key != Some(key) {
            // TODO(alt-backend): flush do lote anterior e bind do pipeline/textura de `key`.
            self.pending.batches += 1;
            self.last_key = Some(key);
        }
    }

    #[inline]
    fn valid(r: &Rect) -> bool {
        r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite() && r.w != 0.0 && r.h != 0.0
    }

    #[inline]
    fn area(r: &Rect) -> f64 {
        f64::from(r.w.abs()) * f64::from(r.h.abs())
    }
}

impl Painter for AltPainter {
    fn submit(&mut self, list: &DrawList) {
        if self.submitted {
            self.extra_submits = self.extra_submits.wrapping_add(1);
        }
        self.submitted = true;
        let screen = list.screen();
        self.screen = (screen.width, screen.height);
        self.pending.culled = self.pending.culled.saturating_add(list.culled());

        for cmd in list.cmds() {
            match *cmd {
                DrawCmd::Rect { r, color: _ } => {
                    if !Self::valid(&r) {
                        self.pending.skipped += 1;
                        continue;
                    }
                    self.touch(BatchKey::Solid);
                    // TODO(alt-backend): empurrar 4 vértices (cor 0xRRGGBBAA) no buffer do lote.
                    self.pending.rects += 1;
                    self.pending.covered_px += Self::area(&r);
                }
                DrawCmd::Sprite { tex, src, dst, rot: _, color: _, blend, rotated } => {
                    if tex.is_none() || !Self::valid(&dst) || !Self::valid(&src) {
                        self.pending.skipped += 1;
                        continue;
                    }
                    self.touch(BatchKey::Sprite { tex, blend });
                    // TODO(alt-backend): UV de `src` (girado -90° se `rotated`), espelho por w/h
                    // negativos e rotação `rot` em torno do centro de `dst`.
                    self.pending.sprites += 1;
                    self.pending.sprites_rotated += u32::from(rotated);
                    match blend {
                        Blend::Alpha => {}
                        Blend::Additive => self.pending.additive += 1,
                        Blend::Multiply => self.pending.multiply += 1,
                    }
                    self.pending.covered_px += Self::area(&dst);
                }
                DrawCmd::Quad { tex, p, uv: _, color: _, blend } => {
                    if tex.is_none() || !p.iter().flatten().all(|v| v.is_finite()) {
                        self.pending.skipped += 1;
                        continue;
                    }
                    self.touch(BatchKey::Sprite { tex, blend });
                    self.pending.sprites += 1;
                }
                // TODO(alt-backend): scissor.
                DrawCmd::Clip(_) => {}
                DrawCmd::Text { font, size, x, y, color: _, clip_w: _, align: _, start, len } => {
                    if !(size > 0.0 && x.is_finite() && y.is_finite()) {
                        self.pending.skipped += 1;
                        continue;
                    }
                    // `text_of` devolve "" para faixa inválida: nunca panica.
                    let text = list.text_of(start, len);
                    if text.is_empty() {
                        self.pending.skipped += 1;
                        continue;
                    }
                    self.touch(BatchKey::Text { font });
                    // TODO(alt-backend): glifos do atlas da fonte + scissor para `clip_w`.
                    self.pending.texts += 1;
                    self.pending.text_bytes = self.pending.text_bytes.saturating_add(text.len() as u32);
                }
            }
        }
    }
}
