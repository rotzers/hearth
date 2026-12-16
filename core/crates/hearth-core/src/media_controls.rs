//! System media controls on desktop: MPRIS on Linux (sound menu, media keys, KDE Connect),
//! SMTC on Windows (media overlay, keyboard media keys), Now Playing on macOS (CLI; the Flutter
//! app uses audio_service there). Mobile platforms go through audio_service in the app.
//!
//! Optionally shows the current synced-lyric line as the title, so car head units and
//! smartwatches that only display title/artist show lyrics.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
#[cfg(all(feature = "media-controls", any(target_os = "linux", target_os = "windows", target_os = "macos")))]
use std::time::Duration;

use parking_lot::Mutex;

#[cfg_attr(
    not(all(feature = "media-controls", any(target_os = "linux", target_os = "windows", target_os = "macos"))),
    allow(unused_imports)
)]
use crate::engine::{PlaybackState, Player};
use crate::error::{Error, Result};
use crate::library::Library;
#[cfg_attr(
    not(all(feature = "media-controls", any(target_os = "linux", target_os = "windows", target_os = "macos"))),
    allow(unused_imports)
)]
use crate::lyrics::{self, Lyrics};

/// Running media controls. Dropping the handle unregisters them.
pub struct MediaControlsHandle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    lyrics_in_metadata: Arc<AtomicBool>,
}

impl MediaControlsHandle {
    pub fn set_lyrics_in_metadata(&self, on: bool) {
        self.lyrics_in_metadata.store(on, Ordering::Release);
    }
}

impl Drop for MediaControlsHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Options for [`start`].
pub struct MediaControlsConfig {
    /// D-Bus name suffix (`org.mpris.MediaPlayer2.<name>`) on Linux.
    pub dbus_name: String,
    pub display_name: String,
    /// Where to write the current cover image for the system to read.
    pub cover_dir: PathBuf,
    /// The LRCLIB cache (read only here; never fetched from this thread).
    pub lyrics_cache_dir: Option<PathBuf>,
    /// Windows: the window to attach to. `None` = look for the Flutter runner window.
    pub hwnd: Option<usize>,
    pub lyrics_in_metadata: bool,
}

