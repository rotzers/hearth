//! SQLite library database: schema, upserts, browsing, search, plays, playlists, duplicates.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::tags::TrackTags;
use crate::dsp::gain::ReplayGainInfo;
use crate::engine::QueueItem;
use crate::error::Result;

const SCHEMA_VERSION: i32 = 4;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS folders (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS albums (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    album_artist TEXT NOT NULL,
    -- Albums without an album artist are grouped per folder so compilations don't splinter.
    group_key TEXT NOT NULL,
    sort_title TEXT NOT NULL,
    UNIQUE (title, album_artist, group_key)
);
CREATE TABLE IF NOT EXISTS artists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    sort_name TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS genres (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
);
CREATE TABLE IF NOT EXISTS tracks (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    folder_id INTEGER NOT NULL REFERENCES folders(id),
    size INTEGER NOT NULL,
    mtime INTEGER NOT NULL,
    title TEXT NOT NULL,
    album_id INTEGER REFERENCES albums(id),
    track_no INTEGER, track_total INTEGER, disc_no INTEGER, disc_total INTEGER,
    year INTEGER,
    duration REAL NOT NULL,
    sample_rate INTEGER, bit_depth INTEGER, bitrate INTEGER, channels INTEGER,
    codec TEXT NOT NULL,
    rg_track_gain REAL, rg_track_peak REAL, rg_album_gain REAL, rg_album_peak REAL,
    has_lyrics INTEGER NOT NULL DEFAULT 0,
    has_artwork INTEGER NOT NULL DEFAULT 0,
    work TEXT, movement TEXT, conductor TEXT, comment TEXT, mbid TEXT,
    movement_no INTEGER,
    rating INTEGER,
    favourite INTEGER NOT NULL DEFAULT 0,
    rating_at INTEGER, favourite_at INTEGER,   -- when last changed (sync: newest wins)
    added_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS tracks_album ON tracks(album_id, disc_no, track_no);
CREATE INDEX IF NOT EXISTS tracks_folder ON tracks(folder_id);
CREATE INDEX IF NOT EXISTS tracks_work ON tracks(work, album_id);
CREATE TABLE IF NOT EXISTS track_artists (
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    artist_id INTEGER NOT NULL REFERENCES artists(id),
    role INTEGER NOT NULL,          -- 0 artist, 1 album artist, 2 composer
    position INTEGER NOT NULL,
    PRIMARY KEY (track_id, artist_id, role)
);
CREATE INDEX IF NOT EXISTS track_artists_artist ON track_artists(artist_id, role);
CREATE TABLE IF NOT EXISTS track_genres (
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    genre_id INTEGER NOT NULL REFERENCES genres(id),
    PRIMARY KEY (track_id, genre_id)
);
CREATE TABLE IF NOT EXISTS plays (
    id INTEGER PRIMARY KEY,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    played_at INTEGER NOT NULL,
    seconds REAL NOT NULL,
    completed INTEGER NOT NULL,
    skipped INTEGER NOT NULL,
    context TEXT,
    device TEXT,
    origin TEXT,          -- device id a synced play came from; NULL = played here
    origin_id INTEGER     -- its id on that device
);
CREATE INDEX IF NOT EXISTS plays_track ON plays(track_id, played_at);
CREATE INDEX IF NOT EXISTS plays_time ON plays(played_at);
CREATE TABLE IF NOT EXISTS playlists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    rules TEXT,                      -- JSON smart-playlist rules; NULL for static playlists
    uid TEXT,                        -- stable id across devices (sync)
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS playlist_entries (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    track_id INTEGER REFERENCES tracks(id) ON DELETE SET NULL,
    path TEXT NOT NULL,
    PRIMARY KEY (playlist_id, position)
);
CREATE TABLE IF NOT EXISTS bookmarks (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    position REAL NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS track_fts USING fts5(
    title, artists, album, genres, filename,
    tokenize = 'unicode61 remove_diacritics 2'
);
"#;

/// Leading articles ignored when sorting.
pub const DEFAULT_ARTICLES: &[&str] =
    &["the", "a", "an", "die", "der", "das", "les", "le", "la", "l'", "el", "los", "il", "de"];

pub fn sort_key(name: &str, articles: &[String]) -> String {
    let lower = name.trim().to_lowercase();
    for a in articles {
        let a = a.to_lowercase();
        if a.ends_with('\'') {
            if let Some(rest) = lower.strip_prefix(&a) {
                if !rest.is_empty() {
                    return rest.to_string();
                }
            }
        } else if let Some(rest) = lower.strip_prefix(&format!("{a} ")) {
            if !rest.trim().is_empty() {
                return rest.trim().to_string();
            }
        }
    }
    lower
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// A track row as the UI needs it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    pub id: i64,
    pub path: PathBuf,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub album_id: Option<i64>,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    pub duration_secs: f64,
    pub codec: String,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub bitrate_kbps: Option<u32>,
    pub replay_gain: ReplayGainInfo,
    pub has_lyrics: bool,
    pub has_artwork: bool,
    pub rating: Option<u8>,
    pub favourite: bool,
    pub play_count: u32,
    pub last_played: Option<i64>,
    pub added_at: i64,
    /// Classical: the work this track is a movement of ("Symphony No. 5 in C minor").
    pub work: Option<String>,
    pub movement: Option<String>,
    pub movement_no: Option<u32>,
    pub conductor: Option<String>,
}

impl Track {
    pub fn to_queue_item(&self) -> QueueItem {
        QueueItem {
            path: self.path.clone(),
            track_id: Some(self.id),
            title: Some(self.title.clone()),
            artist: Some(self.artists.join(", ")),
            album: self.album.clone(),
            album_key: self.album_id.map(|a| a.to_string()),
            disc_number: self.disc_number,
            track_number: self.track_number,
            replay_gain: self.replay_gain,
            start_secs: None,
            eq: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Album {
    pub id: i64,
    pub title: String,
    pub album_artist: String,
    pub year: Option<i32>,
    pub track_count: u32,
    pub duration_secs: f64,
    /// A track that has embedded art (for the cover thumbnail), if any.
    pub artwork_track_id: Option<i64>,
    pub folder: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Artist {
    pub id: i64,
    pub name: String,
    pub track_count: u32,
    pub album_count: u32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Genre {
    pub id: i64,
    pub name: String,
    pub track_count: u32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FolderEntry {
    pub path: PathBuf,
    pub name: String,
    pub track_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtistRole {
    Artist = 0,
    AlbumArtist = 1,
    Composer = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AlbumSort {
    #[default]
    Title,
    Artist,
    Year,
    Added,
    PlayCount,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct SearchResults {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub is_smart: bool,
    pub track_count: u32,
}

/// Problems worth fixing in a library, for the health report screen.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct HealthReport {
    pub albums_missing_artwork: Vec<Album>,
    /// No artist, no album, or a title that's just the file name.
    pub tracks_missing_tags: Vec<Track>,
    pub albums_missing_track_numbers: Vec<Album>,
    /// Albums whose tracks differ in sample rate or bit depth (often a mixed-source rip).
    pub albums_mixed_formats: Vec<(Album, Vec<String>)>,
    pub tracks_without_replaygain: u32,
    pub duplicate_groups: u32,
}

/// What the scanner already knows about a file.
#[derive(Debug, Clone, Copy)]
pub struct KnownFile {
    pub id: i64,
    pub size: u64,
    pub mtime: i64,
}

/// Handle to a library database file.
pub struct Library {
    pub(crate) conn: Connection,
    articles: Vec<String>,
}

/// Column list for queries returning [`Track`] (used with [`Library::track_query`]).
pub const TRACK_SELECT_PUB: &str = TRACK_SELECT;

pub(crate) const TRACK_SELECT: &str = "
    SELECT t.id, t.path, t.title, t.album_id, al.title, al.album_artist, t.track_no, t.disc_no, t.year,
           t.duration, t.codec, t.sample_rate, t.bit_depth, t.bitrate,
           t.rg_track_gain, t.rg_track_peak, t.rg_album_gain, t.rg_album_peak,
           t.has_lyrics, t.has_artwork, t.rating, t.favourite, t.added_at,
           (SELECT group_concat(a.name, char(31)) FROM track_artists ta JOIN artists a ON a.id = ta.artist_id
              WHERE ta.track_id = t.id AND ta.role = 0 ORDER BY ta.position),
           (SELECT count(*) FROM plays p WHERE p.track_id = t.id AND p.completed = 1),
           (SELECT max(played_at) FROM plays p WHERE p.track_id = t.id),
           t.work, t.movement, t.movement_no, t.conductor
    FROM tracks t LEFT JOIN albums al ON al.id = t.album_id";

pub(crate) fn row_to_track(r: &rusqlite::Row<'_>) -> rusqlite::Result<Track> {
    let artists: Option<String> = r.get(23)?;
    let album_artist: Option<String> = r.get(5)?;
    Ok(Track {
        id: r.get(0)?,
        path: PathBuf::from(r.get::<_, String>(1)?),
        title: r.get(2)?,
        album_id: r.get(3)?,
        album: r.get(4)?,
        album_artist: album_artist.filter(|s| !s.is_empty()),
        track_number: r.get(6)?,
        disc_number: r.get(7)?,
        year: r.get(8)?,
        duration_secs: r.get(9)?,
        codec: r.get(10)?,
        sample_rate: r.get(11)?,
        bit_depth: r.get(12)?,
        bitrate_kbps: r.get(13)?,
        replay_gain: ReplayGainInfo {
            track_gain_db: r.get(14)?,
            track_peak: r.get(15)?,
            album_gain_db: r.get(16)?,
            album_peak: r.get(17)?,
        },
        has_lyrics: r.get(18)?,
        has_artwork: r.get(19)?,
        rating: r.get(20)?,
        favourite: r.get(21)?,
        added_at: r.get(22)?,
        artists: artists.map(|s| s.split('\u{1f}').map(String::from).collect()).unwrap_or_default(),
        play_count: r.get(24)?,
        last_played: r.get(25)?,
        work: r.get(26)?,
        movement: r.get(27)?,
        movement_no: r.get(28)?,
        conductor: r.get(29)?,
    })
}

impl Library {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < SCHEMA_VERSION {
            if version > 0 && version < 3 {
                // v3: movement numbers, and work/movement derived from titles. Re-read every
                // file's tags on the next scan (mtime 0 never matches) to fill them in.
                let has: bool =
                    conn.prepare("SELECT 1 FROM pragma_table_info('tracks') WHERE name = 'movement_no'")?.exists([])?;
                if !has {
                    conn.execute_batch(
                        "ALTER TABLE tracks ADD COLUMN movement_no INTEGER; UPDATE tracks SET mtime = 0;",
                    )?;
                }
            }
            if version > 0 && version < 4 {
                super::sync::migrate_v4(&conn)?;
            }
            conn.execute_batch(SCHEMA)?;
            conn.execute_batch(super::features::SCHEMA)?;
            conn.execute_batch(super::sync::SCHEMA)?;
            conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
        }
        let mut lib = Self { conn, articles: DEFAULT_ARTICLES.iter().map(|s| s.to_string()).collect() };
        if let Some(a) = lib.get_setting("sort_articles")? {
            lib.articles = serde_json::from_str(&a).unwrap_or(lib.articles);
        }
        // Give every library its sync identity up front, so backups (and copies of the file)
        // always carry it and restored history is recognised by the device it came from.
        lib.device_id()?;
        Ok(lib)
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// The next scan re-reads every file's tags (after changing artist splitting, say).
    pub fn mark_all_for_rescan(&self) -> Result<()> {
        self.conn.execute("UPDATE tracks SET mtime = 0", [])?;
        Ok(())
    }

    pub(crate) fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    // ----- settings ---------------------------------------------------------------------------

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_json<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        Ok(self.get_setting(key)?.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub fn set_json<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.set_setting(key, &serde_json::to_string(value).map_err(|e| crate::Error::Other(e.to_string()))?)
    }

    /// Change the leading articles ignored when sorting, and re-sort everything.
    pub fn set_sort_articles(&mut self, articles: Vec<String>) -> Result<()> {
        self.set_json("sort_articles", &articles)?;
        self.articles = articles;
        let tx = self.conn.transaction()?;
        {
            let rows: Vec<(i64, String)> = tx
                .prepare("SELECT id, name FROM artists")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (id, name) in rows {
                tx.execute(
                    "UPDATE artists SET sort_name = ?1 WHERE id = ?2",
                    params![sort_key(&name, &self.articles), id],
                )?;
            }
            let rows: Vec<(i64, String)> = tx
                .prepare("SELECT id, title FROM albums")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (id, title) in rows {
                tx.execute(
                    "UPDATE albums SET sort_title = ?1 WHERE id = ?2",
                    params![sort_key(&title, &self.articles), id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ----- writes (scanner) -------------------------------------------------------------------

    /// Paths already in the library under `root`, with size and mtime.
    pub fn known_files(&self, root: &Path) -> Result<HashMap<PathBuf, KnownFile>> {
        let prefix = format!("{}%", like_escape(&path_text(root)));
        let mut stmt = self.conn.prepare("SELECT id, path, size, mtime FROM tracks WHERE path LIKE ?1 ESCAPE '\\'")?;
        let rows = stmt.query_map([prefix], |r| {
            Ok((
                PathBuf::from(r.get::<_, String>(1)?),
                KnownFile { id: r.get(0)?, size: r.get::<_, i64>(2)? as u64, mtime: r.get(3)? },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        Ok(self.conn.transaction()?)
    }

    /// Insert or update one track inside a transaction. Returns the track id.
    pub fn upsert_track(
        tx: &Transaction<'_>,
        articles: &[String],
        path: &Path,
        size: u64,
        mtime: i64,
        tags: &TrackTags,
    ) -> Result<i64> {
        let path_s = path_text(path);
        let folder = path.parent().map(path_text).unwrap_or_default();
        tx.execute("INSERT OR IGNORE INTO folders(path) VALUES (?1)", [&folder])?;
        let folder_id: i64 = tx.query_row("SELECT id FROM folders WHERE path = ?1", [&folder], |r| r.get(0))?;

        let filename = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let title = tags.title.clone().unwrap_or_else(|| filename.clone());

        let album_id = match &tags.album {
            Some(album) => {
                let album_artist = tags.album_artists.join(", ");
                let group_key = if album_artist.is_empty() { folder.clone() } else { String::new() };
                tx.execute(
                    "INSERT OR IGNORE INTO albums(title, album_artist, group_key, sort_title) VALUES (?1, ?2, ?3, ?4)",
                    params![album, album_artist, group_key, sort_key(album, articles)],
                )?;
                Some(tx.query_row(
                    "SELECT id FROM albums WHERE title = ?1 AND album_artist = ?2 AND group_key = ?3",
                    params![album, album_artist, group_key],
                    |r| r.get::<_, i64>(0),
                )?)
            }
            None => None,
        };

        let ts = now();
        let rg = &tags.replay_gain;
        let existing: Option<i64> =
            tx.query_row("SELECT id FROM tracks WHERE path = ?1", [&path_s], |r| r.get(0)).optional()?;
        let id = match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE tracks SET folder_id=?2, size=?3, mtime=?4, title=?5, album_id=?6, track_no=?7, track_total=?8,
                       disc_no=?9, disc_total=?10, year=?11, duration=?12, sample_rate=?13, bit_depth=?14, bitrate=?15,
                       channels=?16, codec=?17, rg_track_gain=?18, rg_track_peak=?19, rg_album_gain=?20, rg_album_peak=?21,
                       has_lyrics=?22, has_artwork=?23, work=?24, movement=?25, conductor=?26, comment=?27, mbid=?28,
                       updated_at=?29 WHERE id=?1",
                    params![
                        id, folder_id, size as i64, mtime, title, album_id, tags.track_number, tags.track_total,
                        tags.disc_number, tags.disc_total, tags.year, tags.duration_secs, tags.sample_rate, tags.bit_depth,
                        tags.bitrate_kbps, tags.channels, tags.codec, rg.track_gain_db, rg.track_peak, rg.album_gain_db,
                        rg.album_peak, tags.has_lyrics, tags.has_artwork, tags.work, tags.movement, tags.conductor,
                        tags.comment, tags.musicbrainz_id, ts
                    ],
                )?;
                tx.execute("DELETE FROM track_artists WHERE track_id = ?1", [id])?;
                tx.execute("DELETE FROM track_genres WHERE track_id = ?1", [id])?;
                tx.execute("DELETE FROM track_fts WHERE rowid = ?1", [id])?;
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO tracks(path, folder_id, size, mtime, title, album_id, track_no, track_total, disc_no,
                       disc_total, year, duration, sample_rate, bit_depth, bitrate, channels, codec, rg_track_gain,
                       rg_track_peak, rg_album_gain, rg_album_peak, has_lyrics, has_artwork, work, movement, conductor,
                       comment, mbid, added_at, updated_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?29)",
                    params![
                        path_s, folder_id, size as i64, mtime, title, album_id, tags.track_number, tags.track_total,
                        tags.disc_number, tags.disc_total, tags.year, tags.duration_secs, tags.sample_rate, tags.bit_depth,
                        tags.bitrate_kbps, tags.channels, tags.codec, rg.track_gain_db, rg.track_peak, rg.album_gain_db,
                        rg.album_peak, tags.has_lyrics, tags.has_artwork, tags.work, tags.movement, tags.conductor,
                        tags.comment, tags.musicbrainz_id, ts
                    ],
                )?;
                tx.last_insert_rowid()
            }
        };

        tx.execute("UPDATE tracks SET movement_no = ?2 WHERE id = ?1", params![id, tags.movement_no])?;

        let link = |names: &[String], role: ArtistRole| -> Result<()> {
            for (pos, name) in names.iter().enumerate() {
                tx.execute(
                    "INSERT OR IGNORE INTO artists(name, sort_name) VALUES (?1, ?2)",
                    params![name, sort_key(name, articles)],
                )?;
                let aid: i64 = tx.query_row("SELECT id FROM artists WHERE name = ?1", [name], |r| r.get(0))?;
                tx.execute(
                    "INSERT OR IGNORE INTO track_artists(track_id, artist_id, role, position) VALUES (?1, ?2, ?3, ?4)",
                    params![id, aid, role as i32, pos as i64],
                )?;
            }
            Ok(())
        };
        link(&tags.artists, ArtistRole::Artist)?;
        link(&tags.album_artists, ArtistRole::AlbumArtist)?;
        link(&tags.composers, ArtistRole::Composer)?;
        for g in &tags.genres {
            tx.execute("INSERT OR IGNORE INTO genres(name) VALUES (?1)", [g])?;
            let gid: i64 = tx.query_row("SELECT id FROM genres WHERE name = ?1", [g], |r| r.get(0))?;
            tx.execute("INSERT OR IGNORE INTO track_genres(track_id, genre_id) VALUES (?1, ?2)", params![id, gid])?;
        }
        tx.execute(
            "INSERT INTO track_fts(rowid, title, artists, album, genres, filename) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                title,
                tags.artists
                    .iter()
                    .chain(&tags.album_artists)
                    .chain(&tags.composers)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" "),
                tags.album.clone().unwrap_or_default(),
                tags.genres.join(" "),
                filename
            ],
        )?;
        Ok(id)
    }

    /// Delete tracks by id (missing or now-hidden files) and tidy up empty albums/artists.
    pub fn remove_tracks(tx: &Transaction<'_>, ids: &[i64]) -> Result<()> {
        for id in ids {
            tx.execute("DELETE FROM track_fts WHERE rowid = ?1", [id])?;
            tx.execute("DELETE FROM tracks WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    pub fn prune_orphans(tx: &Transaction<'_>) -> Result<()> {
        tx.execute_batch(
            "DELETE FROM albums WHERE id NOT IN (SELECT DISTINCT album_id FROM tracks WHERE album_id IS NOT NULL);
             DELETE FROM artists WHERE id NOT IN (SELECT DISTINCT artist_id FROM track_artists);
             DELETE FROM genres WHERE id NOT IN (SELECT DISTINCT genre_id FROM track_genres);
             DELETE FROM folders WHERE id NOT IN (SELECT DISTINCT folder_id FROM tracks);",
        )?;
        Ok(())
    }

    pub fn articles(&self) -> &[String] {
        &self.articles
    }

    // ----- reads ------------------------------------------------------------------------------

    pub fn track_count(&self) -> Result<u64> {
        Ok(self.conn.query_row("SELECT count(*) FROM tracks", [], |r| r.get::<_, i64>(0))? as u64)
    }

    pub fn track(&self, id: i64) -> Result<Option<Track>> {
        Ok(self.conn.query_row(&format!("{TRACK_SELECT} WHERE t.id = ?1"), [id], row_to_track).optional()?)
    }

    pub fn track_by_path(&self, path: &Path) -> Result<Option<Track>> {
        Ok(self
            .conn
            .query_row(&format!("{TRACK_SELECT} WHERE t.path = ?1"), [path_text(path)], row_to_track)
            .optional()?)
    }

    pub fn tracks_by_ids(&self, ids: &[i64]) -> Result<Vec<Track>> {
        let mut out = Vec::with_capacity(ids.len());
        let mut stmt = self.conn.prepare_cached(&format!("{TRACK_SELECT} WHERE t.id = ?1"))?;
        for id in ids {
            if let Some(t) = stmt.query_row([id], row_to_track).optional()? {
                out.push(t);
            }
        }
        Ok(out)
    }

    pub fn albums(&self, sort: AlbumSort) -> Result<Vec<Album>> {
        let order = match sort {
            AlbumSort::Title => "al.sort_title, al.album_artist",
            AlbumSort::Artist => "lower(al.album_artist), year, al.sort_title",
            AlbumSort::Year => "year DESC, al.sort_title",
            AlbumSort::Added => "added DESC",
            AlbumSort::PlayCount => "plays DESC, al.sort_title",
        };
        self.album_query(&format!("GROUP BY al.id ORDER BY {order}"), [])
    }

    fn album_query<P: rusqlite::Params>(&self, tail: &str, p: P) -> Result<Vec<Album>> {
        let sql = format!(
            "SELECT al.id, al.title, al.album_artist, min(t.year) AS year, count(t.id), sum(t.duration),
                    (SELECT t2.id FROM tracks t2 WHERE t2.album_id = al.id AND t2.has_artwork = 1 LIMIT 1),
                    (SELECT f.path FROM folders f WHERE f.id = (SELECT min(t5.folder_id) FROM tracks t5 WHERE t5.album_id = al.id)),
                    max(t.added_at) AS added,
                    (SELECT count(*) FROM plays p JOIN tracks t3 ON t3.id = p.track_id WHERE t3.album_id = al.id) AS plays
             FROM albums al JOIN tracks t ON t.album_id = al.id {tail}"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(p, |r| {
            let album_artist: String = r.get(2)?;
            Ok(Album {
                id: r.get(0)?,
                title: r.get(1)?,
                album_artist: if album_artist.is_empty() { "Various Artists".into() } else { album_artist },
                year: r.get(3)?,
                track_count: r.get(4)?,
                duration_secs: r.get::<_, Option<f64>>(5)?.unwrap_or(0.0),
                artwork_track_id: r.get(6)?,
                folder: r.get::<_, Option<String>>(7)?.map(PathBuf::from),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn album(&self, id: i64) -> Result<Option<Album>> {
        Ok(self.album_query("WHERE al.id = ?1 GROUP BY al.id", [id])?.into_iter().next())
    }

    pub fn album_tracks(&self, album_id: i64) -> Result<Vec<Track>> {
        self.track_query(
            &format!("{TRACK_SELECT} WHERE t.album_id = ?1 ORDER BY coalesce(t.disc_no, 1), t.track_no, t.path"),
            [album_id],
        )
    }

    pub fn artists(&self, role: ArtistRole) -> Result<Vec<Artist>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.name, count(DISTINCT ta.track_id), count(DISTINCT t.album_id)
             FROM artists a JOIN track_artists ta ON ta.artist_id = a.id AND ta.role = ?1
             JOIN tracks t ON t.id = ta.track_id
             GROUP BY a.id ORDER BY a.sort_name",
        )?;
        let rows = stmt.query_map([role as i32], |r| {
            Ok(Artist { id: r.get(0)?, name: r.get(1)?, track_count: r.get(2)?, album_count: r.get(3)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn artist_albums(&self, artist_id: i64) -> Result<Vec<Album>> {
        self.album_query(
            "WHERE al.id IN (SELECT t4.album_id FROM tracks t4 JOIN track_artists ta ON ta.track_id = t4.id WHERE ta.artist_id = ?1)
             GROUP BY al.id ORDER BY year, al.sort_title",
            [artist_id],
        )
    }

    pub fn artist_tracks(&self, artist_id: i64) -> Result<Vec<Track>> {
        self.track_query(
            &format!(
                "{TRACK_SELECT} WHERE t.id IN (SELECT track_id FROM track_artists WHERE artist_id = ?1)
                       ORDER BY al.sort_title, coalesce(t.disc_no, 1), t.track_no"
            ),
            [artist_id],
        )
    }

    /// Genre names of one track.
    pub fn track_genres(&self, track_id: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT g.name FROM genres g JOIN track_genres tg ON tg.genre_id = g.id WHERE tg.track_id = ?1 ORDER BY g.name",
        )?;
        let rows = stmt.query_map([track_id], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn genres(&self) -> Result<Vec<Genre>> {
        let mut stmt = self.conn.prepare(
            "SELECT g.id, g.name, count(tg.track_id) FROM genres g JOIN track_genres tg ON tg.genre_id = g.id
             GROUP BY g.id ORDER BY lower(g.name)",
        )?;
        let rows = stmt.query_map([], |r| Ok(Genre { id: r.get(0)?, name: r.get(1)?, track_count: r.get(2)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn genre_tracks(&self, genre_id: i64) -> Result<Vec<Track>> {
        self.track_query(
            &format!(
                "{TRACK_SELECT} WHERE t.id IN (SELECT track_id FROM track_genres WHERE genre_id = ?1)
                       ORDER BY al.sort_title, coalesce(t.disc_no, 1), t.track_no"
            ),
            [genre_id],
        )
    }

    /// Sub-folders (with track counts) and tracks directly inside `dir`.
    pub fn browse_folder(&self, dir: &Path) -> Result<(Vec<FolderEntry>, Vec<Track>)> {
        let dir_s = path_text(dir).trim_end_matches(['/', '\\']).to_string();
        let sep = if dir_s.contains('\\') && !dir_s.contains('/') { '\\' } else { '/' };
        let prefix = format!("{dir_s}{sep}");
        let mut stmt = self.conn.prepare(
            "SELECT f.path, count(t.id) FROM folders f JOIN tracks t ON t.folder_id = f.id
             WHERE f.path LIKE ?1 ESCAPE '\\' GROUP BY f.id",
        )?;
        let mut children: HashMap<String, u32> = HashMap::new();
        let rows = stmt
            .query_map([format!("{}%", like_escape(&prefix))], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))?;
        for row in rows {
            let (path, count) = row?;
            let rest = &path[prefix.len()..];
            let child = rest.split(sep).next().unwrap_or(rest);
            if !child.is_empty() {
                *children.entry(child.to_string()).or_default() += count;
            }
        }
        let mut folders: Vec<FolderEntry> = children
            .into_iter()
            .map(|(name, track_count)| FolderEntry {
                path: PathBuf::from(format!("{prefix}{name}")),
                name,
                track_count,
            })
            .collect();
        folders.sort_by_key(|a| a.name.to_lowercase());
        let tracks = self.track_query(
            &format!("{TRACK_SELECT} WHERE t.folder_id = (SELECT id FROM folders WHERE path = ?1) ORDER BY t.path"),
            [dir_s],
        )?;
        Ok((folders, tracks))
    }

    pub fn track_query<P: rusqlite::Params>(&self, sql: &str, p: P) -> Result<Vec<Track>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(p, row_to_track)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Full-text search over titles, artists, albums, genres and file names, as you type.
    pub fn search(&self, query: &str, limit: usize) -> Result<SearchResults> {
        let words: Vec<String> = query
            .split(|c: char| c.is_whitespace() || "\"*^():-+".contains(c))
            .filter(|w| !w.is_empty())
            .map(|w| format!("\"{}\"*", w.replace('"', "")))
            .collect();
        if words.is_empty() {
            return Ok(SearchResults::default());
        }
        let fts = words.join(" ");
        let tracks = self.track_query(
            &format!("{TRACK_SELECT} JOIN track_fts f ON f.rowid = t.id WHERE track_fts MATCH ?1 ORDER BY bm25(track_fts, 10.0, 5.0, 3.0, 1.0, 1.0) LIMIT ?2"),
            params![fts, limit as i64],
        )?;
        let like = format!("%{}%", like_escape(query.trim()));
        let albums = self.album_query(
            "WHERE al.title LIKE ?1 ESCAPE '\\' OR al.album_artist LIKE ?1 ESCAPE '\\' GROUP BY al.id ORDER BY al.sort_title LIMIT ?2",
            params![like, limit as i64],
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.name, count(DISTINCT ta.track_id), count(DISTINCT t.album_id)
             FROM artists a JOIN track_artists ta ON ta.artist_id = a.id JOIN tracks t ON t.id = ta.track_id
             WHERE a.name LIKE ?1 ESCAPE '\\' GROUP BY a.id ORDER BY a.sort_name LIMIT ?2",
        )?;
        let artists = stmt
            .query_map(params![like, limit as i64], |r| {
                Ok(Artist { id: r.get(0)?, name: r.get(1)?, track_count: r.get(2)?, album_count: r.get(3)? })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(SearchResults { tracks, albums, artists })
    }

    /// Store measured loudness for a track.
    pub fn set_replay_gain(&self, track_id: i64, rg: &ReplayGainInfo) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET rg_track_gain = ?2, rg_track_peak = ?3, rg_album_gain = ?4, rg_album_peak = ?5 WHERE id = ?1",
            params![track_id, rg.track_gain_db, rg.track_peak, rg.album_gain_db, rg.album_peak],
        )?;
        Ok(())
    }

    /// Refresh stored size/mtime after the app itself rewrote a file's tags.
    pub fn touch_file(&self, track_id: i64, path: &Path) -> Result<()> {
        let meta = std::fs::metadata(path)?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.conn.execute(
            "UPDATE tracks SET size = ?2, mtime = ?3 WHERE id = ?1",
            params![track_id, meta.len() as i64, mtime],
        )?;
        Ok(())
    }

    /// (track id, path, album id, has ReplayGain) for every track.
    pub fn loudness_candidates(&self) -> Result<Vec<LoudnessCandidate>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, path, album_id, rg_track_gain IS NOT NULL FROM tracks ORDER BY album_id, disc_no, track_no",
        )?;
        let rows =
            stmt.query_map([], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?), r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn health_report(&self) -> Result<HealthReport> {
        let albums = self.albums(AlbumSort::Artist)?;
        let mut report = HealthReport::default();
        let has_folder_art = |dir: &Path| {
            ["cover", "folder", "front", "album", "Cover", "Folder", "Front", "AlbumArt"]
                .iter()
                .any(|n| ["jpg", "jpeg", "png", "webp"].iter().any(|e| dir.join(format!("{n}.{e}")).exists()))
        };
        for a in &albums {
            if a.artwork_track_id.is_none() && !a.folder.as_deref().map(has_folder_art).unwrap_or(false) {
                report.albums_missing_artwork.push(a.clone());
            }
            let tracks = self.album_tracks(a.id)?;
            if tracks.len() > 1 && tracks.iter().any(|t| t.track_number.is_none()) {
                report.albums_missing_track_numbers.push(a.clone());
            }
            let mut formats: Vec<String> = tracks
                .iter()
                .map(|t| match (t.sample_rate, t.bit_depth) {
                    (Some(r), Some(b)) => format!("{:.1} kHz / {b}-bit", r as f64 / 1000.0),
                    (Some(r), None) => format!("{:.1} kHz", r as f64 / 1000.0),
                    _ => "unknown".into(),
                })
                .collect();
            formats.sort();
            formats.dedup();
            if formats.len() > 1 {
                report.albums_mixed_formats.push((a.clone(), formats));
            }
        }
        for t in self.track_query(&format!("{TRACK_SELECT} ORDER BY t.path"), [])? {
            let stem = t.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if t.artists.is_empty() || t.album.is_none() || t.title == stem {
                report.tracks_missing_tags.push(t);
            }
        }
        report.tracks_without_replaygain =
            self.conn.query_row("SELECT count(*) FROM tracks WHERE rg_track_gain IS NULL", [], |r| r.get(0))?;
        report.duplicate_groups = self.find_duplicates()?.len() as u32;
        Ok(report)
    }

    // ----- user data --------------------------------------------------------------------------

    /// Record a listen. A play counts as completed past 50% or 4 minutes (Last.fm's rule).
    pub fn record_play(&self, track_id: i64, seconds: f64, skipped: bool, context: Option<&str>) -> Result<()> {
        let duration: f64 =
            self.conn.query_row("SELECT duration FROM tracks WHERE id = ?1", [track_id], |r| r.get(0))?;
        let completed = !skipped && (seconds >= duration * 0.5 || seconds >= 240.0);
        self.conn.execute(
            "INSERT INTO plays(track_id, played_at, seconds, completed, skipped, context) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![track_id, now(), seconds, completed, skipped, context],
        )?;
        Ok(())
    }

    /// Remember where a long track was left.
    pub fn set_bookmark(&self, track_id: i64, position_secs: f64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO bookmarks(track_id, position, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(track_id) DO UPDATE SET position = excluded.position, updated_at = excluded.updated_at",
            params![track_id, position_secs, now()],
        )?;
        Ok(())
    }

    /// Kept as position 0 rather than deleted, so sync sees the clear as the newest change.
    pub fn clear_bookmark(&self, track_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE bookmarks SET position = 0, updated_at = ?2 WHERE track_id = ?1 AND position > 0",
            params![track_id, now()],
        )?;
        Ok(())
    }

    pub fn bookmark(&self, track_id: i64) -> Result<Option<f64>> {
        Ok(self
            .conn
            .query_row("SELECT position FROM bookmarks WHERE track_id = ?1 AND position > 0", [track_id], |r| r.get(0))
            .optional()?)
    }

    pub fn set_rating(&self, track_id: i64, rating: Option<u8>) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET rating = ?2, rating_at = ?3 WHERE id = ?1",
            params![track_id, rating.map(|r| r.min(10)), now()],
        )?;
        Ok(())
    }

    pub fn set_favourite(&self, track_id: i64, favourite: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET favourite = ?2, favourite_at = ?3 WHERE id = ?1",
            params![track_id, favourite, now()],
        )?;
        Ok(())
    }

    // ----- playlists --------------------------------------------------------------------------

    pub fn create_playlist(&self, name: &str, rules: Option<&str>) -> Result<i64> {
        let ts = now();
        self.conn.execute(
            "INSERT INTO playlists(name, rules, uid, created_at, updated_at)
             VALUES (?1, ?2, lower(hex(randomblob(16))), ?3, ?3)",
            params![name, rules, ts],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.name, p.rules IS NOT NULL, (SELECT count(*) FROM playlist_entries e WHERE e.playlist_id = p.id)
             FROM playlists p ORDER BY lower(p.name)",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Playlist { id: r.get(0)?, name: r.get(1)?, is_smart: r.get(2)?, track_count: r.get(3)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn rename_playlist(&self, id: i64, name: &str) -> Result<()> {
        self.conn.execute("UPDATE playlists SET name = ?2, updated_at = ?3 WHERE id = ?1", params![id, name, now()])?;
        Ok(())
    }

    pub fn delete_playlist(&self, id: i64) -> Result<()> {
        // Remember the deletion so sync removes it elsewhere instead of bringing it back.
        self.conn.execute(
            "INSERT OR REPLACE INTO playlist_tombstones(uid, deleted_at)
             SELECT uid, ?2 FROM playlists WHERE id = ?1 AND uid IS NOT NULL",
            params![id, now()],
        )?;
        self.conn.execute("DELETE FROM playlists WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Replace a static playlist's entries.
    pub fn set_playlist_entries(&mut self, id: i64, entries: &[PathBuf]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM playlist_entries WHERE playlist_id = ?1", [id])?;
        for (pos, path) in entries.iter().enumerate() {
            let p = path_text(path);
            let track_id: Option<i64> =
                tx.query_row("SELECT id FROM tracks WHERE path = ?1", [&p], |r| r.get(0)).optional()?;
            tx.execute(
                "INSERT INTO playlist_entries(playlist_id, position, track_id, path) VALUES (?1, ?2, ?3, ?4)",
                params![id, pos as i64, track_id, p],
            )?;
        }
        tx.execute("UPDATE playlists SET updated_at = ?2 WHERE id = ?1", params![id, now()])?;
        tx.commit()?;
        Ok(())
    }

    pub fn append_to_playlist(&mut self, id: i64, entries: &[PathBuf]) -> Result<()> {
        let mut all = self.playlist_paths(id)?;
        all.extend_from_slice(entries);
        self.set_playlist_entries(id, &all)
    }

    pub fn playlist_paths(&self, id: i64) -> Result<Vec<PathBuf>> {
        let mut stmt =
            self.conn.prepare("SELECT path FROM playlist_entries WHERE playlist_id = ?1 ORDER BY position")?;
        let rows = stmt.query_map([id], |r| Ok(PathBuf::from(r.get::<_, String>(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Tracks of a playlist: static entries, or the smart rules evaluated now.
    pub fn playlist_tracks(&self, id: i64) -> Result<Vec<Track>> {
        let rules: Option<String> =
            self.conn.query_row("SELECT rules FROM playlists WHERE id = ?1", [id], |r| r.get(0))?;
        if let Some(json) = rules {
            let rules: super::rules::SmartRules =
                serde_json::from_str(&json).map_err(|e| crate::Error::Other(format!("bad rules: {e}")))?;
            return self.evaluate_rules(&rules);
        }
        self.track_query(
            &format!("{TRACK_SELECT} JOIN playlist_entries e ON e.track_id = t.id WHERE e.playlist_id = ?1 ORDER BY e.position"),
            [id],
        )
    }

    // ----- duplicates -------------------------------------------------------------------------

    /// Groups of probable duplicates: same normalised title and first artist, durations within
    /// 2 s. Each group is sorted best quality first (lossless, bit depth, sample rate, bitrate).
    pub fn find_duplicates(&self) -> Result<Vec<Vec<Track>>> {
        let all = self.track_query(&format!("{TRACK_SELECT} ORDER BY t.id"), [])?;
        let norm = |s: &str| -> String {
            let s = s.to_lowercase();
            // Drop bracketed suffixes like "(Remastered 2011)" and punctuation.
            let base = s.split(['(', '[']).next().unwrap_or(&s);
            base.chars().filter(|c| c.is_alphanumeric()).collect()
        };
        let mut groups: HashMap<(String, String), Vec<Track>> = HashMap::new();
        for t in all {
            let key = (norm(&t.title), t.artists.first().map(|a| norm(a)).unwrap_or_default());
            if key.0.is_empty() {
                continue;
            }
            groups.entry(key).or_default().push(t);
        }
        let quality = |t: &Track| -> (bool, u32, u32, u32) {
            let lossless = ["Flac", "Wav", "Aiff", "Ape", "WavPack"].iter().any(|c| t.codec.contains(c))
                || (t.codec.contains("Mp4") && t.bit_depth.is_some());
            (lossless, t.bit_depth.unwrap_or(0), t.sample_rate.unwrap_or(0), t.bitrate_kbps.unwrap_or(0))
        };
        let mut out = Vec::new();
        for (_, mut tracks) in groups {
            if tracks.len() < 2 {
                continue;
            }
            tracks.sort_by_key(|t| std::cmp::Reverse(quality(t)));
            // Split into clusters of similar duration.
            let mut clusters: Vec<Vec<Track>> = Vec::new();
            for t in tracks {
                match clusters.iter_mut().find(|c| (c[0].duration_secs - t.duration_secs).abs() <= 2.0) {
                    Some(c) => c.push(t),
                    None => clusters.push(vec![t]),
                }
            }
            out.extend(clusters.into_iter().filter(|c| c.len() > 1));
        }
        out.sort_by(|a, b| a[0].title.to_lowercase().cmp(&b[0].title.to_lowercase()));
        Ok(out)
    }

    /// Move play history, rating and favourite from duplicates onto the kept track.
    pub fn merge_duplicates(&mut self, keep: i64, others: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in others {
            tx.execute("UPDATE plays SET track_id = ?1 WHERE track_id = ?2", params![keep, id])?;
            tx.execute(
                "UPDATE tracks SET rating = coalesce(rating, (SELECT rating FROM tracks WHERE id = ?2)),
                   favourite = max(favourite, (SELECT favourite FROM tracks WHERE id = ?2)) WHERE id = ?1",
                params![keep, id],
            )?;
            tx.execute("UPDATE playlist_entries SET track_id = ?1, path = (SELECT path FROM tracks WHERE id = ?1) WHERE track_id = ?2", params![keep, id])?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// A path as stored in the database. On Windows, `/` and `\` both separate folders, so they're
/// unified to `\`: a path typed or read from a playlist with `/` then finds the scanned track.
pub(crate) fn path_text(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        s.replace('/', "\\")
    } else {
        s.into_owned()
    }
}

pub(crate) fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// (track id, path, album id, already has ReplayGain)
pub type LoudnessCandidate = (i64, PathBuf, Option<i64>, bool);

#[cfg(test)]
mod tests {

    #[test]
    fn upgrades_a_v3_library_for_sync() {
        let conn = Connection::open_in_memory().unwrap();
        let v3 = SCHEMA
            .replace("    rating_at INTEGER, favourite_at INTEGER,   -- when last changed (sync: newest wins)\n", "")
            .replace(",\n    origin TEXT,          -- device id a synced play came from; NULL = played here\n    origin_id INTEGER     -- its id on that device\n", "\n")
            .replace("    uid TEXT,                        -- stable id across devices (sync)\n", "");
        assert!(!v3.contains("rating_at") && !v3.contains("origin_id") && !v3.contains("uid TEXT"));
        conn.execute_batch(&v3).unwrap();
        conn.execute_batch(super::super::features::SCHEMA).unwrap();
        conn.execute_batch(
            "PRAGMA user_version = 3;
             INSERT INTO folders(id, path) VALUES (1, '/m');
             INSERT INTO tracks(path, folder_id, size, mtime, title, duration, codec, added_at, updated_at, rating, favourite)
             VALUES ('/m/a.flac', 1, 10, 12345, 'A', 1.0, 'flac', 0, 0, 8, 1);
             INSERT INTO playlists(name, created_at, updated_at) VALUES ('Old', 5, 5), ('Older', 4, 4);
             INSERT INTO plays(track_id, played_at, seconds, completed, skipped) VALUES (1, 100, 1.0, 1, 0);",
        )
        .unwrap();
        let lib = Library::init(conn).unwrap();
        let (r_at, f_at, mtime): (i64, i64, i64) = lib
            .conn
            .query_row("SELECT rating_at, favourite_at, mtime FROM tracks", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!((r_at, f_at), (1, 1), "existing marks lose to any later change elsewhere");
        assert_eq!(mtime, 12345, "no re-scan needed for v4");
        let uids: Vec<String> = lib
            .conn
            .prepare("SELECT uid FROM playlists")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        assert_eq!(uids.len(), 2);
        assert!(uids.iter().all(|u| u.len() == 32) && uids[0] != uids[1]);
        // Existing plays export as this device's.
        let b = lib.export_sync(0).unwrap();
        assert_eq!(b.plays.len(), 1);
        assert_eq!(b.plays[0].origin, lib.device_id().unwrap());
        assert_eq!(b.playlists.len(), 2);
        assert_eq!(b.marks[0].rating, Some(8));
    }

    #[test]
    fn upgrades_a_v2_library() {
        // A v2 database: same schema minus movement_no, the work index and track_features.
        let conn = Connection::open_in_memory().unwrap();
        let v2 = SCHEMA
            .replace("    movement_no INTEGER,\n", "")
            .replace("CREATE INDEX IF NOT EXISTS tracks_work ON tracks(work, album_id);", "");
        conn.execute_batch(&v2).unwrap();
        conn.execute_batch(
            "PRAGMA user_version = 2;
             INSERT INTO folders(id, path) VALUES (1, '/m');
             INSERT INTO tracks(path, folder_id, size, mtime, title, duration, codec, added_at, updated_at)
             VALUES ('/m/a.flac', 1, 10, 12345, 'A', 1.0, 'flac', 0, 0);",
        )
        .unwrap();
        let lib = Library::init(conn).unwrap();
        let (mtime, mv): (i64, Option<i64>) =
            lib.conn.query_row("SELECT mtime, movement_no FROM tracks", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((mtime, mv), (0, None), "tags re-read on next scan");
        let version: i32 = lib.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(lib.features_coverage().unwrap(), (0, 1));
        // The row is still readable. By id: lookups by path use `\` on Windows, the row above has `/`.
        let t = lib.tracks_by_ids(&[1]).unwrap().remove(0);
        assert_eq!(t.title, "A");
    }

    use super::*;

    #[test]
    fn sort_key_ignores_articles() {
        let a: Vec<String> = DEFAULT_ARTICLES.iter().map(|s| s.to_string()).collect();
        assert_eq!(sort_key("The Beatles", &a), "beatles");
        assert_eq!(sort_key("L'Impératrice", &a), "impératrice");
        assert_eq!(sort_key("The", &a), "the");
        assert_eq!(sort_key("Theory of a Deadman", &a), "theory of a deadman");
    }
}
