//! The app-facing facade. The Flutter bridge (and any other front end) owns one [`Core`]:
//! library + player + settings persistence + automatic play-history recording.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;

use crate::decode::AudioFormat;
use crate::dsp::eq::EqSettings;
use crate::dsp::presets;
use crate::engine::{
    Backend, EngineSettings, EnqueuePosition, Player, PlayerConfig, PlayerEvent, PlayerStatus, QueueItem, SleepTimer,
};
use crate::error::{Error, Result};
use crate::library::{self, backup, m3u, Library, ScanOptions, ScanReport, TagEdit, Track};
use crate::lyrics::{self, Lyrics};

const KEY_ENGINE: &str = "engine_settings";
const KEY_SCAN: &str = "scan_options";
const KEY_PRESETS: &str = "eq_user_presets";
const KEY_QUEUE: &str = "saved_queue";
const KEY_BOOKMARK_MIN: &str = "bookmark_min_secs";
const KEY_EQ_PROFILES: &str = "eq_profiles";
const KEY_ONLINE_LYRICS: &str = "online_lyrics";
const KEY_LYRICS_URL: &str = "lyrics_base_url";
const KEY_LYRICS_IN_METADATA: &str = "lyrics_in_metadata";

/// Tracks at least this long remember their position (DJ mixes, audiobooks, live sets).
pub const DEFAULT_BOOKMARK_MIN_SECS: f64 = 20.0 * 60.0;

fn bookmark_min(lib: &Library) -> f64 {
    lib.get_json(KEY_BOOKMARK_MIN).ok().flatten().unwrap_or(DEFAULT_BOOKMARK_MIN_SECS)
}

/// Events for the UI: player events plus library notifications.
/// Where edited lyrics are saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsTarget {
    /// `song.lrc` next to `song.flac`: works for every format, travels with the folder.
    Sidecar,
    /// Inside the file's tags: travels with the file.
    Embedded,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum CoreEvent {
    Player {
        event: PlayerEvent,
    },
    ScanProgress {
        phase: String,
        done: u32,
        total: u32,
    },
    ScanFinished {
        report: ScanReport,
    },
    PlayRecorded {
        track_id: i64,
        completed: bool,
    },
    /// Progress of a background library job ("loudness", "quality", "verify").
    JobProgress {
        job: String,
        done: u32,
        total: u32,
    },
    /// Data from another device was merged (play counts, ratings, playlists may have changed).
    Synced {
        device_name: String,
        report: library::sync::SyncReport,
    },
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct LoudnessReport {
    pub tracks_scanned: u32,
    pub tags_written: u32,
    pub failed: Vec<(PathBuf, String)>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct AnalysisReport {
    pub analyzed: u32,
    pub failed: Vec<(PathBuf, String)>,
}

/// A track flagged by a library check.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Finding {
    pub track: Track,
    pub detail: String,
}

/// Where EQ presets apply automatically. Values are preset names (built-in or user).
/// Priority: device, then album, then genre, then the default EQ.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EqProfiles {
    /// Output device name → preset.
    #[serde(default)]
    pub devices: std::collections::BTreeMap<String, String>,
    /// Album id → preset.
    #[serde(default)]
    pub albums: std::collections::BTreeMap<i64, String>,
    /// Genre (case-insensitive) → preset.
    #[serde(default)]
    pub genres: std::collections::BTreeMap<String, String>,
}

/// Profiles with presets resolved, for building queue items.
struct ResolvedProfiles {
    profiles: EqProfiles,
    presets: Vec<EqSettings>,
}

impl ResolvedProfiles {
    fn preset(&self, name: &str) -> Option<EqSettings> {
        self.presets.iter().find(|p| p.name == name).map(|p| EqSettings { enabled: true, ..p.clone() })
    }

    fn eq_for_track(&self, lib: &Library, t: &Track) -> Option<EqSettings> {
        if let Some(name) = t.album_id.and_then(|a| self.profiles.albums.get(&a)) {
            return self.preset(name);
        }
        if self.profiles.genres.is_empty() {
            return None;
        }
        let genres = lib.track_genres(t.id).unwrap_or_default();
        genres
            .iter()
            .find_map(|g| self.profiles.genres.iter().find(|(k, _)| k.eq_ignore_ascii_case(g)).map(|(_, v)| v))
            .and_then(|name| self.preset(name))
    }

    fn eq_for_device(&self, device: Option<&str>) -> Option<EqSettings> {
        device.and_then(|d| self.profiles.devices.get(d)).and_then(|name| self.preset(name))
    }
}

fn resolve_profiles(lib: &Library) -> ResolvedProfiles {
    let mut presets = presets::builtin();
    presets.extend(lib.get_json::<Vec<EqSettings>>(KEY_PRESETS).ok().flatten().unwrap_or_default());
    ResolvedProfiles { profiles: lib.get_json(KEY_EQ_PROFILES).ok().flatten().unwrap_or_default(), presets }
}

/// Record a play and update the long-track bookmark for a track that stopped being heard.
fn record_listen(lib: &Library, prev: &crate::engine::PreviousTrack, tx: &Sender<CoreEvent>) {
    let Some(id) = prev.track_id else { return };
    let secs = prev.played_secs;
    let full = prev.duration_secs.map(|d| secs >= d - 0.5).unwrap_or(false);
    let skipped = !full && secs < 30.0;
    let completed = !skipped && (prev.duration_secs.map(|d| secs >= d * 0.5).unwrap_or(false) || secs >= 240.0);
    if secs >= 1.0 && lib.record_play(id, secs, skipped, None).is_ok() {
        let _ = tx.send(CoreEvent::PlayRecorded { track_id: id, completed });
    }
    // Long tracks: remember where we stopped, forget once finished.
    if let Some(d) = prev.duration_secs.filter(|d| *d >= bookmark_min(lib)) {
        let r = if worth_bookmarking(secs, d) { lib.set_bookmark(id, secs) } else { lib.clear_bookmark(id) };
        if let Err(e) = r {
            log::warn!("bookmark: {e}");
        }
    }
}

