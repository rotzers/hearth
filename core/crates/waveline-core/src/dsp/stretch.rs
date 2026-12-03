//! Speed and pitch, independently (Signalsmith Stretch, MIT).
//!
//! The stretcher delays its output by `input_latency / speed + output_latency` frames. We drop
//! exactly that much at the start and flush it at the end, so a stretched track keeps its
//! timing and length (`input / speed`) and tracks still join without gaps.

#[cfg(feature = "time-stretch")]
use signalsmith_stretch::Stretch;

/// True when the settings need no processing at all (bit-exact bypass).
pub fn is_identity(speed: f64, semitones: f64) -> bool {
    (speed - 1.0).abs() < 1e-4 && semitones.abs() < 1e-4
}

/// Valid range for speed.
pub const SPEED_RANGE: (f64, f64) = (0.5, 2.0);
/// Valid range for pitch shift in semitones.
pub const PITCH_RANGE: (f64, f64) = (-12.0, 12.0);

pub struct Stretcher {
    #[cfg(feature = "time-stretch")]
    inner: Stretch,
    channels: usize,
    speed: f64,
    carry: f64,
    drop: usize,
    in_latency: usize,
    out_latency: usize,
    tmp: Vec<f32>,
}

impl Stretcher {
    /// `None` when no processing is needed or the feature is disabled.
    pub fn new(channels: usize, sample_rate: u32, speed: f64, semitones: f64) -> Option<Self> {
        if is_identity(speed, semitones) {
            return None;
        }
        #[cfg(feature = "time-stretch")]
        {
            let speed = speed.clamp(SPEED_RANGE.0, SPEED_RANGE.1);
            let semitones = semitones.clamp(PITCH_RANGE.0, PITCH_RANGE.1);
            let mut inner = Stretch::preset_default(channels as u32, sample_rate);
            inner.set_transpose_factor_semitones(semitones as f32, None);
            let (in_latency, out_latency) = (inner.input_latency(), inner.output_latency());
            let mut s = Self {
                inner,
                channels,
                speed,
                carry: 0.0,
                drop: 0,
                in_latency,
                out_latency,
                tmp: Vec::new(),
            };
            s.reset();
            Some(s)
        }
        #[cfg(not(feature = "time-stretch"))]
        {
            let _ = (channels, sample_rate);
            log::warn!("built without time-stretch; speed/pitch ignored");
            None
        }
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    /// Start a new stream (new track or after a seek).
    pub fn reset(&mut self) {
        #[cfg(feature = "time-stretch")]
        self.inner.reset();
        self.carry = 0.0;
        self.drop = (self.in_latency as f64 / self.speed).round() as usize + self.out_latency;
    }

    /// Feed interleaved input, append stretched interleaved output.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let ch = self.channels;
        let want = (input.len() / ch) as f64 / self.speed + self.carry;
        let frames = want.floor() as usize;
        self.carry = want - frames as f64;
        self.tmp.clear();
        self.tmp.resize(frames * ch, 0.0);
        #[cfg(feature = "time-stretch")]
        self.inner.process(input, &mut self.tmp);
        self.emit(frames, out);
    }

    /// End of stream: push out what the latency still holds.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let zeros = vec![0.0f32; self.in_latency * self.channels];
        self.process(&zeros, out);
        let ch = self.channels;
        self.tmp.clear();
        self.tmp.resize(self.out_latency * ch, 0.0);
        #[cfg(feature = "time-stretch")]
        self.inner.flush(&mut self.tmp);
        self.emit(self.out_latency, out);
    }

    fn emit(&mut self, frames: usize, out: &mut Vec<f32>) {
        let skip = self.drop.min(frames);
        self.drop -= skip;
        out.extend_from_slice(&self.tmp[skip * self.channels..frames * self.channels]);
    }
}

#[cfg(all(test, feature = "time-stretch"))]
mod tests {
    use super::*;

    fn sine(freq: f32, frames: usize) -> Vec<f32> {
        (0..frames).map(|n| (2.0 * std::f32::consts::PI * freq * n as f32 / 44_100.0).sin() * 0.5).collect()
    }

    fn run(speed: f64, semis: f64, input: &[f32]) -> Vec<f32> {
        let mut s = Stretcher::new(1, 44_100, speed, semis).unwrap();
        let mut out = Vec::new();
        for c in input.chunks(700) {
            s.process(c, &mut out);
        }
        s.finish(&mut out);
        out
    }

    /// Dominant frequency by zero crossings over the middle of the signal.
    fn freq(v: &[f32]) -> f32 {
        let mid = &v[v.len() / 4..v.len() * 3 / 4];
        let crossings = mid.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        crossings as f32 * 44_100.0 / mid.len() as f32
    }

    #[test]
    fn identity_is_bypassed() {
        assert!(Stretcher::new(2, 44_100, 1.0, 0.0).is_none());
    }

    #[test]
    fn speed_changes_length_not_pitch() {
        let input = sine(440.0, 44_100);
        for speed in [0.75, 1.25, 1.5] {
            let out = run(speed, 0.0, &input);
            let expected = (44_100.0 / speed).round() as i64;
            assert!((out.len() as i64 - expected).abs() <= 1, "speed {speed}: {} vs {expected}", out.len());
            assert!((freq(&out) - 440.0).abs() < 8.0, "speed {speed}: pitch drifted to {}", freq(&out));
        }
    }

    #[test]
    fn pitch_changes_frequency_not_length() {
        let input = sine(440.0, 44_100);
        let out = run(1.0, 12.0, &input);
        assert!((out.len() as i64 - 44_100).abs() <= 1);
        assert!((freq(&out) - 880.0).abs() < 15.0, "got {}", freq(&out));
    }

    #[test]
    fn output_stays_aligned_with_input() {
        // A click at 0.5 s must come out at 0.5 s / speed.
        let mut input = vec![0f32; 44_100];
        input[22_050] = 1.0;
        let out = run(1.25, 0.0, &input);
        let peak = out.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0;
        assert!((peak as i64 - 17_640).abs() < 40, "click at {peak}");
    }
}
