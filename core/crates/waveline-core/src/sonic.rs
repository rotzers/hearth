//! Sonic analysis: what a track sounds like, measured from the audio rather than its tags.
//!
//! From up to the first 150 s of a track (downmixed, resampled to 22.05 kHz) it measures:
//!
//! * **Tempo** — onset strength from mel-band spectral flux, autocorrelated; candidate tempos
//!   between 60 and 200 BPM are scored on four beat multiples (sub-frame precision) with a mild
//!   preference for ~120 BPM, the usual way to settle half/double-tempo ambiguity.
//! * **Key** — the average chroma (energy per pitch class) correlated with the Krumhansl–Kessler
//!   major/minor profiles, all 24 rotations.
//! * **Energy, brightness, dynamics, onset rate** — loudness, spectral centroid, loudness spread
//!   and events per second.
//! * **Timbre** — mean and spread of 12 MFCCs.
//!
//! These form a short vector used to find similar tracks (radio, "more like this") and smart
//! playlist rules (BPM, key, energy). Separately, a compact **fingerprint** of the first 30 s
//! (Haitsma–Kalker style: one bit per band per step, the sign of the change in band-energy
//! differences) recognises the same recording in different files and formats.

use std::path::Path;

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::decode::Decoder;
use crate::dsp::resample::StreamResampler;
use crate::error::Result;

/// Bumped when the measurements change, so old results are re-analysed.
pub const VERSION: i32 = 1;
pub const RATE: u32 = 22_050;
const FRAME: usize = 2048;
const HOP: usize = 512;
const MAX_SECS: f64 = 150.0;
const FPS: f64 = RATE as f64 / HOP as f64;

const MELS: usize = 40;
const MFCCS: usize = 13;

/// Fingerprint: 33 log-spaced bands over 300–3000 Hz give 32 bits per step; steps are four
/// frames (~93 ms) of summed energy, which keeps it stable against small offsets between
/// encodes.
const FP_BANDS: usize = 33;
const FP_GROUP: usize = 4;
const FP_SECS: f64 = 30.0;

/// Length of [`SonicFeatures::vector`].
pub const VECTOR_LEN: usize = 6 + 2 * (MFCCS - 1);

#[derive(Debug, Clone, PartialEq)]
pub struct SonicFeatures {
    /// 0 when there is no steady beat (ambient, speech, a held chord).
    pub bpm: f32,
    /// Peak-to-average of the tempo score; below ~1.3 there is no clear beat.
    pub bpm_confidence: f32,
    /// 0–11 major (C, C♯, …, B), 12–23 minor (Cm, …, Bm).
    pub key: u8,
    /// Margin between the best and second-best key correlation (0–2).
    pub key_confidence: f32,
    /// 0 (quiet, sparse) … 1 (loud, busy).
    pub energy: f32,
    /// Average spectral centroid, Hz.
    pub brightness_hz: f32,
    /// Spread between loud and quiet passages, dB.
    pub dynamics_db: f32,
    /// Note onsets per second.
    pub onset_rate: f32,
    /// Raw (unnormalised) similarity vector, [`VECTOR_LEN`] values.
    pub vector: Vec<f32>,
    pub fingerprint: Vec<u32>,
}

