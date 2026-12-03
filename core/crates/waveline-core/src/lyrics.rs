//! Lyrics: LRC parsing (line-synced and enhanced word-synced), sidecar `.lrc` lookup, and
//! finding the current line for a playback position.

use std::path::Path;

/// One timed word inside an enhanced-LRC line.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LyricWord {
    pub time_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LyricLine {
    pub time_secs: f64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<LyricWord>,
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Lyrics {
    /// Empty when the lyrics are plain (unsynced) text.
    pub lines: Vec<LyricLine>,
    pub plain: Option<String>,
    /// Source: "embedded", "sidecar".
    pub source: String,
}

impl Lyrics {
    pub fn is_synced(&self) -> bool {
        !self.lines.is_empty()
    }

    /// Index of the line being sung at `position_secs`.
    pub fn line_at(&self, position_secs: f64) -> Option<usize> {
        match self.lines.partition_point(|l| l.time_secs <= position_secs) {
            0 => None,
            n => Some(n - 1),
        }
    }
}

fn parse_timestamp(s: &str) -> Option<f64> {
    // mm:ss, mm:ss.xx, mm:ss:xx, hh:mm:ss.xx
    let parts: Vec<&str> = s.split(':').collect();
    let nums: Option<Vec<f64>> = parts.iter().map(|p| p.trim().parse::<f64>().ok()).collect();
    let nums = nums?;
    match nums.as_slice() {
        [m, s] => Some(m * 60.0 + s),
        // mm:ss:xx (centiseconds) vs hh:mm:ss
        [a, b, c] if parts[2].trim().len() == 2 && !parts[2].contains('.') => Some(a * 60.0 + b + c / 100.0),
        [h, m, s] => Some(h * 3600.0 + m * 60.0 + s),
        _ => None,
    }
}

/// Parse LRC text. Text without any timestamps comes back as plain lyrics.
pub fn parse_lrc(text: &str) -> Lyrics {
    let mut offset_ms = 0.0;
    let mut lines = Vec::new();
    let mut plain_lines = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim();
        let mut times = Vec::new();
        while let Some(inner) = rest.strip_prefix('[') {
            let Some(end) = inner.find(']') else { break };
            let tag = &inner[..end];
            if let Some(t) = parse_timestamp(tag) {
                times.push(t);
            } else if let Some(v) = tag.strip_prefix("offset:") {
                offset_ms = v.trim().parse().unwrap_or(0.0);
            }
            rest = inner[end + 1..].trim_start();
        }
        if times.is_empty() {
            if !raw.trim_start().starts_with('[') {
                plain_lines.push(raw.trim_end().to_string());
            }
            continue;
        }
        // Enhanced LRC: <mm:ss.xx>word <mm:ss.xx>word
        let mut words = Vec::new();
        let mut clean = String::new();
        let mut r = rest;
        while let Some(start) = r.find('<') {
            clean.push_str(&r[..start]);
            let Some(end) = r[start..].find('>') else { break };
            let ts = &r[start + 1..start + end];
            r = &r[start + end + 1..];
            let next = r.find('<').unwrap_or(r.len());
            if let Some(t) = parse_timestamp(ts) {
                let w = r[..next].to_string();
                if !w.trim().is_empty() {
                    words.push(LyricWord { time_secs: t, text: w.clone() });
                }
            }
        }
        clean.push_str(r);
        let text = if words.is_empty() {
            clean.trim().to_string()
        } else {
            words.iter().map(|w| w.text.as_str()).collect::<String>().trim().to_string()
        };
        for t in times {
            lines.push(LyricLine { time_secs: t, text: text.clone(), words: words.clone() });
        }
    }
    // LRC offset: positive means lyrics show earlier.
    let shift = offset_ms / 1000.0;
    for l in &mut lines {
        l.time_secs = (l.time_secs - shift).max(0.0);
        for w in &mut l.words {
            w.time_secs = (w.time_secs - shift).max(0.0);
        }
    }
    lines.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
    let plain = if lines.is_empty() {
        let p = plain_lines.join("\n").trim().to_string();
        (!p.is_empty()).then_some(p)
    } else {
        None
    };
    Lyrics { lines, plain, source: String::new() }
}

/// Lyrics for a file: a sidecar `.lrc` next to it wins, then embedded tags.
pub fn for_file(path: &Path) -> Option<Lyrics> {
    let sidecar = path.with_extension("lrc");
    if let Ok(text) = std::fs::read_to_string(&sidecar) {
        let mut l = parse_lrc(&text);
        l.source = "sidecar".into();
        return Some(l);
    }
    let text = crate::library::tags::embedded_lyrics(path)?;
    let mut l = parse_lrc(&text);
    l.source = "embedded".into();
    Some(l)
}

