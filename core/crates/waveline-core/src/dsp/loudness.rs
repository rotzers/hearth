//! On-device loudness scanning (EBU R128) to compute ReplayGain 2.0 values for untagged files.

use std::path::Path;

use ebur128::{EbuR128, Mode};

use super::gain::ReplayGainInfo;
use crate::decode::Decoder;
use crate::error::{Error, Result};

/// ReplayGain 2.0 reference loudness.
pub const REFERENCE_LUFS: f64 = -18.0;

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct TrackLoudness {
    pub integrated_lufs: f64,
    pub true_peak: f64,
    pub gain_db: f64,
}

/// Measure one file. Returns the meter too, for album computation.
pub fn scan_file(path: &Path) -> Result<(TrackLoudness, EbuR128)> {
    let mut dec = Decoder::open(path)?;
    let fmt = dec.format();
    let mut meter = EbuR128::new(fmt.channels as u32, fmt.sample_rate, Mode::I | Mode::TRUE_PEAK)
        .map_err(|e| Error::Other(format!("loudness meter: {e:?}")))?;
    let mut buf = vec![0f32; 8192 * fmt.channels as usize];
    loop {
        let n = dec.read(&mut buf)?;
        if n == 0 {
            break;
        }
        meter.add_frames_f32(&buf[..n]).map_err(|e| Error::Other(format!("loudness: {e:?}")))?;
    }
    let lufs = meter.loudness_global().map_err(|e| Error::Other(format!("loudness: {e:?}")))?;
    let mut peak: f64 = 0.0;
    for c in 0..fmt.channels as u32 {
        peak = peak.max(meter.true_peak(c).unwrap_or(0.0));
    }
    let lufs = if lufs.is_finite() { lufs } else { -70.0 };
    Ok((TrackLoudness { integrated_lufs: lufs, true_peak: peak, gain_db: REFERENCE_LUFS - lufs }, meter))
}

/// Scan an album: per-track values plus album gain/peak.
pub fn scan_album(paths: &[&Path]) -> Result<Vec<ReplayGainInfo>> {
    let mut tracks = Vec::new();
    let mut meters = Vec::new();
    for p in paths {
        let (t, m) = scan_file(p)?;
        tracks.push(t);
        meters.push(m);
    }
    let album_lufs = EbuR128::loudness_global_multiple(meters.iter())
        .map_err(|e| Error::Other(format!("album loudness: {e:?}")))?;
    let album_gain = (REFERENCE_LUFS - album_lufs) as f32;
    let album_peak = tracks.iter().map(|t| t.true_peak).fold(0.0, f64::max) as f32;
    Ok(tracks
        .iter()
        .map(|t| ReplayGainInfo {
            track_gain_db: Some(t.gain_db as f32),
            track_peak: Some(t.true_peak as f32),
            album_gain_db: Some(album_gain),
            album_peak: Some(album_peak),
        })
        .collect())
}
