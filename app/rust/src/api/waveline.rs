//! Everything the Flutter app can call. flutter_rust_bridge generates the Dart side from this
//! file (lib/src/rust/api/waveline.dart). Types here are plain DTOs so the generated Dart is
//! simple classes; modes are strings to avoid code generation for enums with data.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use flutter_rust_bridge::frb;
use waveline_core::api::CoreEvent;
use waveline_core::dsp::biquad::FilterKind;
use waveline_core::dsp::eq::{EqBand, EqMode, EqSettings};
use waveline_core::dsp::gain::ReplayGainMode;
use waveline_core::engine::{PlaybackState, PlayerEvent, RepeatMode, ShuffleMode, SleepTimer};
use waveline_core::library::{self, AlbumSort, ArtistRole, ScanOptions, TagEdit, TagField};
use waveline_core::Core;

use crate::frb_generated::StreamSink;

static CORE: OnceLock<Core> = OnceLock::new();

fn core() -> anyhow::Result<&'static Core> {
    CORE.get().ok_or_else(|| anyhow::anyhow!("call open() first"))
}

/// For native callers outside Dart (home-screen widget intents).
#[frb(ignore)]
pub(crate) fn running_core() -> Option<&'static Core> {
    CORE.get()
}

#[frb(init)]
pub fn init_app() {
    flutter_rust_bridge::setup_default_user_utils();
}

/// Open the library and audio engine. `data_dir` = app support directory.
pub fn open(data_dir: String) -> anyhow::Result<()> {
    if CORE.get().is_none() {
        let c = Core::open(PathBuf::from(data_dir))?;
        let _ = CORE.set(c);
    }
    Ok(())
}

#[frb(sync)]
pub fn core_version() -> String {
    waveline_core::version().to_string()
}

// ----- DTOs -----------------------------------------------------------------------------------

pub struct TrackDto {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub album_id: Option<i64>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    pub duration_secs: f64,
    pub codec: String,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub bitrate_kbps: Option<u32>,
    pub has_lyrics: bool,
    pub has_artwork: bool,
    pub favourite: bool,
    pub rating: Option<u8>,
    pub play_count: u32,
    /// Classical: the work this is a movement of, and the movement's own name and number.
    pub work: Option<String>,
    pub movement: Option<String>,
    pub movement_no: Option<u32>,
}

impl From<library::Track> for TrackDto {
    fn from(t: library::Track) -> Self {
        Self {
            id: t.id,
            path: t.path.to_string_lossy().into_owned(),
            title: t.title,
            artists: t.artists,
            album: t.album,
            album_id: t.album_id,
            track_number: t.track_number,
            disc_number: t.disc_number,
            year: t.year,
            duration_secs: t.duration_secs,
            codec: t.codec,
            sample_rate: t.sample_rate,
            bit_depth: t.bit_depth,
            bitrate_kbps: t.bitrate_kbps,
            has_lyrics: t.has_lyrics,
            has_artwork: t.has_artwork,
            favourite: t.favourite,
            rating: t.rating,
            play_count: t.play_count,
            work: t.work,
            movement: t.movement,
            movement_no: t.movement_no,
        }
    }
}

pub struct AlbumDto {
    pub id: i64,
    pub title: String,
    pub album_artist: String,
    pub year: Option<i32>,
    pub track_count: u32,
    pub duration_secs: f64,
    pub artwork_track_id: Option<i64>,
}

impl From<library::Album> for AlbumDto {
    fn from(a: library::Album) -> Self {
        Self {
            id: a.id,
            title: a.title,
            album_artist: a.album_artist,
            year: a.year,
            track_count: a.track_count,
            duration_secs: a.duration_secs,
            artwork_track_id: a.artwork_track_id,
        }
    }
}

pub struct ArtistDto {
    pub id: i64,
    pub name: String,
    pub track_count: u32,
    pub album_count: u32,
}

pub struct GenreDto {
    pub id: i64,
    pub name: String,
    pub track_count: u32,
}

pub struct FolderDto {
    pub path: String,
    pub name: String,
    pub track_count: u32,
}

pub struct FolderListing {
    pub folders: Vec<FolderDto>,
    pub tracks: Vec<TrackDto>,
}

pub struct SearchDto {
    pub tracks: Vec<TrackDto>,
    pub albums: Vec<AlbumDto>,
    pub artists: Vec<ArtistDto>,
}

pub struct PlaylistDto {
    pub id: i64,
    pub name: String,
    pub is_smart: bool,
    pub track_count: u32,
}

pub struct QueueEntryDto {
    pub track_id: Option<i64>,
    pub path: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
}

pub struct StatusDto {
    /// "playing", "paused" or "stopped".
    pub state: String,
    pub queue_index: Option<u32>,
    pub queue_len: u32,
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    pub track_id: Option<i64>,
    pub sample_rate: Option<u32>,
    pub device: Option<String>,
    pub sleep_remaining_secs: Option<f64>,
    pub sleep_active: bool,
}

pub struct SettingsDto {
    pub crossfade_secs: f32,
    pub smart_crossfade: bool,
    /// "off", "track", "album", "smart"
    pub replay_gain_mode: String,
    pub replay_gain_preamp_db: f32,
    pub limiter: bool,
    pub volume: f32,
    pub balance: f32,
    pub mono: bool,
    /// "off", "all", "one"
    pub repeat: String,
    pub shuffle: bool,
    /// "tracks", "smart" (no same artist twice in a row), "albums"
    pub shuffle_mode: String,
    /// 0.5–2.0, pitch preserved.
    pub speed: f32,
    /// −12…+12 semitones.
    pub pitch_semitones: f32,
    /// Resume when the output that disappeared (headphones, Bluetooth) comes back.
    pub resume_on_reconnect: bool,
}