/// A position is worth remembering unless it's at the very start or practically the end.
fn worth_bookmarking(secs: f64, duration: f64) -> bool {
    secs >= (duration * 0.01).min(5.0) && secs < duration - (duration * 0.05).min(30.0)
}

/// Apply the EQ bound to the current output device (or remove a stale one).
fn apply_device_eq(lib: &Library, player: &Player) {
    let device = player.status().device;
    let wanted = resolve_profiles(lib).eq_for_device(device.as_deref());
    if player.status().settings.device_eq != wanted {
        player.update_settings(|s| s.device_eq = wanted);
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SavedQueue {
    items: Vec<QueueItem>,
    index: usize,
    position_secs: f64,
}

/// Library + player, ready for a UI.
pub struct Core {
    data_dir: PathBuf,
    library: Arc<Mutex<Library>>,
    player: Arc<Player>,
    events_tx: Sender<CoreEvent>,
    events_rx: Receiver<CoreEvent>,
    pump: Option<JoinHandle<()>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    media_controls: Mutex<Option<crate::media_controls::MediaControlsHandle>>,
    /// Set by cancel_jobs(); long library jobs check it between tracks.
    cancel: std::sync::atomic::AtomicBool,
    #[cfg(feature = "remote")]
    remote: Mutex<Option<crate::remote::RemoteHandle>>,
}

impl Core {
    /// Open (or create) the library in `data_dir` and start the player on the system output,
    /// falling back to a silent output when no device is available.
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(data_dir, None)
    }

    /// Like [`open`](Self::open) with an explicit backend (tests use `Backend::Null`).
    pub fn open_with(data_dir: impl AsRef<Path>, backend: Option<Backend>) -> Result<Self> {
        let data_dir = data_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&data_dir)?;
        let restored = apply_pending_restore(&data_dir)?;
        let library = Library::open(data_dir.join("library.db"))?;
        if restored {
            library.take_new_sync_identity()?;
        }
        let settings: EngineSettings = library.get_json(KEY_ENGINE)?.unwrap_or_default();
        let backend = backend.unwrap_or_else(default_backend);
        let player = match Player::new(PlayerConfig { backend, buffer_ms: 300, settings: settings.clone() }) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("no audio output ({e}); using a silent output");
                Player::new(PlayerConfig {
                    backend: Backend::Null { format: AudioFormat { sample_rate: 48_000, channels: 2 }, realtime: true },
                    buffer_ms: 300,
                    settings,
                })?
            }
        };
        let (events_tx, events_rx) = unbounded();
        let mut core = Self {
            data_dir,
            library: Arc::new(Mutex::new(library)),
            player: Arc::new(player),
            events_tx,
            events_rx,
            pump: None,
            stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            media_controls: Mutex::new(None),
            cancel: std::sync::atomic::AtomicBool::new(false),
            #[cfg(feature = "remote")]
            remote: Mutex::new(None),
        };
        core.start_pump();
        apply_device_eq(&core.library.lock(), &core.player);
        core.restore_queue();
        Ok(core)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn player(&self) -> &Player {
        &self.player
    }

    /// Run `f` with the library locked.
    pub fn with_library<T>(&self, f: impl FnOnce(&mut Library) -> Result<T>) -> Result<T> {
        f(&mut self.library.lock())
    }

    /// Next UI event, waiting up to `timeout`.
    pub fn next_event(&self, timeout: Duration) -> Option<CoreEvent> {
        self.events_rx.recv_timeout(timeout).ok()
    }

    /// Forwards player events and records plays when the audible track changes.
    fn start_pump(&mut self) {
        let player = self.player.clone();
        let library = self.library.clone();
        let tx = self.events_tx.clone();
        let stop = self.stop.clone();
        self.pump = Some(
            std::thread::Builder::new()
                .name("waveline-events".into())
                .spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Acquire) {
                        let Some(ev) = player.wait_event(Duration::from_millis(250)) else { continue };
                        let finished_track = match &ev {
                            PlayerEvent::TrackChanged { previous: Some(prev), .. } => Some(*prev),
                            PlayerEvent::Stopped { previous: Some(prev) } => Some(*prev),
                            _ => None,
                        };
                        if let Some(prev) = finished_track {
                            record_listen(&library.lock(), &prev, &tx);
                        }
                        if matches!(ev, PlayerEvent::OutputChanged { .. }) {
                            apply_device_eq(&library.lock(), &player);
                        }
                        let _ = tx.send(CoreEvent::Player { event: ev });
                    }
                })
                .expect("spawn event pump"),
        );
    }

    // ----- settings ---------------------------------------------------------------------------

    pub fn engine_settings(&self) -> EngineSettings {
        self.player.status().settings
    }

    pub fn set_engine_settings(&self, s: EngineSettings) -> Result<()> {
        self.library.lock().set_json(KEY_ENGINE, &s)?;
        self.player.set_settings(s);
        Ok(())
    }

    pub fn update_engine_settings(&self, f: impl FnOnce(&mut EngineSettings)) -> Result<EngineSettings> {
        let mut s = self.engine_settings();
        f(&mut s);
        self.set_engine_settings(s.clone())?;
        Ok(s)
    }

    pub fn scan_options(&self) -> Result<ScanOptions> {
        Ok(self.library.lock().get_json(KEY_SCAN)?.unwrap_or_else(|| ScanOptions::new(Vec::new())))
    }

    pub fn set_scan_options(&self, o: &ScanOptions) -> Result<()> {
        self.library.lock().set_json(KEY_SCAN, o)
    }

    // ----- library ----------------------------------------------------------------------------

    /// Scan with the saved options. Progress arrives as `CoreEvent::ScanProgress`.
    pub fn scan(&self) -> Result<ScanReport> {
        let opts = self.scan_options()?;
        let tx = self.events_tx.clone();
        let report = {
            let mut lib = self.library.lock();
            library::scan(&mut lib, &opts, |p| {
                let _ = tx.send(CoreEvent::ScanProgress { phase: p.phase.to_string(), done: p.done, total: p.total });
            })?
        };
        let _ = self.events_tx.send(CoreEvent::ScanFinished { report: report.clone() });
        Ok(report)
    }

    /// Edit tags of several files, then refresh them in the library.
    pub fn edit_tags(&self, paths: &[PathBuf], edit: &TagEdit) -> Result<ScanReport> {
        for p in paths {
            library::tags::write(p, edit)?;
        }
        let mut opts = self.scan_options()?;
        let mut report = ScanReport::default();
        // Re-read just these files.
        let mut lib = self.library.lock();
        let split = std::mem::take(&mut opts.split);
        let articles = lib.articles().to_vec();
        let tx = lib.transaction()?;
        for p in paths {
            let meta = std::fs::metadata(p)?;
            let mtime = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let tags = library::tags::read(p, &split)?;
            Library::upsert_track(&tx, &articles, p, meta.len(), mtime, &tags)?;
            report.updated += 1;
        }
        Library::prune_orphans(&tx)?;
        tx.commit()?;
        Ok(report)
    }

    pub fn artwork(&self, track_id: i64) -> Result<Option<(String, Vec<u8>)>> {
        track_artwork(&self.library, track_id)
    }

    /// Lyrics from a sidecar `.lrc`, the file's tags, the lyrics cache, or (only when the user
    /// enabled it) LRCLIB.
    pub fn lyrics(&self, track_id: i64) -> Result<Option<Lyrics>> {
        let (track, online, base) = {
            let lib = self.library.lock();
            let Some(t) = lib.track(track_id)? else { return Ok(None) };
            let online: bool = lib.get_json(KEY_ONLINE_LYRICS)?.unwrap_or(false);
            let base: String =
                lib.get_json(KEY_LYRICS_URL)?.unwrap_or_else(|| crate::lyrics_online::DEFAULT_BASE_URL.to_string());
            (t, online, base)
        };
        if let Some(l) = lyrics::for_file(&track.path) {
            return Ok(Some(l));
        }
        let client = crate::lyrics_online::LyricsClient::new(base, self.data_dir.join("lyrics"));
        let key = track_id.to_string();
        if !online {
            return Ok(client.cached(&key));
        }
        let Some(artist) = track.artists.first().cloned() else { return Ok(client.cached(&key)) };
        let q = crate::lyrics_online::LyricsQuery {
            artist,
            title: track.title.clone(),
            album: track.album.clone(),
            duration_secs: track.duration_secs,
        };
        match client.get(&key, &q) {
            Ok(l) => Ok(l),
            Err(e) => {
                log::warn!("{e}");
                Ok(None)
            }
        }
    }

    /// Save edited lyrics (LRC or plain text) for a track.
    ///
    /// `Sidecar` writes `<file>.lrc` next to the audio (atomic replace). `Embedded` writes the
    /// file's lyrics tag; an existing sidecar would hide it, so it is renamed to `.lrc.bak`
    /// rather than deleted. Empty text removes the lyrics from that place (a removed sidecar is
    /// also kept as `.lrc.bak`). Returns where the lyrics will now be read from.
    pub fn save_lyrics(&self, track_id: i64, text: &str, target: LyricsTarget) -> Result<Option<Lyrics>> {
        let track = self.library.lock().track(track_id)?.ok_or_else(|| Error::Other("no such track".into()))?;
        let path = track.path.clone();
        let sidecar = path.with_extension("lrc");
        let backup = path.with_extension("lrc.bak");
        let text = text.trim();
        match target {
            LyricsTarget::Sidecar => {
                if text.is_empty() {
                    if sidecar.exists() {
                        std::fs::rename(&sidecar, &backup)?;
                    }
                } else {
                    let tmp = path.with_extension("lrc.tmp");
                    std::fs::write(&tmp, format!("{text}\n"))?;
                    std::fs::rename(&tmp, &sidecar)?;
                }
            }
            LyricsTarget::Embedded => {
                let edit = TagEdit::default().set(library::TagField::Lyrics, text);
                self.edit_tags(std::slice::from_ref(&path), &edit)?;
                if sidecar.exists() {
                    std::fs::rename(&sidecar, &backup)?;
                }
            }
        }
        crate::lyrics_online::LyricsClient::new(String::new(), self.data_dir.join("lyrics"))
            .forget(&track_id.to_string());
        Ok(lyrics::for_file(&path))
    }

    /// Allow looking up lyrics on LRCLIB (sends artist, title, album and duration).
    pub fn set_online_lyrics(&self, enabled: bool) -> Result<()> {
        self.library.lock().set_json(KEY_ONLINE_LYRICS, &enabled)
    }

    pub fn online_lyrics(&self) -> Result<bool> {
        Ok(self.library.lock().get_json(KEY_ONLINE_LYRICS)?.unwrap_or(false))
    }

    pub fn import_m3u(&self, path: &Path, name: Option<&str>) -> Result<i64> {
        let entries = m3u::read(path)?;
        let name = name.map(String::from).unwrap_or_else(|| {
            path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Playlist".into())
        });
        let mut lib = self.library.lock();
        let id = lib.create_playlist(&name, None)?;
        lib.set_playlist_entries(id, &entries.into_iter().map(|e| e.path).collect::<Vec<_>>())?;
        Ok(id)
    }

    pub fn export_m3u(&self, playlist_id: i64, path: &Path, relative: bool) -> Result<()> {
        let tracks = self.library.lock().playlist_tracks(playlist_id)?;
        let entries: Vec<m3u::M3uEntry> = tracks
            .into_iter()
            .map(|t| m3u::M3uEntry {
                duration_secs: Some(t.duration_secs),
                title: Some(format!("{} - {}", t.artists.join(", "), t.title)),
                path: t.path,
            })
            .collect();
        m3u::write(path, &entries, relative)
    }

    pub fn backup_to(&self, dest: &Path) -> Result<()> {
        self.save_queue();
        backup::create(&self.library.lock(), dest)
    }

    /// Restore a backup the next time the library opens (the open database can't be replaced
    /// underneath the running app). `remap` rewrites path prefixes, e.g. a phone's
    /// `/storage/emulated/0/Music` to `/home/me/Music`. The app should then restart.
    pub fn stage_restore(&self, backup_file: &Path, remap: &[(String, String)]) -> Result<()> {
        // Check it now, so a wrong file is reported straight away.
        {
            let c = rusqlite::Connection::open_with_flags(backup_file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            c.query_row("SELECT count(*) FROM tracks", [], |r| r.get::<_, i64>(0))
                .map_err(|_| Error::Other(format!("{} is not a Waveline backup", backup_file.display())))?;
        }
        std::fs::copy(backup_file, self.data_dir.join(PENDING_RESTORE))?;
        write_json_atomic(&self.data_dir.join(PENDING_REMAP), &remap.to_vec())
    }

    // ----- system media controls (desktop) ---------------------------------------------------

    /// Register with the OS media controls (MPRIS / SMTC / Now Playing). On Windows `hwnd` is the
    /// app window; `None` finds the Flutter window.
    pub fn enable_media_controls(&self, hwnd: Option<usize>) -> Result<()> {
        let lyrics_in_metadata = self.library.lock().get_json(KEY_LYRICS_IN_METADATA)?.unwrap_or(false);
        let handle = crate::media_controls::start(
            self.player.clone(),
            Some(self.library.clone()),
            crate::media_controls::MediaControlsConfig {
                dbus_name: "waveline".into(),
                display_name: "Waveline".into(),
                cover_dir: self.data_dir.join("covers"),
                lyrics_cache_dir: Some(self.data_dir.join("lyrics")),
                hwnd,
                lyrics_in_metadata,
            },
        )?;
        *self.media_controls.lock() = Some(handle);
        Ok(())
    }

    pub fn disable_media_controls(&self) {
        *self.media_controls.lock() = None;
    }

    /// Show the current synced-lyric line as the track title in system media controls.
    pub fn set_lyrics_in_metadata(&self, on: bool) -> Result<()> {
        self.library.lock().set_json(KEY_LYRICS_IN_METADATA, &on)?;
        if let Some(h) = self.media_controls.lock().as_ref() {
            h.set_lyrics_in_metadata(on);
        }
        Ok(())
    }

    pub fn lyrics_in_metadata(&self) -> Result<bool> {
        Ok(self.library.lock().get_json(KEY_LYRICS_IN_METADATA)?.unwrap_or(false))
    }

    // ----- library jobs ------------------------------------------------------------------------

    fn job_progress(&self, job: &str, done: usize, total: usize) {
        let _ = self.events_tx.send(CoreEvent::JobProgress { job: job.into(), done: done as u32, total: total as u32 });
    }

    /// Measure loudness (EBU R128 → ReplayGain 2.0) album by album. `only_missing` skips albums
    /// whose tracks all have values. `write_tags` also saves the values into the files.
    pub fn scan_loudness(&self, only_missing: bool, write_tags: bool) -> Result<LoudnessReport> {
        let rows = self.library.lock().loudness_candidates()?;
        // Group by album; tracks without an album are scanned on their own.
        let mut groups: Vec<Vec<(i64, PathBuf, bool)>> = Vec::new();
        let mut album_index: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
        for (id, path, album, has) in rows {
            match album {
                Some(a) => {
                    let g = *album_index.entry(a).or_insert_with(|| {
                        groups.push(Vec::new());
                        groups.len() - 1
                    });
                    groups[g].push((id, path, has));
                }
                None => groups.push(vec![(id, path, has)]),
            }
        }
        if only_missing {
            groups.retain(|g| g.iter().any(|(_, _, has)| !has));
        }
        let total: usize = groups.iter().map(|g| g.len()).sum();
        let mut report = LoudnessReport::default();
        let mut done = 0;
        self.job_progress("loudness", 0, total);
        for g in groups {
            let paths: Vec<&Path> = g.iter().map(|(_, p, _)| p.as_path()).collect();
            match crate::dsp::loudness::scan_album(&paths) {
                Ok(infos) => {
                    let lib = self.library.lock();
                    for ((id, path, _), rg) in g.iter().zip(&infos) {
                        lib.set_replay_gain(*id, rg)?;
                        report.tracks_scanned += 1;
                        if write_tags {
                            let edit = TagEdit::default()
                                .set(
                                    library::TagField::ReplayGainTrackGain,
                                    format!("{:+.2} dB", rg.track_gain_db.unwrap_or(0.0)),
                                )
                                .set(
                                    library::TagField::ReplayGainTrackPeak,
                                    format!("{:.6}", rg.track_peak.unwrap_or(0.0)),
                                )
                                .set(
                                    library::TagField::ReplayGainAlbumGain,
                                    format!("{:+.2} dB", rg.album_gain_db.unwrap_or(0.0)),
                                )
                                .set(
                                    library::TagField::ReplayGainAlbumPeak,
                                    format!("{:.6}", rg.album_peak.unwrap_or(0.0)),
                                );
                            match library::tags::write(path, &edit) {
                                Ok(()) => {
                                    report.tags_written += 1;
                                    let _ = lib.touch_file(*id, path);
                                }
                                Err(e) => report.failed.push((path.clone(), e.to_string())),
                            }
                        }
                    }
                }
                Err(e) => {
                    for (_, path, _) in &g {
                        report.failed.push((path.clone(), e.to_string()));
                    }
                }
            }
            done += g.len();
            self.job_progress("loudness", done, total);
        }
        Ok(report)
    }

    // ----- sync between devices -----------------------------------------------------------------

    pub fn device_name(&self) -> Result<String> {
        self.library.lock().device_name()
    }

    pub fn set_device_name(&self, name: &str) -> Result<()> {
        self.library.lock().set_device_name(name)
    }

    /// Write everything another device needs to a file (to carry over by hand).
    pub fn export_sync_file(&self, path: &Path) -> Result<()> {
        let bundle = self.library.lock().export_sync(0)?;
        write_json_atomic(path, &bundle)
    }

    /// Merge a file written by [`Core::export_sync_file`] on another device.
    pub fn import_sync_file(&self, path: &Path) -> Result<library::sync::SyncReport> {
        let bundle: library::sync::SyncBundle = read_json(path)?;
        let report = self.library.lock().import_sync(&bundle)?;
        self.synced(&bundle.device_name, &report);
        Ok(report)
    }

    /// Sync through a shared folder (Syncthing, Nextcloud, Dropbox, a USB stick…): writes this
    /// device's file there and merges every other device's file that changed since last time.
    /// Run it on each device whenever convenient; the order doesn't matter.
    pub fn sync_folder(&self, dir: &Path) -> Result<Vec<(String, library::sync::SyncReport)>> {
        std::fs::create_dir_all(dir)?;
        let me = self.library.lock().device_id()?;
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            let Some(peer) = name.strip_suffix(".waveline-sync.json") else { continue };
            if peer == me {
                continue;
            }
            // Skip files unchanged since we last merged them (cheap check before parsing).
            let modified = std::fs::metadata(&path)?
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let key = format!("sync_folder_seen:{peer}");
            let seen: i64 = self.library.lock().get_setting(&key)?.and_then(|v| v.parse().ok()).unwrap_or(-1);
            if modified == seen {
                continue;
            }
            let bundle: library::sync::SyncBundle = match read_json(&path) {
                Ok(b) => b,
                Err(e) => {
                    // Half-synced by the file sync tool, or from a newer version: try next time.
                    log::warn!("sync folder: skipping {}: {e}", path.display());
                    continue;
                }
            };
            let report = {
                let mut lib = self.library.lock();
                let r = lib.import_sync(&bundle)?;
                lib.set_setting(&key, &modified.to_string())?;
                r
            };
            self.synced(&bundle.device_name, &report);
            out.push((bundle.device_name, report));
        }
        // Ours goes last, so it already includes what we just merged (other devices pick up
        // each other's changes through us too).
        let bundle = self.library.lock().export_sync(0)?;
        // Rewrite our file only when its content changed, so other devices (and the file sync
        // tool) don't redo work for nothing.
        let own = dir.join(format!("{me}.waveline-sync.json"));
        let unchanged = read_json::<library::sync::SyncBundle>(&own)
            .map(|old| library::sync::SyncBundle { created_at: old.created_at, ..bundle.clone() } == old)
            .unwrap_or(false);
        if !unchanged {
            write_json_atomic(&own, &bundle)?;
        }
        Ok(out)
    }

    /// Sync directly with another device on the LAN that has Remote control turned on (its
    /// address and PIN are shown there). Both devices end up with everything.
    #[cfg(feature = "remote")]
    pub fn sync_with_device(&self, url: &str, pin: &str) -> Result<PeerSyncReport> {
        let r = crate::remote::sync_with(&self.library, url, pin)?;
        self.synced(&r.device_name, &r.received);
        Ok(r)
    }

    fn synced(&self, device_name: &str, report: &library::sync::SyncReport) {
        if report.changed() {
            let _ =
                self.events_tx.send(CoreEvent::Synced { device_name: device_name.to_string(), report: report.clone() });
        }
    }

    // ----- LAN remote --------------------------------------------------------------------------

    /// Start the browser remote on `port` (0 = any free port) with a fresh PIN. Restarting
    /// changes the PIN and logs out every browser.
    #[cfg(feature = "remote")]
    pub fn start_remote(&self, port: u16) -> Result<crate::remote::RemoteInfo> {
        let mut slot = self.remote.lock();
        *slot = None; // stop the old one first so the port is free
        let tx = self.events_tx.clone();
        let on_sync: crate::remote::OnSync = std::sync::Arc::new(move |name, report| {
            if report.changed() {
                let _ = tx.send(CoreEvent::Synced { device_name: name.to_string(), report: report.clone() });
            }
        });
        let handle = crate::remote::start(self.player.clone(), self.library.clone(), port, on_sync)?;
        let info = handle.info().clone();
        *slot = Some(handle);
        Ok(info)
    }

    #[cfg(feature = "remote")]
    pub fn stop_remote(&self) {
        *self.remote.lock() = None;
    }

    #[cfg(feature = "remote")]
    pub fn remote_info(&self) -> Option<crate::remote::RemoteInfo> {
        self.remote.lock().as_ref().map(|h| h.info().clone())
    }

    // ----- classical -----------------------------------------------------------------------------

    pub fn works(&self, composer: Option<&str>) -> Result<Vec<library::Work>> {
        self.library.lock().works(composer)
    }

    pub fn work_tracks(&self, work: &str, album_id: Option<i64>) -> Result<Vec<Track>> {
        self.library.lock().work_tracks(work, album_id)
    }

    /// Play every movement of a recording in order, starting at movement `start` (0-based).
    pub fn play_work(&self, work: &str, album_id: Option<i64>, start: usize) -> Result<()> {
        let items = {
            let lib = self.library.lock();
            let tracks = lib.work_tracks(work, album_id)?;
            self.queue_items(&lib, &tracks)
        };
        self.player.set_queue(items, start, true);
        Ok(())
    }

    // ----- sonic analysis ----------------------------------------------------------------------

    /// Analyse every track that hasn't been (tempo, key, energy, timbre, fingerprint), using
    /// `threads` workers (0 = one per CPU core, minus one so the UI and playback stay smooth).
    /// Progress arrives as `JobProgress { job: "sonic" }`. Stops early, keeping what's done, when
    /// [`Core::cancel_jobs`] is called.
    pub fn analyze_library(&self, threads: usize) -> Result<AnalysisReport> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let todo = self.library.lock().features_candidates()?;
        let total = todo.len();
        let threads = if threads == 0 {
            std::thread::available_parallelism().map(|n| n.get().saturating_sub(1)).unwrap_or(1).max(1)
        } else {
            threads
        }
        .min(total.max(1));
        self.cancel.store(false, std::sync::atomic::Ordering::Relaxed);
        self.job_progress("sonic", 0, total);
        let next = AtomicUsize::new(0);
        let done = AtomicUsize::new(0);
        let report = Mutex::new(AnalysisReport::default());
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| loop {
                    if self.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((id, path)) = todo.get(i) else { break };
                    let result = crate::sonic::analyze(path);
                    match result {
                        Ok(f) => {
                            if let Err(e) = self.library.lock().set_features(*id, &f) {
                                report.lock().failed.push((path.clone(), e.to_string()));
                            } else {
                                report.lock().analyzed += 1;
                            }
                        }
                        Err(e) => report.lock().failed.push((path.clone(), e.to_string())),
                    }
                    let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                    // Don't flood the UI: every 10 tracks and at the end.
                    if d % 10 == 0 || d == total {
                        self.job_progress("sonic", d, total);
                    }
                });
            }
        });
        let report = report.into_inner();
        self.job_progress("sonic", total, total);
        Ok(report)
    }

    /// Ask running library jobs (sonic analysis) to stop after their current track.
    pub fn cancel_jobs(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn track_features(&self, track_id: i64) -> Result<Option<library::TrackFeatures>> {
        self.library.lock().track_features(track_id)
    }

    /// (analysed, total) tracks.
    pub fn analysis_coverage(&self) -> Result<(u32, u32)> {
        self.library.lock().features_coverage()
    }

    /// Analyse one track now if it hasn't been (used before radio from an unanalysed track).
    fn ensure_analyzed(&self, track_id: i64) -> Result<()> {
        let path = {
            let lib = self.library.lock();
            if lib.track_features(track_id)?.is_some() {
                return Ok(());
            }
            lib.track(track_id)?.ok_or_else(|| Error::Other("no such track".into()))?.path
        };
        let f = crate::sonic::analyze(&path)?;
        self.library.lock().set_features(track_id, &f)
    }

    /// Tracks that sound most like `track_id`, closest first.
    pub fn similar_tracks(&self, track_id: i64, limit: usize) -> Result<Vec<Track>> {
        self.ensure_analyzed(track_id)?;
        let lib = self.library.lock();
        let ids: Vec<i64> = lib.similarity_index()?.nearest(track_id, limit).into_iter().map(|(id, _)| id).collect();
        lib.tracks_by_ids(&ids)
    }

    /// Replace the queue with a radio station seeded by `track_id` (see
    /// [`library::SimilarityIndex::radio`]). Returns how many tracks were queued.
    pub fn play_radio(&self, track_id: i64, count: usize) -> Result<usize> {
        self.ensure_analyzed(track_id)?;
        let items = {
            let lib = self.library.lock();
            let index = lib.similarity_index()?;
            if index.len() < 2 {
                return Err(Error::Other("analyse the library first (Library tools → Analyse sound)".into()));
            }
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(1);
            let ids = index.radio(track_id, count, 0.4, seed);
            let tracks = lib.tracks_by_ids(&ids)?;
            self.queue_items(&lib, &tracks)
        };
        let n = items.len();
        self.player.set_queue(items, 0, true);
        Ok(n)
    }

    /// Same recording in more than one file, found by sound (needs analysis).
    pub fn acoustic_duplicates(&self) -> Result<Vec<Vec<Track>>> {
        let lib = self.library.lock();
        lib.acoustic_duplicates()?.into_iter().map(|ids| lib.tracks_by_ids(&ids)).collect()
    }

    /// Lossless files whose spectrum looks like a lossy transcode.
    pub fn find_fake_lossless(&self) -> Result<Vec<Finding>> {
        let tracks =
            self.with_library(|l| l.track_query(&format!("{} ORDER BY t.path", library::db::TRACK_SELECT_PUB), []))?;
        let lossless: Vec<Track> = tracks.into_iter().filter(|t| t.bit_depth.is_some()).collect();
        let total = lossless.len();
        let mut out = Vec::new();
        for (i, t) in lossless.into_iter().enumerate() {
            if let Ok(r) = crate::analysis::spectrum(&t.path) {
                if r.suspect_transcode {
                    out.push(Finding {
                        detail: format!(
                            "Spectrum stops at {:.1} kHz with a {:.0} dB cliff",
                            r.cutoff_hz / 1000.0,
                            r.cliff_db
                        ),
                        track: t,
                    });
                }
            }
            self.job_progress("quality", i + 1, total);
        }
        Ok(out)
    }

    /// Fully decode every file and list the ones that are damaged or unreadable.
    pub fn verify_library(&self) -> Result<Vec<Finding>> {
        let tracks =
            self.with_library(|l| l.track_query(&format!("{} ORDER BY t.path", library::db::TRACK_SELECT_PUB), []))?;
        let total = tracks.len();
        let mut out = Vec::new();
        for (i, t) in tracks.into_iter().enumerate() {
            let c = crate::analysis::verify(&t.path);
            if !c.ok {
                let detail = c.error.clone().unwrap_or_else(|| format!("{} damaged packets skipped", c.bad_packets));
                out.push(Finding { track: t, detail });
            }
            self.job_progress("verify", i + 1, total);
        }
        Ok(out)
    }

    pub fn health_report(&self) -> Result<library::db::HealthReport> {
        self.with_library(|l| l.health_report())
    }

    // ----- EQ presets -------------------------------------------------------------------------

    pub fn eq_presets(&self) -> Result<Vec<EqSettings>> {
        let mut all = presets::builtin();
        let user: Vec<EqSettings> = self.library.lock().get_json(KEY_PRESETS)?.unwrap_or_default();
        all.extend(user);
        Ok(all)
    }

    pub fn save_eq_preset(&self, preset: EqSettings) -> Result<()> {
        let lib = self.library.lock();
        let mut user: Vec<EqSettings> = lib.get_json(KEY_PRESETS)?.unwrap_or_default();
        user.retain(|p| p.name != preset.name);
        user.push(preset);
        lib.set_json(KEY_PRESETS, &user)
    }

    /// Import an Equalizer APO / AutoEQ file and save it as a user preset.
    pub fn import_eq_preset(&self, name: &str, text: &str) -> Result<EqSettings> {
        let p = presets::parse_apo(name, text)?;
        self.save_eq_preset(p.clone())?;
        Ok(p)
    }

    pub fn apply_eq(&self, eq: EqSettings) -> Result<()> {
        self.update_engine_settings(|s| s.eq = eq).map(|_| ())
    }

    // ----- playback ---------------------------------------------------------------------------

    pub fn eq_profiles(&self) -> Result<EqProfiles> {
        Ok(self.library.lock().get_json(KEY_EQ_PROFILES)?.unwrap_or_default())
    }

    /// Save EQ bindings. The device binding applies immediately; album and genre bindings apply
    /// to tracks queued from now on.
    pub fn set_eq_profiles(&self, profiles: &EqProfiles) -> Result<()> {
        let lib = self.library.lock();
        lib.set_json(KEY_EQ_PROFILES, profiles)?;
        apply_device_eq(&lib, &self.player);
        Ok(())
    }

    /// Queue items for library tracks, with bookmarks and per-track EQ applied.
    fn queue_items(&self, lib: &Library, tracks: &[Track]) -> Vec<QueueItem> {
        queue_items_for(lib, tracks)
    }

    /// Change the long-track threshold (seconds).
    pub fn set_bookmark_min_secs(&self, secs: f64) -> Result<()> {
        self.library.lock().set_json(KEY_BOOKMARK_MIN, &secs.max(0.0))
    }

    /// Tracks at least this long resume where they were left (audiobooks, podcasts, mixes).
    pub fn bookmark_min_secs(&self) -> f64 {
        bookmark_min(&self.library.lock())
    }

    pub fn play_tracks(&self, ids: &[i64], start: usize) -> Result<()> {
        let items = {
            let lib = self.library.lock();
            let tracks = lib.tracks_by_ids(ids)?;
            self.queue_items(&lib, &tracks)
        };
        self.player.set_queue(items, start, true);
        Ok(())
    }

    pub fn play_album(&self, album_id: i64, start: usize) -> Result<()> {
        let items = {
            let lib = self.library.lock();
            let tracks = lib.album_tracks(album_id)?;
            self.queue_items(&lib, &tracks)
        };
        self.player.set_queue(items, start, true);
        Ok(())
    }

    pub fn play_files(&self, paths: &[PathBuf], start: usize) {
        let lib = self.library.lock();
        let items = paths
            .iter()
            .map(|p| match lib.track_by_path(p).ok().flatten() {
                Some(t) => self.queue_items(&lib, std::slice::from_ref(&t)).remove(0),
                None => QueueItem::from_path(p),
            })
            .collect();
        drop(lib);
        self.player.set_queue(items, start, true);
    }

    pub fn enqueue_tracks(&self, ids: &[i64], next: bool) -> Result<()> {
        let items = {
            let lib = self.library.lock();
            let tracks = lib.tracks_by_ids(ids)?;
            self.queue_items(&lib, &tracks)
        };
        self.player.enqueue(items, if next { EnqueuePosition::Next } else { EnqueuePosition::End });
        Ok(())
    }

    pub fn status(&self) -> PlayerStatus {
        self.player.status()
    }

    pub fn set_sleep_timer(&self, t: Option<SleepTimer>) {
        self.player.set_sleep_timer(t);
    }

    /// Persist the queue and position so the next launch resumes where you left off.
    pub fn save_queue(&self) {
        let s = self.player.status();
        if let Some(id) = s.queue_index.and_then(|i| self.player.queue().get(i).and_then(|q| q.track_id)) {
            let lib = self.library.lock();
            if s.duration_secs
                .map(|d| d >= bookmark_min(&lib) && worth_bookmarking(s.position_secs, d))
                .unwrap_or(false)
            {
                let _ = lib.set_bookmark(id, s.position_secs);
            }
        }
        let saved = SavedQueue {
            items: self.player.queue(),
            index: s.queue_index.unwrap_or(0),
            position_secs: s.position_secs,
        };
        let _ = self.library.lock().set_json(KEY_QUEUE, &saved);
    }

    fn restore_queue(&self) {
        let saved: Option<SavedQueue> = self.library.lock().get_json(KEY_QUEUE).ok().flatten();
        if let Some(q) = saved.filter(|q| !q.items.is_empty()) {
            self.player.set_queue(q.items, q.index, false);
            if q.position_secs > 1.0 {
                self.player.seek(q.position_secs);
            }
        }
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        *self.media_controls.lock() = None;
        #[cfg(feature = "remote")]
        {
            *self.remote.lock() = None;
        }
        self.save_queue();
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(p) = self.pump.take() {
            let _ = p.join();
        }
    }
}

