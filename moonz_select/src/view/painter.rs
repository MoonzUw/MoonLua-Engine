//! Lista de desenho reutilizável + trait de backend.
//!
//! O `DrawList` mantém `Vec<DrawCmd>` e uma arena de texto (`String`) que são só
//! limpos (`clear`) a cada frame: depois do aquecimento, **zero alocação** por frame.
//! O backend só precisa de: quad texturizado com tint multiplicativo (com recorte de atlas
//! possivelmente guardado girado 90°), retângulo sólido, texto com clip horizontal real
//! (scissor) e blend Alpha/Additive. **Nenhum shader customizado.**

use std::fmt::{self, Write};

use crate::engine::{Rect, SpriteFrame};
use crate::ids::{FontId, TextureId};
use crate::tuning::layout::ScreenMetrics;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Alpha,
    /// Substitui o `BlendMode.SCREEN/ADD` do V-Slice (sem shader).
    Additive,
    /// `BlendMode.MULTIPLY` (`dst * src`): tinge o que já está desenhado.
    Multiply,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub enum DrawCmd {
    Rect { r: Rect, color: u32 },
    /// `src`: recorte como está na textura. `dst`: retângulo **exibido** (largura/altura
    /// negativas = espelhamento). `rot`: rotação extra em radianos em torno do centro de `dst`.
    /// `rotated`: o recorte está guardado girado 90° horário (Sparrow `rotated="true"`);
    /// o backend desenha `src` com `dst.h × dst.w` e gira -90° para caber em `dst`.
    Sprite { tex: TextureId, src: Rect, dst: Rect, rot: f32, color: u32, blend: Blend, rotated: bool },
    /// `clip_w > 0`: o texto não passa da faixa horizontal de largura `clip_w` ancorada em `x`
    /// conforme `align` (Left: `[x, x+clip_w]`, Center: centrada, Right: termina em `x`).
    /// O backend corta na última letra inteira que cabe e usa scissor com
    /// `tuning::layout::text::CLIP_PAD` de folga (nada de letra cortada ao meio).
    Text { font: FontId, size: f32, x: f32, y: f32, color: u32, clip_w: f32, align: Align, start: u32, len: u32 },
}

/// Backend gráfico (macroquad, wgpu, GLES...). Chamado 1×/frame.
pub trait Painter {
    fn submit(&mut self, list: &DrawList);
}

// ---------------------------------------------------------------------------
// Cores (0xRRGGBBAA)
// ---------------------------------------------------------------------------

#[inline]
pub fn with_alpha(c: u32, a: f32) -> u32 {
    let na = (((c & 0xFF) as f32) * a.clamp(0.0, 1.0)).round() as u32;
    (c & 0xFFFF_FF00) | na
}

/// Multiplicação componente a componente (tint).
#[inline]
pub fn mul_color(a: u32, b: u32) -> u32 {
    let m = |sa: u32, sb: u32| (((a >> sa) & 0xFF) * ((b >> sb) & 0xFF) + 127) / 255;
    (m(24, 24) << 24) | (m(16, 16) << 16) | (m(8, 8) << 8) | m(0, 0)
}

#[inline]
pub fn lerp_color(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let l = |s: u32| {
        let (x, y) = (((a >> s) & 0xFF) as f32, ((b >> s) & 0xFF) as f32);
        (x + (y - x) * t).round() as u32
    };
    (l(24) << 24) | (l(16) << 16) | (l(8) << 8) | l(0)
}

// ---------------------------------------------------------------------------
// DrawList
// ---------------------------------------------------------------------------

pub struct DrawList {
    cmds: Vec<DrawCmd>,
    arena: String,
    screen: ScreenMetrics,
    cull: Rect,
    culled: u32,
}

impl Default for DrawList {
    fn default() -> Self { Self::with_capacity(512, 4096) }
}

impl DrawList {
    // As primitivas de desenho espelham a API do backend (posição, escala, rotação, cor, blend);
    // agrupá-las em structs só moveria o ruído para os call sites.
    pub fn with_capacity(cmds: usize, text_bytes: usize) -> Self {
        let screen = ScreenMetrics::HD;
        Self {
            cmds: Vec::with_capacity(cmds),
            arena: String::with_capacity(text_bytes),
            screen,
            cull: Rect::default(),
            culled: 0,
        }
    }

    /// Começa um frame (mantém capacidade).
    pub fn begin(&mut self, screen: ScreenMetrics) {
        self.cmds.clear();
        self.arena.clear();
        self.screen = screen;
        self.culled = 0;
        let m = crate::tuning::layout::freeplay::CULL_MARGIN;
        self.cull = Rect::new(-m, -m, screen.width + 2.0 * m, screen.height + 2.0 * m);
    }

