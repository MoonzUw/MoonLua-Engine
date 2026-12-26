//! Interpolação e easing (portes das funções do Flixel/`MathUtil` usadas pelo V-Slice).

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

/// `MathUtil.smoothLerpPrecision` do V-Slice: independente de framerate.
/// `duration` = tempo para chegar a `1 - precision` do caminho.
#[inline]
pub fn smooth_lerp(base: f32, target: f32, dt: f32, duration: f32, precision: f32) -> f32 {
    if dt == 0.0 {
        return base;
    }
    if base == target {
        return target;
    }
    lerp(target, base, precision.powf(dt / duration))
}

/// `MathUtil.snap`.
#[inline]
pub fn snap(base: f32, target: f32, threshold: f32) -> f32 {
    if (base - target).abs() <= threshold { target } else { base }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ease {
    Linear,
    ExpoOut,
    ExpoIn,
    QuartOut,
    QuintOut,
    QuadInOut,
    QuartInOut,
    BackIn,
    QuadOut,
    SineOut,
    CircInOut,
}

pub fn ease(e: Ease, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match e {
        Ease::Linear => t,
        Ease::ExpoOut => if t >= 1.0 { 1.0 } else { 1.0 - 2f32.powf(-10.0 * t) },
        Ease::ExpoIn => if t <= 0.0 { 0.0 } else { 2f32.powf(10.0 * (t - 1.0)) },
        Ease::QuartOut => 1.0 - (1.0 - t).powi(4),
        Ease::QuintOut => 1.0 - (1.0 - t).powi(5),
        Ease::QuadInOut => if t <= 0.5 { 2.0 * t * t } else { (-2.0 * t + 4.0) * t - 1.0 },
        Ease::QuartInOut => if t <= 0.5 { 8.0 * t.powi(4) } else { 1.0 - 8.0 * (t - 1.0).powi(4) },
        Ease::QuadOut => t * (2.0 - t),
        Ease::SineOut => (t * std::f32::consts::FRAC_PI_2).sin(),
        Ease::CircInOut => {
            if t <= 0.5 { (1.0 - (1.0 - 4.0 * t * t).max(0.0).sqrt()) * 0.5 } else { ((1.0 - (t * 2.0 - 2.0).powi(2)).max(0.0).sqrt() + 1.0) * 0.5 }
        }
        Ease::BackIn => t * t * (2.70158 * t - 1.70158),
    }
}

/// Progresso normalizado `t/dur` com easing; sem alocação.
#[inline]
pub fn progress(e: Ease, t: f32, dur: f32) -> f32 {
    if dur <= 0.0 { 1.0 } else { ease(e, t / dur) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_lerp_is_framerate_independent() {
        let (mut a, mut b) = (0.0, 0.0);
        for _ in 0..60 { a = smooth_lerp(a, 100.0, 1.0 / 60.0, 0.5, 0.01); }
        for _ in 0..30 { b = smooth_lerp(b, 100.0, 1.0 / 30.0, 0.5, 0.01); }
        assert!((a - b).abs() < 1e-3, "{a} vs {b}");
    }

    #[test]
    fn easing_endpoints() {
        for e in [Ease::ExpoOut, Ease::QuartOut, Ease::QuintOut, Ease::QuadInOut, Ease::QuartInOut, Ease::BackIn, Ease::ExpoIn, Ease::QuadOut, Ease::SineOut, Ease::CircInOut] {
            assert!(ease(e, 0.0).abs() < 1e-3, "{e:?}");
            assert!((ease(e, 1.0) - 1.0).abs() < 1e-3, "{e:?}");
        }
    }
}