fn default_backend() -> Backend {
    #[cfg(feature = "output-cpal")]
    {
        Backend::System { device: None }
    }
    #[cfg(not(feature = "output-cpal"))]
    {
        Backend::Null { format: AudioFormat { sample_rate: 48_000, channels: 2 }, realtime: true }
    }
}

/// Embedded cover, or a cover image in the track's folder.
pub(crate) fn track_artwork(library: &Mutex<Library>, track_id: i64) -> Result<Option<(String, Vec<u8>)>> {
    let Some(t) = library.lock().track(track_id)? else { return Ok(None) };
    if let Some(art) = library::tags::embedded_artwork(&t.path) {
        return Ok(Some(art));
    }
    // Folder artwork: cover.jpg, folder.jpg, front.png …
    if let Some(dir) = t.path.parent() {
        for name in ["cover", "folder", "front", "album", "Cover", "Folder", "Front", "AlbumArt"] {
            for ext in ["jpg", "jpeg", "png", "webp"] {
                let p = dir.join(format!("{name}.{ext}"));
                if let Ok(bytes) = std::fs::read(&p) {
                    let mime = if ext == "png" {
                        "image/png"
                    } else if ext == "webp" {
                        "image/webp"
                    } else {
                        "image/jpeg"
                    };
                    return Ok(Some((mime.into(), bytes)));
                }
            }
        }
    }
    Ok(None)
}

