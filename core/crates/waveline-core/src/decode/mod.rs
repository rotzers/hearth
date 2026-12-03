//! File decoding: any supported format in, interleaved `f32` frames out, with encoder delay and
//! padding removed so consecutive tracks join without gaps.

pub mod mp4_gapless;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, Timestamp};

use crate::error::{Error, Result};

/// Sample rate and channel count of a stream of interleaved frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

/// Static facts about an opened track.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StreamInfo {
    pub format: AudioFormat,
    /// Total playable frames after gapless trimming, if the container says.
    pub total_frames: Option<u64>,
    pub codec: String,
    pub bits_per_sample: Option<u32>,
    pub lossless: bool,
}

impl StreamInfo {
    pub fn duration_secs(&self) -> Option<f64> {
        self.total_frames.map(|f| f as f64 / self.format.sample_rate as f64)
    }
}

fn codecs() -> &'static CodecRegistry {
    static REG: OnceLock<CodecRegistry> = OnceLock::new();
    REG.get_or_init(|| {
        let mut reg = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut reg);
        #[cfg(feature = "opus")]
        reg.register_audio_decoder::<symphonia_adapter_libopus::OpusDecoder>();
        reg
    })
}

/// File extensions the decoder understands, lower case.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "flac", "wav", "wave", "aif", "aiff", "aifc", "mp3", "mp2", "m4a", "m4b", "mp4", "aac", "alac", "caf", "ogg",
    "oga", "opus", "mka", "webm",
];

pub fn is_supported_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| SUPPORTED_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Trimming the decoder must do itself (MP4 containers), measured in frames.
#[derive(Debug, Clone, Copy, Default)]
struct ManualTrim {
    /// Frames still to drop from the start of the decoded stream.
    skip: u64,
    /// Stop after this many frames have been emitted (counted from the track start).
    limit: Option<u64>,
}

/// Decodes one file into interleaved `f32` frames.
pub struct Decoder {
    path: PathBuf,
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    info: StreamInfo,
    /// Decoded samples not yet handed out (interleaved).
    pending: Vec<f32>,
    pending_pos: usize,
    scratch: Vec<f32>,
    manual: ManualTrim,
    /// Frames emitted since the start of the track (after trimming); the playback position.
    position: u64,
    /// Encoder delay of the container, needed to map seek timestamps for MP4.
    container_delay: u64,
    /// Frames to discard after a seek to land exactly on the requested frame.
    seek_discard: u64,
    time_base_rate: Option<(u32, u32)>,
    finished: bool,
    bad_packets: u32,
}

impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoder").field("path", &self.path).field("info", &self.info).finish()
    }
}

impl Decoder {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file = File::open(&path).map_err(|source| Error::Open { path: path.clone(), source })?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
        if let Some(ext) = &ext {
            hint.with_extension(ext);
        }
        let unsupported = |reason: String| Error::Unsupported { path: path.clone(), reason };

        let reader = symphonia::default::get_probe()
            .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
            .map_err(|e| unsupported(e.to_string()))?;

