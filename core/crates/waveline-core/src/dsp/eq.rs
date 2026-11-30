//! Graphic and parametric equalizer with preamp and automatic clipping headroom.

use super::biquad::{Coeffs, FilterKind, State};
use super::db_to_gain;

/// One EQ band.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EqBand {
    pub kind: FilterKind,
    pub freq: f64,
    #[serde(default)]
    pub gain_db: f64,
    pub q: f64,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

impl EqBand {
    pub fn peaking(freq: f64, gain_db: f64, q: f64) -> Self {
        Self { kind: FilterKind::Peaking, freq, gain_db, q, enabled: true }
    }
}

/// How the band layout was created; the UI shows sliders for graphic presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EqMode {
    #[default]
    Graphic,
    Parametric,
}

/// A complete EQ configuration, also the on-disk preset format.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EqSettings {
    pub name: String,
    #[serde(default)]
    pub mode: EqMode,
    #[serde(default)]
    pub enabled: bool,
    /// Gain applied before the filters, in dB (−20 … +12).
    #[serde(default)]
    pub preamp_db: f64,
    /// Lower the preamp automatically by the largest boost so the EQ cannot clip.
    #[serde(default = "yes")]
    pub auto_preamp: bool,
    pub bands: Vec<EqBand>,
}

/// ISO centre frequencies for the supported graphic layouts.
pub fn graphic_frequencies(bands: usize) -> &'static [f64] {
    match bands {
        5 => &[62.0, 250.0, 1_000.0, 4_000.0, 16_000.0],
        10 => &[31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0],
        15 => &[
            25.0, 40.0, 63.0, 100.0, 160.0, 250.0, 400.0, 630.0, 1_000.0, 1_600.0, 2_500.0, 4_000.0, 6_300.0, 10_000.0,
            16_000.0,
        ],
        _ => &[
            20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0, 500.0, 630.0,
            800.0, 1_000.0, 1_250.0, 1_600.0, 2_000.0, 2_500.0, 3_150.0, 4_000.0, 5_000.0, 6_300.0, 8_000.0, 10_000.0,
            12_500.0, 16_000.0, 20_000.0,
        ],
    }
}

/// Q for a peaking band `octaves` wide.
pub fn q_for_bandwidth(octaves: f64) -> f64 {
    let p = 2f64.powf(octaves);
    p.sqrt() / (p - 1.0)
}

impl EqSettings {
    /// A flat graphic EQ with 5, 10, 15 or 31 bands.
    pub fn graphic(bands: usize) -> Self {
        let freqs = graphic_frequencies(bands);
        let octaves = match freqs.len() {
            5 => 2.0,
            10 => 1.0,
            15 => 2.0 / 3.0,
            _ => 1.0 / 3.0,
        };
        let q = q_for_bandwidth(octaves);
        Self {
            name: "Flat".into(),
            mode: EqMode::Graphic,
            enabled: true,
            preamp_db: 0.0,
            auto_preamp: true,
            bands: freqs.iter().map(|&f| EqBand::peaking(f, 0.0, q)).collect(),
        }
    }

    /// Set graphic band gains in order (missing values stay unchanged).
    pub fn with_gains(mut self, gains: &[f64]) -> Self {
        for (b, g) in self.bands.iter_mut().zip(gains) {
            b.gain_db = g.clamp(-15.0, 15.0);
        }
        self
    }

    fn coeffs(&self, sample_rate: f64) -> Vec<Coeffs> {
        self.bands
            .iter()
            .filter(|b| b.enabled)
            .map(|b| Coeffs::design(b.kind, sample_rate, b.freq, b.gain_db, b.q))
            .filter(|c| !c.is_identity())
            .collect()
    }

    /// Combined filter response (dB) at `freq`, excluding preamp.
    pub fn response_db(&self, freq: f64, sample_rate: f64) -> f64 {
        self.coeffs(sample_rate).iter().map(|c| c.magnitude_db(freq, sample_rate)).sum()
    }