    pub fn screen(&self) -> ScreenMetrics { self.screen }
    pub fn cmds(&self) -> &[DrawCmd] { &self.cmds }
    /// Quantos comandos foram descartados por estarem fora da viewport.
    pub fn culled(&self) -> u32 { self.culled }
    pub fn len(&self) -> usize { self.cmds.len() }
    /// `(capacidade de comandos, capacidade da arena de texto)` — estável após o aquecimento.
    pub fn capacities(&self) -> (usize, usize) { (self.cmds.capacity(), self.arena.capacity()) }
    pub fn is_empty(&self) -> bool { self.cmds.is_empty() }

    /// Texto de um comando `Text`.
    pub fn text_of(&self, start: u32, len: u32) -> &str {
        self.arena.get(start as usize..(start + len) as usize).unwrap_or("")
    }

    pub fn rect(&mut self, r: Rect, color: u32) {
        if color & 0xFF == 0 || !r.intersects(&self.cull) {
            return;
        }
        self.cmds.push(DrawCmd::Rect { r, color });
    }

    /// Quad já posicionado (`dst`), com culling pela caixa (aproxima rotação pelo círculo circunscrito).
    pub fn sprite_dst(&mut self, tex: TextureId, src: Rect, dst: Rect, rot: f32, color: u32, blend: Blend) {
        self.sprite_dst_ex(tex, src, dst, rot, color, blend, false);
    }

    /// Como [`sprite_dst`](Self::sprite_dst), com `rotated` = recorte guardado girado 90° no atlas.
    #[allow(clippy::too_many_arguments)]
    pub fn sprite_dst_ex(&mut self, tex: TextureId, src: Rect, dst: Rect, rot: f32, color: u32, blend: Blend, rotated: bool) {
        if color & 0xFF == 0 {
            return;
        }
        let visible = if rot == 0.0 {
            dst.intersects(&self.cull)
        } else {
            let r = dst.w.max(dst.h);
            let c = Rect::new(dst.x + dst.w * 0.5 - r, dst.y + dst.h * 0.5 - r, 2.0 * r, 2.0 * r);
            c.intersects(&self.cull)
        };
        if !visible {
            self.culled += 1;
            return;
        }
        self.cmds.push(DrawCmd::Sprite { tex, src, dst, rot, color, blend, rotated });
    }

    /// Posiciona um frame Sparrow. `(x, y)` = canto superior esquerdo do **frame virtual**
    /// (`frameWidth × frameHeight`, sem escala); a escala `(sx, sy)` gira em torno do centro
    /// desse frame (origem padrão do Flixel). O trim (`frameX/Y`) e o `rotated` do atlas são
    /// respeitados; `rot` (radianos) gira o recorte em torno do centro dele.
    #[allow(clippy::too_many_arguments)]
    pub fn frame(&mut self, f: &SpriteFrame, x: f32, y: f32, sx: f32, sy: f32, rot: f32, color: u32, blend: Blend) {
        let (cx, cy) = (x + f.full[0] * 0.5, y + f.full[1] * 0.5);
        let dx = -f.off[0] - f.full[0] * 0.5;
        let dy = -f.off[1] - f.full[1] * 0.5;
        let [w, h] = f.display_size();
        let dst = Rect::new(cx + dx * sx, cy + dy * sy, w * sx, h * sy);
        self.sprite_dst_ex(f.tex, f.src, dst, rot, color, blend, f.rotated);
    }

    /// Frame esticado para caber em `dst` (ignora trim) — usado em fundos.
    pub fn frame_fit(&mut self, f: &SpriteFrame, dst: Rect, color: u32) {
        self.sprite_dst_ex(f.tex, f.src, dst, 0.0, color, Blend::Alpha, f.rotated);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, font: FontId, size: f32, x: f32, y: f32, color: u32, clip_w: f32, align: Align, s: &str) {
        if color & 0xFF == 0 || s.is_empty() || y > self.cull.y + self.cull.h || y + size < self.cull.y {
            return;
        }
        let start = self.arena.len() as u32;
        self.arena.push_str(s);
        self.cmds.push(DrawCmd::Text { font, size, x, y, color, clip_w, align, start, len: s.len() as u32 });
    }

    /// Como `text`, mas formata direto na arena (números sem `String` temporária).
    #[allow(clippy::too_many_arguments)]
    pub fn text_fmt(&mut self, font: FontId, size: f32, x: f32, y: f32, color: u32, clip_w: f32, align: Align, args: fmt::Arguments) {
        if color & 0xFF == 0 || y > self.cull.y + self.cull.h || y + size < self.cull.y {
            return;
        }
        let start = self.arena.len();
        let _ = self.arena.write_fmt(args); // String nunca falha; só pode realocar se estourar a capacidade
        let len = self.arena.len() - start;
        if len == 0 {
            return;
        }
        self.cmds.push(DrawCmd::Text { font, size, x, y, color, clip_w, align, start: start as u32, len: len as u32 });
    }
}
