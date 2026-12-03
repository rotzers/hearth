//! Sync between devices, without a server: listening history, ratings, favourites, resume
//! points and playlists.
//!
//! Each device's files live at different paths (and may be different encodes), so tracks are
//! matched by a portable reference: the MusicBrainz recording id when tagged, otherwise
//! normalised artist + album + title, with the closest duration (within 3 s) breaking ties.
//!
//! Merging is conflict-free and order-independent, so devices can sync in any combination
//! (phone ↔ laptop ↔ desktop) and repeat a sync without harm:
//!
//! * **Plays** are events tagged with the device they happened on and their id there; each is
//!   stored once, so play counts and "last played" add up correctly everywhere. A device never
//!   re-imports its own plays.
//! * **Ratings, favourites, resume points** keep the newest change (timestamps). Ties keep what's
//!   here, so a value never ping-pongs.
//! * **Playlists** carry a permanent id. The newer version wins as a whole; deletions are
//!   remembered (tombstones) so a deleted playlist doesn't come back. Entries for tracks this
//!   device doesn't have are kept as references, so a phone with part of the library doesn't
//!   strip songs out of a playlist made on the desktop.
//!
//! The same [`SyncBundle`] travels by file (a shared folder: Syncthing, Nextcloud, a USB stick)
//! or directly between devices over the LAN remote.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::db::Library;
use crate::error::{Error, Result};

