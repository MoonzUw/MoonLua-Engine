//! Métricas de frame pacing: p50/p95/p99 do tempo de frame, 1% low / 0,1% low (aproximados), maior `dt`
//! e tempo de upload de textura.
//!
//! * O tempo de frame é o intervalo **real** entre inícios de frame (sem o teto de `MAX_DT` nem o `dt`
//!   nominal do aquecimento do `FrameClock`): é ele que mostra os soluços.
//! * Percentis e lows usam um **anel** das últimas [`DEFAULT_WINDOW`] amostras (por isso "aproximados" numa
//!   sessão longa); contagem, fps médio, maior `dt` e uploads valem para a sessão inteira.
//! * **1% low** = fps médio do 1% de frames mais lentos da janela (no mínimo 1 frame); 0,1% low idem.
//! * Zero alocação: o anel e o buffer de ordenação nascem com a capacidade cheia; [`FramePacing::report`]
//!   ordena uma cópia dentro desse buffer.
//! * Os primeiros [`WARMUP`] intervalos (subida inicial de texturas, primeiro `present`) não entram nos
//!   percentis nem no maior `dt`; o tempo de upload deles entra no total de upload.

use std::fmt;
use std::time::{Duration, Instant};

/// Amostras guardadas para percentis (≈ 2 min 16 s a 120 fps).
pub const DEFAULT_WINDOW: usize = 16_384;
/// Intervalos iniciais ignorados nos percentis (o mesmo número de frames de aquecimento do `FrameClock`).
pub const WARMUP: u32 = 2;

/// Nos últimos instantes gira a CPU em vez de dormir: o `sleep` do sistema erra ~1 ms.
const SPIN: Duration = Duration::from_micros(1500);

/// Segura o laço num ritmo fixo, sem acumular atraso: quadro que estourou o prazo recomeça a contagem dali.
#[derive(Debug)]
pub struct Pacer {
    period: Duration,
    next: Option<Instant>,
}

impl Pacer {
    pub fn new(hz: f32) -> Self {
        Self { period: Duration::from_secs_f32(1.0 / hz.clamp(10.0, 5000.0)), next: None }
    }

    /// Prazo do próximo quadro, dado que um terminou em `now`.
    fn deadline(&mut self, now: Instant) -> Instant {
        let at = self.next.map_or(now, |n| if n < now { now } else { n });
        self.next = Some(at + self.period);
        at
    }

    pub fn wait(&mut self) {
        let end = self.deadline(Instant::now());
        let left = end.saturating_duration_since(Instant::now());
        if left > SPIN {
            std::thread::sleep(left - SPIN);
        }
        while Instant::now() < end {
            std::hint::spin_loop();
        }
    }
}

/// Coletor de uma sessão.
#[derive(Debug)]
pub struct FramePacing {
    ring: Vec<f32>,
    scratch: Vec<f32>,
    next: usize,
    len: usize,
    last: Option<Instant>,
    intervals: u64,
    measured: u64,
    measured_ms: f64,
    max_ms: f32,
    started: Option<Instant>,
    upload_total: Duration,
    upload_worst: Duration,
    upload_frames: u64,
    uploads: u64,
}

/// Resultado de [`FramePacing::report`]. Tempos em ms, taxas em fps.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PacingReport {
    /// Intervalos medidos (sem o aquecimento) na sessão.
    pub frames: u64,
    /// Amostras usadas nos percentis (≤ janela).
    pub window: usize,
    /// fps médio da sessão (frames medidos / tempo medido).
    pub avg_fps: f64,
    pub p50_ms: f32,
    pub p95_ms: f32,
    pub p99_ms: f32,
    pub low1_fps: f64,
    pub low01_fps: f64,
    /// Maior intervalo real da sessão (sem teto).
    pub max_dt_ms: f32,
    /// Tempo total gasto subindo texturas (inclui o aquecimento).
    pub upload_total_ms: f64,
    /// Pior frame em tempo de upload.
    pub upload_worst_ms: f64,
    /// Frames que subiram pelo menos uma textura.
    pub upload_frames: u64,
    /// Texturas subidas.
    pub uploads: u64,
    /// Tempo de parede desde o primeiro frame (s).
    pub wall_s: f64,
}

impl Default for FramePacing {
    fn default() -> Self {
        Self::with_window(DEFAULT_WINDOW)
    }
}