    /// Largest boost of the filter curve between 20 Hz and 20 kHz (≥ 0).
    pub fn max_boost_db(&self, sample_rate: f64) -> f64 {
        let coeffs = self.coeffs(sample_rate);
        let top = 20_000f64.min(sample_rate * 0.49);
        (0..=240)
            .map(|i| 20.0 * (top / 20.0).powf(i as f64 / 240.0))
            .map(|f| coeffs.iter().map(|c| c.magnitude_db(f, sample_rate)).sum::<f64>())
            .fold(0.0, f64::max)
    }

    /// Preamp actually applied, after auto headroom.
    pub fn effective_preamp_db(&self, sample_rate: f64) -> f64 {
        let auto = if self.auto_preamp { -self.max_boost_db(sample_rate) } else { 0.0 };
        (self.preamp_db + auto).clamp(-30.0, 12.0)
    }
}

/// Real-time equalizer for interleaved audio.
pub struct Equalizer {
    settings: EqSettings,
    sample_rate: u32,
    channels: usize,
    coeffs: Vec<Coeffs>,
    /// states[band * channels + channel]
    states: Vec<State>,
    preamp: f64,
}

impl Equalizer {
    pub fn new(settings: EqSettings, sample_rate: u32, channels: usize) -> Self {
        let mut eq = Self {
            settings,
            sample_rate,
            channels: channels.max(1),
            coeffs: Vec::new(),
            states: Vec::new(),
            preamp: 1.0,
        };
        eq.rebuild();
        eq
    }

    pub fn settings(&self) -> &EqSettings {
        &self.settings
    }

    /// Replace the settings. Filter memory is kept when the band count is unchanged, so slider
    /// moves during playback don't click.
    pub fn set_settings(&mut self, settings: EqSettings) {
        self.settings = settings;
        self.rebuild();
    }

    pub fn set_format(&mut self, sample_rate: u32, channels: usize) {
        if sample_rate != self.sample_rate || channels != self.channels {
            self.sample_rate = sample_rate;
            self.channels = channels.max(1);
            self.states.clear();
            self.rebuild();
        }
    }

    fn rebuild(&mut self) {
        let fs = self.sample_rate as f64;
        self.coeffs = self.settings.coeffs(fs);
        let needed = self.coeffs.len() * self.channels;
        if self.states.len() != needed {
            self.states = vec![State::default(); needed];
        }
        self.preamp = db_to_gain(self.settings.effective_preamp_db(fs));
    }

    pub fn reset(&mut self) {
        self.states.iter_mut().for_each(State::reset);
    }

    pub fn is_active(&self) -> bool {
        self.settings.enabled && (!self.coeffs.is_empty() || (self.preamp - 1.0).abs() > 1e-9)
    }

    /// Process interleaved samples in place.
    pub fn process(&mut self, buf: &mut [f32]) {
        if !self.is_active() {
            return;
        }
        let ch = self.channels;
        for frame in buf.chunks_exact_mut(ch) {
            for (c, s) in frame.iter_mut().enumerate() {
                let mut x = *s as f64 * self.preamp;
                for (b, coeffs) in self.coeffs.iter().enumerate() {
                    x = self.states[b * ch + c].process(coeffs, x);
                }
                *s = x as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_eq_is_transparent() {
        let mut eq = Equalizer::new(EqSettings::graphic(10), 44_100, 2);
        let input: Vec<f32> = (0..2000).map(|i| ((i as f32) * 0.01).sin() * 0.5).collect();
        let mut out = input.clone();
        eq.process(&mut out);
        assert_eq!(input, out);
    }

    #[test]
    fn auto_preamp_offsets_largest_boost() {
        let s = EqSettings::graphic(10).with_gains(&[6.0, 6.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let boost = s.max_boost_db(44_100.0);
        assert!(boost > 6.0 && boost < 9.0, "boost {boost}");
        assert!((s.effective_preamp_db(44_100.0) + boost).abs() < 1e-9);
    }

    #[test]
    fn graphic_layouts_have_expected_band_counts() {
        for n in [5, 10, 15, 31] {
            assert_eq!(EqSettings::graphic(n).bands.len(), n);
        }
    }

    #[test]
    fn one_octave_q() {
        assert!((q_for_bandwidth(1.0) - std::f64::consts::SQRT_2).abs() < 1e-9);
    }
}