/// `[mm:ss.xx]`, rounded to centiseconds first so 59.999 s becomes 01:00.00, not 00:60.00.
pub fn format_timestamp(secs: f64) -> String {
    let cs = (secs.max(0.0) * 100.0).round() as u64;
    format!("{:02}:{:02}.{:02}", cs / 6000, (cs / 100) % 60, cs % 100)
}

/// Write LRC text from lines (used by the synced-lyrics editor). Word timings are kept as
/// enhanced LRC.
pub fn to_lrc(lines: &[LyricLine]) -> String {
    lines
        .iter()
        .map(|l| {
            let body = if l.words.is_empty() {
                l.text.clone()
            } else {
                l.words.iter().map(|w| format!("<{}>{}", format_timestamp(w.time_secs), w.text)).collect()
            };
            format!("[{}]{}", format_timestamp(l.time_secs), body)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// All timings moved by `secs` (positive = later), clamped at zero. For "lyrics are early/late".
pub fn shifted(lines: &[LyricLine], secs: f64) -> Vec<LyricLine> {
    lines
        .iter()
        .map(|l| LyricLine {
            time_secs: (l.time_secs + secs).max(0.0),
            text: l.text.clone(),
            words: l
                .words
                .iter()
                .map(|w| LyricWord { time_secs: (w.time_secs + secs).max(0.0), text: w.text.clone() })
                .collect(),
        })
        .collect()
}

/// Problems that make synced lyrics look wrong: times going backwards (index of the line) or
/// lines after the end of the track.
pub fn check_timing(lines: &[LyricLine], duration_secs: Option<f64>) -> Vec<String> {
    let mut out = Vec::new();
    for (i, w) in lines.windows(2).enumerate() {
        if w[1].time_secs < w[0].time_secs {
            out.push(format!("line {} starts before line {}", i + 2, i + 1));
        }
    }
    if let (Some(d), Some(last)) = (duration_secs, lines.last()) {
        if last.time_secs > d {
            out.push(format!("last line at {} is after the end of the track", format_timestamp(last.time_secs)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synced_lines_with_repeats_and_offset() {
        let l = parse_lrc("[ar:Someone]\n[offset:500]\n[00:12.00]First\n[00:15.50][01:02.00]Chorus\n[00:20.25]Third");
        assert!(l.is_synced());
        assert_eq!(l.lines.len(), 4);
        assert_eq!(l.lines[0].time_secs, 11.5);
        assert_eq!(l.lines[1].text, "Chorus");
        assert_eq!(l.lines[3].time_secs, 61.5);
        assert_eq!(l.line_at(16.0), Some(1));
        assert_eq!(l.line_at(1.0), None);
    }

    #[test]
    fn parses_enhanced_words() {
        let l = parse_lrc("[00:01.00]<00:01.00>Hello <00:01.50>world");
        assert_eq!(l.lines[0].words.len(), 2);
        assert_eq!(l.lines[0].text, "Hello world");
        assert_eq!(l.lines[0].words[1].time_secs, 1.5);
    }

    #[test]
    fn plain_text_is_unsynced() {
        let l = parse_lrc("Just words\nno timing");
        assert!(!l.is_synced());
        assert_eq!(l.plain.as_deref(), Some("Just words\nno timing"));
    }

    #[test]
    fn timestamps_round_without_sixty_seconds() {
        assert_eq!(format_timestamp(59.999), "01:00.00");
        assert_eq!(format_timestamp(61.234), "01:01.23");
        assert_eq!(format_timestamp(6000.0), "100:00.00");
        assert_eq!(parse_lrc(&format!("[{}]x", format_timestamp(6000.0))).lines[0].time_secs, 6000.0);
    }

    #[test]
    fn enhanced_words_round_trip_and_shift() {
        let l = parse_lrc("[00:01.00]<00:01.00>Hello <00:01.50>world");
        assert_eq!(parse_lrc(&to_lrc(&l.lines)).lines, l.lines);
        let s = shifted(&l.lines, -1.2);
        assert_eq!(s[0].time_secs, 0.0);
        assert!((s[0].words[1].time_secs - 0.3).abs() < 1e-9);
    }

    #[test]
    fn timing_problems_are_reported() {
        let mut l = parse_lrc("[00:01.00]a\n[00:02.00]b").lines;
        l[1].time_secs = 0.5;
        assert_eq!(check_timing(&l, Some(1.0)).len(), 1);
        assert_eq!(check_timing(&parse_lrc("[00:03.00]a").lines, Some(2.0)).len(), 1);
    }

    #[test]
    fn round_trips() {
        let l = parse_lrc("[00:05.10]a\n[01:00.00]b");
        assert_eq!(parse_lrc(&to_lrc(&l.lines)).lines, l.lines);
    }
}