impl FramePacing {
    pub fn with_window(window: usize) -> Self {
        let window = window.max(1);
        Self {
            ring: vec![0.0; window],
            scratch: Vec::with_capacity(window),
            next: 0,
            len: 0,
            last: None,
            intervals: 0,
            measured: 0,
            measured_ms: 0.0,
            max_ms: 0.0,
            started: None,
            upload_total: Duration::ZERO,
            upload_worst: Duration::ZERO,
            upload_frames: 0,
            uploads: 0,
        }
    }

    /// Recomeça a sessão (mantém a memória).
    pub fn reset(&mut self) {
        self.next = 0;
        self.len = 0;
        self.last = None;
        self.intervals = 0;
        self.measured = 0;
        self.measured_ms = 0.0;
        self.max_ms = 0.0;
        self.started = None;
        self.upload_total = Duration::ZERO;
        self.upload_worst = Duration::ZERO;
        self.upload_frames = 0;
        self.uploads = 0;
    }

    /// Marca o início de um frame em `now` (chamar 1×/frame, no mesmo ponto do laço que o `FrameClock::tick`).
    pub fn frame_start(&mut self, now: Instant) {
        self.started.get_or_insert(now);
        if let Some(prev) = self.last.replace(now) {
            let ms = now.saturating_duration_since(prev).as_secs_f32() * 1e3;
            self.push_interval(ms);
        }
    }

    /// Registra um intervalo em ms (para testes e para hosts que já medem o próprio `dt`).
    pub fn push_interval(&mut self, ms: f32) {
        self.intervals = self.intervals.saturating_add(1);
        if self.intervals <= u64::from(WARMUP) || !ms.is_finite() || ms < 0.0 {
            return;
        }
        if let Some(slot) = self.ring.get_mut(self.next) {
            *slot = ms;
        }
        self.next = (self.next + 1) % self.ring.len();
        self.len = (self.len + 1).min(self.ring.len());
        self.measured = self.measured.saturating_add(1);
        self.measured_ms += f64::from(ms);
        self.max_ms = self.max_ms.max(ms);
    }

    /// Upload de texturas deste frame: `time` gasto e `count` texturas (0 = nada a registrar).
    pub fn record_upload(&mut self, time: Duration, count: u32) {
        if count == 0 && time.is_zero() {
            return;
        }
        self.upload_total += time;
        self.upload_worst = self.upload_worst.max(time);
        self.upload_frames = self.upload_frames.saturating_add(1);
        self.uploads = self.uploads.saturating_add(u64::from(count));
    }

    /// Calcula o relatório (ordena a janela no buffer próprio: sem alocar).
    pub fn report(&mut self) -> PacingReport {
        self.scratch.clear();
        self.scratch.extend(self.ring.iter().take(self.len).copied());
        self.scratch.sort_unstable_by(f32::total_cmp);
        let s = &self.scratch;
        let pct = |q: f64| -> f32 {
            if s.is_empty() {
                return 0.0;
            }
            // Nearest-rank: menor valor com pelo menos q·n amostras ≤ ele.
            let rank = (q * s.len() as f64).ceil().max(1.0) as usize;
            s.get(rank.min(s.len()) - 1).copied().unwrap_or(0.0)
        };
        let low = |frac: f64| -> f64 {
            if s.is_empty() {
                return 0.0;
            }
            let n = ((s.len() as f64 * frac).ceil() as usize).clamp(1, s.len());
            let worst = &s[s.len() - n..];
            let mean_ms = worst.iter().map(|&v| f64::from(v)).sum::<f64>() / n as f64;
            if mean_ms > 0.0 { 1e3 / mean_ms } else { 0.0 }
        };
        let wall_s = match (self.started, self.last) {
            (Some(a), Some(b)) => b.saturating_duration_since(a).as_secs_f64(),
            _ => 0.0,
        };
        PacingReport {
            frames: self.measured,
            window: s.len(),
            avg_fps: if self.measured_ms > 0.0 { self.measured as f64 * 1e3 / self.measured_ms } else { 0.0 },
            p50_ms: pct(0.50),
            p95_ms: pct(0.95),
            p99_ms: pct(0.99),
            low1_fps: low(0.01),
            low01_fps: low(0.001),
            max_dt_ms: self.max_ms,
            upload_total_ms: self.upload_total.as_secs_f64() * 1e3,
            upload_worst_ms: self.upload_worst.as_secs_f64() * 1e3,
            upload_frames: self.upload_frames,
            uploads: self.uploads,
            wall_s,
        }
    }
}