pub struct EqBandDto {
    /// "peaking", "low_shelf", "high_shelf", "low_pass", "high_pass", "notch", "band_pass"
    pub kind: String,
    pub freq: f64,
    pub gain_db: f64,
    pub q: f64,
    pub enabled: bool,
}

pub struct EqDto {
    pub name: String,
    /// "graphic" or "parametric"
    pub mode: String,
    pub enabled: bool,
    pub preamp_db: f64,
    pub auto_preamp: bool,
    pub bands: Vec<EqBandDto>,
}

pub struct LyricLineDto {
    pub time_secs: f64,
    pub text: String,
}

pub struct LyricsDto {
    pub synced: bool,
    pub lines: Vec<LyricLineDto>,
    pub plain: Option<String>,
    /// "sidecar", "embedded" or "lrclib".
    pub source: String,
}

impl From<waveline_core::lyrics::Lyrics> for LyricsDto {
    fn from(l: waveline_core::lyrics::Lyrics) -> Self {
        Self {
            synced: l.is_synced(),
            lines: l.lines.into_iter().map(|x| LyricLineDto { time_secs: x.time_secs, text: x.text }).collect(),
            plain: l.plain,
            source: l.source,
        }
    }
}

pub struct ScanOptionsDto {
    pub roots: Vec<String>,
    pub hidden: Vec<String>,
    pub min_duration_secs: f64,
    pub respect_nomedia: bool,
    /// Where multi-artist tags are split ("; ", " feat. ", " & "…).
    pub artist_separators: Vec<String>,
    /// Names never split ("AC/DC", "Simon & Garfunkel").
    pub artist_exceptions: Vec<String>,
}

pub struct TagChangeDto {
    /// TagField name in snake_case, e.g. "title", "album_artist", "year".
    pub field: String,
    /// None clears the field.
    pub value: Option<String>,
}

/// One event for the UI. `kind` is one of: track_changed, state_changed, queue_ended,
/// track_failed, sleep_timer_fired, output_lost, output_changed, scan_progress, scan_finished,
/// play_recorded.
pub struct EventDto {
    pub kind: String,
    pub queue_index: Option<u32>,
    pub state: Option<String>,
    pub message: Option<String>,
    pub done: u32,
    pub total: u32,
}

impl EventDto {
    fn new(kind: &str) -> Self {
        Self { kind: kind.into(), queue_index: None, state: None, message: None, done: 0, total: 0 }
    }
}

fn state_str(s: PlaybackState) -> String {
    match s {
        PlaybackState::Playing => "playing",
        PlaybackState::Paused => "paused",
        PlaybackState::Stopped => "stopped",
    }
    .into()
}

fn tracks(v: Vec<library::Track>) -> Vec<TrackDto> {
    v.into_iter().map(TrackDto::from).collect()
}

// ----- events ---------------------------------------------------------------------------------

/// Stream of engine and library events. Call once at startup.
pub fn event_stream(sink: StreamSink<EventDto>) -> anyhow::Result<()> {
    let c = core()?;
    std::thread::Builder::new().name("waveline-dart-events".into()).spawn(move || loop {
        let Some(ev) = c.next_event(Duration::from_millis(500)) else { continue };
        let dto = match ev {
            CoreEvent::Player { event } => match event {
                PlayerEvent::TrackChanged { queue_index, .. } => {
                    EventDto { queue_index: queue_index.map(|i| i as u32), ..EventDto::new("track_changed") }
                }
                PlayerEvent::StateChanged { state } => {
                    EventDto { state: Some(state_str(state)), ..EventDto::new("state_changed") }
                }
                PlayerEvent::TrackFailed { queue_index, error } => EventDto {
                    queue_index: Some(queue_index as u32),
                    message: Some(error),
                    ..EventDto::new("track_failed")
                },
                PlayerEvent::QueueEnded => EventDto::new("queue_ended"),
                PlayerEvent::SleepTimerFired => EventDto::new("sleep_timer_fired"),
                PlayerEvent::OutputLost { reason } => {
                    EventDto { message: Some(reason), ..EventDto::new("output_lost") }
                }
                PlayerEvent::OutputChanged { device, .. } => {
                    EventDto { message: device, ..EventDto::new("output_changed") }
                }
                PlayerEvent::Stopped { .. } => {
                    EventDto { state: Some("stopped".into()), ..EventDto::new("state_changed") }
                }
            },
            CoreEvent::ScanProgress { phase, done, total } => {
                EventDto { message: Some(phase), done, total, ..EventDto::new("scan_progress") }
            }
            CoreEvent::ScanFinished { report } => EventDto {
                message: Some(format!(
                    "{} added, {} updated, {} removed",
                    report.added, report.updated, report.removed
                )),
                done: report.added + report.updated,
                total: report.removed,
                ..EventDto::new("scan_finished")
            },
            CoreEvent::PlayRecorded { .. } => EventDto::new("play_recorded"),
            CoreEvent::Synced { device_name, .. } => EventDto { message: Some(device_name), ..EventDto::new("synced") },
            CoreEvent::JobProgress { job, done, total } => {
                EventDto { message: Some(job), done, total, ..EventDto::new("job_progress") }
            }
        };
        if sink.add(dto).is_err() {
            break;
        }
    })?;
    Ok(())
}

// ----- library --------------------------------------------------------------------------------

pub fn get_scan_options() -> anyhow::Result<ScanOptionsDto> {
    let o = core()?.scan_options()?;
    Ok(ScanOptionsDto {
        roots: o.roots.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        hidden: o.hidden.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        min_duration_secs: o.min_duration_secs,
        respect_nomedia: o.respect_nomedia,
        artist_separators: o.split.separators.clone(),
        artist_exceptions: o.split.exceptions.clone(),
    })
}

