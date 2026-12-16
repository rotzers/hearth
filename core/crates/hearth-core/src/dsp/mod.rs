//! Signal processing: EQ, gain, limiting, resampling, channel mapping, loudness.

pub mod biquad;
pub mod channels;
pub mod eq;
pub mod gain;
pub mod limiter;
pub mod loudness;
pub mod presets;
pub mod resample;
pub mod stretch;

/// Convert decibels to a linear gain factor.
#[inline]
pub fn db_to_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// Equal-power crossfade gains for progress `t` in 0..=1: (outgoing, incoming).
#[inline]
pub fn equal_power(t: f32) -> (f32, f32) {
    let t = t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    (t.cos(), t.sin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_power_sums_to_unit_energy() {
        for i in 0..=10 {
            let (a, b) = equal_power(i as f32 / 10.0);
            assert!((a * a + b * b - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn db_conversion() {
        assert!((db_to_gain(-6.0206) - 0.5).abs() < 1e-4);
    }
}
