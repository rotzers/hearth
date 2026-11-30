//! EQ preset import/export and built-in presets.
//!
//! Imports the text format used by Equalizer APO and AutoEQ's `ParametricEQ.txt`:
//!
//! ```text
//! Preamp: -6.2 dB
//! Filter 1: ON PK Fc 105 Hz Gain -2.3 dB Q 0.70
//! Filter 2: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.71
//! ```

use super::biquad::FilterKind;
use super::eq::{EqBand, EqMode, EqSettings};
use crate::error::{Error, Result};

/// Parse Equalizer APO / AutoEQ parametric text.
pub fn parse_apo(name: &str, text: &str) -> Result<EqSettings> {
    let mut preamp = 0.0;
    let mut bands = Vec::new();
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("preamp:") {
            preamp = parse_number(rest.trim().trim_end_matches("db").trim())
                .ok_or_else(|| Error::Preset(format!("line {}: bad preamp", lineno + 1)))?;
            continue;
        }
        if !lower.starts_with("filter") {
            continue; // Other APO commands (Include, Channel, Device...) are ignored.
        }
        let Some((_, spec)) = line.split_once(':') else { continue };
        if let Some(band) = parse_filter(spec)
            .map_err(|e| Error::Preset(format!("line {}: {e}", lineno + 1)))?
        {
            bands.push(band);
        }
    }
    if bands.is_empty() {
        return Err(Error::Preset("no filters found".into()));
    }
    Ok(EqSettings {
        name: name.to_string(),
        mode: EqMode::Parametric,
        enabled: true,
        preamp_db: preamp,
        // Imported presets carry their own preamp; don't stack auto headroom on top.
        auto_preamp: false,
        bands,
    })
}

fn parse_number(s: &str) -> Option<f64> {
    s.trim().replace(',', ".").parse().ok()
}

fn parse_filter(spec: &str) -> std::result::Result<Option<EqBand>, String> {
    let tokens: Vec<&str> = spec.split_whitespace().collect();
    if tokens.is_empty() {
        return Ok(None);
    }
    let enabled = match tokens[0].to_ascii_uppercase().as_str() {
        "ON" => true,
        "OFF" => false,
        other => return Err(format!("expected ON/OFF, got {other}")),
    };
    let type_tok = tokens.get(1).ok_or("missing filter type")?.to_ascii_uppercase();
    let kind = match type_tok.as_str() {
        "PK" | "PEQ" | "MODAL" => FilterKind::Peaking,
        "LS" | "LSC" | "LSQ" => FilterKind::LowShelf,
        "HS" | "HSC" | "HSQ" => FilterKind::HighShelf,
        "LP" | "LPQ" => FilterKind::LowPass,
        "HP" | "HPQ" => FilterKind::HighPass,
        "NO" => FilterKind::Notch,
        "BP" => FilterKind::BandPass,
        "NONE" => return Ok(None),
        other => return Err(format!("unsupported filter type {other}")),
    };
    let mut freq = None;
    let mut gain = 0.0;
    let mut q = None;
    let mut i = 2;
    while i < tokens.len() {
        let key = tokens[i].to_ascii_lowercase();
        let val = tokens.get(i + 1).copied().unwrap_or("");
        match key.as_str() {
            "fc" => {
                let mut f = parse_number(val).ok_or("bad Fc")?;
                if tokens.get(i + 2).map(|u| u.eq_ignore_ascii_case("khz")).unwrap_or(false) {
                    f *= 1000.0;
                }
                freq = Some(f);
                i += 2;
            }
            "gain" => {
                gain = parse_number(val).ok_or("bad Gain")?;
                i += 2;
            }
            "q" => {
                q = Some(parse_number(val).ok_or("bad Q")?);
                i += 2;
            }
            "bw" => {
                // "BW Oct 1.0"
                let octaves = tokens.get(i + 2).and_then(|v| parse_number(v)).ok_or("bad BW")?;
                q = Some(super::eq::q_for_bandwidth(octaves));
                i += 3;
            }
            _ => i += 1,
        }
    }
    let freq = freq.ok_or("missing Fc")?;
    let q = q.unwrap_or(match kind {
        FilterKind::Peaking | FilterKind::Notch | FilterKind::BandPass => 1.0,
        _ => std::f64::consts::FRAC_1_SQRT_2,
    });
    Ok(Some(EqBand { kind, freq, gain_db: gain, q, enabled }))
}