#[cfg(all(feature = "media-controls", any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub fn start(
    player: Arc<Player>,
    library: Option<Arc<Mutex<Library>>>,
    cfg: MediaControlsConfig,
) -> Result<MediaControlsHandle> {
    use souvlaki::{
        MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig, SeekDirection,
    };

    // Without a session bus souvlaki's D-Bus thread panics later; fail cleanly instead.
    #[cfg(target_os = "linux")]
    {
        let uid_bus =
            std::env::var("XDG_RUNTIME_DIR").map(|d| std::path::Path::new(&d).join("bus").exists()).unwrap_or(false);
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() && !uid_bus {
            return Err(Error::Other("no D-Bus session bus".into()));
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let lyrics_flag = Arc::new(AtomicBool::new(cfg.lyrics_in_metadata));
    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<()>>(1);
    let (stop2, lyrics2) = (stop.clone(), lyrics_flag.clone());

    let thread = std::thread::Builder::new()
        .name("hearth-media-controls".into())
        .spawn(move || {
            let hwnd = window_handle(cfg.hwnd);
            #[cfg(target_os = "windows")]
            if hwnd.is_none() {
                let _ = ready_tx.send(Err(Error::Other("no window for media controls".into())));
                return;
            }
            let config = PlatformConfig { dbus_name: &cfg.dbus_name, display_name: &cfg.display_name, hwnd };
            let mut controls = match MediaControls::new(config) {
                Ok(c) => c,
                Err(e) => {
                    let _ = ready_tx.send(Err(Error::Other(format!("media controls: {e:?}"))));
                    return;
                }
            };
            let p = player.clone();
            let attached = controls.attach(move |event| {
                let pos = || p.status().position_secs;
                match event {
                    MediaControlEvent::Play => p.play(),
                    MediaControlEvent::Pause => p.pause(),
                    MediaControlEvent::Toggle => p.toggle_pause(),
                    MediaControlEvent::Next => p.next(),
                    MediaControlEvent::Previous => p.previous(),
                    MediaControlEvent::Stop => p.stop(),
                    MediaControlEvent::Seek(SeekDirection::Forward) => p.seek(pos() + 10.0),
                    MediaControlEvent::Seek(SeekDirection::Backward) => p.seek((pos() - 10.0).max(0.0)),
                    MediaControlEvent::SeekBy(SeekDirection::Forward, d) => p.seek(pos() + d.as_secs_f64()),
                    MediaControlEvent::SeekBy(SeekDirection::Backward, d) => p.seek((pos() - d.as_secs_f64()).max(0.0)),
                    MediaControlEvent::SetPosition(MediaPosition(d)) => p.seek(d.as_secs_f64()),
                    MediaControlEvent::SetVolume(v) => p.update_settings(|s| s.volume = v.clamp(0.0, 1.0) as f32),
                    _ => {}
                }
            });
            if let Err(e) = attached {
                let _ = ready_tx.send(Err(Error::Other(format!("media controls: {e:?}"))));
                return;
            }
            let _ = ready_tx.send(Ok(()));

            // Mirror player state into the system controls.
            let _ = std::fs::create_dir_all(&cfg.cover_dir);
            let mut shown: Option<(Option<i64>, Option<usize>, Option<String>)> = None;
            let mut last_state: Option<(PlaybackState, i64)> = None;
            // Keyed by file path: CLI-queued files have no library id.
            let mut lyrics_cache: Option<(Option<PathBuf>, Option<Lyrics>)> = None;
            let mut cover_url: Option<String> = None;
            while !stop2.load(Ordering::Acquire) {
                let s = player.status();
                let queue = player.queue();
                let item = s.queue_index.and_then(|i| queue.get(i));
                let track_id = item.and_then(|q| q.track_id);

                // Lyrics for the lyric-line option (local files and the lyrics cache only).
                let line = if lyrics2.load(Ordering::Acquire) {
                    let path = item.map(|q| q.path.clone());
                    if lyrics_cache.as_ref().map(|(p, _)| *p != path).unwrap_or(true) {
                        let l = item.and_then(|q| lyrics::for_file(&q.path)).or_else(|| {
                            let key = track_id?.to_string();
                            crate::lyrics_online::LyricsClient::new("", cfg.lyrics_cache_dir.clone()?).cached(&key)
                        });
                        lyrics_cache = Some((path, l));
                    }
                    lyrics_cache
                        .as_ref()
                        .and_then(|(_, l)| l.as_ref())
                        .filter(|l| l.is_synced())
                        .and_then(|l| l.line_at(s.position_secs).map(|i| l.lines[i].text.clone()))
                        .filter(|t| !t.trim().is_empty())
                } else {
                    None
                };

                let key = (track_id, s.queue_index, line.clone());
                if shown.as_ref() != Some(&key) {
                    // New track: refresh the cover file.
                    if shown.as_ref().map(|k| k.0 != track_id || k.1 != s.queue_index).unwrap_or(true) {
                        cover_url = write_cover(&library, track_id, item.map(|q| q.path.clone()), &cfg.cover_dir);
                    }
                    let (title, artist) = match (&line, item) {
                        (Some(l), Some(q)) => (
                            Some(l.clone()),
                            Some(format!(
                                "{} — {}",
                                q.title.clone().unwrap_or_default(),
                                q.artist.clone().unwrap_or_default()
                            )),
                        ),
                        (_, Some(q)) => (
                            q.title.clone().or_else(|| q.path.file_stem().map(|f| f.to_string_lossy().into_owned())),
                            q.artist.clone(),
                        ),
                        _ => (None, None),
                    };
                    let album = item.and_then(|q| q.album.clone());
                    let _ = controls.set_metadata(MediaMetadata {
                        title: title.as_deref(),
                        artist: artist.as_deref(),
                        album: album.as_deref(),
                        cover_url: cover_url.as_deref(),
                        duration: s.duration_secs.map(Duration::from_secs_f64),
                    });
                    shown = Some(key);
                }
                // Playback state, and position whenever it jumps (seek) rather than every tick.
                let progress = Some(MediaPosition(Duration::from_secs_f64(s.position_secs.max(0.0))));
                let second = s.position_secs as i64;
                let jumped = last_state.map(|(st, sec)| st != s.state || (second - sec).abs() > 2).unwrap_or(true);
                if jumped || second % 5 == 0 {
                    let playback = match s.state {
                        PlaybackState::Playing => MediaPlayback::Playing { progress },
                        PlaybackState::Paused => MediaPlayback::Paused { progress },
                        PlaybackState::Stopped => MediaPlayback::Stopped,
                    };
                    let _ = controls.set_playback(playback);
                }
                last_state = Some((s.state, second));
                std::thread::sleep(Duration::from_millis(250));
            }
            let _ = controls.detach();
        })
        .map_err(|e| Error::Other(e.to_string()))?;

    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(MediaControlsHandle { stop, thread: Some(thread), lyrics_in_metadata: lyrics_flag }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => Err(Error::Other("media controls did not start".into())),
    }
}

#[cfg(not(all(feature = "media-controls", any(target_os = "linux", target_os = "windows", target_os = "macos"))))]
pub fn start(
    _player: Arc<Player>,
    _library: Option<Arc<Mutex<Library>>>,
    _cfg: MediaControlsConfig,
) -> Result<MediaControlsHandle> {
    Err(Error::Other("media controls are not available on this platform".into()))
}

/// Write the cover to a file and return a `file://` URL for it.
#[allow(dead_code)]
fn write_cover(
    library: &Option<Arc<Mutex<Library>>>,
    track_id: Option<i64>,
    path: Option<PathBuf>,
    dir: &std::path::Path,
) -> Option<String> {
    let path = match (library, track_id) {
        (Some(lib), Some(id)) => lib.lock().track(id).ok().flatten().map(|t| t.path).or(path),
        _ => path,
    }?;
    let (mime, bytes) = crate::library::tags::embedded_artwork(&path)?;
    let ext = if mime.contains("png") { "png" } else { "jpg" };
    // Alternate between two names so the desktop notices the change.
    let name = format!("cover-{}.{ext}", track_id.unwrap_or(0) % 2);
    let file = dir.join(name);
    std::fs::write(&file, bytes).ok()?;
    let abs = std::fs::canonicalize(&file).ok()?;
    let s = abs.to_string_lossy().replace('\\', "/");
    Some(if s.starts_with('/') { format!("file://{s}") } else { format!("file:///{s}") })
}

#[cfg(all(feature = "media-controls", target_os = "windows"))]
fn window_handle(explicit: Option<usize>) -> Option<*mut std::ffi::c_void> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    if let Some(h) = explicit {
        return Some(h as *mut std::ffi::c_void);
    }
    // The Flutter Windows runner's top-level window class.
    unsafe { FindWindowW(w!("FLUTTER_RUNNER_WIN32_WINDOW"), PCWSTR::null()) }.ok().map(|h| h.0)
}

#[cfg(not(all(feature = "media-controls", target_os = "windows")))]
#[allow(dead_code)]
fn window_handle(_explicit: Option<usize>) -> Option<*mut std::ffi::c_void> {
    None
}
