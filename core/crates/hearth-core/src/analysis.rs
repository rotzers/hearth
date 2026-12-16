//! File analysis: spectral bandwidth (fake-lossless detection) and integrity checks.

use std::path::Path;

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::decode::Decoder;
use crate::error::Result;

const FFT: usize = 8192;
/// Analyse at most this many windows, spread over the file.
const MAX_WINDOWS: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bandwidth {
    /// Content reaches close to the Nyquist frequency: consistent with a true lossless source.
    FullBand,
    /// A sharp cliff well below Nyquist: typical of an MP3/AAC encoder's lowpass, so a
    /// "lossless" file with this was probably made from a lossy one.
    LossyCutoff,
    /// Rolls off early but gradually (old recordings, mellow mixes): no conclusion.
    Inconclusive,
    /// Too quiet to judge.
    Silent,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SpectrumReport {
    /// Highest frequency with real content, Hz.
    pub cutoff_hz: f64,
    pub nyquist_hz: f64,
    /// Level drop across the cutoff (dB over ~1 kHz). Encoder lowpasses are > 30 dB.
    pub cliff_db: f64,
    pub bandwidth: Bandwidth,
    /// True when the file is in a lossless format but looks like a lossy transcode.
    pub suspect_transcode: bool,
}

/// Measure where a file's spectrum ends and how sharply.
pub fn spectrum(path: &Path) -> Result<SpectrumReport> {
    let mut dec = Decoder::open(path)?;
    let fmt = dec.format();
    let ch = fmt.channels as usize;
    let rate = fmt.sample_rate as f64;
    let lossless = dec.info().lossless;

    // Decode everything to mono (cheap for FLAC; bounded memory via windows of interest).
    let total = dec.info().total_frames.unwrap_or(0) as usize;
    let stride = if total > FFT * MAX_WINDOWS { total / MAX_WINDOWS } else { FFT };
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT);
    let window: Vec<f32> =
        (0..FFT).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (FFT - 1) as f32).cos()).collect();
    let mut power = vec![0f64; FFT / 2];
    let mut used = 0usize;

    // Windows don't overlap (stride >= FFT): collect samples whose index falls in the next one.
    let mut buf = vec![0f32; 4096 * ch];
    let mut win: Vec<f32> = Vec::with_capacity(FFT);
    let mut spec = vec![Complex::new(0f32, 0f32); FFT];
    let mut index = 0usize;
    let mut next_start = 0usize;
    loop {
        let n = dec.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for f in buf[..n].chunks_exact(ch) {
            if index >= next_start {
                win.push(f.iter().sum::<f32>() / ch as f32);
                if win.len() == FFT {
                    let energy: f32 = win.iter().map(|x| x * x).sum::<f32>() / FFT as f32;
                    if energy > 1e-7 {
                        for (i, c) in spec.iter_mut().enumerate() {
                            *c = Complex::new(win[i] * window[i], 0.0);
                        }
                        fft.process(&mut spec);
                        for (p, c) in power.iter_mut().zip(&spec[..FFT / 2]) {
                            *p += c.norm_sqr() as f64;
                        }
                        used += 1;
                    }
                    win.clear();
                    next_start += stride;
                }
            }
            index += 1;
        }
    }

    let nyquist = rate / 2.0;
    if used == 0 {
        return Ok(SpectrumReport {
            cutoff_hz: 0.0,
            nyquist_hz: nyquist,
            cliff_db: 0.0,
            bandwidth: Bandwidth::Silent,
            suspect_transcode: false,
        });
    }
    // Average into 100 Hz bands, in dB.
    let bin_hz = rate / FFT as f64;
    let band_hz = 100.0;
    let bands = (nyquist / band_hz) as usize;
    let mut db = vec![-300.0f64; bands];
    for (b, slot) in db.iter_mut().enumerate() {
        let lo = ((b as f64 * band_hz) / bin_hz) as usize;
        let hi = (((b + 1) as f64 * band_hz) / bin_hz).ceil() as usize;
        let hi = hi.min(FFT / 2).max(lo + 1);
        let mean = power[lo..hi].iter().sum::<f64>() / (hi - lo) as f64 / used as f64;
        *slot = 10.0 * mean.max(1e-30).log10();
    }
    // Reference: loudest band between 200 Hz and 4 kHz. Content = within 70 dB of it.
    let reference = db[2..40.min(bands)].iter().cloned().fold(f64::MIN, f64::max);
    let threshold = reference - 70.0;
    let top = (0..bands).rev().find(|&b| db[b] > threshold).unwrap_or(0);
    let cutoff_hz = (top + 1) as f64 * band_hz;
    // Cliff: average level 1 kHz below the cutoff vs 1 kHz above it.
    let below = avg(&db[top.saturating_sub(12)..top.saturating_sub(2)]);
    let above = avg(&db[(top + 3).min(bands)..(top + 13).min(bands)]);
    let cliff_db = if top + 3 >= bands { 0.0 } else { below - above };

    let bandwidth = if cutoff_hz >= nyquist.min(22_050.0) * 0.92 {
        Bandwidth::FullBand
    } else if cliff_db >= 30.0 && cutoff_hz < 20_500.0 {
        Bandwidth::LossyCutoff
    } else {
        Bandwidth::Inconclusive
    };
    Ok(SpectrumReport {
        cutoff_hz,
        nyquist_hz: nyquist,
        cliff_db,
        bandwidth,
        suspect_transcode: lossless && bandwidth == Bandwidth::LossyCutoff,
    })
}

fn avg(v: &[f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.iter().sum::<f64>() / v.len() as f64
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct FileCheck {
    pub ok: bool,
    pub bad_packets: u32,
    pub decoded_secs: f64,
    pub expected_secs: Option<f64>,
    pub error: Option<String>,
}

/// Decode a whole file and report corruption: undecodable packets, truncation, open errors.
pub fn verify(path: &Path) -> FileCheck {
    let mut dec = match Decoder::open(path) {
        Ok(d) => d,
        Err(e) => {
            return FileCheck {
                ok: false,
                bad_packets: 0,
                decoded_secs: 0.0,
                expected_secs: None,
                error: Some(e.to_string()),
            }
        }
    };
    let fmt = dec.format();
    let expected_secs = dec.info().duration_secs();
    let mut buf = vec![0f32; 8192 * fmt.channels as usize];
    let mut frames = 0u64;
    let mut error = None;
    loop {
        match dec.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => frames += (n / fmt.channels as usize) as u64,
            Err(e) => {
                error = Some(e.to_string());
                break;
            }
        }
    }
    let decoded_secs = frames as f64 / fmt.sample_rate as f64;
    // Lossless formats state their exact length; lossy ones (VBR MP3 without a header) may not.
    let tolerance = if dec.info().lossless { 0.01 } else { 0.5 };
    let truncated = expected_secs.map(|e| decoded_secs < e - tolerance).unwrap_or(false);
    let bad_packets = dec.bad_packets();
    if truncated && error.is_none() {
        error = Some(format!("missing audio: decoded {decoded_secs:.2} s of {:.2} s", expected_secs.unwrap_or(0.0)));
    }
    FileCheck { ok: bad_packets == 0 && error.is_none(), bad_packets, decoded_secs, expected_secs, error }
}