const NOTE_NAMES: [&str; 12] = ["C", "C♯", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B"];

/// "C major", "F♯ minor".
pub fn key_name(key: u8) -> String {
    let k = key as usize % 24;
    format!("{} {}", NOTE_NAMES[k % 12], if k < 12 { "major" } else { "minor" })
}

/// Camelot wheel code used by DJs for harmonic mixing ("8B" = C major, "8A" = A minor).
pub fn camelot(key: u8) -> String {
    let k = key as usize % 24;
    let pc = k % 12;
    if k < 12 {
        // C major = 8B; each fifth up adds one.
        let n = (pc * 7 + 7) % 12 + 1;
        format!("{n}B")
    } else {
        // A minor = 8A.
        let n = ((pc + 3) % 12 * 7 + 7) % 12 + 1;
        format!("{n}A")
    }
}

/// Parse "C major", "C", "Cm", "C minor", "F#m", "F♯ minor", "Bb", "B♭m", Camelot "8A"/"8B", or
/// a number 0–23.
pub fn parse_key(s: &str) -> Option<u8> {
    let t = s.trim();
    if let Ok(n) = t.parse::<u8>() {
        return (n < 24).then_some(n);
    }
    // Camelot.
    let up = t.to_uppercase();
    if let Some(num) = up.strip_suffix('A').or_else(|| up.strip_suffix('B')) {
        if let Ok(n) = num.parse::<usize>() {
            if (1..=12).contains(&n) {
                // n = (pc*7 + 7) % 12 + 1  →  pc = (n - 8) * 7 mod 12 (7 is its own inverse mod 12).
                let pc = ((n as i64 - 8) * 7).rem_euclid(12) as usize;
                return Some(if up.ends_with('B') { pc as u8 } else { 12 + ((pc + 9) % 12) as u8 });
            }
        }
    }
    let mut chars = t.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    let base = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let (shift, rest) = if let Some(r) = rest.strip_prefix('#').or_else(|| rest.strip_prefix('♯')) {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b').or_else(|| rest.strip_prefix('♭')) {
        (11, r)
    } else {
        (0, rest.as_str())
    };
    let rest = rest.trim().to_lowercase();
    let minor = match rest.as_str() {
        "" | "maj" | "major" | "dur" => false,
        "m" | "min" | "minor" | "moll" => true,
        _ => return None,
    };
    let pc = (base + shift) % 12;
    Some(if minor { 12 + pc as u8 } else { pc as u8 })
}

/// Keys that mix smoothly with `key`: itself, its relative major/minor, and a fifth either side.
pub fn compatible_keys(key: u8) -> [u8; 4] {
    let k = key % 24;
    let pc = k % 12;
    if k < 12 {
        [k, 12 + (pc + 9) % 12, (pc + 7) % 12, (pc + 5) % 12]
    } else {
        [k, (pc + 3) % 12, 12 + (pc + 7) % 12, 12 + (pc + 5) % 12]
    }
}

/// Decode, downmix and analyse a file.
pub fn analyze(path: &Path) -> Result<SonicFeatures> {
    let mut dec = Decoder::open(path)?;
    let fmt = dec.format();
    let ch = fmt.channels.max(1) as usize;
    let max_frames = (MAX_SECS * fmt.sample_rate as f64) as usize;
    let mut rs = StreamResampler::new(fmt.sample_rate, RATE, 1);
    let mut buf = vec![0f32; 4096 * ch];
    let mut chunk = Vec::with_capacity(4096);
    let mut mono = Vec::with_capacity((MAX_SECS * RATE as f64) as usize);
    let mut read = 0usize;
    while read < max_frames {
        let n = dec.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let frames = (n / ch).min(max_frames - read);
        chunk.clear();
        chunk.extend((0..frames).map(|i| buf[i * ch..(i + 1) * ch].iter().sum::<f32>() / ch as f32));
        rs.process(&chunk, &mut mono);
        read += frames;
    }
    rs.finish(&mut mono);
    Ok(analyze_samples(&mono))
}

fn hz_to_mel(f: f64) -> f64 {
    2595.0 * (1.0 + f / 700.0).log10()
}

fn mel_to_hz(m: f64) -> f64 {
    700.0 * (10f64.powf(m / 2595.0) - 1.0)
}

/// Triangular filters, each a list of (bin, weight).
fn mel_filters(n_bins: usize) -> Vec<Vec<(usize, f32)>> {
    let (lo, hi) = (hz_to_mel(30.0), hz_to_mel(8000.0));
    let edges: Vec<f64> = (0..MELS + 2).map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (MELS + 1) as f64)).collect();
    let bin_hz = RATE as f64 / FRAME as f64;
    (0..MELS)
        .map(|m| {
            let (a, b, c) = (edges[m], edges[m + 1], edges[m + 2]);
            (0..n_bins)
                .filter_map(|k| {
                    let f = k as f64 * bin_hz;
                    let w = if f > a && f <= b {
                        (f - a) / (b - a)
                    } else if f > b && f < c {
                        (c - f) / (c - b)
                    } else {
                        0.0
                    };
                    (w > 0.0).then_some((k, w as f32))
                })
                .collect()
        })
        .collect()
}

/// Bin ranges of the fingerprint bands.
fn fp_bands() -> Vec<(usize, usize)> {
    let bin_hz = RATE as f64 / FRAME as f64;
    let (lo, hi) = (300f64.ln(), 3000f64.ln());
    (0..FP_BANDS)
        .map(|b| {
            let f0 = (lo + (hi - lo) * b as f64 / FP_BANDS as f64).exp();
            let f1 = (lo + (hi - lo) * (b + 1) as f64 / FP_BANDS as f64).exp();
            let k0 = (f0 / bin_hz).round() as usize;
            let k1 = ((f1 / bin_hz).round() as usize).max(k0 + 1);
            (k0, k1)
        })
        .collect()
}

