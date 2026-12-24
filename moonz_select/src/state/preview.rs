//! Agendador de preview com debounce + backend assíncrono "latest wins".
//!
//! * `PreviewScheduler` roda no loop principal: só decide *quando* pedir (sem I/O).
//! * `PreviewWorker<B>` roda numa thread própria: coalesce pedidos rápidos, descarta
//!   gerações obsoletas e só então faz o I/O de abrir/decodificar o trecho.
//!   Assim navegar rápido no Android não gera uma fila de aberturas de arquivo.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::engine::{AudioPreview, PreviewPlaying, PreviewRequest};
use crate::state::data::PreviewSpec;
use crate::tuning::timing::logic as T;

// ---------------------------------------------------------------------------
// Scheduler (main thread)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct PreviewConfig {
    pub debounce: f32,
    pub min_gap: f32,
    pub volume: f32,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self { debounce: T::PREVIEW_DEBOUNCE, min_gap: T::PREVIEW_MIN_GAP, volume: T::PREVIEW_VOLUME }
    }
}

#[derive(Clone, Copy)]
struct Pending {
    spec: PreviewSpec,
    /// Segundos restantes de debounce.
    wait: f32,
}

/// O tempo é acumulado por `dt` do frame (não pelo relógio de áudio) para que o
/// debounce funcione mesmo sem dispositivo de áudio / com o relógio parado.
pub struct PreviewScheduler {
    cfg: PreviewConfig,
    pending: Option<Pending>,
    token: u32,
    since_last_request: f32,
    active: bool,
    /// Multiplicador do DJ (`getMusicPreviewMult`).
    pub volume_mult: f32,
}

impl PreviewScheduler {
    pub fn new(cfg: PreviewConfig) -> Self {
        Self { cfg, pending: None, token: 0, since_last_request: f32::MAX, active: false, volume_mult: 1.0 }
    }

    /// Chamado a cada troca de seleção/dificuldade. Cancela o pedido anterior ainda pendente.
    pub fn select(&mut self, spec: Option<PreviewSpec>, audio: &mut dyn AudioPreview) {
        // Para o que está tocando imediatamente (V-Slice faz `music.pause()`), mas só se havia algo.
        if self.active {
            audio.stop(T::PREVIEW_SWITCH_FADE);
            self.active = false;
        }
        self.pending = spec.filter(PreviewSpec::is_valid).map(|spec| Pending { spec, wait: self.cfg.debounce });
        self.token = self.token.wrapping_add(1);
    }

    /// Chamar 1×/frame.
    pub fn update(&mut self, dt: f32, audio: &mut dyn AudioPreview) {
        self.since_last_request = (self.since_last_request + dt).min(1000.0);
        let Some(p) = self.pending.as_mut() else { return };
        p.wait -= dt;
        if p.wait > 0.0 || self.since_last_request < self.cfg.min_gap {
            return;
        }
        let spec = p.spec;
        self.pending = None;
        self.since_last_request = 0.0;
        self.active = true;
        audio.request(PreviewRequest {
            token: self.token,
            sound: spec.sound,
            start_ms: spec.start_ms,
            end_ms: spec.end_ms,
            volume: self.cfg.volume * self.volume_mult,
            fade_in: T::PREVIEW_FADE_IN,
            fade_out: T::PREVIEW_FADE_OUT,
            looped: true,
        });
    }

    /// Para tudo (sair da tela / confirmar música).
    pub fn cancel(&mut self, audio: &mut dyn AudioPreview, fade: f32) {
        self.pending = None;
        self.token = self.token.wrapping_add(1);
        if self.active {
            audio.stop(fade);
            self.active = false;
        }
    }

    pub fn token(&self) -> u32 { self.token }
    pub fn is_pending(&self) -> bool { self.pending.is_some() }
    pub fn is_active(&self) -> bool { self.active }
}

// ---------------------------------------------------------------------------
// Worker (thread de I/O)
// ---------------------------------------------------------------------------