pub fn set_scan_options(options: ScanOptionsDto) -> anyhow::Result<()> {
    let c = core()?;
    let mut o = c.scan_options().unwrap_or_else(|_| ScanOptions::new(vec![]));
    o.roots = options.roots.into_iter().map(PathBuf::from).collect();
    o.hidden = options.hidden.into_iter().map(PathBuf::from).collect();
    o.min_duration_secs = options.min_duration_secs;
    o.respect_nomedia = options.respect_nomedia;
    // Separators keep their spaces (" & " differs from "&"); empty lines are dropped.
    o.split.separators = options.artist_separators.into_iter().filter(|s| !s.is_empty()).collect();
    o.split.exceptions =
        options.artist_exceptions.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    c.set_scan_options(&o)?;
    Ok(())
}

/// Re-read every file's tags on a background scan (after changing how artists are split).
pub fn reread_all_tags() -> anyhow::Result<()> {
    core()?.with_library(|l| l.mark_all_for_rescan())?;
    scan_library()
}

/// Start a library scan in the background. Progress arrives on the event stream.
pub fn scan_library() -> anyhow::Result<()> {
    let c = core()?;
    std::thread::spawn(move || {
        if let Err(e) = c.scan() {
            log::error!("scan failed: {e}");
        }
    });
    Ok(())
}

/// sort: "title", "artist", "year", "added", "play_count"
pub fn albums(sort: String) -> anyhow::Result<Vec<AlbumDto>> {
    let sort = match sort.as_str() {
        "artist" => AlbumSort::Artist,
        "year" => AlbumSort::Year,
        "added" => AlbumSort::Added,
        "play_count" => AlbumSort::PlayCount,
        _ => AlbumSort::Title,
    };
    Ok(core()?.with_library(|l| l.albums(sort))?.into_iter().map(AlbumDto::from).collect())
}

pub fn album_tracks(album_id: i64) -> anyhow::Result<Vec<TrackDto>> {
    Ok(tracks(core()?.with_library(|l| l.album_tracks(album_id))?))
}

/// role: "artist", "album_artist", "composer"
pub fn artists(role: String) -> anyhow::Result<Vec<ArtistDto>> {
    let role = match role.as_str() {
        "album_artist" => ArtistRole::AlbumArtist,
        "composer" => ArtistRole::Composer,
        _ => ArtistRole::Artist,
    };
    Ok(core()?
        .with_library(|l| l.artists(role))?
        .into_iter()
        .map(|a| ArtistDto { id: a.id, name: a.name, track_count: a.track_count, album_count: a.album_count })
        .collect())
}

pub fn artist_albums(artist_id: i64) -> anyhow::Result<Vec<AlbumDto>> {
    Ok(core()?.with_library(|l| l.artist_albums(artist_id))?.into_iter().map(AlbumDto::from).collect())
}

pub fn artist_tracks(artist_id: i64) -> anyhow::Result<Vec<TrackDto>> {
    Ok(tracks(core()?.with_library(|l| l.artist_tracks(artist_id))?))
}

pub fn genres() -> anyhow::Result<Vec<GenreDto>> {
    Ok(core()?
        .with_library(|l| l.genres())?
        .into_iter()
        .map(|g| GenreDto { id: g.id, name: g.name, track_count: g.track_count })
        .collect())
}

pub fn genre_tracks(genre_id: i64) -> anyhow::Result<Vec<TrackDto>> {
    Ok(tracks(core()?.with_library(|l| l.genre_tracks(genre_id))?))
}

pub fn browse_folder(path: String) -> anyhow::Result<FolderListing> {
    let (folders, t) = core()?.with_library(|l| l.browse_folder(std::path::Path::new(&path)))?;
    Ok(FolderListing {
        folders: folders
            .into_iter()
            .map(|f| FolderDto {
                path: f.path.to_string_lossy().into_owned(),
                name: f.name,
                track_count: f.track_count,
            })
            .collect(),
        tracks: tracks(t),
    })
}

pub fn search(query: String) -> anyhow::Result<SearchDto> {
    let r = core()?.with_library(|l| l.search(&query, 50))?;
    Ok(SearchDto {
        tracks: tracks(r.tracks),
        albums: r.albums.into_iter().map(AlbumDto::from).collect(),
        artists: r
            .artists
            .into_iter()
            .map(|a| ArtistDto { id: a.id, name: a.name, track_count: a.track_count, album_count: a.album_count })
            .collect(),
    })
}

/// kind: "heavy_rotation", "forgotten_favourites", "never_played", "recently_added"
pub fn mix(kind: String, limit: u32) -> anyhow::Result<Vec<TrackDto>> {
    let c = core()?;
    Ok(tracks(c.with_library(|l| match kind.as_str() {
        "heavy_rotation" => l.mix_heavy_rotation(30, limit),
        "forgotten_favourites" => l.mix_forgotten_favourites(90, limit),
        "never_played" => l.mix_never_played(limit),
        _ => l.mix_recently_added(limit),
    })?))
}

pub fn playlists() -> anyhow::Result<Vec<PlaylistDto>> {
    Ok(core()?
        .with_library(|l| l.playlists())?
        .into_iter()
        .map(|p| PlaylistDto { id: p.id, name: p.name, is_smart: p.is_smart, track_count: p.track_count })
        .collect())
}

pub fn playlist_tracks(playlist_id: i64) -> anyhow::Result<Vec<TrackDto>> {
    Ok(tracks(core()?.with_library(|l| l.playlist_tracks(playlist_id))?))
}

/// `rules_json` = SmartRules JSON for a smart playlist, None for a static one.
pub fn create_playlist(name: String, rules_json: Option<String>) -> anyhow::Result<i64> {
    if let Some(r) = &rules_json {
        serde_check(r)?;
    }
    Ok(core()?.with_library(|l| l.create_playlist(&name, rules_json.as_deref()))?)
}