/// Queue entries for library tracks: resume points for long tracks, per-album/genre EQ.
pub(crate) fn queue_items_for(lib: &Library, tracks: &[Track]) -> Vec<QueueItem> {
    let min = bookmark_min(lib);
    let profiles = resolve_profiles(lib);
    tracks
        .iter()
        .map(|t| {
            let mut q = t.to_queue_item();
            if t.duration_secs >= min {
                q.start_secs = lib.bookmark(t.id).ok().flatten();
            }
            q.eq = profiles.eq_for_track(lib, t);
            q
        })
        .collect()
}

#[cfg(feature = "remote")]
pub use crate::remote::PeerSyncReport;

fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let f = std::fs::File::create(&tmp)?;
        let mut w = std::io::BufWriter::new(f);
        serde_json::to_writer(&mut w, value).map_err(|e| Error::Other(e.to_string()))?;
        std::io::Write::flush(&mut w)?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let f = std::fs::File::open(path)?;
    serde_json::from_reader(std::io::BufReader::new(f)).map_err(|e| Error::Other(format!("{}: {e}", path.display())))
}

const PENDING_RESTORE: &str = "restore-pending.db";
const PENDING_REMAP: &str = "restore-pending.json";

/// Apply a restore staged by [`Core::stage_restore`]. Returns whether one was applied.
fn apply_pending_restore(data_dir: &Path) -> Result<bool> {
    let pending = data_dir.join(PENDING_RESTORE);
    if !pending.exists() {
        return Ok(false);
    }
    let remap: Vec<(String, String)> = read_json(&data_dir.join(PENDING_REMAP)).unwrap_or_default();
    let result = backup::restore(&pending, &data_dir.join("library.db"), &remap);
    let _ = std::fs::remove_file(&pending);
    let _ = std::fs::remove_file(data_dir.join(PENDING_REMAP));
    match result {
        Ok(report) => {
            log::info!("restored backup: {report:?}");
            Ok(true)
        }
        Err(e) => {
            log::warn!("staged restore failed, keeping the current library: {e}");
            Ok(false)
        }
    }
}