/// Implementado pela engine (kira/rodio/...). Roda **fora** da thread principal.
pub trait PreviewBackend: Send + 'static {
    /// Parte lenta: abre o arquivo/stream e prepara o trecho. Retorne `false` se falhar
    /// (arquivo ausente, formato inválido...). Não deve dar panic.
    fn prepare(&mut self, req: &PreviewRequest) -> bool;
    /// Parte rápida: inicia a reprodução do que `prepare` deixou pronto e devolve o
    /// instante de início no relógio de áudio (SmoothClock).
    fn commit(&mut self, req: &PreviewRequest) -> f64;
    fn stop(&mut self, fade_out: f32);
}

#[derive(Default)]
struct Mailbox {
    pending: Option<PreviewRequest>,
    stop: Option<f32>,
    shutdown: bool,
}

struct Shared {
    mb: Mutex<Mailbox>,
    cv: Condvar,
    playing_token: AtomicU32,
    playing_start_bits: AtomicU64,
    /// Geração mais recente aceita (para a worker abortar entre prepare e commit).
    latest: AtomicU32,
}

const NOT_PLAYING: u32 = u32::MAX;

pub struct PreviewWorker {
    shared: Arc<Shared>,
    join: Option<JoinHandle<()>>,
}

impl PreviewWorker {
    pub fn spawn<B: PreviewBackend>(mut backend: B) -> Self {
        let shared = Arc::new(Shared {
            mb: Mutex::new(Mailbox::default()),
            cv: Condvar::new(),
            playing_token: AtomicU32::new(NOT_PLAYING),
            playing_start_bits: AtomicU64::new(0),
            latest: AtomicU32::new(0),
        });
        let sh = Arc::clone(&shared);
        let join = std::thread::Builder::new()
            .name("moonz-preview".into())
            .spawn(move || loop {
                // 1) Espera trabalho.
                let (req, stop) = {
                    let mut g = match sh.mb.lock() {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                    while g.pending.is_none() && g.stop.is_none() && !g.shutdown {
                        g = match sh.cv.wait(g) {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                    }
                    if g.shutdown {
                        break;
                    }
                    (g.pending.take(), g.stop.take())
                };
                if let Some(fade) = stop {
                    backend.stop(fade);
                    sh.playing_token.store(NOT_PLAYING, Ordering::Release);
                }
                // 2) I/O fora do lock.
                if let Some(req) = req {
                    let ok = backend.prepare(&req);
                    // Chegou algo mais novo durante o I/O? Então este resultado é obsoleto.
                    let stale = sh.latest.load(Ordering::Acquire) != req.token;
                    if ok && !stale {
                        let t0 = backend.commit(&req);
                        sh.playing_start_bits.store(t0.to_bits(), Ordering::Relaxed);
                        sh.playing_token.store(req.token, Ordering::Release);
                    }
                }
            })
            .ok();
        Self { shared, join }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Mailbox> {
        match self.shared.mb.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }
}

impl AudioPreview for PreviewWorker {
    /// Seção crítica de poucas instruções (copia 40 bytes). Nunca faz I/O.
    fn request(&mut self, req: PreviewRequest) {
        self.shared.latest.store(req.token, Ordering::Release);
        self.lock().pending = Some(req); // sobrescreve: "latest wins"
        self.shared.cv.notify_one();
    }

    fn stop(&mut self, fade_out: f32) {
        // Invalida qualquer prepare em andamento.
        self.shared.latest.fetch_add(1, Ordering::AcqRel);
        {
            let mut g = self.lock();
            g.pending = None;
            g.stop = Some(fade_out);
        }
        self.shared.playing_token.store(NOT_PLAYING, Ordering::Release);
        self.shared.cv.notify_one();
    }

    fn playing(&self) -> Option<PreviewPlaying> {
        let token = self.shared.playing_token.load(Ordering::Acquire);
        (token != NOT_PLAYING).then(|| PreviewPlaying {
            token,
            started_at: f64::from_bits(self.shared.playing_start_bits.load(Ordering::Relaxed)),
        })
    }
}

impl Drop for PreviewWorker {
    fn drop(&mut self) {
        self.lock().shutdown = true;
        self.shared.cv.notify_all();
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
