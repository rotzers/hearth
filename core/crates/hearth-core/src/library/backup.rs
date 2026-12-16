//! One-file backups: a consistent SQLite snapshot holding library data, play history, ratings,
//! playlists, EQ presets and settings. Restoring remaps folder prefixes so a backup made on one
//! device works on another.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use super::db::Library;
use crate::error::{Error, Result};

pub const EXTENSION: &str = "hearthbackup";

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct RestoreReport {
    pub tracks: u64,
    pub plays: u64,
    pub playlists: u64,
    /// Tracks whose file isn't present at the (remapped) path on this device.
    pub missing_files: u64,
}

/// Write a snapshot of the library to `dest` (overwritten).
pub fn create(lib: &Library, dest: &Path) -> Result<()> {
    if dest.exists() {
        std::fs::remove_file(dest)?;
    }
    lib.connection().execute("VACUUM INTO ?1", [dest.to_string_lossy()])?;
    Ok(())
}

/// Create a timestamped backup in `dir`, keeping the newest `keep` files.
pub fn auto_backup(lib: &Library, dir: &Path, keep: usize) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let t = secs % 86_400;
    let name = format!("hearth-{y:04}{m:02}{d:02}-{:02}{:02}{:02}.{EXTENSION}", t / 3600, t / 60 % 60, t % 60);
    let path = dir.join(name);
    create(lib, &path)?;
    rotate(dir, keep)?;
    Ok(path)
}

/// Delete all but the newest `keep` backups in `dir`.
pub fn rotate(dir: &Path, keep: usize) -> Result<()> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|e| e == EXTENSION).unwrap_or(false))
        .collect();
    files.sort();
    let excess = files.len().saturating_sub(keep.max(1));
    for f in files.into_iter().take(excess) {
        std::fs::remove_file(f)?;
    }
    Ok(())
}

/// Restore `backup` into `target_db` (the app must not hold the target open). Each `(from,
/// to)` pair rewrites path prefixes, e.g. `("/storage/emulated/0/Music", "/home/me/Music")`.
pub fn restore(backup: &Path, target_db: &Path, remap: &[(String, String)]) -> Result<RestoreReport> {
    // Validate before touching the target.
    {
        let c = Connection::open(backup)?;
        let ok: rusqlite::Result<i64> = c.query_row("SELECT count(*) FROM tracks", [], |r| r.get(0));
        if ok.is_err() {
            return Err(Error::Other(format!("{} is not a Hearth backup", backup.display())));
        }
    }
    for suffix in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{suffix}", target_db.display()));
        if p.exists() {
            std::fs::remove_file(p)?;
        }
    }
    std::fs::copy(backup, target_db)?;
    let c = Connection::open(target_db)?;
    for (from, to) in remap {
        let from_len = from.chars().count() as i64;
        for (table, col) in [("tracks", "path"), ("folders", "path"), ("playlist_entries", "path")] {
            c.execute(
                &format!("UPDATE {table} SET {col} = ?2 || substr({col}, ?3 + 1) WHERE substr({col}, 1, ?3) = ?1"),
                params![from, to, from_len],
            )?;
        }
    }
    let count = |sql: &str| -> Result<u64> { Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))? as u64) };
    let mut report = RestoreReport {
        tracks: count("SELECT count(*) FROM tracks")?,
        plays: count("SELECT count(*) FROM plays")?,
        playlists: count("SELECT count(*) FROM playlists")?,
        missing_files: 0,
    };
    let mut stmt = c.prepare("SELECT path FROM tracks")?;
    for p in stmt.query_map([], |r| r.get::<_, String>(0))? {
        if !Path::new(&p?).exists() {
            report.missing_files += 1;
        }
    }
    Ok(report)
}

/// Days since 1970-01-01 to (year, month, day). Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_787), (2026, 11, 30));
    }
}
