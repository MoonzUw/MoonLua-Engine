//! Contratos mínimos que a engine precisa implementar para plugar este módulo.
//!
//! Regras do contrato:
//! * `Vfs` só é chamado em **load/unload** (nunca em update/render).
//! * `AudioPreview::request/stop` **não podem bloquear** (use `PreviewWorker`).
//! * `AudioClock::now` deve ser o relógio suavizado (SmoothClock) em segundos.

use crate::ids::{FontId, SoundId, TextureId};

/// Retângulo em pixels (espaço lógico 1280×720 ou espaço de textura).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self { Self { x, y, w, h } }
    #[inline]
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    #[inline]
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

/// Um frame de atlas no formato Sparrow (`x,y,w,h` + `frameX/Y/Width/Height` + `rotated`).
/// `off` e `full` descrevem o frame "virtual" (trim); `(0,0)` + tamanho exibido se não houver.
///
/// `src` é sempre o recorte **como está guardado na textura**. Com `rotated == true`
/// (TexturePacker/Sparrow `rotated="true"`) o recorte está girado 90° no sentido horário:
/// na tela ele ocupa `src.h × src.w` (ver [`SpriteFrame::display_size`]) e o backend
/// precisa girá-lo -90° ao desenhar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpriteFrame {
    pub tex: TextureId,
    pub src: Rect,
    pub off: [f32; 2],
    pub full: [f32; 2],
    pub rotated: bool,
}

impl SpriteFrame {
    /// Frame cobrindo a textura inteira (sem trim, sem rotação).
    pub fn whole(tex: TextureId, w: f32, h: f32) -> Self {
        Self { tex, src: Rect::new(0.0, 0.0, w, h), off: [0.0, 0.0], full: [w, h], rotated: false }
    }

    /// Tamanho do recorte na tela (já desrotacionado).
    #[inline]
    pub fn display_size(&self) -> [f32; 2] {
        if self.rotated { [self.src.h, self.src.w] } else { [self.src.w, self.src.h] }
    }
}

/// Acesso a assets via VFS com overlay de prioridade `mod -> dependências -> fallback`.
/// A engine resolve o overlay; este módulo só passa o caminho lógico
/// (ex.: `"freeplay/freeplayCapsule/capsule/freeplayCapsule"`, sem extensão).
///
/// Contagem de referências: cada `load_*` bem-sucedido deve ser pareado com um
/// `release_*`; o VFS pode deduplicar internamente.
pub trait Vfs {
    /// Textura simples. `None` se não existir em nenhuma camada do overlay.
    fn load_texture(&mut self, logical: &str) -> Option<TextureId>;
    /// Frames de um atlas Sparrow cujo nome começa com `prefix` (ordenados). Vazio/None = falhou.
    fn load_frames(&mut self, atlas: &str, prefix: &str) -> Option<Box<[SpriteFrame]>>;
    fn load_font(&mut self, logical: &str) -> Option<FontId>;
    /// Registra uma fonte sonora para preview. O stream é aberto pela thread de áudio.
    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId>;
    fn release_texture(&mut self, id: TextureId);
    fn release_font(&mut self, id: FontId);
    /// Textura embutida "faltando asset" (xadrez 8×8). **Nunca falha.**
    fn placeholder_texture(&mut self) -> TextureId;
    /// Fonte embutida padrão. **Nunca falha.**
    fn default_font(&mut self) -> FontId;
    /// Tamanho em pixels da textura (para frames "whole").
    fn texture_size(&self, id: TextureId) -> (f32, f32);
}

/// Relógio de áudio suavizado (SmoothClock), em segundos.
pub trait AudioClock {
    fn now(&self) -> f64;
}

/// Pedido de preview. `Copy` e sem heap: pode ser postado do hot path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewRequest {
    /// Geração; resultados de gerações antigas são descartados.
    pub token: u32,
    pub sound: SoundId,
    pub start_ms: u32,
    pub end_ms: u32,
    pub volume: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    /// Quando chega em `end_ms`, recomeça em `start_ms` (V-Slice re-toca o preview).
    pub looped: bool,
}

/// Estado de reprodução publicado pelo backend (leitura lock-free).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewPlaying {
    pub token: u32,
    /// Instante (relógio de áudio) em que o preview começou. Base do beat-sync.
    pub started_at: f64,
}

/// Interface não-bloqueante com o áudio de preview.
pub trait AudioPreview {
    fn request(&mut self, req: PreviewRequest);
    fn stop(&mut self, fade_out: f32);
    fn playing(&self) -> Option<PreviewPlaying>;
}

/// Preview mudo, útil em testes ou quando não há dispositivo de áudio.
#[derive(Default)]
pub struct NullAudio;
impl AudioPreview for NullAudio {
    fn request(&mut self, _: PreviewRequest) {}
    fn stop(&mut self, _: f32) {}
    fn playing(&self) -> Option<PreviewPlaying> { None }
}

/// Relógio fixo (testes / sem áudio).
#[derive(Default)]
pub struct ManualClock(pub f64);
impl AudioClock for ManualClock {
    fn now(&self) -> f64 { self.0 }
}
