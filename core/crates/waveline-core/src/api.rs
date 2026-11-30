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

/// Events for the UI: player events plus library notifications.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum CoreEvent {
    Player { event: PlayerEvent },
    ScanProgress { phase: String, done: u32, total: u32 },
    ScanFinished { report: ScanReport },
    PlayRecorded { track_id: i64, completed: bool },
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
        let library = Library::open(data_dir.join("library.db"))?;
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
        };
        core.start_pump();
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
                        if let PlayerEvent::TrackChanged { previous: Some(prev), .. } = &ev {
                            let id = player.queue().get(prev.queue_index).and_then(|q| q.track_id);
                            if let Some(id) = id {
                                let secs = prev.played_secs;
                                let full = prev.duration_secs.map(|d| secs >= d - 0.5).unwrap_or(false);
                                let skipped = !full && secs < 30.0;
                                let completed = !skipped
                                    && (prev.duration_secs.map(|d| secs >= d * 0.5).unwrap_or(false) || secs >= 240.0);
                                if library.lock().record_play(id, secs, skipped, None).is_ok() {
                                    let _ = tx.send(CoreEvent::PlayRecorded { track_id: id, completed });
                                }
                            }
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
        let Some(t) = self.library.lock().track(track_id)? else { return Ok(None) };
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

    pub fn lyrics(&self, track_id: i64) -> Result<Option<Lyrics>> {
        let Some(t) = self.library.lock().track(track_id)? else { return Ok(None) };
        Ok(lyrics::for_file(&t.path))
    }

    /// Save edited synced lyrics as a sidecar `.lrc` next to the file.
    pub fn save_lyrics(&self, track_id: i64, lines: &[lyrics::LyricLine]) -> Result<PathBuf> {
        let t = self.library.lock().track(track_id)?.ok_or_else(|| Error::Other("unknown track".into()))?;
        let path = t.path.with_extension("lrc");
        std::fs::write(&path, lyrics::to_lrc(lines))?;
        Ok(path)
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

    pub fn play_tracks(&self, ids: &[i64], start: usize) -> Result<()> {
        let tracks = self.library.lock().tracks_by_ids(ids)?;
        self.player.set_queue(tracks.iter().map(Track::to_queue_item).collect(), start, true);
        Ok(())
    }

    pub fn play_album(&self, album_id: i64, start: usize) -> Result<()> {
        let tracks = self.library.lock().album_tracks(album_id)?;
        self.player.set_queue(tracks.iter().map(Track::to_queue_item).collect(), start, true);
        Ok(())
    }

    pub fn play_files(&self, paths: &[PathBuf], start: usize) {
        let lib = self.library.lock();
        let items = paths
            .iter()
            .map(|p| {
                lib.track_by_path(p)
                    .ok()
                    .flatten()
                    .map(|t| t.to_queue_item())
                    .unwrap_or_else(|| QueueItem::from_path(p))
            })
            .collect();
        self.player.set_queue(items, start, true);
    }

    pub fn enqueue_tracks(&self, ids: &[i64], next: bool) -> Result<()> {
        let tracks = self.library.lock().tracks_by_ids(ids)?;
        self.player.enqueue(
            tracks.iter().map(Track::to_queue_item).collect(),
            if next { EnqueuePosition::Next } else { EnqueuePosition::End },
        );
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