pub const FORMAT: &str = "waveline-sync";
pub const FORMAT_VERSION: u32 = 1;
/// Prefix of playlist entries for tracks this device doesn't have (followed by the JSON
/// [`TrackRef`]).
const SYNC_PATH: &str = "sync:";
/// Durations further apart than this are different recordings.
const DURATION_TOLERANCE: f64 = 3.0;

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS playlist_tombstones (
    uid TEXT PRIMARY KEY,
    deleted_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS plays_origin ON plays(origin, origin_id) WHERE origin IS NOT NULL;
UPDATE playlists SET uid = lower(hex(randomblob(16))) WHERE uid IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS playlists_uid ON playlists(uid);
"#;

fn add_column(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<()> {
    let exists =
        conn.prepare(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"))?.exists([column])?;
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
    }
    Ok(())
}

/// v3 → v4: the columns sync needs on existing tables.
pub(crate) fn migrate_v4(conn: &Connection) -> Result<()> {
    add_column(conn, "tracks", "rating_at", "INTEGER")?;
    add_column(conn, "tracks", "favourite_at", "INTEGER")?;
    add_column(conn, "plays", "origin", "TEXT")?;
    add_column(conn, "plays", "origin_id", "INTEGER")?;
    add_column(conn, "playlists", "uid", "TEXT")?;
    // Existing ratings and favourites count as set at the time of the upgrade's oldest moment,
    // so any later change on another device wins over them.
    conn.execute_batch(
        "UPDATE tracks SET rating_at = 1 WHERE rating IS NOT NULL AND rating_at IS NULL;
         UPDATE tracks SET favourite_at = 1 WHERE favourite = 1 AND favourite_at IS NULL;",
    )?;
    Ok(())
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Lowercase, letters and digits only, single spaces: "Don’t Stop Me Now!" → "dont stop me now".
pub fn normalise(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        } else if c.is_whitespace() || c == '-' || c == '_' || c == '/' {
            space = true;
        }
        // Apostrophes and other punctuation vanish without leaving a gap.
    }
    out
}

/// How a track is recognised on another device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mbid: Option<String>,
    /// normalise(artist) | normalise(album) | normalise(title)
    pub tags: String,
    pub dur: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayEvent {
    /// Device the play happened on, and its id there.
    pub origin: String,
    pub origin_id: i64,
    #[serde(default)]
    pub device: Option<String>,
    pub track: TrackRef,
    pub played_at: i64,
    pub seconds: f64,
    pub completed: bool,
    pub skipped: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub track: TrackRef,
    pub rating: Option<u8>,
    /// 0 = never set.
    pub rating_at: i64,
    pub favourite: bool,
    pub favourite_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookmarkEntry {
    pub track: TrackRef,
    /// 0 = cleared (finished).
    pub position: f64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncPlaylist {
    pub uid: String,
    pub name: String,
    pub rules: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub entries: Vec<TrackRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tombstone {
    pub uid: String,
    pub deleted_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncBundle {
    pub format: String,
    pub version: u32,
    pub device_id: String,
    pub device_name: String,
    pub created_at: i64,
    /// Highest local play id included: the receiver asks for plays after it next time.
    pub plays_through: i64,
    pub plays: Vec<PlayEvent>,
    pub marks: Vec<Mark>,
    pub bookmarks: Vec<BookmarkEntry>,
    pub playlists: Vec<SyncPlaylist>,
    pub tombstones: Vec<Tombstone>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncReport {
    pub plays_added: u32,
    /// Plays of tracks this device doesn't have.
    pub plays_unmatched: u32,
    pub marks_updated: u32,
    pub bookmarks_updated: u32,
    pub playlists_added: u32,
    pub playlists_updated: u32,
    pub playlists_deleted: u32,
}

impl SyncReport {
    pub fn changed(&self) -> bool {
        self.plays_added
            + self.marks_updated
            + self.bookmarks_updated
            + self.playlists_added
            + self.playlists_updated
            + self.playlists_deleted
            > 0
    }

    pub fn add(&mut self, o: &SyncReport) {
        self.plays_added += o.plays_added;
        self.plays_unmatched += o.plays_unmatched;
        self.marks_updated += o.marks_updated;
        self.bookmarks_updated += o.bookmarks_updated;
        self.playlists_added += o.playlists_added;
        self.playlists_updated += o.playlists_updated;
        self.playlists_deleted += o.playlists_deleted;
    }
}

/// Local tracks by reference, for resolving incoming ones.
struct Resolver {
    by_mbid: HashMap<String, Vec<(i64, f64)>>,
    by_tags: HashMap<String, Vec<(i64, f64)>>,
}

impl Resolver {
    fn resolve(&self, r: &TrackRef) -> Option<i64> {
        let closest = |c: &Vec<(i64, f64)>| {
            c.iter()
                .filter(|(_, d)| (d - r.dur).abs() <= DURATION_TOLERANCE)
                .min_by(|a, b| (a.1 - r.dur).abs().total_cmp(&(b.1 - r.dur).abs()))
                .map(|(id, _)| *id)
        };
        r.mbid
            .as_ref()
            .and_then(|m| self.by_mbid.get(m))
            .and_then(closest)
            .or_else(|| self.by_tags.get(&r.tags).and_then(closest))
    }
}

impl Library {
    /// This device's sync id (random, created on first use).
    pub fn device_id(&self) -> Result<String> {
        if let Some(id) = self.get_setting("device_id")? {
            return Ok(id);
        }
        let id: String = self.connection().query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        self.set_setting("device_id", &id)?;
        Ok(id)
    }

    /// Shown on other devices ("Synced 120 plays from Pixel 9").
    pub fn device_name(&self) -> Result<String> {
        Ok(self.get_setting("device_name")?.unwrap_or_else(|| {
            std::env::var("HOSTNAME")
                .or_else(|_| std::env::var("COMPUTERNAME"))
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Waveline".into())
        }))
    }

    pub fn set_device_name(&self, name: &str) -> Result<()> {
        self.set_setting("device_name", name.trim())
    }

    /// Track id → portable reference, for every track.
    fn track_refs(&self) -> Result<HashMap<i64, TrackRef>> {
        let mut stmt = self.connection().prepare(
            "SELECT t.id, t.mbid, t.title, t.duration, al.title,
                    (SELECT a.name FROM track_artists ta JOIN artists a ON a.id = ta.artist_id
                      WHERE ta.track_id = t.id AND ta.role = 0 ORDER BY ta.position LIMIT 1)
             FROM tracks t LEFT JOIN albums al ON al.id = t.album_id",
        )?;
        let rows = stmt.query_map([], |r| {
            let title: String = r.get(2)?;
            let album: Option<String> = r.get(4)?;
            let artist: Option<String> = r.get(5)?;
            Ok((
                r.get::<_, i64>(0)?,
                TrackRef {
                    mbid: r.get::<_, Option<String>>(1)?.filter(|m| !m.is_empty()),
                    tags: format!(
                        "{}|{}|{}",
                        normalise(artist.as_deref().unwrap_or("")),
                        normalise(album.as_deref().unwrap_or("")),
                        normalise(&title)
                    ),
                    dur: r.get(3)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn resolver(refs: &HashMap<i64, TrackRef>) -> Resolver {
        let mut by_mbid: HashMap<String, Vec<(i64, f64)>> = HashMap::new();
        let mut by_tags: HashMap<String, Vec<(i64, f64)>> = HashMap::new();
        for (id, r) in refs {
            if let Some(m) = &r.mbid {
                by_mbid.entry(m.clone()).or_default().push((*id, r.dur));
            }
            by_tags.entry(r.tags.clone()).or_default().push((*id, r.dur));
        }
        Resolver { by_mbid, by_tags }
    }

    /// Everything other devices need, with plays after local play id `plays_after` (0 = all).
    pub fn export_sync(&self, plays_after: i64) -> Result<SyncBundle> {
        let me = self.device_id()?;
        let my_name = self.device_name()?;
        let refs = self.track_refs()?;
        let conn = self.connection();

        let mut plays = Vec::new();
        let mut plays_through = plays_after;
        {
            let mut stmt = conn.prepare(
                "SELECT id, track_id, played_at, seconds, completed, skipped, origin, origin_id, device
                 FROM plays WHERE id > ?1 ORDER BY id",
            )?;
            let mut rows = stmt.query([plays_after])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                plays_through = plays_through.max(id);
                let Some(track) = refs.get(&r.get::<_, i64>(1)?) else { continue };
                let origin: Option<String> = r.get(6)?;
                let local = origin.is_none();
                plays.push(PlayEvent {
                    origin: origin.unwrap_or_else(|| me.clone()),
                    origin_id: if local { id } else { r.get(7)? },
                    device: if local { Some(my_name.clone()) } else { r.get(8)? },
                    track: track.clone(),
                    played_at: r.get(2)?,
                    seconds: r.get(3)?,
                    completed: r.get(4)?,
                    skipped: r.get(5)?,
                });
            }
        }

        let mut marks = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, rating, coalesce(rating_at, 0), favourite, coalesce(favourite_at, 0) FROM tracks
                 WHERE rating_at IS NOT NULL OR favourite_at IS NOT NULL",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                if let Some(track) = refs.get(&r.get::<_, i64>(0)?) {
                    marks.push(Mark {
                        track: track.clone(),
                        rating: r.get(1)?,
                        rating_at: r.get(2)?,
                        favourite: r.get(3)?,
                        favourite_at: r.get(4)?,
                    });
                }
            }
        }

        let mut bookmarks = Vec::new();
        {
            let mut stmt = conn.prepare("SELECT track_id, position, updated_at FROM bookmarks")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                if let Some(track) = refs.get(&r.get::<_, i64>(0)?) {
                    bookmarks.push(BookmarkEntry { track: track.clone(), position: r.get(1)?, updated_at: r.get(2)? });
                }
            }
        }

        let mut playlists = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT id, uid, name, rules, created_at, updated_at FROM playlists WHERE uid IS NOT NULL")?;
            let lists: Vec<(i64, String, String, Option<String>, i64, i64)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut entries_stmt =
                conn.prepare("SELECT track_id, path FROM playlist_entries WHERE playlist_id = ?1 ORDER BY position")?;
            for (id, uid, name, rules, created_at, updated_at) in lists {
                let mut entries = Vec::new();
                let mut rows = entries_stmt.query([id])?;
                while let Some(r) = rows.next()? {
                    let track_id: Option<i64> = r.get(0)?;
                    let path: String = r.get(1)?;
                    if let Some(t) = track_id.and_then(|id| refs.get(&id)) {
                        entries.push(t.clone());
                    } else if let Some(json) = path.strip_prefix(SYNC_PATH) {
                        // A track this device never had: pass the reference on unchanged.
                        if let Ok(t) = serde_json::from_str::<TrackRef>(json) {
                            entries.push(t);
                        }
                    }
                    // Other missing files (deleted locally, outside the library) are dropped.
                }
                playlists.push(SyncPlaylist { uid, name, rules, created_at, updated_at, entries });
            }
        }

        let tombstones = conn
            .prepare("SELECT uid, deleted_at FROM playlist_tombstones")?
            .query_map([], |r| Ok(Tombstone { uid: r.get(0)?, deleted_at: r.get(1)? }))?
            .collect::<rusqlite::Result<_>>()?;

        Ok(SyncBundle {
            format: FORMAT.into(),
            version: FORMAT_VERSION,
            device_id: me,
            device_name: my_name,
            created_at: now(),
            plays_through,
            plays,
            marks,
            bookmarks,
            playlists,
            tombstones,
        })
    }

    /// Merge another device's bundle. Safe to repeat: importing the same bundle twice changes
    /// nothing the second time.
    pub fn import_sync(&mut self, b: &SyncBundle) -> Result<SyncReport> {
        if b.format != FORMAT || b.version > FORMAT_VERSION {
            return Err(Error::Other(format!(
                "not a Waveline sync file this version understands ({} v{})",
                b.format, b.version
            )));
        }
        let me = self.device_id()?;
        if b.device_id == me {
            return Ok(SyncReport::default());
        }
        let refs = self.track_refs()?;
        let resolver = Self::resolver(&refs);
        let mut report = SyncReport::default();
        let tx = self.connection_mut().transaction()?;

        // Plays.
        {
            let mut insert = tx.prepare(
                "INSERT OR IGNORE INTO plays(track_id, played_at, seconds, completed, skipped, context, device, origin, origin_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'sync', ?6, ?7, ?8)",
            )?;
            for p in &b.plays {
                if p.origin == me {
                    continue; // our own play coming back via another device
                }
                match resolver.resolve(&p.track) {
                    Some(id) => {
                        report.plays_added += insert.execute(params![
                            id,
                            p.played_at,
                            p.seconds,
                            p.completed,
                            p.skipped,
                            p.device,
                            p.origin,
                            p.origin_id
                        ])? as u32;
                    }
                    None => report.plays_unmatched += 1,
                }
            }
        }

        // Ratings and favourites: newest wins.
        for m in &b.marks {
            let Some(id) = resolver.resolve(&m.track) else { continue };
            let (rating_at, favourite_at): (i64, i64) = tx.query_row(
                "SELECT coalesce(rating_at, 0), coalesce(favourite_at, 0) FROM tracks WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let mut changed = false;
            if m.rating_at > rating_at {
                tx.execute(
                    "UPDATE tracks SET rating = ?2, rating_at = ?3 WHERE id = ?1",
                    params![id, m.rating.map(|r| r.min(10)), m.rating_at],
                )?;
                changed = true;
            }
            if m.favourite_at > favourite_at {
                tx.execute(
                    "UPDATE tracks SET favourite = ?2, favourite_at = ?3 WHERE id = ?1",
                    params![id, m.favourite, m.favourite_at],
                )?;
                changed = true;
            }
            report.marks_updated += changed as u32;
        }

        // Resume points: newest wins (a cleared one is position 0).
        for bm in &b.bookmarks {
            let Some(id) = resolver.resolve(&bm.track) else { continue };
            let local: Option<i64> =
                tx.query_row("SELECT updated_at FROM bookmarks WHERE track_id = ?1", [id], |r| r.get(0)).optional()?;
            if local.map(|t| bm.updated_at > t).unwrap_or(bm.position > 0.0) {
                tx.execute(
                    "INSERT INTO bookmarks(track_id, position, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(track_id) DO UPDATE SET position = excluded.position, updated_at = excluded.updated_at",
                    params![id, bm.position.max(0.0), bm.updated_at],
                )?;
                report.bookmarks_updated += 1;
            }
        }

        // Playlist deletions, then playlists.
        for t in &b.tombstones {
            let local: Option<(i64, i64)> = tx
                .query_row("SELECT id, updated_at FROM playlists WHERE uid = ?1", [&t.uid], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            if let Some((id, updated_at)) = local {
                // Edited here after it was deleted there: the edit wins and keeps it.
                if updated_at <= t.deleted_at {
                    tx.execute("DELETE FROM playlists WHERE id = ?1", [id])?;
                    report.playlists_deleted += 1;
                }
            }
            tx.execute(
                "INSERT INTO playlist_tombstones(uid, deleted_at) VALUES (?1, ?2)
                 ON CONFLICT(uid) DO UPDATE SET deleted_at = max(deleted_at, excluded.deleted_at)",
                params![t.uid, t.deleted_at],
            )?;
        }
        for p in &b.playlists {
            let deleted_at: Option<i64> = tx
                .query_row("SELECT deleted_at FROM playlist_tombstones WHERE uid = ?1", [&p.uid], |r| r.get(0))
                .optional()?;
            if deleted_at.map(|d| d >= p.updated_at).unwrap_or(false) {
                continue;
            }
            let local: Option<(i64, i64)> = tx
                .query_row("SELECT id, updated_at FROM playlists WHERE uid = ?1", [&p.uid], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            let id = match local {
                Some((_, updated_at)) if updated_at >= p.updated_at => continue,
                Some((id, _)) => {
                    tx.execute(
                        "UPDATE playlists SET name = ?2, rules = ?3, updated_at = ?4 WHERE id = ?1",
                        params![id, p.name, p.rules, p.updated_at],
                    )?;
                    tx.execute("DELETE FROM playlist_entries WHERE playlist_id = ?1", [id])?;
                    report.playlists_updated += 1;
                    id
                }
                None => {
                    tx.execute(
                        "INSERT INTO playlists(name, rules, uid, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![p.name, p.rules, p.uid, p.created_at, p.updated_at],
                    )?;
                    report.playlists_added += 1;
                    tx.last_insert_rowid()
                }
            };
            for (pos, r) in p.entries.iter().enumerate() {
                let (track_id, path) = match resolver.resolve(r) {
                    Some(tid) => {
                        let path: String =
                            tx.query_row("SELECT path FROM tracks WHERE id = ?1", [tid], |x| x.get(0))?;
                        (Some(tid), path)
                    }
                    None => (
                        None,
                        format!("{SYNC_PATH}{}", serde_json::to_string(r).map_err(|e| Error::Other(e.to_string()))?),
                    ),
                };
                tx.execute(
                    "INSERT INTO playlist_entries(playlist_id, position, track_id, path) VALUES (?1, ?2, ?3, ?4)",
                    params![id, pos as i64, track_id, path],
                )?;
            }
        }
        tx.commit()?;
        self.resolve_synced_entries()?;
        Ok(report)
    }

    /// Playlist entries that arrived for tracks this device didn't have: link the ones that are
    /// here now (after a scan, or another sync). Returns how many were linked.
    pub fn resolve_synced_entries(&self) -> Result<u32> {
        let pending: Vec<(i64, i64, String)> = self
            .connection()
            .prepare("SELECT playlist_id, position, path FROM playlist_entries WHERE track_id IS NULL AND path LIKE 'sync:%'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        if pending.is_empty() {
            return Ok(0);
        }
        let resolver = Self::resolver(&self.track_refs()?);
        let mut n = 0;
        for (pl, pos, path) in pending {
            let Ok(r) = serde_json::from_str::<TrackRef>(&path[SYNC_PATH.len()..]) else { continue };
            if let Some(tid) = resolver.resolve(&r) {
                self.connection().execute(
                    "UPDATE playlist_entries SET track_id = ?3, path = (SELECT path FROM tracks WHERE id = ?3)
                     WHERE playlist_id = ?1 AND position = ?2",
                    params![pl, pos, tid],
                )?;
                n += 1;
            }
        }
        Ok(n)
    }

    /// After restoring a backup: this device gets a new sync identity (the backup's may still
    /// be in use on the device it came from), while the restored history keeps its original
    /// identity so other devices recognise those plays and don't count them twice.
    pub fn take_new_sync_identity(&self) -> Result<()> {
        let old = self.device_id()?;
        let conn = self.connection();
        conn.execute("UPDATE plays SET origin = ?1, origin_id = id WHERE origin IS NULL", [&old])?;
        conn.execute("DELETE FROM settings WHERE key = 'device_id' OR key LIKE 'sync_%'", [])?;
        Ok(())
    }

    /// Per-peer progress for incremental LAN sync: (their plays we have up to, our plays they
    /// have up to).
    pub fn sync_cursors(&self, peer: &str) -> Result<(i64, i64)> {
        let get = |k: String| -> Result<i64> { Ok(self.get_setting(&k)?.and_then(|v| v.parse().ok()).unwrap_or(0)) };
        Ok((get(format!("sync_recv:{peer}"))?, get(format!("sync_sent:{peer}"))?))
    }

    pub fn set_sync_cursors(&self, peer: &str, recv: i64, sent: i64) -> Result<()> {
        self.set_setting(&format!("sync_recv:{peer}"), &recv.to_string())?;
        self.set_setting(&format!("sync_sent:{peer}"), &sent.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_for_matching() {
        assert_eq!(normalise("Don’t Stop Me Now!"), "dont stop me now");
        assert_eq!(normalise("  AC/DC  "), "ac dc");
        assert_eq!(normalise("Beyoncé"), "beyoncé");
        assert_eq!(normalise("Song (Remastered 2011)"), "song remastered 2011");
        assert_eq!(normalise("Hello - World"), "hello world");
    }

    #[test]
    fn resolves_by_mbid_then_tags_then_closest_duration() {
        let mut refs = HashMap::new();
        refs.insert(1, TrackRef { mbid: None, tags: "a|b|c".into(), dur: 200.0 });
        refs.insert(2, TrackRef { mbid: None, tags: "a|b|c".into(), dur: 260.0 }); // live version
        refs.insert(3, TrackRef { mbid: Some("m1".into()), tags: "x|y|z".into(), dur: 100.0 });
        let r = Library::resolver(&refs);
        assert_eq!(r.resolve(&TrackRef { mbid: None, tags: "a|b|c".into(), dur: 201.5 }), Some(1));
        assert_eq!(r.resolve(&TrackRef { mbid: None, tags: "a|b|c".into(), dur: 258.0 }), Some(2));
        assert_eq!(r.resolve(&TrackRef { mbid: None, tags: "a|b|c".into(), dur: 230.0 }), None);
        // Different tags, same MusicBrainz recording.
        assert_eq!(r.resolve(&TrackRef { mbid: Some("m1".into()), tags: "other".into(), dur: 100.4 }), Some(3));
    }
}
