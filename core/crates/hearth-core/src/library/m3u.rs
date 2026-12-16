//! M3U / M3U8 playlist import and export. Exports use paths relative to the playlist file so
//! playlists keep working on another device with the same folder layout.

use std::path::{Component, Path, PathBuf};

use crate::error::Result;

#[derive(Debug, Clone, PartialEq)]
pub struct M3uEntry {
    pub path: PathBuf,
    pub duration_secs: Option<f64>,
    pub title: Option<String>,
}

/// Parse M3U text. Relative paths resolve against `base_dir`.
pub fn parse(text: &str, base_dir: &Path) -> Vec<M3uEntry> {
    let text = text.trim_start_matches('\u{feff}');
    let mut out = Vec::new();
    let mut pending: (Option<f64>, Option<String>) = (None, None);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            let (dur, title) = info.split_once(',').unwrap_or((info, ""));
            pending = (
                dur.trim().parse().ok().filter(|d: &f64| *d >= 0.0),
                Some(title.trim().to_string()).filter(|t| !t.is_empty()),
            );
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let raw = if let Some(rest) = line.strip_prefix("file://") { percent_decode(rest) } else { line.to_string() };
        if raw.contains("://") {
            pending = (None, None);
            continue; // Streams are out of scope (local files only).
        }
        let normalised = if cfg!(windows) { raw.clone() } else { raw.replace('\\', "/") };
        let p = PathBuf::from(&normalised);
        let is_windows_abs = normalised.len() > 2 && normalised.as_bytes()[1] == b':';
        let path = if p.is_absolute() || is_windows_abs { p } else { normalise(&base_dir.join(p)) };
        out.push(M3uEntry { path, duration_secs: pending.0, title: pending.1.take() });
        pending = (None, None);
    }
    out
}

pub fn read(path: &Path) -> Result<Vec<M3uEntry>> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes.clone()).unwrap_or_else(|_| bytes.iter().map(|&b| b as char).collect());
    Ok(parse(&text, path.parent().unwrap_or(Path::new("."))))
}

/// Write an extended M3U8 file. With `relative`, paths are written relative to the playlist.
pub fn write(path: &Path, entries: &[M3uEntry], relative: bool) -> Result<()> {
    let base = path.parent().unwrap_or(Path::new("."));
    let mut out = String::from("#EXTM3U\n");
    for e in entries {
        if e.duration_secs.is_some() || e.title.is_some() {
            out.push_str(&format!(
                "#EXTINF:{},{}\n",
                e.duration_secs.map(|d| d.round() as i64).unwrap_or(-1),
                e.title.clone().unwrap_or_default()
            ));
        }
        let p = if relative { relative_path(&e.path, base).unwrap_or_else(|| e.path.clone()) } else { e.path.clone() };
        out.push_str(&p.to_string_lossy().replace('\\', "/"));
        out.push('\n');
    }
    std::fs::write(path, out)?;
    Ok(())
}

fn normalise(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `target` relative to `base`, or None when they share no root.
pub fn relative_path(target: &Path, base: &Path) -> Option<PathBuf> {
    let (target, base) = (normalise(target), normalise(base));
    let t: Vec<Component> = target.components().collect();
    let b: Vec<Component> = base.components().collect();
    if t.first() != b.first() {
        return None;
    }
    let common = t.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c.as_os_str());
    }
    Some(out)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extended_and_relative_entries() {
        let text = "\u{feff}#EXTM3U\n#EXTINF:215,Artist - Song\n../Music/a.flac\nhttp://radio/stream\nfile:///home/me/My%20Song.mp3\nC:\\Music\\b.mp3\n";
        let e = parse(text, Path::new("/home/me/Playlists"));
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].path, PathBuf::from("/home/me/Music/a.flac"));
        assert_eq!(e[0].duration_secs, Some(215.0));
        assert_eq!(e[0].title.as_deref(), Some("Artist - Song"));
        assert_eq!(e[1].path, PathBuf::from("/home/me/My Song.mp3"));
    }

    #[test]
    fn relative_paths() {
        assert_eq!(relative_path(Path::new("/a/b/c.flac"), Path::new("/a/p")), Some(PathBuf::from("../b/c.flac")));
        assert_eq!(relative_path(Path::new("/a/b/c.flac"), Path::new("/a/b")), Some(PathBuf::from("c.flac")));
    }

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("hearth-m3u-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("pl")).unwrap();
        let entries =
            vec![M3uEntry { path: dir.join("music/x.flac"), duration_secs: Some(61.4), title: Some("X".into()) }];
        let file = dir.join("pl/list.m3u8");
        write(&file, &entries, true).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("../music/x.flac"));
        assert_eq!(read(&file).unwrap()[0].path, normalise(&dir.join("music/x.flac")));
        std::fs::remove_dir_all(dir).ok();
    }
}