impl fmt::Display for PacingReport {
    /// Uma linha para o log (`[pacing] ...`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} frames ({:.1} s), {:.0} fps médios | p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms | 1% low {:.0} fps, 0.1% low {:.0} fps | maior dt {:.1} ms | upload: {} textura(s) em {} frame(s), {:.1} ms no total, pior frame {:.1} ms",
            self.frames,
            self.wall_s,
            self.avg_fps,
            self.p50_ms,
            self.p95_ms,
            self.p99_ms,
            self.low1_fps,
            self.low01_fps,
            self.max_dt_ms,
            self.uploads,
            self.upload_frames,
            self.upload_total_ms,
            self.upload_worst_ms
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(p: &mut FramePacing, values: impl IntoIterator<Item = f32>) {
        for _ in 0..WARMUP {
            p.push_interval(999.0); // aquecimento: ignorado
        }
        for v in values {
            p.push_interval(v);
        }
    }

    #[test]
    fn pacer_keeps_the_beat_and_forgives_a_late_frame() {
        let mut p = Pacer::new(100.0);
        let t = Instant::now();
        let ms = |n| Duration::from_millis(n);
        assert_eq!(p.deadline(t), t);
        assert_eq!(p.deadline(t + ms(3)), t + ms(10));
        assert_eq!(p.deadline(t + ms(12)), t + ms(20));
        // Atrasou 25 ms: segue já, sem correr atrás dos perdidos.
        assert_eq!(p.deadline(t + ms(55)), t + ms(55));
        assert_eq!(p.deadline(t + ms(56)), t + ms(65));
    }

    #[test]
    fn percentiles_and_lows_on_known_data() {
        let mut p = FramePacing::with_window(2000);
        // 990 frames de 10 ms + 10 frames de 40 ms (1%).
        feed(&mut p, std::iter::repeat_n(10.0, 990).chain(std::iter::repeat_n(40.0, 10)));
        let r = p.report();
        assert_eq!(r.frames, 1000);
        assert_eq!(r.window, 1000);
        assert_eq!(r.p50_ms, 10.0);
        assert_eq!(r.p95_ms, 10.0);
        assert_eq!(r.p99_ms, 10.0);
        assert!((r.low1_fps - 25.0).abs() < 1e-6, "{}", r.low1_fps);
        assert!((r.low01_fps - 25.0).abs() < 1e-6);
        assert_eq!(r.max_dt_ms, 40.0); // o aquecimento (999) não conta
        assert!((r.avg_fps - 1000.0 / 10.3).abs() < 1e-3);
    }

    #[test]
    fn window_keeps_only_recent_samples_but_max_is_session_wide() {
        let mut p = FramePacing::with_window(100);
        feed(&mut p, std::iter::once(80.0).chain(std::iter::repeat_n(5.0, 300)));
        let r = p.report();
        assert_eq!(r.window, 100);
        assert_eq!(r.p99_ms, 5.0);
        assert_eq!(r.max_dt_ms, 80.0);
        assert_eq!(r.frames, 301);
    }

    #[test]
    fn uploads_accumulate_and_empty_report_is_zero() {
        let mut p = FramePacing::default();
        assert_eq!(p.report(), PacingReport::default());
        p.record_upload(Duration::from_millis(12), 3);
        p.record_upload(Duration::ZERO, 0);
        p.record_upload(Duration::from_millis(30), 1);
        let r = p.report();
        assert_eq!((r.uploads, r.upload_frames), (4, 2));
        assert!((r.upload_total_ms - 42.0).abs() < 1e-6 && (r.upload_worst_ms - 30.0).abs() < 1e-6);
        assert!(!r.to_string().is_empty());
    }

    #[test]
    fn report_does_not_grow_buffers() {
        let mut p = FramePacing::with_window(64);
        feed(&mut p, (0..500).map(|i| (i % 17) as f32));
        let caps = (p.ring.capacity(), p.scratch.capacity());
        let _ = p.report();
        let _ = p.report();
        assert_eq!((p.ring.capacity(), p.scratch.capacity()), caps);
    }

    #[test]
    fn frame_start_measures_real_intervals() {
        let mut p = FramePacing::default();
        let t0 = Instant::now();
        for i in 0..10u64 {
            p.frame_start(t0 + Duration::from_millis(i * 7));
        }
        let r = p.report();
        assert_eq!(r.frames, 9 - u64::from(WARMUP));
        assert!((r.p50_ms - 7.0).abs() < 1e-3);
    }
}
