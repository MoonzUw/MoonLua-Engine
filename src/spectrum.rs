//! Espectro leve da música para props reativos (as barras de um visualizador): FFT própria, sem dependências.
//!
//! Lê as amostras já decodificadas do `Inst` na posição do relógio da música. Não toca na thread de áudio nem no relógio, e
//! não aloca depois de criado. Entrada estranha (posição fora do som, taxa zero, NaN) vira silêncio, nunca pânico.

use kira::Frame;
use std::f32::consts::{PI, TAU};

/// Barras de um visualizador (as do `ABotVis` do V-Slice).
pub const BARS: usize = 7;
/// Altura de cada barra, 0..=1, do grave para o agudo.
pub type Levels = [f32; BARS];

/// Amostras por análise (potência de 2): ~46 ms a 44,1 kHz, o bastante para separar os graves.
const SIZE: usize = 2048;
/// Faixa de frequências dividida entre as barras, em escala logarítmica (Hz).
const RANGE_HZ: (f32, f32) = (30.0, 16_000.0);
/// Volume (dB) da barra vazia e da cheia, no grave.
const RANGE_DB: (f32, f32) = (-48.0, -10.0);
/// A música perde energia para o agudo: cada barra compensa isto em dB em relação à anterior.
const TILT_DB: f32 = 3.5;
/// Rapidez com que a barra sobe (1/s) e queda máxima (alturas por segundo).
const ATTACK: f32 = 40.0;
const DECAY: f32 = 2.6;

/// FFT radix-2 no lugar. `cos`/`sin` = `SIZE / 2` fatores.
fn fft(re: &mut [f32], im: &mut [f32], cos: &[f32], sin: &[f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let (half, step) = (len / 2, n / len);
        for start in (0..n).step_by(len) {
            for k in 0..half {
                let (c, s) = (cos[k * step], sin[k * step]);
                let (a, b) = (start + k, start + k + half);
                let (x, y) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                (re[a], im[a]) = (re[a] + x, im[a] + y);
            }
        }
        len *= 2;
    }
}

/// Analisador com os buffers e as tabelas prontos.
pub struct Analyzer {
    window: Vec<f32>,
    cos: Vec<f32>,
    sin: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    levels: Levels,
}

impl Default for Analyzer {
    fn default() -> Self {
        let table = |n: usize, f: &dyn Fn(f32) -> f32| (0..n).map(|i| f(i as f32 / SIZE as f32)).collect::<Vec<f32>>();
        // Hann, já dividida pela soma: um seno no volume máximo dá amplitude 1.
        let window = table(SIZE, &|t| (1.0 - (TAU * t).cos()) * 2.0 / SIZE as f32);
        Self {
            window,
            cos: table(SIZE / 2, &|t| (2.0 * PI * t).cos()),
            sin: table(SIZE / 2, &|t| -(2.0 * PI * t).sin()),
            re: vec![0.0; SIZE],
            im: vec![0.0; SIZE],
            levels: [0.0; BARS],
        }
    }
}

impl Analyzer {
    pub fn levels(&self) -> Levels {
        self.levels
    }

    /// Avança `dt` segundos com o som na posição `at_s`: as [`SIZE`] amostras que acabaram de tocar.
    pub fn update(&mut self, frames: &[Frame], sample_rate: u32, at_s: f64, dt: f32) -> Levels {
        let target = self.measure(frames, sample_rate, at_s);
        self.approach(target, dt)
    }

    /// Alturas do instante, sem suavizar.
    fn measure(&mut self, frames: &[Frame], sample_rate: u32, at_s: f64) -> Levels {
        if sample_rate == 0 || !at_s.is_finite() || at_s <= 0.0 {
            return [0.0; BARS];
        }
        // Depois do fim do som só há silêncio: o limite evita estourar a conta.
        let end = ((at_s * f64::from(sample_rate)) as usize).min(frames.len() + SIZE);
        for (i, (re, im)) in self.re.iter_mut().zip(&mut self.im).enumerate() {
            let sample = (end + i).checked_sub(SIZE).and_then(|s| frames.get(s)).map_or(0.0, |f| (f.left + f.right) * 0.5);
            *re = if sample.is_finite() { sample * self.window[i] } else { 0.0 };
            *im = 0.0;
        }
        fft(&mut self.re, &mut self.im, &self.cos, &self.sin);

        let bin_hz = sample_rate as f32 / SIZE as f32;
        let edge = |bar: usize| {
            let hz = RANGE_HZ.0 * (RANGE_HZ.1 / RANGE_HZ.0).powf(bar as f32 / BARS as f32);
            ((hz / bin_hz).round() as usize).clamp(1, SIZE / 2)
        };
        std::array::from_fn(|bar| {
            let from = edge(bar);
            let to = edge(bar + 1).clamp(from, SIZE / 2 - 1).max(from + 1).min(SIZE / 2);
            let power = (from..to).map(|k| self.re[k] * self.re[k] + self.im[k] * self.im[k]).fold(0.0, f32::max);
            let db = 10.0 * power.max(1e-12).log10() + TILT_DB * bar as f32;
            let level = (db - RANGE_DB.0) / (RANGE_DB.1 - RANGE_DB.0);
            if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 }
        })
    }

    /// Leva as barras até `target`: sobem depressa e caem devagar, igual em qualquer taxa de quadros.
    pub fn approach(&mut self, target: Levels, dt: f32) -> Levels {
        let dt = if dt.is_finite() { dt.clamp(0.0, 0.25) } else { 0.0 };
        for (level, goal) in self.levels.iter_mut().zip(target) {
            *level = if goal > *level { *level + (goal - *level) * (1.0 - (-ATTACK * dt).exp()) } else { goal.max(*level - DECAY * dt) };
        }
        self.levels
    }
}