/// Analyse mono samples at [`RATE`].
pub fn analyze_samples(x: &[f32]) -> SonicFeatures {
    let n_bins = FRAME / 2 + 1;
    let window: Vec<f32> =
        (0..FRAME).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FRAME as f32).cos()).collect();
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FRAME);
    let mut spec = vec![Complex::new(0.0, 0.0); FRAME];
    let mut mag = vec![0f32; n_bins];

    let mels = mel_filters(n_bins);
    let bands = fp_bands();
    let bin_hz = RATE as f32 / FRAME as f32;
    // Pitch class of each bin between 55 Hz and 5 kHz (others ignored).
    let pitch_class: Vec<Option<usize>> = (0..n_bins)
        .map(|k| {
            let f = k as f32 * bin_hz;
            (55.0..5000.0).contains(&f).then(|| {
                let midi = 69.0 + 12.0 * (f / 440.0).log2();
                (midi.round() as i64).rem_euclid(12) as usize
            })
        })
        .collect();

    let n_frames = if x.len() >= FRAME { 1 + (x.len() - FRAME) / HOP } else { 0 };
    let mut mel_frames: Vec<[f32; MELS]> = Vec::with_capacity(n_frames);
    let mut loud_db = Vec::with_capacity(n_frames);
    let mut chroma = [0f64; 12];
    let mut centroid_sum = 0f64;
    let mut centroid_w = 0f64;
    let mut mfcc_sum = [0f64; MFCCS];
    let mut mfcc_sq = [0f64; MFCCS];
    let mut mfcc_n = 0usize;
    let mut fp_energy: Vec<[f32; FP_BANDS]> = Vec::new();
    let fp_frames = (FP_SECS * FPS) as usize;

    for f in 0..n_frames {
        let seg = &x[f * HOP..f * HOP + FRAME];
        let rms = (seg.iter().map(|v| v * v).sum::<f32>() / FRAME as f32).sqrt();
        let db = 20.0 * rms.max(1e-6).log10();
        loud_db.push(db);
        for (i, s) in seg.iter().enumerate() {
            spec[i] = Complex::new(s * window[i], 0.0);
        }
        fft.process(&mut spec);
        for k in 0..n_bins {
            mag[k] = spec[k].norm();
        }

        // Mel energies (log) → onset flux and MFCCs.
        let mut mel = [0f32; MELS];
        for (m, filt) in mels.iter().enumerate() {
            let e: f32 = filt.iter().map(|&(k, w)| mag[k] * mag[k] * w).sum();
            mel[m] = (e + 1e-10).log10() * 10.0;
        }
        mel_frames.push(mel);

        // Ignore near-silent frames for the spectral averages.
        if db > -60.0 {
            for c in 0..MFCCS {
                let v: f64 = mel
                    .iter()
                    .enumerate()
                    .map(|(m, e)| *e as f64 * (std::f64::consts::PI * c as f64 * (m as f64 + 0.5) / MELS as f64).cos())
                    .sum::<f64>()
                    * (2.0 / MELS as f64);
                mfcc_sum[c] += v;
                mfcc_sq[c] += v * v;
            }
            mfcc_n += 1;
            let total: f32 = mag.iter().sum();
            if total > 0.0 {
                let c: f32 = mag.iter().enumerate().map(|(k, m)| k as f32 * bin_hz * m).sum::<f32>() / total;
                centroid_sum += (c * total) as f64;
                centroid_w += total as f64;
            }
            for (k, pc) in pitch_class.iter().enumerate() {
                if let Some(pc) = pc {
                    chroma[*pc] += (mag[k] * mag[k]) as f64;
                }
            }
        }

        if f < fp_frames {
            let mut e = [0f32; FP_BANDS];
            for (b, &(k0, k1)) in bands.iter().enumerate() {
                e[b] = mag[k0..k1.min(n_bins)].iter().map(|m| m * m).sum();
            }
            fp_energy.push(e);
        }
    }

    // Onset strength: rise in band level, measured against a floor 50 dB under the track's
    // loudest band, so a quiet sound after silence counts for less than a loud one.
    let floor = mel_frames.iter().flat_map(|m| m.iter()).fold(f32::MIN, |a, &b| a.max(b)) - 50.0;
    let onset: Vec<f32> = (0..mel_frames.len())
        .map(|t| {
            if t == 0 {
                return 0.0;
            }
            mel_frames[t]
                .iter()
                .zip(mel_frames[t - 1].iter())
                .map(|(a, b)| (a.max(floor) - b.max(floor)).max(0.0))
                .sum::<f32>()
        })
        .collect();
    let onsets = count_onsets(&onset);
    let secs = n_frames.max(1) as f64 / FPS;
    // A beat needs onsets to count: at least one every four seconds.
    let (bpm, bpm_confidence) = if onsets as f64 >= secs / 4.0 { tempo(&onset) } else { (0.0, 0.0) };
    let (key, key_confidence) = estimate_key(&chroma);

    let mut sorted = loud_db.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let pct = |p: f64| -> f32 {
        if sorted.is_empty() {
            -100.0
        } else {
            sorted[((sorted.len() - 1) as f64 * p) as usize]
        }
    };
    // Mean power, so sparse but loud material (drums with gaps) still counts as loud.
    let power = loud_db.iter().map(|d| 10f64.powf(*d as f64 / 10.0)).sum::<f64>() / loud_db.len().max(1) as f64;
    let loudness = (10.0 * power.max(1e-10).log10()) as f32;
    let dynamics_db = (pct(0.95) - pct(0.10)).max(0.0);
    let onset_rate = onsets as f32 / secs as f32;
    let energy =
        (((loudness + 35.0) / 25.0).clamp(0.0, 1.0) * 0.6 + (onset_rate / 6.0).clamp(0.0, 1.0) * 0.4).clamp(0.0, 1.0);
    let brightness_hz = if centroid_w > 0.0 { (centroid_sum / centroid_w) as f32 } else { 0.0 };

    let n = mfcc_n.max(1) as f64;
    let mut vector = Vec::with_capacity(VECTOR_LEN);
    // Beatless tracks sit at the slow end of the tempo axis.
    vector.push(bpm.max(50.0).log2());
    vector.push(energy);
    vector.push(brightness_hz.max(1.0).log2());
    vector.push(dynamics_db);
    vector.push(onset_rate);
    vector.push(if key < 12 { 1.0 } else { 0.0 });
    vector.extend(mfcc_sum[1..].iter().map(|s| (s / n) as f32));
    vector.extend(mfcc_sum[1..].iter().zip(&mfcc_sq[1..]).map(|(s, sq)| {
        let mean = s / n;
        ((sq / n - mean * mean).max(0.0)).sqrt() as f32
    }));

    SonicFeatures {
        bpm,
        bpm_confidence,
        key,
        key_confidence,
        energy,
        brightness_hz,
        dynamics_db,
        onset_rate,
        vector,
        fingerprint: fingerprint(&fp_energy),
    }
}