        let track = reader.default_track(TrackType::Audio).ok_or_else(|| unsupported("no audio track".into()))?;
        let track_id = track.id;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| unsupported("no audio codec parameters".into()))?
            .clone();
        let time_base_rate = track.time_base.map(|tb| (tb.numer.get(), tb.denom.get()));
        let num_frames = track.num_frames;
        let track_delay = track.delay.unwrap_or(0) as u64;
        let track_padding = track.padding.unwrap_or(0) as u64;

        let decoder = codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| unsupported(e.to_string()))?;

        let codec = codecs()
            .get_audio_decoder(params.codec)
            .map(|d| d.codec.info.short_name.to_string())
            .unwrap_or_else(|| format!("{:?}", params.codec));
        let codec_lc = codec.to_ascii_lowercase();
        let lossless = ["flac", "alac", "pcm", "wav", "aiff"].iter().any(|c| codec_lc.contains(c));

        let sample_rate = params.sample_rate.ok_or_else(|| unsupported("unknown sample rate".into()))?;
        let channels = params.channels.as_ref().map(|c| c.count() as u16).unwrap_or(2).max(1);

        // MP4 containers need manual trimming: Symphonia doesn't apply edit lists or iTunSMPB.
        let is_mp4 = matches!(ext.as_deref(), Some("m4a" | "m4b" | "mp4" | "alac"));
        let mut manual = ManualTrim::default();
        let mut container_delay = 0;
        let mut total_frames = num_frames.map(|n| n.saturating_sub(track_delay + track_padding));
        if is_mp4 {
            if let Some(g) = mp4_gapless::read(&path) {
                manual.skip = g.delay;
                container_delay = g.delay;
                manual.limit = g.valid_frames;
                total_frames = g.valid_frames.or_else(|| num_frames.map(|n| n.saturating_sub(g.delay)));
            }
        }

        Ok(Self {
            path,
            reader,
            decoder,
            track_id,
            info: StreamInfo {
                format: AudioFormat { sample_rate, channels },
                total_frames,
                codec,
                bits_per_sample: params.bits_per_sample,
                lossless,
            },
            pending: Vec::new(),
            pending_pos: 0,
            scratch: Vec::new(),
            manual,
            position: 0,
            container_delay,
            seek_discard: 0,
            time_base_rate,
            finished: false,
            bad_packets: 0,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    pub fn format(&self) -> AudioFormat {
        self.info.format
    }

    /// Playback position in frames from the start of the track.
    pub fn position_frames(&self) -> u64 {
        self.position
    }

    /// Packets that failed to decode and were skipped (corruption).
    pub fn bad_packets(&self) -> u32 {
        self.bad_packets
    }

    pub fn is_finished(&self) -> bool {
        self.finished && self.pending_pos >= self.pending.len()
    }

    /// Fill `out` with interleaved frames. Returns the number of *samples* written, which is
    /// always a whole number of frames. Returns 0 only at the end of the track.
    pub fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        let ch = self.info.format.channels as usize;
        let want = out.len() / ch * ch;
        let mut written = 0;
        while written < want {
            if self.pending_pos >= self.pending.len() {
                if self.finished || !self.decode_next()? {
                    self.finished = true;
                    break;
                }
                continue;
            }
            let avail = self.pending.len() - self.pending_pos;
            let mut n = avail.min(want - written);
            if let Some(limit) = self.manual.limit {
                let left = limit.saturating_sub(self.position) as usize * ch;
                if left == 0 {
                    self.finished = true;
                    self.pending.clear();
                    self.pending_pos = 0;
                    break;
                }
                n = n.min(left);
            }
            out[written..written + n].copy_from_slice(&self.pending[self.pending_pos..self.pending_pos + n]);
            self.pending_pos += n;
            written += n;
            self.position += (n / ch) as u64;
        }
        Ok(written)
    }

    /// Decode the next packet into `pending`. Returns false at end of stream.
    fn decode_next(&mut self) -> Result<bool> {
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(false),
                Err(SymError::ResetRequired) => return Ok(false),
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(e) => return Err(Error::Decode(e.to_string())),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let buf = match self.decoder.decode(&packet) {
                Ok(b) => b,
                // Corrupt packet: skip it, like every mainstream player does.
                Err(SymError::DecodeError(e)) => {
                    self.bad_packets += 1;
                    log::warn!("{}: skipping bad packet: {e}", self.path.display());
                    continue;
                }
                Err(SymError::IoError(_)) => continue,
                Err(e) => return Err(Error::Decode(e.to_string())),
            };
            let ch = buf.spec().channels().count().max(1);
            if ch != self.info.format.channels as usize {
                // Rare: channel count changes mid-stream. Keep the declared layout.
                log::warn!("{}: channel count changed {} -> {ch}", self.path.display(), self.info.format.channels);
            }
            self.scratch.clear();
            buf.copy_to_vec_interleaved(&mut self.scratch);
            let declared = self.info.format.channels as usize;
            let frames = self.scratch.len() / ch;
            self.pending.clear();
            self.pending_pos = 0;
            if ch == declared {
                std::mem::swap(&mut self.pending, &mut self.scratch);
            } else {
                self.pending.reserve(frames * declared);
                for f in 0..frames {
                    for c in 0..declared {
                        self.pending.push(self.scratch[f * ch + c.min(ch - 1)]);
                    }
                }
            }
            // Leading trim (MP4 encoder delay, or post-seek alignment).
            let skip = self.manual.skip + self.seek_discard;
            if skip > 0 {
                let drop = (skip as usize).min(frames);
                self.pending_pos = drop * declared;
                let dropped = drop as u64;
                let from_manual = dropped.min(self.manual.skip);
                self.manual.skip -= from_manual;
                self.seek_discard -= dropped - from_manual;
                if self.pending_pos >= self.pending.len() {
                    continue;
                }
            }
            return Ok(true);
        }
    }

    /// Seek to `secs` from the start of the track (after trimming). Sample-accurate: the next
    /// `read` starts exactly at the requested frame. Returns the new position in seconds.
    pub fn seek(&mut self, secs: f64) -> Result<f64> {
        let rate = self.info.format.sample_rate as f64;
        let mut target = (secs.max(0.0) * rate).round() as u64;
        if let Some(total) = self.info.total_frames {
            target = target.min(total);
        }
        // Container timestamps include the MP4 encoder delay.
        let container_frame = target + self.container_delay;
        let to = match self.time_base_rate {
            Some((num, den)) if num == 1 && den == self.info.format.sample_rate => {
                SeekTo::Timestamp { ts: Timestamp::new(container_frame as i64), track_id: self.track_id }
            }
            _ => {
                let t = Time::try_from_secs_f64(container_frame as f64 / rate)
                    .ok_or_else(|| Error::Seek("invalid time".into()))?;
                SeekTo::Time { time: t, track_id: Some(self.track_id) }
            }
        };
        let seeked = self.reader.seek(SeekMode::Accurate, to).map_err(|e| Error::Seek(e.to_string()))?;
        self.decoder.reset();
        self.pending.clear();
        self.pending_pos = 0;
        self.finished = false;

        // Convert the actual landing timestamp to frames.
        let ts_to_frames = |ts: Timestamp| -> u64 {
            match self.time_base_rate {
                Some((num, den)) if den > 0 => {
                    let v = ts.get().max(0) as u128 * num as u128 * self.info.format.sample_rate as u128 / den as u128;
                    v as u64
                }
                _ => ts.get().max(0) as u64,
            }
        };
        let actual = ts_to_frames(seeked.actual_ts);
        let required = ts_to_frames(seeked.required_ts);
        // Frames between where the reader landed and where we asked to be.
        self.seek_discard = required.saturating_sub(actual);
        // Leading MP4 delay still applies if we landed inside it.
        self.manual.skip = self.container_delay.saturating_sub(actual.min(self.container_delay));
        if self.manual.skip > 0 {
            self.seek_discard = self.seek_discard.saturating_sub(self.manual.skip);
        }
        self.position = target;
        Ok(target as f64 / rate)
    }
}

/// Decode a whole file to memory. Convenience for tests, analysis and loudness scanning.
pub fn decode_all(path: impl AsRef<Path>) -> Result<(AudioFormat, Vec<f32>)> {
    let mut dec = Decoder::open(path)?;
    let fmt = dec.format();
    let mut out = Vec::new();
    let mut buf = vec![0f32; 4096 * fmt.channels as usize];
    loop {
        let n = dec.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok((fmt, out))
}
