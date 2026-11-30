//! ReplayGain / R128 volume normalisation.

/// How track loudness is normalised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayGainMode {
    Off,
    Track,
    Album,
    /// Album gain while an album plays in order, track gain otherwise (shuffle, playlists).
    #[default]
    Smart,
}

/// Loudness values for one track, from tags or an on-device scan.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ReplayGainInfo {
    pub track_gain_db: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub album_peak: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReplayGainSettings {
    pub mode: ReplayGainMode,
    /// Extra gain applied to tagged files, dB.
    pub preamp_db: f32,
    /// Gain for files with no ReplayGain data, dB.
    pub untagged_db: f32,
    /// Reduce gain so the tagged peak cannot exceed full scale.
    pub prevent_clipping: bool,
}

impl Default for ReplayGainSettings {
    fn default() -> Self {
        Self { mode: ReplayGainMode::Smart, preamp_db: 0.0, untagged_db: 0.0, prevent_clipping: true }
    }
}

/// Linear gain for a track. `album_context` is true when the track plays as part of its album
/// in order (used by `Smart`).
pub fn track_gain(info: &ReplayGainInfo, settings: &ReplayGainSettings, album_context: bool) -> f32 {
    let use_album = match settings.mode {
        ReplayGainMode::Off => return 1.0,
        ReplayGainMode::Track => false,
        ReplayGainMode::Album => true,
        ReplayGainMode::Smart => album_context,
    };
    let (gain, peak) = if use_album {
        (info.album_gain_db.or(info.track_gain_db), info.album_peak.or(info.track_peak))
    } else {
        (info.track_gain_db.or(info.album_gain_db), info.track_peak.or(info.album_peak))
    };
    let Some(gain) = gain else {
        return super::db_to_gain(settings.untagged_db as f64) as f32;
    };
    let mut linear = super::db_to_gain((gain + settings.preamp_db) as f64) as f32;
    if settings.prevent_clipping {
        if let Some(peak) = peak.filter(|p| *p > 0.0) {
            linear = linear.min(1.0 / peak);
        }
    }
    linear
}

/// Parse a ReplayGain tag value like "-7.32 dB" or "+1.5".
pub fn parse_gain_tag(value: &str) -> Option<f32> {
    let v = value.trim().trim_end_matches(|c: char| c.is_alphabetic() || c.is_whitespace());
    v.trim_start_matches('+').trim().replace(',', ".").parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> ReplayGainInfo {
        ReplayGainInfo {
            track_gain_db: Some(-6.0),
            track_peak: Some(0.9),
            album_gain_db: Some(-4.0),
            album_peak: Some(0.99),
        }
    }

    #[test]
    fn smart_picks_album_only_in_album_context() {
        let s = ReplayGainSettings::default();
        let t = track_gain(&info(), &s, false);
        let a = track_gain(&info(), &s, true);
        assert!((20.0 * t.log10() + 6.0).abs() < 1e-4);
        assert!((20.0 * a.log10() + 4.0).abs() < 1e-4);
    }

    #[test]
    fn clipping_prevention_caps_gain() {
        let s = ReplayGainSettings { mode: ReplayGainMode::Track, preamp_db: 10.0, ..Default::default() };
        assert!((track_gain(&info(), &s, false) - 1.0 / 0.9).abs() < 1e-5);
    }

    #[test]
    fn parses_tag_values() {
        assert_eq!(parse_gain_tag("-7.32 dB"), Some(-7.32));
        assert_eq!(parse_gain_tag("+1.50 dB"), Some(1.5));
        assert_eq!(parse_gain_tag("bogus"), None);
    }
}