/// Peaks of the onset envelope that stand out from their surroundings.
fn count_onsets(onset: &[f32]) -> usize {
    let w = (FPS * 0.1) as usize; // 100 ms neighbourhood
    let mean = onset.iter().sum::<f32>() / onset.len().max(1) as f32;
    (0..onset.len())
        .filter(|&i| {
            let lo = i.saturating_sub(w);
            let hi = (i + w + 1).min(onset.len());
            let local = &onset[lo..hi];
            let is_max = local.iter().all(|&v| v <= onset[i]);
            let avg = local.iter().sum::<f32>() / local.len() as f32;
            // 20 dB summed over the bands: a real attack, not noise in a quiet passage.
            is_max && onset[i] > 20.0 && onset[i] > mean * 1.5 && onset[i] > avg * 1.3
        })
        .count()
}

/// Tempo (BPM) and confidence from the onset envelope.
fn tempo(onset: &[f32]) -> (f32, f32) {
    if onset.len() < (FPS * 4.0) as usize {
        return (0.0, 0.0);
    }
    // Remove the local mean (~0.5 s) and keep positive bumps.
    let w = (FPS * 0.25) as usize;
    let mut prefix = vec![0f64; onset.len() + 1];
    for (i, v) in onset.iter().enumerate() {
        prefix[i + 1] = prefix[i] + *v as f64;
    }
    let env: Vec<f32> = (0..onset.len())
        .map(|i| {
            let lo = i.saturating_sub(w);
            let hi = (i + w + 1).min(onset.len());
            let local = ((prefix[hi] - prefix[lo]) / (hi - lo) as f64) as f32;
            (onset[i] - local).max(0.0)
        })
        .collect();

    // Autocorrelation up to four beats at 60 BPM (one beat = one second).
    let max_lag = (FPS * 4.0).ceil() as usize + 2;
    let max_lag = max_lag.min(env.len() - 1);
    let acf: Vec<f64> = (0..=max_lag)
        .map(|lag| env[lag..].iter().zip(env.iter()).map(|(a, b)| (*a as f64) * (*b as f64)).sum::<f64>())
        .collect();
    let at = |lag: f64| -> f64 {
        let i = lag.floor() as usize;
        if i + 1 >= acf.len() {
            return 0.0;
        }
        let t = lag - i as f64;
        acf[i] * (1.0 - t) + acf[i + 1] * t
    };

    let mut best = (0.0f64, 0.0f64);
    let mut total = 0.0;
    let mut count = 0.0;
    let mut bpm = 60.0;
    let mut scores = Vec::new();
    while bpm <= 200.0 {
        let lag = 60.0 * FPS / bpm;
        let raw: f64 = (1..=4).map(|k| at(lag * k as f64)).sum();
        // Log-normal preference centred on 120 BPM, about an octave wide.
        let prior = (-0.5 * ((bpm / 120.0).log2() / 0.9).powi(2)).exp();
        let s = raw * prior;
        scores.push((bpm, s));
        total += s;
        count += 1.0;
        if s > best.1 {
            best = (bpm, s);
        }
        bpm += 0.1;
    }
    if best.1 <= 0.0 {
        return (0.0, 0.0);
    }
    let mean = total / count;
    // Parabolic refinement around the peak.
    let i = scores.iter().position(|&(b, _)| b == best.0).unwrap_or(0);
    let mut refined = best.0;
    if i > 0 && i + 1 < scores.len() {
        let (a, b, c) = (scores[i - 1].1, scores[i].1, scores[i + 1].1);
        let d = a - 2.0 * b + c;
        if d.abs() > 1e-12 {
            refined += 0.1 * (0.5 * (a - c) / d).clamp(-0.5, 0.5);
        }
    }
    // Octave check: if strong onsets fall on every beat of double the tempo (not just weak
    // off-beat hi-hats), the faster tempo is the one people tap along to (DnB at 174, not 87).
    let peak = |lag: f64| at(lag - 1.0).max(at(lag)).max(at(lag + 1.0));
    let slow_lag = 60.0 * FPS / refined;
    if refined * 2.0 <= 200.0 && peak(slow_lag / 2.0) >= 0.8 * peak(slow_lag) {
        refined *= 2.0;
    }
    (refined as f32, (best.1 / mean.max(1e-12)) as f32)
}

const MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

fn pearson(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let ma = a.iter().sum::<f64>() / 12.0;
    let mb = b.iter().sum::<f64>() / 12.0;
    let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
    for i in 0..12 {
        num += (a[i] - ma) * (b[i] - mb);
        da += (a[i] - ma).powi(2);
        db += (b[i] - mb).powi(2);
    }
    if da <= 0.0 || db <= 0.0 {
        0.0
    } else {
        num / (da * db).sqrt()
    }
}

fn estimate_key(chroma: &[f64; 12]) -> (u8, f32) {
    let total: f64 = chroma.iter().sum();
    if total <= 0.0 {
        return (0, 0.0);
    }
    // Compress so a few loud notes don't dominate.
    let c: [f64; 12] = std::array::from_fn(|i| (chroma[i] / total).sqrt());
    let mut scores: Vec<(u8, f64)> = Vec::with_capacity(24);
    for tonic in 0..12 {
        for (mode, prof) in [(0u8, &MAJOR), (12u8, &MINOR)] {
            let rotated: [f64; 12] = std::array::from_fn(|i| prof[(i + 12 - tonic) % 12]);
            scores.push((mode + tonic as u8, pearson(&c, &rotated)));
        }
    }
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    (scores[0].0, (scores[0].1 - scores[1].1) as f32)
}