fn serde_check(json: &str) -> anyhow::Result<()> {
    let _: library::SmartRules = serde_json_from(json)?;
    Ok(())
}

fn serde_json_from<T: for<'de> serde::Deserialize<'de>>(json: &str) -> anyhow::Result<T> {
    Ok(serde_json::from_str(json)?)
}

pub fn add_to_playlist(playlist_id: i64, track_ids: Vec<i64>) -> anyhow::Result<()> {
    let c = core()?;
    let paths: Vec<PathBuf> = c.with_library(|l| l.tracks_by_ids(&track_ids))?.into_iter().map(|t| t.path).collect();
    c.with_library(|l| l.append_to_playlist(playlist_id, &paths))?;
    Ok(())
}

pub fn delete_playlist(playlist_id: i64) -> anyhow::Result<()> {
    Ok(core()?.with_library(|l| l.delete_playlist(playlist_id))?)
}

/// Import an M3U/M3U8 file as a new playlist.
pub fn import_playlist_file(path: String) -> anyhow::Result<i64> {
    Ok(core()?.import_m3u(std::path::Path::new(&path), None)?)
}

/// Export a playlist as M3U8 with paths relative to the file.
pub fn export_playlist_file(playlist_id: i64, path: String) -> anyhow::Result<()> {
    Ok(core()?.export_m3u(playlist_id, std::path::Path::new(&path), true)?)
}

pub fn duplicates() -> anyhow::Result<Vec<Vec<TrackDto>>> {
    Ok(core()?.with_library(|l| l.find_duplicates())?.into_iter().map(tracks).collect())
}

pub fn merge_duplicates(keep: i64, others: Vec<i64>) -> anyhow::Result<()> {
    Ok(core()?.with_library(|l| l.merge_duplicates(keep, &others))?)
}

/// Cover image bytes (embedded or folder art).
pub fn artwork(track_id: i64) -> anyhow::Result<Option<Vec<u8>>> {
    Ok(core()?.artwork(track_id)?.map(|(_, bytes)| bytes))
}

pub fn lyrics(track_id: i64) -> anyhow::Result<Option<LyricsDto>> {
    Ok(core()?.lyrics(track_id)?.map(LyricsDto::from))
}

// ----- lyrics editor ----------------------------------------------------------------------------

/// Save edited lyrics. `target`: "sidecar" (song.lrc next to the file) or "embedded" (file
/// tags; an existing sidecar is renamed to .lrc.bak so it doesn't hide them). Empty text
/// removes them. Returns what will be shown from now on.
pub fn save_lyrics(track_id: i64, text: String, target: String) -> anyhow::Result<Option<LyricsDto>> {
    let target = match target.as_str() {
        "embedded" => waveline_core::api::LyricsTarget::Embedded,
        _ => waveline_core::api::LyricsTarget::Sidecar,
    };
    Ok(core()?.save_lyrics(track_id, &text, target)?.map(LyricsDto::from))
}

fn core_lines(lines: &[LyricLineDto]) -> Vec<waveline_core::lyrics::LyricLine> {
    lines
        .iter()
        .map(|l| waveline_core::lyrics::LyricLine { time_secs: l.time_secs, text: l.text.clone(), words: vec![] })
        .collect()
}

/// Lines → LRC text, with timestamps formatted the way every player reads them.
#[frb(sync)]
pub fn lines_to_lrc(lines: Vec<LyricLineDto>) -> String {
    waveline_core::lyrics::to_lrc(&core_lines(&lines))
}

/// Parse LRC (or plain) text as the player would.
#[frb(sync)]
pub fn parse_lyrics(text: String) -> LyricsDto {
    waveline_core::lyrics::parse_lrc(&text).into()
}

/// "[mm:ss.xx]" for a time.
#[frb(sync)]
pub fn lrc_timestamp(secs: f64) -> String {
    waveline_core::lyrics::format_timestamp(secs)
}

/// Problems that would make synced lyrics look wrong (lines out of order, past the end).
#[frb(sync)]
pub fn check_lyrics_timing(lines: Vec<LyricLineDto>, duration_secs: Option<f64>) -> Vec<String> {
    waveline_core::lyrics::check_timing(&core_lines(&lines), duration_secs)
}

pub fn set_favourite(track_id: i64, favourite: bool) -> anyhow::Result<()> {
    Ok(core()?.with_library(|l| l.set_favourite(track_id, favourite))?)
}

pub fn edit_tags(track_ids: Vec<i64>, changes: Vec<TagChangeDto>) -> anyhow::Result<()> {
    let c = core()?;
    let paths: Vec<PathBuf> = c.with_library(|l| l.tracks_by_ids(&track_ids))?.into_iter().map(|t| t.path).collect();
    let mut edit = TagEdit::default();
    for ch in changes {
        let field: TagField = serde_json::from_value(serde_json::Value::String(ch.field.clone()))
            .map_err(|_| anyhow::anyhow!("unknown tag field {}", ch.field))?;
        edit.fields.insert(field, ch.value);
    }
    c.edit_tags(&paths, &edit)?;
    Ok(())
}

pub fn backup_library(dest_path: String) -> anyhow::Result<()> {
    Ok(core()?.backup_to(std::path::Path::new(&dest_path))?)
}

// ----- playback -------------------------------------------------------------------------------

pub fn play_tracks(track_ids: Vec<i64>, start: u32) -> anyhow::Result<()> {
    Ok(core()?.play_tracks(&track_ids, start as usize)?)
}

pub fn play_album(album_id: i64, start: u32) -> anyhow::Result<()> {
    Ok(core()?.play_album(album_id, start as usize)?)
}

pub fn enqueue(track_ids: Vec<i64>, next: bool) -> anyhow::Result<()> {
    Ok(core()?.enqueue_tracks(&track_ids, next)?)
}

