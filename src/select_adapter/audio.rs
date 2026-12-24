//! Áudio do Character Select / Freeplay sobre o `kira`.
//!
//! * [`EngineClock`]: relógio monotônico (segundos desde o start da engine).
//! * [`KiraPreview`]: `PreviewBackend` que roda **na thread do `PreviewWorker`**:
//!   decodifica o `.ogg` fora da thread principal, mantém só o último áudio decodificado
//!   em cache (o Inst inteiro em PCM é grande; no Android 1 entrada é o limite sensato)
//!   e só toca a versão mais recente (a coalescência é do worker/`PreviewScheduler`).
//! * Limpeza: `stop` para o handle com fade e `Drop` derruba o `AudioManager` junto com a thread.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
use kira::{AudioManager, AudioManagerSettings, DefaultBackend, Tween};
use moonz_select::engine::{AudioClock, PreviewRequest};
use moonz_select::ids::SoundId;
use moonz_select::state::preview::PreviewBackend;

use super::vfs::{sound_path, SoundTable};
use crate::audio::{decode_tolerant, linear_to_db};

/// Relógio de áudio do módulo: segundos monotônicos desde a criação.
/// `Copy`: a thread de preview e o host compartilham a mesma origem, então
/// `started_at` (devolvido pelo backend) e `now()` (lido pelo host) são comparáveis.
#[derive(Clone, Copy, Debug)]
pub struct EngineClock {
    t0: Instant,
}

impl EngineClock {
    pub fn new() -> Self {
        Self { t0: Instant::now() }
    }
}

impl Default for EngineClock {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioClock for EngineClock {
    #[inline]
    fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }
}

/// Volume geral (linear, 0..=1) compartilhado com a thread de preview.
#[derive(Clone)]
pub struct SharedVolume(Arc<AtomicU32>);

impl SharedVolume {
    pub fn new(v: f32) -> Self {
        Self(Arc::new(AtomicU32::new(v.to_bits())))
    }
    #[inline]
    pub fn set(&self, v: f32) {
        self.0.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
    #[inline]
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

pub struct KiraPreview {
    table: SoundTable,
    volume: SharedVolume,
    clock: EngineClock,
    manager: Option<AudioManager<DefaultBackend>>,
    manager_failed: bool,
    cache: Option<(SoundId, StaticSoundData)>,
    ready: Option<StaticSoundData>,
    handle: Option<StaticSoundHandle>,
    warned: Vec<SoundId>,
}

impl KiraPreview {
    pub fn new(table: SoundTable, volume: SharedVolume, clock: EngineClock) -> Self {
        Self { table, volume, clock, manager: None, manager_failed: false, cache: None, ready: None, handle: None, warned: Vec::new() }
    }

    fn warn_once(&mut self, id: SoundId, msg: String) {
        if !self.warned.contains(&id) {
            self.warned.push(id);
            eprintln!("[preview] {msg}");
        }
    }

    fn manager(&mut self) -> Option<&mut AudioManager<DefaultBackend>> {
        if self.manager.is_none() && !self.manager_failed {
            match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
                Ok(m) => self.manager = Some(m),
                Err(e) => {
                    self.manager_failed = true;
                    eprintln!("[preview] sem dispositivo de áudio: {e}");
                }
            }
        }
        self.manager.as_mut()
    }
}

fn secs(s: f32) -> Tween {
    Tween { duration: Duration::from_secs_f32(s.max(0.0)), ..Default::default() }
}

impl PreviewBackend for KiraPreview {
    /// Parte lenta (I/O + decodificação). Nunca dá panic: falha vira `false`.
    fn prepare(&mut self, req: &PreviewRequest) -> bool {
        let data = match &self.cache {
            Some((id, d)) if *id == req.sound => d.clone(),
            _ => {
                let Some(path) = sound_path(&self.table, req.sound) else {
                    self.warn_once(req.sound, format!("som {:?} não registrado", req.sound));
                    return false;
                };
                match decode_tolerant(&path) {
                    Ok(d) => {
                        self.cache = Some((req.sound, d.clone()));
                        d
                    }
                    Err(e) => {
                        self.warn_once(req.sound, format!("{}: {e}", path.display()));
                        return false;
                    }
                }
            }
        };
        let total = data.duration().as_secs_f64();
        let start = (req.start_ms as f64 / 1000.0).min((total - 0.5).max(0.0));
        let end = (req.end_ms as f64 / 1000.0).min(total);
        let vol = (req.volume * self.volume.get()).clamp(0.0, 1.0);
        let mut s = data.volume(linear_to_db(vol)).fade_in_tween(secs(req.fade_in));
        s = if end > start + 0.5 {
            if req.looped {
                s.start_position(start).loop_region(start..end)
            } else {
                s.slice(start..end)
            }
        } else {
            s.start_position(start) // intervalo inválido: toca a partir do início do trecho
        };
        self.ready = Some(s);
        true
    }

    /// Parte rápida: só inicia o que `prepare` deixou pronto.
    fn commit(&mut self, req: &PreviewRequest) -> f64 {
        if let Some(mut old) = self.handle.take() {
            old.stop(secs(0.08));
        }
        let Some(data) = self.ready.take() else { return self.clock.now() };
        if let Some(m) = self.manager() {
            match m.play(data) {
                Ok(h) => self.handle = Some(h),
                Err(e) => eprintln!("[preview] falha ao tocar: {e}"),
            }
        }
        let _ = req;
        self.clock.now()
    }

    fn stop(&mut self, fade_out: f32) {
        self.ready = None;
        if let Some(mut h) = self.handle.take() {
            h.stop(secs(fade_out));
        }
    }
}
