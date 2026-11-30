//! Look-ahead peak limiter. Guarantees output stays below the ceiling with smooth gain changes.
//!
//! Per input frame: target gain = min(1, ceiling / peak). A sliding minimum over the look-ahead
//! window, then a moving average of the same length, gives a gain curve that is smooth and
//! always at or below the target when the delayed sample reaches the output. Release is slowed
//! further with a one-pole filter that only ever moves the gain *down* faster, never above the
//! safe curve.

use std::collections::VecDeque;

pub struct Limiter {
    channels: usize,
    ceiling: f32,
    lookahead: usize,
    release_coeff: f32,
    /// Delay line of interleaved samples (lookahead - 1 frames).
    delay: VecDeque<f32>,
    /// Monotonic deque of (index, target) for the sliding minimum.
    min_q: VecDeque<(u64, f32)>,
    /// Ring of hold values for the moving average.
    hold_ring: VecDeque<f32>,
    hold_sum: f64,
    gain: f32,
    n: u64,
    enabled: bool,
}

impl Limiter {
    /// `ceiling_db` e.g. −1.0; look-ahead 2 ms; release 80 ms.
    pub fn new(sample_rate: u32, channels: usize, ceiling_db: f32) -> Self {
        let lookahead = ((sample_rate as f32 * 0.002) as usize).max(8);
        let release_coeff = 1.0 - (-1.0 / (0.080 * sample_rate as f32)).exp();
        let channels = channels.max(1);
        let mut l = Self {
            channels,
            ceiling: 10f32.powf(ceiling_db / 20.0),
            lookahead,
            release_coeff,
            delay: VecDeque::with_capacity(lookahead * channels + channels),
            min_q: VecDeque::with_capacity(lookahead + 2),
            hold_ring: VecDeque::with_capacity(lookahead + 1),
            hold_sum: 0.0,
            gain: 1.0,
            n: 0,
            enabled: true,
        };
        l.reset();
        l
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }

    pub fn latency_frames(&self) -> usize {
        self.lookahead - 1
    }

    pub fn reset(&mut self) {
        self.delay.clear();
        self.delay.extend(std::iter::repeat_n(0.0, (self.lookahead - 1) * self.channels));
        self.min_q.clear();
        self.hold_ring.clear();
        self.hold_ring.extend(std::iter::repeat_n(1.0, self.lookahead));
        self.hold_sum = self.lookahead as f64;
        self.gain = 1.0;
        self.n = 0;
    }

    /// Current gain reduction in dB (≤ 0), for a meter in the UI.
    pub fn reduction_db(&self) -> f32 {
        20.0 * self.gain.max(1e-6).log10()
    }

    /// Process interleaved samples in place. Output is delayed by `latency_frames()`.
    pub fn process(&mut self, buf: &mut [f32]) {
        if !self.enabled {
            return;
        }
        let ch = self.channels;
        let la = self.lookahead as u64;
        for frame in buf.chunks_exact_mut(ch) {
            let peak = frame.iter().fold(0f32, |m, s| m.max(s.abs()));
            let target = if peak > self.ceiling { self.ceiling / peak } else { 1.0 };

            // Sliding minimum of targets over the last `lookahead` frames.
            while matches!(self.min_q.back(), Some(&(_, t)) if t >= target) {
                self.min_q.pop_back();
            }
            self.min_q.push_back((self.n, target));
            while matches!(self.min_q.front(), Some(&(i, _)) if i + la <= self.n) {
                self.min_q.pop_front();
            }
            let hold = self.min_q.front().map(|&(_, t)| t).unwrap_or(1.0);

            // Moving average of the hold curve.
            self.hold_sum += hold as f64 - self.hold_ring.pop_front().unwrap_or(1.0) as f64;
            self.hold_ring.push_back(hold);
            let smooth = (self.hold_sum / la as f64) as f32;

            self.gain = if smooth < self.gain { smooth } else { self.gain + (smooth - self.gain) * self.release_coeff };

            for s in frame.iter_mut() {
                self.delay.push_back(*s);
                let out = self.delay.pop_front().unwrap_or(0.0);
                *s = out * self.gain;
            }
            self.n += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_exceeds_ceiling() {
        let mut lim = Limiter::new(44_100, 2, -1.0);
        let ceiling = 10f32.powf(-1.0 / 20.0);
        let mut buf: Vec<f32> = (0..44_100 * 2)
            .map(|i| {
                let t = (i / 2) as f32 / 44_100.0;
                let burst = if (t * 4.0).fract() < 0.1 { 3.0 } else { 0.5 };
                (t * 2.0 * std::f32::consts::PI * 440.0).sin() * burst
            })
            .collect();
        lim.process(&mut buf);
        let max = buf.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(max <= ceiling + 1e-4, "max {max} > {ceiling}");
    }

    #[test]
    fn quiet_signal_passes_unchanged_after_latency() {
        let mut lim = Limiter::new(48_000, 1, -1.0);
        let input: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let mut buf = input.clone();
        lim.process(&mut buf);
        let lat = lim.latency_frames();
        for i in 0..input.len() - lat {
            assert!((buf[i + lat] - input[i]).abs() < 1e-6);
        }
    }
}