#[frb(sync)]
pub fn toggle_pause() {
    if let Ok(c) = core() {
        c.player().toggle_pause();
    }
}

#[frb(sync)]
pub fn play() {
    if let Ok(c) = core() {
        c.player().play();
    }
}

#[frb(sync)]
pub fn pause() {
    if let Ok(c) = core() {
        c.player().pause();
    }
}

#[frb(sync)]
pub fn skip_next() {
    if let Ok(c) = core() {
        c.player().next();
    }
}

#[frb(sync)]
pub fn skip_previous() {
    if let Ok(c) = core() {
        c.player().previous();
    }
}

#[frb(sync)]
pub fn seek(position_secs: f64) {
    if let Ok(c) = core() {
        c.player().seek(position_secs);
    }
}

#[frb(sync)]
pub fn jump_to(queue_index: u32) {
    if let Ok(c) = core() {
        c.player().jump_to(queue_index as usize);
    }
}

#[frb(sync)]
pub fn remove_from_queue(queue_index: u32) {
    if let Ok(c) = core() {
        c.player().remove(queue_index as usize);
    }
}

#[frb(sync)]
pub fn move_in_queue(from: u32, to: u32) {
    if let Ok(c) = core() {
        c.player().move_item(from as usize, to as usize);
    }
}

/// Queue entries in play order.
pub fn queue() -> anyhow::Result<Vec<QueueEntryDto>> {
    let p = core()?.player();
    let q = p.queue();
    Ok(p.play_order()
        .into_iter()
        .filter_map(|i| q.get(i))
        .map(|e| QueueEntryDto {
            track_id: e.track_id,
            path: e.path.to_string_lossy().into_owned(),
            title: e
                .title
                .clone()
                .unwrap_or_else(|| e.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
            artist: e.artist.clone(),
            album: e.album.clone(),
        })
        .collect())
}

/// Cheap snapshot; the UI polls it a few times a second.
#[frb(sync)]
pub fn status() -> StatusDto {
    let Ok(c) = core() else {
        return StatusDto {
            state: "stopped".into(),
            queue_index: None,
            queue_len: 0,
            position_secs: 0.0,
            duration_secs: None,
            track_id: None,
            sample_rate: None,
            device: None,
            sleep_remaining_secs: None,
            sleep_active: false,
        };
    };
    let s = c.status();
    let track_id = s.queue_index.and_then(|i| c.player().queue().get(i).and_then(|q| q.track_id));
    StatusDto {
        state: state_str(s.state),
        queue_index: s.queue_index.map(|i| i as u32),
        queue_len: s.queue_len as u32,
        position_secs: s.position_secs,
        duration_secs: s.duration_secs,
        track_id,
        sample_rate: s.output.map(|f| f.sample_rate),
        device: s.device,
        sleep_remaining_secs: s.sleep_remaining_secs,
        sleep_active: s.sleep_timer.is_some(),
    }
}

pub fn save_session() -> anyhow::Result<()> {
    core()?.save_queue();
    Ok(())
}

pub fn get_settings() -> anyhow::Result<SettingsDto> {
    let s = core()?.engine_settings();
    Ok(SettingsDto {
        crossfade_secs: s.crossfade_secs,
        smart_crossfade: s.smart_crossfade,
        replay_gain_mode: match s.replay_gain.mode {
            ReplayGainMode::Off => "off",
            ReplayGainMode::Track => "track",
            ReplayGainMode::Album => "album",
            ReplayGainMode::Smart => "smart",
        }
        .into(),
        replay_gain_preamp_db: s.replay_gain.preamp_db,
        limiter: s.limiter,
        volume: s.volume,
        balance: s.balance,
        mono: s.mono,
        repeat: match s.repeat {
            RepeatMode::Off => "off",
            RepeatMode::All => "all",
            RepeatMode::One => "one",
        }
        .into(),
        shuffle: s.shuffle,
        shuffle_mode: match s.shuffle_mode {
            ShuffleMode::Tracks => "tracks",
            ShuffleMode::Smart => "smart",
            ShuffleMode::Albums => "albums",
        }
        .into(),
        speed: s.speed,
        pitch_semitones: s.pitch_semitones,
        resume_on_reconnect: s.resume_on_reconnect,
    })
}

pub fn set_settings(settings: SettingsDto) -> anyhow::Result<()> {
    core()?.update_engine_settings(|s| {
        s.crossfade_secs = settings.crossfade_secs.clamp(0.0, 12.0);
        s.smart_crossfade = settings.smart_crossfade;
        s.replay_gain.mode = match settings.replay_gain_mode.as_str() {
            "off" => ReplayGainMode::Off,
            "track" => ReplayGainMode::Track,
            "album" => ReplayGainMode::Album,
            _ => ReplayGainMode::Smart,
        };
        s.replay_gain.preamp_db = settings.replay_gain_preamp_db;
        s.limiter = settings.limiter;
        s.volume = settings.volume.clamp(0.0, 1.0);
        s.balance = settings.balance.clamp(-1.0, 1.0);
        s.mono = settings.mono;
        s.repeat = match settings.repeat.as_str() {
            "all" => RepeatMode::All,
            "one" => RepeatMode::One,
            _ => RepeatMode::Off,
        };
        s.shuffle = settings.shuffle;
        s.shuffle_mode = match settings.shuffle_mode.as_str() {
            "tracks" => ShuffleMode::Tracks,
            "albums" => ShuffleMode::Albums,
            _ => ShuffleMode::Smart,
        };
        s.speed = settings.speed.clamp(0.5, 2.0);
        s.pitch_semitones = settings.pitch_semitones.clamp(-12.0, 12.0);
        s.resume_on_reconnect = settings.resume_on_reconnect;
    })?;
    Ok(())
}

fn kind_str(k: FilterKind) -> String {
    serde_json::to_value(k).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| "peaking".into())
}

