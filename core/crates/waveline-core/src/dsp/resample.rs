//! Streaming sample-rate conversion with exact output length, so resampled tracks still join
//! without gaps. Uses rubato's synchronous FFT resampler (MIT/Apache-2.0).

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

const CHUNK: usize = 1024;

pub struct StreamResampler {
    inner: Option<Fft<f32>>,
    channels: usize,
    rate_in: u32,
    rate_out: u32,
    pending: Vec<f32>,
    out_tmp: Vec<f32>,
    /// Output frames still to drop to compensate the resampler's delay.
    delay_left: usize,
    in_frames: u64,
    out_frames: u64,
}

impl StreamResampler {
    pub fn new(rate_in: u32, rate_out: u32, channels: usize) -> Self {
        let channels = channels.max(1);
        let inner = if rate_in == rate_out {
            None
        } else {
            Some(
                Fft::<f32>::new(rate_in as usize, rate_out as usize, CHUNK, channels, FixedSync::Input)
                    .expect("valid resampler parameters"),
            )
        };
        let delay_left = inner.as_ref().map(|r| r.output_delay()).unwrap_or(0);
        let out_max = inner.as_ref().map(|r| r.output_frames_max()).unwrap_or(0);
        Self {
            inner,
            channels,
            rate_in,
            rate_out,
            pending: Vec::with_capacity(CHUNK * 2 * channels),
            out_tmp: vec![0.0; out_max * channels],
            delay_left,
            in_frames: 0,
            out_frames: 0,
        }
    }

    pub fn is_passthrough(&self) -> bool {
        self.inner.is_none()
    }

    pub fn rates(&self) -> (u32, u32) {
        (self.rate_in, self.rate_out)
    }

    /// Feed interleaved input; append resampled interleaved output to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.in_frames += (input.len() / self.channels) as u64;
        if self.inner.is_none() {
            out.extend_from_slice(input);
            self.out_frames += (input.len() / self.channels) as u64;
            return;
        }
        self.pending.extend_from_slice(input);
        self.run(out, false);
    }

    /// Flush the tail. Total output equals round(input × rate_out / rate_in) frames exactly.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        if self.inner.is_none() {
            return;
        }
        let expected =
            (self.in_frames as u128 * self.rate_out as u128 + self.rate_in as u128 / 2) / self.rate_in as u128;
        let expected = expected as u64;
        let mut guard = 0;
        while self.out_frames < expected && guard < 64 {
            self.run(out, true);
            guard += 1;
        }
        if self.out_frames > expected {
            let extra = (self.out_frames - expected) as usize * self.channels;
            out.truncate(out.len().saturating_sub(extra));
            self.out_frames = expected;
        }
    }

    fn run(&mut self, out: &mut Vec<f32>, flushing: bool) {
        let ch = self.channels;
        let Some(r) = self.inner.as_mut() else { return };
        loop {
            let need = r.input_frames_next();
            let have = self.pending.len() / ch;
            if have < need && !flushing {
                break;
            }
            let (used_in, written) = if have >= need {
                let input = InterleavedSlice::new(&self.pending[..need * ch], ch, need).expect("sizes");
                let max = r.output_frames_max();
                let mut output = InterleavedSlice::new_mut(&mut self.out_tmp[..max * ch], ch, max).expect("sizes");
                let (i, o) = r.process_into_buffer(&input, &mut output, None).expect("resample");
                (i, o)
            } else {
                // Flush: pad with silence to a full chunk.
                self.pending.resize(need * ch, 0.0);
                let input = InterleavedSlice::new(&self.pending[..need * ch], ch, need).expect("sizes");
                let max = r.output_frames_max();
                let mut output = InterleavedSlice::new_mut(&mut self.out_tmp[..max * ch], ch, max).expect("sizes");
                let (i, o) = r.process_into_buffer(&input, &mut output, None).expect("resample");
                (i.max(have), o)
            };
            self.pending.drain(..(used_in.min(self.pending.len() / ch)) * ch);
            let skip = self.delay_left.min(written);
            self.delay_left -= skip;
            out.extend_from_slice(&self.out_tmp[skip * ch..written * ch]);
            self.out_frames += (written - skip) as u64;
            if flushing {
                break;
            }
        }
    }

    pub fn reset(&mut self) {
        if let Some(r) = self.inner.as_mut() {
            r.reset();
            self.delay_left = r.output_delay();
        }
        self.pending.clear();
        self.in_frames = 0;
        self.out_frames = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, freq: f32, frames: usize) -> Vec<f32> {
        (0..frames).map(|n| (2.0 * std::f32::consts::PI * freq * n as f32 / rate as f32).sin() * 0.5).collect()
    }

    #[test]
    fn exact_length_and_phase_44k_to_48k() {
        let input = sine(44_100, 1_000.0, 44_100);
        let mut r = StreamResampler::new(44_100, 48_000, 1);
        let mut out = Vec::new();
        for chunk in input.chunks(777) {
            r.process(chunk, &mut out);
        }
        r.finish(&mut out);
        assert_eq!(out.len(), 48_000);
        let expected = sine(48_000, 1_000.0, 48_000);
        // Compare the middle (edges have filter ramps).
        let err: f32 =
            out[4_000..44_000].iter().zip(&expected[4_000..44_000]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(err < 0.01, "max error {err}");
    }

    #[test]
    fn passthrough_when_rates_match() {
        let mut r = StreamResampler::new(48_000, 48_000, 2);
        let mut out = Vec::new();
        r.process(&[0.1, 0.2, 0.3, 0.4], &mut out);
        r.finish(&mut out);
        assert_eq!(out, vec![0.1, 0.2, 0.3, 0.4]);
    }
}
