//! Eventos emitidos pela lógica para o host (áudio de UI, vibração, música).
//! Fila de capacidade fixa: sem alocação.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sfx {
    /// `scrollMenu`
    Scroll,
    /// `CS_confirm`
    Confirm,
    /// som de bloqueado (`CS_locked`)
    Locked,
    Cancel,
    Unlock,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    None,
    Sfx(Sfx),
    /// Vibração curta (0..1) — mobile.
    Haptic(f32),
    /// Música de menu: reduzir pitch/volume (CharSelect ao confirmar).
    MusicDuck { pitch: f32, volume: f32, pitch_secs: f32, volume_secs: f32 },
    /// Música de menu: voltar ao normal.
    MusicRestore { secs: f32 },
    /// Quando o preview de Freeplay troca, a música de menu deve ficar pausada.
    PauseMenuMusic,
    ResumeMenuMusic,
}

const CAP: usize = 24;

pub struct EventQueue {
    buf: [Event; CAP],
    len: usize,
    dropped: u32,
}

impl Default for EventQueue {
    fn default() -> Self { Self { buf: [Event::None; CAP], len: 0, dropped: 0 } }
}

impl EventQueue {
    pub fn push(&mut self, e: Event) {
        if self.len < CAP {
            self.buf[self.len] = e;
            self.len += 1;
        } else {
            self.dropped += 1; // host não drenou a tempo; descarta o mais novo
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = Event> + '_ { self.buf[..self.len].iter().copied() }
    pub fn clear(&mut self) { self.len = 0; }
    pub fn len(&self) -> usize { self.len }
    pub fn is_empty(&self) -> bool { self.len == 0 }
    pub fn dropped(&self) -> u32 { self.dropped }
}