fn eq_to_dto(e: EqSettings) -> EqDto {
    EqDto {
        name: e.name,
        mode: if e.mode == EqMode::Graphic { "graphic".into() } else { "parametric".into() },
        enabled: e.enabled,
        preamp_db: e.preamp_db,
        auto_preamp: e.auto_preamp,
        bands: e
            .bands
            .into_iter()
            .map(|b| EqBandDto { kind: kind_str(b.kind), freq: b.freq, gain_db: b.gain_db, q: b.q, enabled: b.enabled })
            .collect(),
    }
}

fn eq_from_dto(d: EqDto) -> anyhow::Result<EqSettings> {
    let mut bands = Vec::with_capacity(d.bands.len());
    for b in d.bands {
        let kind: FilterKind = serde_json::from_value(serde_json::Value::String(b.kind.clone()))
            .map_err(|_| anyhow::anyhow!("unknown filter kind {}", b.kind))?;
        bands.push(EqBand { kind, freq: b.freq, gain_db: b.gain_db, q: b.q, enabled: b.enabled });
    }
    Ok(EqSettings {
        name: d.name,
        mode: if d.mode == "parametric" { EqMode::Parametric } else { EqMode::Graphic },
        enabled: d.enabled,
        preamp_db: d.preamp_db,
        auto_preamp: d.auto_preamp,
        bands,
    })
}

pub fn current_eq() -> anyhow::Result<EqDto> {
    Ok(eq_to_dto(core()?.engine_settings().eq))
}

pub fn set_eq(eq: EqDto) -> anyhow::Result<()> {
    Ok(core()?.apply_eq(eq_from_dto(eq)?)?)
}

pub fn eq_presets() -> anyhow::Result<Vec<EqDto>> {
    Ok(core()?.eq_presets()?.into_iter().map(eq_to_dto).collect())
}

pub fn save_eq_preset(eq: EqDto) -> anyhow::Result<()> {
    Ok(core()?.save_eq_preset(eq_from_dto(eq)?)?)
}

/// Import an AutoEQ ParametricEQ.txt / Equalizer APO file's text.
pub fn import_eq_preset(name: String, text: String) -> anyhow::Result<EqDto> {
    Ok(eq_to_dto(core()?.import_eq_preset(&name, &text)?))
}

/// Exactly one of `minutes`, `tracks` or `end_of_album` should be set; all empty cancels.
pub fn set_sleep_timer(
    minutes: Option<f64>,
    tracks: Option<u32>,
    end_of_album: bool,
    finish_track: bool,
    fade_secs: f64,
) -> anyhow::Result<()> {
    let t = if let Some(m) = minutes {
        Some(SleepTimer::After { secs: m * 60.0, finish_track, fade_secs })
    } else if let Some(n) = tracks {
        Some(SleepTimer::Tracks { count: n })
    } else if end_of_album {
        Some(SleepTimer::EndOfAlbum)
    } else {
        None
    };
    core()?.set_sleep_timer(t);
    Ok(())
}

pub fn output_devices() -> Vec<String> {
    waveline_core::engine::output::list_devices()
}

pub fn set_output_device(name: Option<String>) -> anyhow::Result<()> {
    core()?.player().set_device(name);
    Ok(())
}

// ----- EQ auto-switching ------------------------------------------------------------------------

pub struct EqBindingDto {
    /// Device name, genre, or album id (as text).
    pub key: String,
    pub preset: String,
}

pub struct EqProfilesDto {
    pub devices: Vec<EqBindingDto>,
    pub albums: Vec<EqBindingDto>,
    pub genres: Vec<EqBindingDto>,
}

pub fn get_eq_profiles() -> anyhow::Result<EqProfilesDto> {
    let p = core()?.eq_profiles()?;
    let list = |m: Vec<(String, String)>| m.into_iter().map(|(key, preset)| EqBindingDto { key, preset }).collect();
    Ok(EqProfilesDto {
        devices: list(p.devices.into_iter().collect()),
        albums: list(p.albums.into_iter().map(|(k, v)| (k.to_string(), v)).collect()),
        genres: list(p.genres.into_iter().collect()),
    })
}

pub fn set_eq_profiles(profiles: EqProfilesDto) -> anyhow::Result<()> {
    let mut p = waveline_core::api::EqProfiles::default();
    for b in profiles.devices {
        p.devices.insert(b.key, b.preset);
    }
    for b in profiles.albums {
        if let Ok(id) = b.key.parse::<i64>() {
            p.albums.insert(id, b.preset);
        }
    }
    for b in profiles.genres {
        p.genres.insert(b.key, b.preset);
    }
    Ok(core()?.set_eq_profiles(&p)?)
}

/// Which EQ is in effect: "device", "track" (album/genre binding) or "default".
#[frb(sync)]
pub fn eq_source() -> String {
    let Ok(c) = core() else { return "default".into() };
    let s = c.status();
    if s.settings.device_eq.is_some() {
        return "device".into();
    }
    let per_track = s.queue_index.and_then(|i| c.player().queue().get(i).map(|q| q.eq.is_some())).unwrap_or(false);
    if per_track { "track" } else { "default" }.into()
}

// ----- library tools ----------------------------------------------------------------------------

pub struct LoudnessReportDto {
    pub tracks_scanned: u32,
    pub tags_written: u32,
    pub failed: Vec<String>,
}

/// Measure loudness album by album (progress arrives as "job_progress" events with
/// message "loudness").
pub fn scan_loudness(only_missing: bool, write_tags: bool) -> anyhow::Result<LoudnessReportDto> {
    let r = core()?.scan_loudness(only_missing, write_tags)?;
    Ok(LoudnessReportDto {
        tracks_scanned: r.tracks_scanned,
        tags_written: r.tags_written,
        failed: r.failed.into_iter().map(|(p, e)| format!("{}: {e}", p.display())).collect(),
    })
}