fn fingerprint(energy: &[[f32; FP_BANDS]]) -> Vec<u32> {
    // Sum groups of frames, then one bit per band pair per step.
    let steps: Vec<[f32; FP_BANDS]> =
        energy.chunks_exact(FP_GROUP).map(|g| std::array::from_fn(|b| g.iter().map(|e| e[b]).sum::<f32>())).collect();
    let mut out = Vec::with_capacity(steps.len().saturating_sub(1));
    for t in 1..steps.len() {
        let mut word = 0u32;
        for b in 0..FP_BANDS - 1 {
            let now = steps[t][b] - steps[t][b + 1];
            let before = steps[t - 1][b] - steps[t - 1][b + 1];
            if now - before > 0.0 {
                word |= 1 << b;
            }
        }
        out.push(word);
    }
    out
}

/// Bit error rate between two fingerprints at the best alignment within ±3 steps (~0.3 s).
/// The same recording scores below ~0.2; unrelated audio scores ~0.5. Needs 5 s of overlap.
pub fn fingerprint_distance(a: &[u32], b: &[u32]) -> f32 {
    let mut best = 1.0f32;
    for shift in -3i64..=3 {
        let (aa, bb) = if shift >= 0 {
            (&a[(shift as usize).min(a.len())..], b)
        } else {
            (a, &b[((-shift) as usize).min(b.len())..])
        };
        let n = aa.len().min(bb.len());
        if n < 50 {
            continue;
        }
        let bits: u32 = aa[..n].iter().zip(&bb[..n]).map(|(x, y)| (x ^ y).count_ones()).sum();
        best = best.min(bits as f32 / (n * (FP_BANDS - 1)) as f32);
    }
    best
}

/// Serialise to/from the database (little-endian).
pub fn f32s_to_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