/// Sem som para analisar (relógio de fallback): as barras pulam a cada batida, alternando quais sobem mais.
pub fn beat_levels(beat: f64) -> Levels {
    if !beat.is_finite() || beat < 0.0 {
        return [0.0; BARS];
    }
    const SHAPE: Levels = [0.95, 0.7, 0.85, 0.6, 0.8, 0.5, 0.65];
    let pulse = (1.0 - beat.fract() as f32).powi(2);
    let odd = beat as u64 % 2 == 1;
    std::array::from_fn(|i| {
        let peak = SHAPE[if odd { BARS - 1 - i } else { i }];
        0.12 + (peak - 0.12) * pulse
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 44_100;

    fn sine(hz: f32, volume: f32) -> Vec<Frame> {
        (0..RATE as usize).map(|i| Frame::from_mono((TAU * hz * i as f32 / RATE as f32).sin() * volume)).collect()
    }

    #[test]
    fn fft_finds_the_amplitude_of_a_sine() {
        let mut a = Analyzer::default();
        let hz = 100.0 * RATE as f32 / SIZE as f32; // centro da raia 100
        a.measure(&sine(hz, 0.5), RATE, 0.5);
        let amp = |k: usize| a.re[k].hypot(a.im[k]);
        assert!((amp(100) - 0.5).abs() < 1e-3, "{}", amp(100));
        assert!(amp(110) < 1e-3 && amp(50) < 1e-3);
    }

    #[test]
    fn each_band_answers_to_its_own_frequency() {
        let ratio = RANGE_HZ.1 / RANGE_HZ.0;
        for bar in 0..BARS {
            let hz = RANGE_HZ.0 * ratio.powf((bar as f32 + 0.5) / BARS as f32);
            let l = Analyzer::default().measure(&sine(hz, 0.05), RATE, 0.5);
            let best = (0..BARS).max_by(|a, b| l[*a].total_cmp(&l[*b])).unwrap();
            assert_eq!(best, bar, "{hz} Hz: {l:?}");
            assert!(l[bar] > 0.5, "{hz} Hz: {l:?}");
        }
    }

    #[test]
    fn silence_and_bad_input_stay_at_zero() {
        let s = sine(440.0, 1.0);
        let nan = vec![Frame::from_mono(f32::NAN); SIZE * 2];
        let mut a = Analyzer::default();
        for (frames, rate, at) in [
            (&[][..], RATE, 0.5), (&s[..], 0, 0.5), (&s, RATE, f64::NAN), (&s, RATE, -1.0), (&s, RATE, 0.0), (&s, RATE, 1e300), (&nan, RATE, 0.05),
        ] {
            assert_eq!(a.update(frames, rate, at, 0.016), [0.0; BARS], "{rate} {at}");
        }
        a.approach([1.0; BARS], f32::NAN);
        assert_eq!(a.levels(), [0.0; BARS]);
    }

    #[test]
    fn bars_rise_fast_and_fall_slowly_at_any_frame_rate() {
        let run = |fps: usize| {
            let mut a = Analyzer::default();
            let dt = 1.0 / fps as f32;
            (0..fps / 10).for_each(|_| _ = a.approach([1.0; BARS], dt));
            let up = a.levels()[0];
            (0..fps / 10).for_each(|_| _ = a.approach([0.0; BARS], dt));
            (up, a.levels()[0])
        };
        let (a, b) = (run(60), run(240));
        assert!(a.0 > 0.95 && a.1 > 0.6, "{a:?}");
        assert!((a.0 - b.0).abs() < 0.02 && (a.1 - b.1).abs() < 0.02, "{a:?} {b:?}");
    }

    #[test]
    fn beat_fallback_pulses_and_is_quiet_before_the_song() {
        assert_eq!(beat_levels(-0.5), [0.0; BARS]);
        assert_eq!(beat_levels(f64::NAN), [0.0; BARS]);
        let (hit, off, next) = (beat_levels(4.0), beat_levels(4.9), beat_levels(5.0));
        assert!(hit[0] > 0.9 && off[0] < 0.2);
        assert_eq!(next[BARS - 1], hit[0]);
    }
}