pub struct FindingDto {
    pub track: TrackDto,
    pub detail: String,
}

/// Lossless files that look like lossy transcodes ("job_progress" message "quality").
pub fn find_fake_lossless() -> anyhow::Result<Vec<FindingDto>> {
    Ok(core()?
        .find_fake_lossless()?
        .into_iter()
        .map(|f| FindingDto { track: f.track.into(), detail: f.detail })
        .collect())
}

/// Decode every file and list damaged ones ("job_progress" message "verify").
pub fn verify_library() -> anyhow::Result<Vec<FindingDto>> {
    Ok(core()?.verify_library()?.into_iter().map(|f| FindingDto { track: f.track.into(), detail: f.detail }).collect())
}

pub struct MixedFormatDto {
    pub album: AlbumDto,
    pub formats: Vec<String>,
}

pub struct HealthDto {
    pub albums_missing_artwork: Vec<AlbumDto>,
    pub tracks_missing_tags: Vec<TrackDto>,
    pub albums_missing_track_numbers: Vec<AlbumDto>,
    pub albums_mixed_formats: Vec<MixedFormatDto>,
    pub tracks_without_replaygain: u32,
    pub duplicate_groups: u32,
}

pub fn health_report() -> anyhow::Result<HealthDto> {
    let r = core()?.health_report()?;
    Ok(HealthDto {
        albums_missing_artwork: r.albums_missing_artwork.into_iter().map(AlbumDto::from).collect(),
        tracks_missing_tags: tracks(r.tracks_missing_tags),
        albums_missing_track_numbers: r.albums_missing_track_numbers.into_iter().map(AlbumDto::from).collect(),
        albums_mixed_formats: r
            .albums_mixed_formats
            .into_iter()
            .map(|(a, formats)| MixedFormatDto { album: a.into(), formats })
            .collect(),
        tracks_without_replaygain: r.tracks_without_replaygain,
        duplicate_groups: r.duplicate_groups,
    })
}

// ----- lyrics & desktop integration -------------------------------------------------------------

/// Look up missing lyrics on LRCLIB (sends artist, title, album and duration). Off by default.
pub fn set_online_lyrics(enabled: bool) -> anyhow::Result<()> {
    Ok(core()?.set_online_lyrics(enabled)?)
}

pub fn get_online_lyrics() -> anyhow::Result<bool> {
    Ok(core()?.online_lyrics()?)
}

/// Show the current synced-lyric line as the title in system media controls (car displays,
/// watches, desktop widgets).
pub fn set_lyrics_in_metadata(enabled: bool) -> anyhow::Result<()> {
    Ok(core()?.set_lyrics_in_metadata(enabled)?)
}

pub fn get_lyrics_in_metadata() -> anyhow::Result<bool> {
    Ok(core()?.lyrics_in_metadata()?)
}

/// Desktop (Linux, Windows): register with the system media controls. Mobile and macOS use
/// audio_service instead. Errors are non-fatal (e.g. no D-Bus session).
pub fn enable_media_controls() -> anyhow::Result<()> {
    Ok(core()?.enable_media_controls(None)?)
}

// ----- sonic analysis ---------------------------------------------------------------------------

pub struct TrackFeaturesDto {
    /// None: no steady beat.
    pub bpm: Option<f32>,
    /// "A minor"
    pub key_name: String,
    /// "8A"
    pub camelot: String,
    /// 0–1
    pub energy: f32,
    pub brightness_hz: f32,
    pub dynamics_db: f32,
}

pub fn track_features(track_id: i64) -> anyhow::Result<Option<TrackFeaturesDto>> {
    Ok(core()?.track_features(track_id)?.map(|f| TrackFeaturesDto {
        bpm: f.bpm,
        key_name: f.key_name,
        camelot: f.camelot,
        energy: f.energy,
        brightness_hz: f.brightness_hz,
        dynamics_db: f.dynamics_db,
    }))
}

pub struct AnalysisReportDto {
    pub analyzed: u32,
    pub failed: Vec<String>,
}

/// Analyse tracks not analysed yet ("job_progress" events with message "sonic"). `threads` 0 =
/// all cores but one; phones may prefer 1–2 to stay cool.
pub fn analyze_library(threads: u32) -> anyhow::Result<AnalysisReportDto> {
    let r = core()?.analyze_library(threads as usize)?;
    Ok(AnalysisReportDto {
        analyzed: r.analyzed,
        failed: r.failed.into_iter().map(|(p, e)| format!("{}: {e}", p.display())).collect(),
    })
}

/// Stop a running analysis after the current tracks (what's done is kept).
#[frb(sync)]
pub fn cancel_jobs() {
    if let Ok(c) = core() {
        c.cancel_jobs();
    }
}

pub struct CoverageDto {
    pub analyzed: u32,
    pub total: u32,
}

pub fn analysis_coverage() -> anyhow::Result<CoverageDto> {
    let (analyzed, total) = core()?.analysis_coverage()?;
    Ok(CoverageDto { analyzed, total })
}

pub fn similar_tracks(track_id: i64, limit: u32) -> anyhow::Result<Vec<TrackDto>> {
    Ok(tracks(core()?.similar_tracks(track_id, limit as usize)?))
}

/// Replace the queue with a radio station seeded by this track. Returns tracks queued.
pub fn play_radio(track_id: i64, count: u32) -> anyhow::Result<u32> {
    Ok(core()?.play_radio(track_id, count as usize)? as u32)
}

/// Same recording in several files, found by sound.
pub fn acoustic_duplicates() -> anyhow::Result<Vec<Vec<TrackDto>>> {
    Ok(core()?.acoustic_duplicates()?.into_iter().map(tracks).collect())
}

