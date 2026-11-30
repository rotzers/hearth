//! Channel layout conversion and the balance / mono controls.

/// Convert interleaved audio between channel counts, appending to `out`.
///
/// Mono is copied to every output channel. Multichannel input is folded down to stereo with
/// ITU-R BS.775 coefficients, assuming the WAV/FLAC order FL FR FC LFE BL BR (SL SR).
pub fn convert(input: &[f32], in_ch: usize, out: &mut Vec<f32>, out_ch: usize) {
    if in_ch == out_ch {
        out.extend_from_slice(input);
        return;
    }
    let frames = input.len() / in_ch;
    out.reserve(frames * out_ch);
    for f in input.chunks_exact(in_ch) {
        match (in_ch, out_ch) {
            (1, n) => out.extend(std::iter::repeat_n(f[0], n)),
            (_, 1) => out.push(f.iter().sum::<f32>() / in_ch as f32),
            (_, 2) => {
                let (l, r) = downmix_stereo(f);
                out.push(l);
                out.push(r);
            }
            (_, n) => {
                // Up- or cross-mixing between unusual layouts: keep shared channels, zero the rest.
                for c in 0..n {
                    out.push(if c < in_ch { f[c] } else { 0.0 });
                }
            }
        }
    }
}

fn downmix_stereo(f: &[f32]) -> (f32, f32) {
    const C: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let g = |i: usize| f.get(i).copied().unwrap_or(0.0);
    let (l, r) = match f.len() {
        2 => (g(0), g(1)),
        3 => (g(0) + C * g(2), g(1) + C * g(2)),
        4 => (g(0) + C * g(2), g(1) + C * g(3)),
        // 5.0 / 5.1 / 7.1: FL FR FC [LFE] surrounds…; LFE is dropped as is customary.
        n => {
            let (sl, sr) = if n == 5 { (g(3), g(4)) } else { (g(4), g(5)) };
            let (bl, br) = if n >= 8 { (g(6), g(7)) } else { (0.0, 0.0) };
            (g(0) + C * g(2) + C * sl + C * bl, g(1) + C * g(2) + C * sr + C * br)
        }
    };
    // Mild normalisation keeps typical mixes near their original level; the rare in-phase
    // full-scale peak across all channels is caught by the output limiter.
    let norm = match f.len() {
        2 => 1.0,
        3 | 4 => 0.85,
        _ => C,
    };
    (l * norm, r * norm)
}

/// Stereo balance (−1 = left only, +1 = right only) and optional mono fold, in place.
pub fn apply_balance_mono(buf: &mut [f32], channels: usize, balance: f32, mono: bool) {
    if channels != 2 || (balance == 0.0 && !mono) {
        return;
    }
    let b = balance.clamp(-1.0, 1.0);
    let (gl, gr) = if b > 0.0 { (1.0 - b, 1.0) } else { (1.0, 1.0 + b) };
    for f in buf.chunks_exact_mut(2) {
        if mono {
            let m = 0.5 * (f[0] + f[1]);
            f[0] = m;
            f[1] = m;
        }
        f[0] *= gl;
        f[1] *= gr;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_to_stereo_duplicates() {
        let mut out = Vec::new();
        convert(&[0.1, 0.2], 1, &mut out, 2);
        assert_eq!(out, vec![0.1, 0.1, 0.2, 0.2]);
    }

    #[test]
    fn surround_downmix_does_not_clip_centre() {
        let mut out = Vec::new();
        convert(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0], 6, &mut out, 2);
        assert!(out[0] <= 1.0 && out[0] > 0.45, "centre {}", out[0]);
        assert_eq!(out[0], out[1]);
    }

    #[test]
    fn balance_and_mono() {
        let mut b = vec![1.0, 0.0];
        apply_balance_mono(&mut b, 2, 0.0, true);
        assert_eq!(b, vec![0.5, 0.5]);
        let mut b = vec![1.0, 1.0];
        apply_balance_mono(&mut b, 2, 0.5, false);
        assert_eq!(b, vec![0.5, 1.0]);
    }
}