pub fn bytes_to_f32s(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

pub fn u32s_to_bytes(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

pub fn bytes_to_u32s(b: &[u8]) -> Vec<u32> {
    b.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clicks(bpm: f64, secs: f64) -> Vec<f32> {
        let n = (secs * RATE as f64) as usize;
        let period = 60.0 / bpm * RATE as f64;
        let mut x = vec![0f32; n];
        let mut beat = 0.0;
        while (beat as usize) < n {
            let start = beat as usize;
            for i in 0..((0.03 * RATE as f64) as usize).min(n - start) {
                // Short decaying noise-ish burst (deterministic).
                let t = i as f32 / RATE as f32;
                let s = ((i as u32).wrapping_mul(2_654_435_761) >> 16) as f32 / 65_536.0 - 0.5;
                x[start + i] += s * (-t * 120.0).exp();
            }
            beat += period;
        }
        x
    }

    fn chords(chords: &[&[f64]], secs_each: f64) -> Vec<f32> {
        let mut x = Vec::new();
        for notes in chords {
            let n = (secs_each * RATE as f64) as usize;
            for i in 0..n {
                let t = i as f64 / RATE as f64;
                let env = (t * 20.0).min(1.0) * ((secs_each - t) * 20.0).min(1.0);
                let s: f64 = notes
                    .iter()
                    .map(|&midi| {
                        let f = 440.0 * 2f64.powf((midi - 69.0) / 12.0);
                        (2.0 * std::f64::consts::PI * f * t).sin() + 0.3 * (4.0 * std::f64::consts::PI * f * t).sin()
                    })
                    .sum();
                x.push((0.15 * env * s) as f32);
            }
        }
        x
    }

    #[test]
    fn finds_tempo_of_click_tracks() {
        for bpm in [90.0, 128.0, 174.0] {
            let f = analyze_samples(&clicks(bpm, 30.0));
            assert!((f.bpm as f64 - bpm).abs() < 1.0, "{bpm}: got {}", f.bpm);
            assert!(f.bpm_confidence > 1.3, "{bpm}: confidence {}", f.bpm_confidence);
        }
    }

    #[test]
    fn quiet_offbeat_hihats_do_not_double_the_tempo() {
        // Kick/snare at 90 BPM with hi-hats on the off-beats, 12 dB quieter and brighter.
        let beats = clicks(90.0, 30.0);
        let mut hats = clicks(90.0, 30.0 + 60.0 / 180.0);
        hats.drain(..(60.0 / 180.0 * RATE as f64) as usize);
        let mut prev = 0.0;
        let hats: Vec<f32> = hats
            .iter()
            .map(|s| {
                let hp = s - prev; // crude high-pass: hats are brighter
                prev = *s;
                hp * 0.25
            })
            .collect();
        let mix: Vec<f32> = beats.iter().zip(hats.iter().chain(std::iter::repeat(&0.0))).map(|(a, b)| a + b).collect();
        let f = analyze_samples(&mix);
        assert!((f.bpm - 90.0).abs() < 1.0, "got {}", f.bpm);
    }

    #[test]
    fn a_held_chord_has_no_tempo() {
        let f = analyze_samples(&chords(&[&[60.0, 64.0, 67.0]], 12.0));
        assert_eq!(f.bpm, 0.0);
    }

    #[test]
    fn finds_major_and_minor_keys() {
        // I–IV–V–I in C major.
        let c = chords(&[&[60.0, 64.0, 67.0], &[65.0, 69.0, 72.0], &[67.0, 71.0, 74.0], &[60.0, 64.0, 67.0]], 2.0);
        let f = analyze_samples(&c);
        assert_eq!(key_name(f.key), "C major", "confidence {}", f.key_confidence);
        // i–iv–V–i in A minor (G♯ in the dominant).
        let a = chords(&[&[57.0, 60.0, 64.0], &[62.0, 65.0, 69.0], &[64.0, 68.0, 71.0], &[57.0, 60.0, 64.0]], 2.0);
        assert_eq!(key_name(analyze_samples(&a).key), "A minor");
        // Same progression a tone up: D major.
        let d = chords(&[&[62.0, 66.0, 69.0], &[67.0, 71.0, 74.0], &[69.0, 73.0, 76.0], &[62.0, 66.0, 69.0]], 2.0);
        assert_eq!(key_name(analyze_samples(&d).key), "D major");
    }

    #[test]
    fn camelot_codes() {
        assert_eq!(camelot(0), "8B"); // C
        assert_eq!(camelot(7), "9B"); // G
        assert_eq!(camelot(12 + 9), "8A"); // Am
        assert_eq!(camelot(12 + 4), "9A"); // Em
        assert_eq!(compatible_keys(0), [0, 21, 7, 5]); // C: Am, G, F
        for k in 0..24u8 {
            assert_eq!(parse_key(&key_name(k)), Some(k), "{}", key_name(k));
            assert_eq!(parse_key(&camelot(k)), Some(k), "{}", camelot(k));
        }
        assert_eq!(parse_key("Am"), Some(21));
        assert_eq!(parse_key("F#m"), Some(18));
        assert_eq!(parse_key("Bb"), Some(10));
        assert_eq!(parse_key("H"), None);
    }

    #[test]
    fn busy_loud_music_has_more_energy_than_a_quiet_drone() {
        let busy = analyze_samples(&clicks(160.0, 20.0).iter().map(|s| s * 3.0).collect::<Vec<_>>());
        let drone: Vec<f32> = (0..RATE as usize * 20)
            .map(|i| 0.01 * (i as f32 * 220.0 * std::f32::consts::TAU / RATE as f32).sin())
            .collect();
        let quiet = analyze_samples(&drone);
        assert!(busy.energy > quiet.energy + 0.3, "{} vs {}", busy.energy, quiet.energy);
        assert_eq!(busy.vector.len(), VECTOR_LEN);
    }

    #[test]
    fn fingerprint_matches_itself_shifted_and_not_other_audio() {
        let mut seed = 1u32;
        let mut noise = |n: usize| -> Vec<f32> {
            (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
                })
                .collect()
        };
        // Noise shaped by a slow random envelope, so there is structure to fingerprint.
        let shaped = |base: Vec<f32>, env: Vec<f32>| -> Vec<f32> {
            base.iter().enumerate().map(|(i, s)| s * env[i / 2205].abs()).collect()
        };
        let n = RATE as usize * 30;
        let a = shaped(noise(n), noise(n / 2205 + 1));
        let b = shaped(noise(n), noise(n / 2205 + 1));
        let fa = analyze_samples(&a).fingerprint;
        // Same audio, 15 ms later and slightly quieter (like a different encode).
        let mut shifted = vec![0f32; 330];
        shifted.extend(a.iter().map(|s| s * 0.8));
        let fs = analyze_samples(&shifted).fingerprint;
        let fb = analyze_samples(&b).fingerprint;
        let same = fingerprint_distance(&fa, &fs);
        let other = fingerprint_distance(&fa, &fb);
        assert!(same < 0.2, "same recording: {same}");
        assert!(other > 0.35, "different audio: {other}");
    }
}