// ----- classical --------------------------------------------------------------------------------

pub struct WorkDto {
    pub title: String,
    pub composer: Option<String>,
    pub album_id: Option<i64>,
    pub album: Option<String>,
    pub performer: Option<String>,
    pub year: Option<i32>,
    pub movements: u32,
    pub duration_secs: f64,
    pub first_track_id: i64,
}

pub fn works(composer: Option<String>) -> anyhow::Result<Vec<WorkDto>> {
    Ok(core()?
        .works(composer.as_deref())?
        .into_iter()
        .map(|w| WorkDto {
            title: w.title,
            composer: w.composer,
            album_id: w.album_id,
            album: w.album,
            performer: w.performer,
            year: w.year,
            movements: w.movements,
            duration_secs: w.duration_secs,
            first_track_id: w.first_track_id,
        })
        .collect())
}

pub fn work_tracks(work: String, album_id: Option<i64>) -> anyhow::Result<Vec<TrackDto>> {
    Ok(tracks(core()?.work_tracks(&work, album_id)?))
}

pub fn play_work(work: String, album_id: Option<i64>, start: u32) -> anyhow::Result<()> {
    Ok(core()?.play_work(&work, album_id, start as usize)?)
}

// ----- LAN remote -------------------------------------------------------------------------------

pub struct RemoteInfoDto {
    pub port: u16,
    pub pin: String,
    pub urls: Vec<String>,
}

fn remote_dto(i: waveline_core::remote::RemoteInfo) -> RemoteInfoDto {
    RemoteInfoDto { port: i.port, pin: i.pin, urls: i.urls }
}

/// Start the browser remote (new PIN each time). Port 0 = any free port.
pub fn start_remote(port: u16) -> anyhow::Result<RemoteInfoDto> {
    Ok(remote_dto(core()?.start_remote(port)?))
}

pub fn stop_remote() -> anyhow::Result<()> {
    core()?.stop_remote();
    Ok(())
}

#[frb(sync)]
pub fn remote_info() -> Option<RemoteInfoDto> {
    core().ok()?.remote_info().map(remote_dto)
}

// ----- audiobooks -------------------------------------------------------------------------------

/// Tracks at least this long (seconds) resume where they were left.
pub fn get_bookmark_min_secs() -> anyhow::Result<f64> {
    Ok(core()?.bookmark_min_secs())
}

pub fn set_bookmark_min_secs(secs: f64) -> anyhow::Result<()> {
    Ok(core()?.set_bookmark_min_secs(secs)?)
}

// ----- sync between devices ---------------------------------------------------------------------

pub struct SyncReportDto {
    pub plays_added: u32,
    pub plays_unmatched: u32,
    pub marks_updated: u32,
    pub bookmarks_updated: u32,
    pub playlists_added: u32,
    pub playlists_updated: u32,
    pub playlists_deleted: u32,
}

impl From<library::sync::SyncReport> for SyncReportDto {
    fn from(r: library::sync::SyncReport) -> Self {
        Self {
            plays_added: r.plays_added,
            plays_unmatched: r.plays_unmatched,
            marks_updated: r.marks_updated,
            bookmarks_updated: r.bookmarks_updated,
            playlists_added: r.playlists_added,
            playlists_updated: r.playlists_updated,
            playlists_deleted: r.playlists_deleted,
        }
    }
}

pub struct DeviceSyncDto {
    pub device_name: String,
    /// What changed here.
    pub received: SyncReportDto,
    /// What changed on the other device (LAN sync only).
    pub sent: Option<SyncReportDto>,
}

pub fn get_device_name() -> anyhow::Result<String> {
    Ok(core()?.device_name()?)
}

pub fn set_device_name(name: String) -> anyhow::Result<()> {
    Ok(core()?.set_device_name(&name)?)
}

/// Sync through a shared folder (Syncthing, Nextcloud, a USB stick…). One entry per other
/// device whose file was read.
pub fn sync_folder(dir: String) -> anyhow::Result<Vec<DeviceSyncDto>> {
    Ok(core()?
        .sync_folder(std::path::Path::new(&dir))?
        .into_iter()
        .map(|(device_name, r)| DeviceSyncDto { device_name, received: r.into(), sent: None })
        .collect())
}

/// Sync with another Waveline on the LAN that has Remote control on (its address and PIN).
pub fn sync_with_device(url: String, pin: String) -> anyhow::Result<DeviceSyncDto> {
    let r = core()?.sync_with_device(&url, &pin)?;
    Ok(DeviceSyncDto { device_name: r.device_name, received: r.received.into(), sent: Some(r.sent.into()) })
}

pub fn export_sync_file(path: String) -> anyhow::Result<()> {
    Ok(core()?.export_sync_file(std::path::Path::new(&path))?)
}

pub fn import_sync_file(path: String) -> anyhow::Result<SyncReportDto> {
    Ok(core()?.import_sync_file(std::path::Path::new(&path))?.into())
}

// ----- restore ----------------------------------------------------------------------------------

pub struct PathRemapDto {
    /// Music folder as the backup knows it ("/storage/emulated/0/Music").
    pub from: String,
    /// Where that music is on this device ("/home/me/Music").
    pub to: String,
}

/// Restore a backup when Waveline next starts (it can't replace the library while running).
/// Ask the user to restart. Throws straight away if the file isn't a Waveline backup.
pub fn stage_restore(backup_path: String, remap: Vec<PathRemapDto>) -> anyhow::Result<()> {
    let pairs: Vec<(String, String)> =
        remap.into_iter().filter(|r| !r.from.trim().is_empty()).map(|r| (r.from, r.to)).collect();
    Ok(core()?.stage_restore(std::path::Path::new(&backup_path), &pairs)?)
}
