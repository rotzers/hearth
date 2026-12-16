//! Incremental library scanner: walks folders, reads tags of new or changed files only, and
//! removes files that disappeared or are now hidden.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use walkdir::WalkDir;

use super::db::Library;
use super::tags::{self, SplitConfig, TrackTags};
use crate::decode::is_supported_path;
use crate::error::Result;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScanOptions {
    pub roots: Vec<PathBuf>,
    /// Folders excluded from the library (and everything below them).
    #[serde(default)]
    pub hidden: Vec<PathBuf>,
    /// Skip folders containing a `.nomedia` file (Android convention).
    #[serde(default = "yes")]
    pub respect_nomedia: bool,
    /// Ignore files shorter than this (voice notes, ringtones). 0 disables.
    #[serde(default = "thirty")]
    pub min_duration_secs: f64,
    #[serde(default)]
    pub split: SplitConfig,
    /// Re-read tags of every file, not just changed ones.
    #[serde(default)]
    pub force: bool,
}

fn yes() -> bool {
    true
}
fn thirty() -> f64 {
    30.0
}

impl ScanOptions {
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self {
            roots,
            hidden: Vec::new(),
            respect_nomedia: true,
            min_duration_secs: 30.0,
            split: SplitConfig::default(),
            force: false,
        }
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ScanReport {
    pub added: u32,
    pub updated: u32,
    pub removed: u32,
    pub unchanged: u32,
    pub skipped_short: u32,
    pub failed: Vec<(PathBuf, String)>,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ScanProgress {
    pub phase: &'static str,
    pub done: u32,
    pub total: u32,
}

fn is_hidden(path: &Path, hidden: &[PathBuf]) -> bool {
    hidden.iter().any(|h| path.starts_with(h))
}

/// Scan the configured roots into the library.
pub fn scan(lib: &mut Library, opts: &ScanOptions, mut progress: impl FnMut(&ScanProgress)) -> Result<ScanReport> {
    let started = Instant::now();
    let mut report = ScanReport::default();

    // 1. Walk.
    let mut found: Vec<(PathBuf, u64, i64)> = Vec::new();
    for root in &opts.roots {
        let walker = WalkDir::new(root).follow_links(true).into_iter().filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            let name = e.file_name().to_string_lossy();
            if e.file_type().is_dir() {
                if name.starts_with('.') || is_hidden(e.path(), &opts.hidden) {
                    return false;
                }
                if opts.respect_nomedia && e.path().join(".nomedia").exists() {
                    return false;
                }
            }
            true
        });
        for entry in walker.filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() || !is_supported_path(entry.path()) || is_hidden(entry.path(), &opts.hidden)
            {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                found.push((entry.path().to_path_buf(), meta.len(), mtime));
            }
        }
    }
    progress(&ScanProgress { phase: "listing", done: found.len() as u32, total: found.len() as u32 });

    // 2. Diff against what we know.
    let mut known = std::collections::HashMap::new();
    for root in &opts.roots {
        known.extend(lib.known_files(root)?);
    }
    let seen: HashSet<&PathBuf> = found.iter().map(|(p, _, _)| p).collect();
    let to_read: Vec<&(PathBuf, u64, i64)> = found
        .iter()
        .filter(|(p, size, mtime)| {
            opts.force || known.get(p).map(|k| k.size != *size || k.mtime != *mtime).unwrap_or(true)
        })
        .collect();
    report.unchanged = (found.len() - to_read.len()) as u32;

    // 3. Read tags in parallel (I/O bound), write in batched transactions.
    let total = to_read.len() as u32;
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8);
    let articles = lib.articles().to_vec();
    let mut done = 0u32;
    for batch in to_read.chunks(256) {
        let results: Vec<(PathBuf, u64, i64, std::result::Result<TrackTags, String>)> = std::thread::scope(|s| {
            let chunk = batch.len().div_ceil(workers).max(1);
            let handles: Vec<_> = batch
                .chunks(chunk)
                .map(|part| {
                    let split = &opts.split;
                    s.spawn(move || {
                        part.iter()
                            .map(|(p, size, mtime)| {
                                (p.clone(), *size, *mtime, tags::read(p, split).map_err(|e| e.to_string()))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        let tx = lib.transaction()?;
        let mut short_ids = Vec::new();
        for (path, size, mtime, res) in results {
            match res {
                Ok(t)
                    if opts.min_duration_secs > 0.0
                        && t.duration_secs > 0.0
                        && t.duration_secs < opts.min_duration_secs =>
                {
                    report.skipped_short += 1;
                    if let Some(k) = known.get(&path) {
                        short_ids.push(k.id);
                    }
                }
                Ok(t) => {
                    Library::upsert_track(&tx, &articles, &path, size, mtime, &t)?;
                    if known.contains_key(&path) {
                        report.updated += 1;
                    } else {
                        report.added += 1;
                    }
                }
                Err(e) => report.failed.push((path, e)),
            }
        }
        Library::remove_tracks(&tx, &short_ids)?;
        tx.commit()?;
        done += batch.len() as u32;
        progress(&ScanProgress { phase: "reading", done, total });
    }

    // 4. Remove files that vanished (or now sit in hidden folders).
    let gone: Vec<i64> = known.iter().filter(|(p, _)| !seen.contains(p)).map(|(_, k)| k.id).collect();
    report.removed = gone.len() as u32;
    let tx = lib.transaction()?;
    Library::remove_tracks(&tx, &gone)?;
    Library::prune_orphans(&tx)?;
    tx.commit()?;

    report.elapsed_secs = started.elapsed().as_secs_f64();
    progress(&ScanProgress { phase: "done", done: total, total });
    Ok(report)
}