/// Write settings in Equalizer APO format.
pub fn to_apo(settings: &EqSettings) -> String {
    let mut out = format!("Preamp: {:.1} dB\n", settings.preamp_db);
    for (i, b) in settings.bands.iter().enumerate() {
        let t = match b.kind {
            FilterKind::Peaking => "PK",
            FilterKind::LowShelf => "LSC",
            FilterKind::HighShelf => "HSC",
            FilterKind::LowPass => "LPQ",
            FilterKind::HighPass => "HPQ",
            FilterKind::Notch => "NO",
            FilterKind::BandPass => "BP",
        };
        out.push_str(&format!(
            "Filter {}: {} {} Fc {} Hz Gain {:.1} dB Q {:.2}\n",
            i + 1,
            if b.enabled { "ON" } else { "OFF" },
            t,
            b.freq,
            b.gain_db,
            b.q
        ));
    }
    out
}

/// Built-in 10-band presets (dB per band, 31 Hz … 16 kHz).
pub fn builtin() -> Vec<EqSettings> {
    let table: &[(&str, [f64; 10])] = &[
        ("Flat", [0.0; 10]),
        ("Bass boost", [6.0, 5.0, 4.0, 2.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("Bass reducer", [-6.0, -5.0, -4.0, -2.0, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("Treble boost", [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 2.0, 4.0, 5.0, 6.0]),
        ("Vocal", [-2.0, -2.0, -1.0, 1.0, 3.0, 3.5, 3.0, 1.5, 0.0, -1.0]),
        ("Loudness", [5.0, 4.0, 2.0, 0.0, -1.0, 0.0, 0.0, 1.0, 3.0, 4.0]),
        ("Rock", [4.0, 3.0, 2.0, 0.5, -1.0, -0.5, 1.0, 2.5, 3.5, 4.0]),
        ("Pop", [-1.0, 0.0, 1.5, 3.0, 3.5, 2.5, 1.0, 0.0, -0.5, -1.0]),
        ("Jazz", [3.0, 2.0, 1.0, 1.5, -1.0, -1.0, 0.0, 1.0, 2.0, 3.0]),
        ("Classical", [3.0, 2.0, 1.5, 0.5, -0.5, -0.5, 0.0, 1.5, 2.5, 3.0]),
        ("Electronic", [4.5, 4.0, 1.5, 0.0, -1.5, 1.0, 0.5, 1.0, 3.5, 4.5]),
        ("Acoustic", [3.0, 2.5, 2.0, 1.0, 1.0, 1.0, 2.0, 2.5, 2.0, 1.5]),
        ("Spoken word", [-4.0, -3.0, -1.0, 1.0, 3.0, 3.5, 3.0, 1.5, 0.0, -2.0]),
        ("Small speakers", [-6.0, -3.0, 0.0, 2.0, 2.0, 1.0, 1.0, 2.0, 2.0, 1.0]),
    ];
    table
        .iter()
        .map(|(name, gains)| {
            let mut s = EqSettings::graphic(10).with_gains(gains);
            s.name = (*name).to_string();
            s
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTOEQ: &str = "Preamp: -6.4 dB
Filter 1: ON LSC Fc 105 Hz Gain 6.0 dB Q 0.70
Filter 2: ON PK Fc 180 Hz Gain -3.1 dB Q 0.53
Filter 3: ON PK Fc 1,2 kHz Gain 1.5 dB Q 2.0
Filter 4: OFF HSC Fc 10000 Hz Gain -2.0 dB Q 0.70
Filter 5: ON PK Fc 3000 Hz Gain 2.0 dB BW Oct 1.0
";

    #[test]
    fn parses_autoeq_file() {
        let s = parse_apo("HD 650", AUTOEQ).unwrap();
        assert_eq!(s.preamp_db, -6.4);
        assert_eq!(s.bands.len(), 5);
        assert_eq!(s.bands[0].kind, FilterKind::LowShelf);
        assert_eq!(s.bands[2].freq, 1200.0);
        assert!(!s.bands[3].enabled);
        assert!((s.bands[4].q - std::f64::consts::SQRT_2).abs() < 1e-9);
        assert_eq!(s.mode, EqMode::Parametric);
    }

    #[test]
    fn round_trips_through_apo_text() {
        let s = parse_apo("x", AUTOEQ).unwrap();
        let again = parse_apo("x", &to_apo(&s)).unwrap();
        assert_eq!(s.bands.len(), again.bands.len());
        for (a, b) in s.bands.iter().zip(&again.bands) {
            assert_eq!(a.kind, b.kind);
            assert!((a.freq - b.freq).abs() < 1e-9 && (a.gain_db - b.gain_db).abs() < 0.051);
        }
    }

    #[test]
    fn rejects_empty_and_bad_input() {
        assert!(parse_apo("x", "Preamp: -3 dB\n").is_err());
        assert!(parse_apo("x", "Filter 1: ON ZZ Fc 100 Hz\n").is_err());
    }

    #[test]
    fn builtins_are_ten_band() {
        assert!(builtin().iter().all(|p| p.bands.len() == 10));
    }
}
