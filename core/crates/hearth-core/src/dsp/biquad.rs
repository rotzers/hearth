//! Second-order IIR filters from Robert Bristow-Johnson's Audio EQ Cookbook.

use std::f64::consts::PI;

/// Filter shapes available to EQ bands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    Notch,
    BandPass,
}

/// Normalised biquad coefficients (a0 = 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coeffs {
    pub const IDENTITY: Coeffs = Coeffs { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    /// Design a filter. `freq` in Hz, `gain_db` used by peaking and shelf filters, `q` > 0.
    /// Frequencies at or above 0.98 × Nyquist return the identity filter.
    pub fn design(kind: FilterKind, sample_rate: f64, freq: f64, gain_db: f64, q: f64) -> Coeffs {
        let nyquist = sample_rate / 2.0;
        // NaN-safe: anything that is not a positive, sub-Nyquist frequency is bypassed.
        if freq.is_nan() || freq <= 0.0 || freq >= nyquist * 0.98 || q.is_nan() || q <= 0.0 {
            return Coeffs::IDENTITY;
        }
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sample_rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            FilterKind::Peaking => {
                (1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a)
            }
            FilterKind::LowShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + s),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - s),
                    (a + 1.0) + (a - 1.0) * cos + s,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - s,
                )
            }
            FilterKind::HighShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + s),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - s),
                    (a + 1.0) - (a - 1.0) * cos + s,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - s,
                )
            }
            FilterKind::LowPass => {
                ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            FilterKind::HighPass => {
                ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            FilterKind::Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            FilterKind::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
        };
        Coeffs { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
    }

    /// Magnitude response in dB at `freq`.
    pub fn magnitude_db(&self, freq: f64, sample_rate: f64) -> f64 {
        let w = 2.0 * PI * freq / sample_rate;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        let mag2 = (nr * nr + ni * ni) / (dr * dr + di * di);
        10.0 * mag2.max(1e-30).log10()
    }

    pub fn is_identity(&self) -> bool {
        *self == Coeffs::IDENTITY
    }
}

/// Per-channel filter memory (transposed direct form II, f64 for low noise).
#[derive(Debug, Clone, Copy, Default)]
pub struct State {
    z1: f64,
    z2: f64,
}

impl State {
    #[inline]
    pub fn process(&mut self, c: &Coeffs, x: f64) -> f64 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }

    pub fn reset(&mut self) {
        *self = State::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaking_hits_gain_at_centre() {
        let c = Coeffs::design(FilterKind::Peaking, 48_000.0, 1_000.0, 6.0, 1.0);
        assert!((c.magnitude_db(1_000.0, 48_000.0) - 6.0).abs() < 0.01);
        assert!(c.magnitude_db(50.0, 48_000.0).abs() < 0.1);
    }

    #[test]
    fn shelves_reach_gain_far_from_corner() {
        let lo = Coeffs::design(FilterKind::LowShelf, 44_100.0, 200.0, -4.0, 0.707);
        assert!((lo.magnitude_db(20.0, 44_100.0) + 4.0).abs() < 0.2);
        assert!(lo.magnitude_db(10_000.0, 44_100.0).abs() < 0.1);
        let hi = Coeffs::design(FilterKind::HighShelf, 44_100.0, 5_000.0, 3.0, 0.707);
        assert!((hi.magnitude_db(18_000.0, 44_100.0) - 3.0).abs() < 0.3);
    }

    #[test]
    fn lowpass_is_minus_3db_at_corner_with_butterworth_q() {
        let c = Coeffs::design(FilterKind::LowPass, 48_000.0, 2_000.0, 0.0, std::f64::consts::FRAC_1_SQRT_2);
        assert!((c.magnitude_db(2_000.0, 48_000.0) + 3.01).abs() < 0.05);
    }

    #[test]
    fn above_nyquist_is_identity() {
        assert!(Coeffs::design(FilterKind::Peaking, 44_100.0, 22_000.0, 6.0, 1.0).is_identity());
    }

    #[test]
    fn filter_output_matches_response() {
        // A 1 kHz sine through a +6 dB peak at 1 kHz should come out ~2x louder.
        let fs = 48_000.0;
        let c = Coeffs::design(FilterKind::Peaking, fs, 1_000.0, 6.0, 1.0);
        let mut s = State::default();
        let mut peak: f64 = 0.0;
        for n in 0..48_000 {
            let x = (2.0 * PI * 1_000.0 * n as f64 / fs).sin() * 0.25;
            let y = s.process(&c, x);
            if n > 24_000 {
                peak = peak.max(y.abs());
            }
        }
        assert!((20.0 * (peak / 0.25).log10() - 6.0).abs() < 0.05, "peak {peak}");
    }
}
