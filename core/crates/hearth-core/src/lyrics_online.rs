//! Opt-in lyrics lookup on LRCLIB (<https://lrclib.net>, free, no API key), with an on-disk
//! cache so each track is looked up at most once (misses are retried after a week).

// Without the feature only the cache half is live; the network half compiles to stubs.
#![cfg_attr(not(feature = "online-lyrics"), allow(dead_code, unused_imports))]

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::error::{Error, Result};
use crate::lyrics::{parse_lrc, Lyrics};

pub const DEFAULT_BASE_URL: &str = "https://lrclib.net";
const MISS_RETRY: Duration = Duration::from_secs(7 * 24 * 3600);

/// What we know about the track to look up.
#[derive(Debug, Clone)]
pub struct LyricsQuery {
    pub artist: String,
    pub title: String,
    pub album: Option<String>,
    pub duration_secs: f64,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibRecord {
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

pub struct LyricsClient {
    base_url: String,
    cache_dir: PathBuf,
}

impl LyricsClient {
    pub fn new(base_url: impl Into<String>, cache_dir: impl Into<PathBuf>) -> Self {
        Self { base_url: base_url.into().trim_end_matches('/').to_string(), cache_dir: cache_dir.into() }
    }

    fn cache_paths(&self, key: &str) -> (PathBuf, PathBuf, PathBuf) {
        (
            self.cache_dir.join(format!("{key}.lrc")),
            self.cache_dir.join(format!("{key}.txt")),
            self.cache_dir.join(format!("{key}.none")),
        )
    }

    /// Cached result only; never touches the network.
    /// Drop the cached result (after the user edits the lyrics or wants a fresh lookup).
    pub fn forget(&self, key: &str) {
        let (a, b, c) = self.cache_paths(key);
        for p in [a, b, c] {
            let _ = std::fs::remove_file(p);
        }
    }

    pub fn cached(&self, key: &str) -> Option<Lyrics> {
        let (lrc, txt, _) = self.cache_paths(key);
        for p in [lrc, txt] {
            if let Ok(text) = std::fs::read_to_string(&p) {
                let mut l = parse_lrc(&text);
                l.source = "lrclib".into();
                return Some(l);
            }
        }
        None
    }

    fn recently_missed(path: &Path) -> bool {
        std::fs::metadata(path)
            .and_then(|m| m.modified())
            .map(|t| SystemTime::now().duration_since(t).unwrap_or_default() < MISS_RETRY)
            .unwrap_or(false)
    }

    /// Cache first, then LRCLIB. `key` identifies the track in the cache (its library id).
    pub fn get(&self, key: &str, q: &LyricsQuery) -> Result<Option<Lyrics>> {
        if let Some(l) = self.cached(key) {
            return Ok(Some(l));
        }
        let (lrc, txt, none) = self.cache_paths(key);
        if Self::recently_missed(&none) {
            return Ok(None);
        }
        std::fs::create_dir_all(&self.cache_dir)?;
        match self.fetch(q)? {
            Some(rec) if !rec.instrumental => {
                if let Some(s) = rec.synced_lyrics.filter(|s| !s.trim().is_empty()) {
                    std::fs::write(&lrc, &s)?;
                } else if let Some(p) = rec.plain_lyrics.filter(|s| !s.trim().is_empty()) {
                    std::fs::write(&txt, &p)?;
                } else {
                    std::fs::write(&none, b"")?;
                }
                Ok(self.cached(key))
            }
            _ => {
                std::fs::write(&none, b"")?;
                Ok(None)
            }
        }
    }

    #[cfg(feature = "online-lyrics")]
    fn fetch(&self, q: &LyricsQuery) -> Result<Option<LrclibRecord>> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .http_status_as_error(false)
            .user_agent(concat!("Hearth/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        let net = |e: ureq::Error| Error::Other(format!("lyrics lookup failed: {e}"));
        // Exact match first (artist + title + album + duration).
        let mut req = agent
            .get(format!("{}/api/get", self.base_url))
            .query("artist_name", &q.artist)
            .query("track_name", &q.title)
            .query("duration", format!("{}", q.duration_secs.round() as i64));
        if let Some(album) = &q.album {
            req = req.query("album_name", album);
        }
        let mut resp = req.call().map_err(net)?;
        if resp.status() == 200 {
            return Ok(Some(resp.body_mut().read_json().map_err(net)?));
        }
        if resp.status() != 404 {
            return Err(Error::Other(format!("lyrics lookup: HTTP {}", resp.status())));
        }
        // Fall back to search, picking the closest duration (within 3 s).
        let mut resp = agent
            .get(format!("{}/api/search", self.base_url))
            .query("artist_name", &q.artist)
            .query("track_name", &q.title)
            .call()
            .map_err(net)?;
        if resp.status() != 200 {
            return Ok(None);
        }
        let results: Vec<LrclibRecord> = resp.body_mut().read_json().map_err(net)?;
        Ok(results
            .into_iter()
            .filter(|r| r.duration.map(|d| (d - q.duration_secs).abs() <= 3.0).unwrap_or(false))
            .min_by(|a, b| {
                let da = (a.duration.unwrap_or(0.0) - q.duration_secs).abs();
                let db = (b.duration.unwrap_or(0.0) - q.duration_secs).abs();
                // Prefer synced lyrics, then the closest duration.
                (a.synced_lyrics.is_none(), da)
                    .partial_cmp(&(b.synced_lyrics.is_none(), db))
                    .unwrap_or(std::cmp::Ordering::Equal)
            }))
    }

    #[cfg(not(feature = "online-lyrics"))]
    fn fetch(&self, _q: &LyricsQuery) -> Result<Option<LrclibRecord>> {
        Ok(None)
    }
}

#[cfg(all(test, feature = "online-lyrics"))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// A tiny LRCLIB stand-in: /api/get answers 404, /api/search returns two candidates.
    fn mock_server(hits: std::sync::Arc<std::sync::atomic::AtomicUsize>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap() == 0 || h == "\r\n" {
                        break;
                    }
                }
                let (status, body) = if line.contains("/api/get") && line.contains("Known") {
                    ("200 OK", r#"{"duration":200,"instrumental":false,"plainLyrics":"a","syncedLyrics":"[00:01.00]Hello\n[00:02.50]World"}"#.to_string())
                } else if line.contains("/api/get") {
                    ("404 Not Found", r#"{"code":404}"#.to_string())
                } else if line.contains("Searchable") {
                    ("200 OK", r#"[{"duration":100,"plainLyrics":"wrong one"},{"duration":181,"plainLyrics":"plain","syncedLyrics":"[00:03.00]Found by search"}]"#.to_string())
                } else {
                    ("200 OK", "[]".to_string())
                };
                let mut s = stream;
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        format!("http://{addr}")
    }

    fn q(title: &str, secs: f64) -> LyricsQuery {
        LyricsQuery { artist: "Artist".into(), title: title.into(), album: None, duration_secs: secs }
    }

    #[test]
    fn fetches_caches_and_remembers_misses() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let url = mock_server(hits.clone());
        let cache = std::env::temp_dir().join(format!("hearth-lyrics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let c = LyricsClient::new(url, &cache);

        let l = c.get("1", &q("Known Song", 200.0)).unwrap().unwrap();
        assert!(l.is_synced());
        assert_eq!(l.lines[1].text, "World");
        let before = hits.load(std::sync::atomic::Ordering::SeqCst);
        assert!(c.get("1", &q("Known Song", 200.0)).unwrap().is_some());
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), before, "second lookup must hit the cache");

        // Exact lookup misses; search picks the candidate within 3 s that has synced lyrics.
        let l = c.get("2", &q("Searchable", 180.0)).unwrap().unwrap();
        assert_eq!(l.lines[0].text, "Found by search");

        // Nothing anywhere: remembered, so no second request.
        assert!(c.get("3", &q("Nothing", 100.0)).unwrap().is_none());
        let before = hits.load(std::sync::atomic::Ordering::SeqCst);
        assert!(c.get("3", &q("Nothing", 100.0)).unwrap().is_none());
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), before);
        let _ = std::fs::remove_dir_all(&cache);
    }
}
