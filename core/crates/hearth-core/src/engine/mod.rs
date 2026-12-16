//! Playback engine.
//!
//! * [`renderer::Renderer`] is synchronous and deterministic: queue, gapless handoff, crossfade,
//!   ReplayGain, EQ, limiter, volume and sleep timer. Tests render it straight to memory.
//! * [`player::Player`] runs a renderer on a producer thread and feeds an audio device through a
//!   lock-free ring buffer. The device callback never locks, allocates or touches files.

pub mod output;
pub mod player;
pub mod renderer;

use std::path::PathBuf;

use crate::dsp::eq::EqSettings;
use crate::dsp::gain::{ReplayGainInfo, ReplayGainSettings};

pub use player::{Backend, PlaybackState, Player, PlayerConfig, PlayerEvent, PlayerStatus, PreviousTrack};
pub use renderer::{RenderEvent, Renderer};

/// One entry in the play queue.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QueueItem {
    pub path: PathBuf,
    /// Library track id, when the file is in the library.
    #[serde(default)]
    pub track_id: Option<i64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    /// Identifies the album for smart crossfade and smart ReplayGain (album + album artist).
    #[serde(default)]
    pub album_key: Option<String>,
    #[serde(default)]
    pub disc_number: Option<u32>,
    #[serde(default)]
    pub track_number: Option<u32>,
    #[serde(default)]
    pub replay_gain: ReplayGainInfo,
    /// Start this far into the track (long-track bookmarks). Used once, then cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_secs: Option<f64>,
    /// EQ for this track (album/genre binding). `None` uses the default EQ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eq: Option<EqSettings>,
}

impl QueueItem {
    pub fn from_path(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            track_id: None,
            title: None,
            artist: None,
            album: None,
            album_key: None,
            disc_number: None,
            track_number: None,
            replay_gain: ReplayGainInfo::default(),
            start_secs: None,
            eq: None,
        }
    }

    /// True when `next` directly follows `self` on the same album.
    pub fn is_followed_on_album_by(&self, next: &QueueItem) -> bool {
        match (&self.album_key, &next.album_key) {
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
        match (self.track_number, next.track_number) {
            (Some(t1), Some(t2)) => {
                let d1 = self.disc_number.unwrap_or(1);
                let d2 = next.disc_number.unwrap_or(1);
                (d1 == d2 && t2 == t1 + 1) || (d2 == d1 + 1 && t2 == 1)
            }
            // Same album, unknown numbering: assume album order.
            _ => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

/// How shuffle orders the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShuffleMode {
    /// Uniform random order.
    Tracks,
    /// Random, but never the same artist twice in a row when it can be avoided.
    #[default]
    Smart,
    /// Shuffle whole albums; tracks inside an album keep their order.
    Albums,
}

/// Where to insert enqueued tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnqueuePosition {
    Next,
    End,
}

/// When playback should stop on its own.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum SleepTimer {
    /// Stop after this much playback time. Optionally let the current track finish, else fade
    /// out over `fade_secs`.
    After { secs: f64, finish_track: bool, fade_secs: f64 },
    /// Stop after this many more tracks finish (the current one counts as the first).
    Tracks { count: u32 },
    /// Stop when the current album ends.
    EndOfAlbum,
}

/// Engine settings the UI can change at any time.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EngineSettings {
    /// 0 disables crossfade. Up to 12 s.
    pub crossfade_secs: f32,
    /// Never crossfade between consecutive tracks of the same album.
    pub smart_crossfade: bool,
    pub replay_gain: ReplayGainSettings,
    pub eq: EqSettings,
    pub limiter: bool,
    pub volume: f32,
    pub balance: f32,
    pub mono: bool,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    #[serde(default)]
    pub shuffle_mode: ShuffleMode,
    /// EQ bound to the current output device (e.g. headphone correction). Overrides per-track
    /// and default EQ. Set by the app when the device changes; not a user setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_eq: Option<EqSettings>,
    /// Playback speed, 0.5–2.0. Pitch is preserved.
    #[serde(default = "one")]
    pub speed: f32,
    /// Pitch shift in semitones, −12…+12 (−0.3177 retunes A440 to A432).
    #[serde(default)]
    pub pitch_semitones: f32,
    /// After pausing because the output device disappeared (headphones unplugged, Bluetooth out
    /// of range), resume when that same device comes back within 10 minutes.
    #[serde(default = "yes")]
    pub resume_on_reconnect: bool,
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

impl Default for EngineSettings {
    fn default() -> Self {
        let mut eq = EqSettings::graphic(10);
        eq.enabled = false;
        Self {
            crossfade_secs: 0.0,
            smart_crossfade: true,
            replay_gain: ReplayGainSettings::default(),
            eq,
            limiter: true,
            volume: 1.0,
            balance: 0.0,
            mono: false,
            repeat: RepeatMode::Off,
            shuffle: false,
            shuffle_mode: ShuffleMode::Smart,
            device_eq: None,
            speed: 1.0,
            pitch_semitones: 0.0,
            resume_on_reconnect: true,
        }
    }
}
