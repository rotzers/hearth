//! Synchronous renderer: turns a queue of files into one continuous stream of output frames.

use std::collections::VecDeque;

use super::{EngineSettings, EnqueuePosition, QueueItem, RepeatMode, ShuffleMode, SleepTimer};
use crate::decode::{AudioFormat, Decoder};
use crate::dsp::channels;
use crate::dsp::eq::{EqSettings, Equalizer};
use crate::dsp::equal_power;
use crate::dsp::gain::track_gain;
use crate::dsp::limiter::Limiter;
use crate::dsp::resample::StreamResampler;
use crate::dsp::stretch::Stretcher;
use crate::error::Result;

const DECODE_CHUNK: usize = 4096;

/// Things that happened while rendering. `at_frame` counts output frames since the renderer
/// was created, so a player can line events up with what the listener actually hears.
#[derive(Debug, Clone, PartialEq)]
pub enum RenderEvent {
    /// A track became audible at `at_frame`, starting at `offset_secs` into it (non-zero after
    /// a seek).
    TrackStarted {
        queue_index: usize,
        at_frame: u64,
        offset_secs: f64,
        duration_secs: Option<f64>,
        /// Playback speed from this point (track seconds per output second).
        speed: f64,
    },
    /// A track could not be opened or decoded; it was skipped.
    TrackFailed { queue_index: usize, error: String },
    /// Nothing left to play.
    QueueEnded { at_frame: u64 },
    /// The sleep timer stopped playback.
    SleepTimerFired { at_frame: u64 },
}

/// One decoding track with its own format conversion and gain.
struct Voice {
    queue_index: usize,
    dec: Decoder,
    resampler: StreamResampler,
    gain: f32,
    out_channels: usize,
    out_rate: u32,
    buf: VecDeque<f32>,
    done: bool,
    emitted: u64,
    base_secs: f64,
    read_tmp: Vec<f32>,
    conv_tmp: Vec<f32>,
    rs_tmp: Vec<f32>,
}

impl Voice {
    fn open(queue_index: usize, item: &QueueItem, out: AudioFormat, gain: f32) -> Result<Self> {
        let dec = Decoder::open(&item.path)?;
        let fmt = dec.format();
        Ok(Self {
            queue_index,
            resampler: StreamResampler::new(fmt.sample_rate, out.sample_rate, out.channels as usize),
            dec,
            gain,
            out_channels: out.channels as usize,
            out_rate: out.sample_rate,
            buf: VecDeque::with_capacity(out.sample_rate as usize * out.channels as usize),
            done: false,
            emitted: 0,
            base_secs: 0.0,
            read_tmp: vec![0.0; DECODE_CHUNK * fmt.channels as usize],
            conv_tmp: Vec::new(),
            rs_tmp: Vec::new(),
        })
    }

    fn buffered(&self) -> usize {
        self.buf.len() / self.out_channels
    }

    /// Decode until at least `frames` are buffered or the track is fully decoded.
    fn fill_to(&mut self, frames: usize) -> Result<()> {
        let in_ch = self.dec.format().channels as usize;
        while !self.done && self.buffered() < frames {
            let n = self.dec.read(&mut self.read_tmp)?;
            self.rs_tmp.clear();
            if n == 0 {
                self.resampler.finish(&mut self.rs_tmp);
                self.done = true;
            } else {
                self.conv_tmp.clear();
                channels::convert(&self.read_tmp[..n], in_ch, &mut self.conv_tmp, self.out_channels);
                self.resampler.process(&self.conv_tmp, &mut self.rs_tmp);
            }
            let g = self.gain;
            self.buf.extend(self.rs_tmp.iter().map(|s| s * g));
        }
        Ok(())
    }

    /// Move up to `frames` frames into `out` (interleaved). Returns frames moved.
    fn pop(&mut self, out: &mut [f32], frames: usize) -> usize {
        let n = frames.min(self.buffered()).min(out.len() / self.out_channels);
        let samples = n * self.out_channels;
        for (dst, src) in out[..samples].iter_mut().zip(self.buf.drain(..samples)) {
            *dst = src;
        }
        self.emitted += n as u64;
        n
    }

    fn position_secs(&self) -> f64 {
        self.base_secs + self.emitted as f64 / self.out_rate as f64
    }

    fn duration_secs(&self) -> Option<f64> {
        self.dec.info().duration_secs()
    }

    fn finished(&self) -> bool {
        self.done && self.buf.is_empty()
    }

    fn seek(&mut self, secs: f64) -> Result<f64> {
        let pos = self.dec.seek(secs)?;
        self.resampler.reset();
        self.buf.clear();
        self.done = false;
        self.emitted = 0;
        self.base_secs = pos;
        Ok(pos)
    }
}

struct Outgoing {
    voice: Voice,
    done: u64,
    total: u64,
}

struct SleepState {
    timer: SleepTimer,
    elapsed: u64,
    /// (frames faded so far, fade length)
    fading: Option<(u64, u64)>,
    stop_at_boundary: bool,
    tracks_left: u32,
}

/// The synchronous playback core. See the module docs.
pub struct Renderer {
    fmt: AudioFormat,
    queue: Vec<QueueItem>,
    order: Vec<usize>,
    cursor: usize,
    settings: EngineSettings,
    current: Option<Voice>,
    outgoing: Option<Outgoing>,
    eq: Equalizer,
    limiter: Limiter,
    volume_now: f32,
    frames_out: u64,
    /// Frames already written in the render call in progress (event timestamps need it).
    in_render: u64,
    /// Frames produced by the tracks, before speed/pitch processing.
    src_frames: u64,
    /// (source frame, output frame, speed) at the last stretch (re)start: maps event times from
    /// the source timeline to the output timeline.
    anchor: (u64, u64, f64),
    /// One continuous time-stretcher on the whole stream, so track joins stay seamless.
    stretch: Option<Stretcher>,
    st_fifo: VecDeque<f32>,
    st_in: Vec<f32>,
    st_tmp: Vec<f32>,
    st_drained: bool,
    /// (output frame, track offset secs, speed) of recent track starts, for position_secs().
    pos_marks: VecDeque<(u64, f64, f64)>,
    events: Vec<RenderEvent>,
    halted: bool,
    ended: bool,
    sleep: Option<SleepState>,
    mix_a: Vec<f32>,
    mix_b: Vec<f32>,
    rng: u64,
}

impl Renderer {
    pub fn new(fmt: AudioFormat, settings: EngineSettings) -> Self {
        let ch = fmt.channels as usize;
        let mut limiter = Limiter::new(fmt.sample_rate, ch, -1.0);
        limiter.set_enabled(settings.limiter);
        let mut r = Self {
            eq: Equalizer::new(settings.eq.clone(), fmt.sample_rate, ch),
            limiter,
            volume_now: settings.volume,
            fmt,
            queue: Vec::new(),
            order: Vec::new(),
            cursor: 0,
            settings,
            current: None,
            outgoing: None,
            frames_out: 0,
            in_render: 0,
            src_frames: 0,
            anchor: (0, 0, 1.0),
            stretch: None,
            st_fifo: VecDeque::new(),
            st_in: Vec::new(),
            st_tmp: Vec::new(),
            st_drained: false,
            pos_marks: VecDeque::new(),
            events: Vec::new(),
            halted: false,
            ended: true,
            sleep: None,
            mix_a: Vec::new(),
            mix_b: Vec::new(),
            rng: 0x9E37_79B9_7F4A_7C15,
        };
        r.rebuild_stretch();
        r
    }

    // ----- queue ---------------------------------------------------------------------------

    pub fn format(&self) -> AudioFormat {
        self.fmt
    }

    pub fn queue(&self) -> &[QueueItem] {
        &self.queue
    }

    /// Queue indices in play order.
    pub fn order(&self) -> &[usize] {
        &self.order
    }

    pub fn settings(&self) -> &EngineSettings {
        &self.settings
    }

    pub fn frames_out(&self) -> u64 {
        self.frames_out
    }

    /// Replace the queue and start at `start` (a queue index).
    pub fn set_queue(&mut self, items: Vec<QueueItem>, start: usize) {
        self.queue = items;
        self.current = None;
        self.outgoing = None;
        self.halted = false;
        self.ended = self.queue.is_empty();
        let start = start.min(self.queue.len().saturating_sub(1));
        self.rebuild_order(Some(start));
        self.reset_dsp_state();
    }

    pub fn enqueue(&mut self, items: Vec<QueueItem>, pos: EnqueuePosition) {
        let first_new = self.queue.len();
        let count = items.len();
        self.queue.extend(items);
        let new_indices = first_new..first_new + count;
        if self.order.is_empty() {
            self.order.extend(new_indices);
            self.cursor = 0;
            self.ended = false;
            return;
        }
        match pos {
            EnqueuePosition::Next => {
                let at = (self.cursor + 1).min(self.order.len());
                self.order.splice(at..at, new_indices);
            }
            EnqueuePosition::End => self.order.extend(new_indices),
        }
        if self.ended && self.current.is_none() {
            // Queue had finished: continue with the new tracks.
            self.cursor = self.order.iter().position(|&i| i == first_new).unwrap_or(0);
            self.ended = false;
        }
    }

    /// Remove a queue entry. Removing the playing track skips to the next one.
    pub fn remove(&mut self, queue_index: usize) {
        if queue_index >= self.queue.len() {
            return;
        }
        let playing = self.current_queue_index() == Some(queue_index);
        let pos = self.order.iter().position(|&i| i == queue_index);
        self.queue.remove(queue_index);
        if let Some(p) = pos {
            self.order.remove(p);
            if p < self.cursor || (p == self.cursor && playing && self.cursor > 0 && self.cursor >= self.order.len()) {
                self.cursor = self.cursor.saturating_sub(1);
            }
        }
        for i in self.order.iter_mut() {
            if *i > queue_index {
                *i -= 1;
            }
        }
        let fix = |v: &mut Voice| {
            if v.queue_index > queue_index {
                v.queue_index -= 1;
            }
        };
        if playing {
            self.current = None;
            if self.cursor >= self.order.len() {
                self.ended = true;
            }
        } else if let Some(v) = self.current.as_mut() {
            fix(v);
        }
        if let Some(o) = self.outgoing.as_mut() {
            if o.voice.queue_index == queue_index {
                self.outgoing = None;
            } else {
                fix(&mut o.voice);
            }
        }
    }

    /// Move a queue entry (queue order; also the play order when shuffle is off).
    pub fn move_item(&mut self, from: usize, to: usize) {
        if from >= self.queue.len() || to >= self.queue.len() || from == to {
            return;
        }
        let item = self.queue.remove(from);
        self.queue.insert(to, item);
        let remap = |i: usize| -> usize {
            if i == from {
                to
            } else if from < to && i > from && i <= to {
                i - 1
            } else if from > to && i >= to && i < from {
                i + 1
            } else {
                i
            }
        };
        if self.settings.shuffle {
            for i in self.order.iter_mut() {
                *i = remap(*i);
            }
        } else {
            let cur = self.order.get(self.cursor).map(|&i| remap(i));
            self.order = (0..self.queue.len()).collect();
            if let Some(c) = cur {
                self.cursor = c;
            }
        }
        if let Some(v) = self.current.as_mut() {
            v.queue_index = remap(v.queue_index);
        }
        if let Some(o) = self.outgoing.as_mut() {
            o.voice.queue_index = remap(o.voice.queue_index);
        }
    }

    pub fn clear(&mut self) {
        self.set_queue(Vec::new(), 0);
    }

    fn rebuild_order(&mut self, keep_current: Option<usize>) {
        let n = self.queue.len();
        let keep_current = keep_current.filter(|&i| i < n);
        if !self.settings.shuffle {
            self.order = (0..n).collect();
            self.cursor = keep_current.unwrap_or(0).min(n.saturating_sub(1));
            return;
        }
        self.order = match self.settings.shuffle_mode {
            ShuffleMode::Albums => self.album_shuffle(keep_current),
            mode => {
                let mut rest: Vec<usize> = (0..n).filter(|&i| Some(i) != keep_current).collect();
                self.fisher_yates(&mut rest);
                let mut order: Vec<usize> = keep_current.into_iter().chain(rest).collect();
                if mode == ShuffleMode::Smart {
                    spread_artists(&self.queue, &mut order);
                }
                order
            }
        };
        self.cursor = keep_current.and_then(|c| self.order.iter().position(|&i| i == c)).unwrap_or(0);
    }

    fn fisher_yates(&mut self, v: &mut [usize]) {
        // Small xorshift generator: no extra dependency, reproducible in tests with seed().
        for i in (1..v.len()).rev() {
            let j = (self.next_rand() % (i as u64 + 1)) as usize;
            v.swap(i, j);
        }
    }

    /// Albums in random order, each album's tracks in queue order. The current track's album
    /// comes first so playback continues where it is.
    fn album_shuffle(&mut self, keep_current: Option<usize>) -> Vec<usize> {
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut index_of: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for (i, item) in self.queue.iter().enumerate() {
            match item.album_key.as_deref() {
                Some(k) => match index_of.get(k) {
                    Some(&g) => groups[g].push(i),
                    None => {
                        index_of.insert(k, groups.len());
                        groups.push(vec![i]);
                    }
                },
                None => groups.push(vec![i]),
            }
        }
        let first = keep_current.and_then(|c| groups.iter().position(|g| g.contains(&c)));
        let mut rest: Vec<usize> = (0..groups.len()).filter(|&g| Some(g) != first).collect();
        self.fisher_yates(&mut rest);
        first.into_iter().chain(rest).flat_map(|g| groups[g].clone()).collect()
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    /// Seed the shuffle generator (tests use a fixed seed; the player seeds from the clock).
    pub fn seed(&mut self, seed: u64) {
        self.rng = seed | 1;
    }

    /// Queue index of the playing track (the incoming one during a crossfade).
    pub fn current_queue_index(&self) -> Option<usize> {
        self.current.as_ref().map(|v| v.queue_index).or_else(|| {
            if self.ended {
                None
            } else {
                self.order.get(self.cursor).copied()
            }
        })
    }

    /// Position in the playing track at the renderer's output (before the device buffer).
    pub fn position_secs(&self) -> f64 {
        let rate = self.fmt.sample_rate as f64;
        match self.pos_marks.iter().rev().find(|m| m.0 <= self.frames_out) {
            Some(&(at, offset, speed)) => offset + (self.frames_out - at) as f64 / rate * speed,
            None => self.current.as_ref().map(|v| v.position_secs()).unwrap_or(0.0),
        }
    }

    fn push_started(
        &mut self,
        queue_index: usize,
        at_frame: u64,
        offset_secs: f64,
        duration_secs: Option<f64>,
        speed: f64,
    ) {
        self.events.push(RenderEvent::TrackStarted { queue_index, at_frame, offset_secs, duration_secs, speed });
        // A new start at or before an older mark replaces it (seek, skip).
        while matches!(self.pos_marks.back(), Some(m) if m.0 >= at_frame) {
            self.pos_marks.pop_back();
        }
        self.pos_marks.push_back((at_frame, offset_secs, speed));
        while self.pos_marks.len() > 4 {
            self.pos_marks.pop_front();
        }
    }

    pub fn duration_secs(&self) -> Option<f64> {
        self.current.as_ref().and_then(|v| v.duration_secs())
    }

    pub fn is_ended(&self) -> bool {
        self.ended
    }

    pub fn is_halted(&self) -> bool {
        self.halted
    }

    /// Clear a sleep-timer halt so playback can continue.
    pub fn resume(&mut self) {
        self.halted = false;
        if self.ended && !self.order.is_empty() && self.current.is_none() {
            // Play again from the start of the queue.
            self.cursor = 0;
            self.ended = false;
        }
    }

    pub fn take_events(&mut self) -> Vec<RenderEvent> {
        std::mem::take(&mut self.events)
    }

    // ----- transport -------------------------------------------------------------------------

    /// Position in play order that follows `cursor`, honouring repeat.
    fn next_cursor(&self, user_initiated: bool) -> Option<usize> {
        if self.order.is_empty() {
            return None;
        }
        if self.settings.repeat == RepeatMode::One && !user_initiated {
            return Some(self.cursor);
        }
        if self.cursor + 1 < self.order.len() {
            Some(self.cursor + 1)
        } else if self.settings.repeat != RepeatMode::Off {
            Some(0)
        } else {
            None
        }
    }

    pub fn next(&mut self) {
        self.outgoing = None;
        self.current = None;
        self.reset_dsp_state();
        match self.next_cursor(true) {
            Some(c) => {
                self.cursor = c;
                self.ended = false;
            }
            None => {
                self.ended = true;
                self.events.push(RenderEvent::QueueEnded { at_frame: self.frames_out });
            }
        }
    }

    /// Restart the track if more than 3 s in, else go to the previous one.
    pub fn previous(&mut self) {
        if self.position_secs() > 3.0 || self.order.is_empty() {
            let _ = self.seek(0.0);
            return;
        }
        self.outgoing = None;
        self.current = None;
        self.ended = false;
        if self.cursor > 0 {
            self.cursor -= 1;
        } else if self.settings.repeat == RepeatMode::All {
            self.cursor = self.order.len() - 1;
        }
        self.reset_dsp_state();
    }

    /// Jump to a queue index.
    pub fn jump_to(&mut self, queue_index: usize) {
        if let Some(pos) = self.order.iter().position(|&i| i == queue_index) {
            self.outgoing = None;
            self.current = None;
            self.cursor = pos;
            self.ended = false;
            self.halted = false;
            self.reset_dsp_state();
        }
    }

    /// Seek within the playing track.
    pub fn seek(&mut self, secs: f64) -> Result<f64> {
        self.outgoing = None;
        self.reset_dsp_state();
        if self.current.is_none() && !self.ended {
            self.start_current()?;
        }
        let (at, speed) = (self.frames_out, self.speed());
        let Some(v) = self.current.as_mut() else { return Ok(0.0) };
        let pos = v.seek(secs)?;
        let (queue_index, duration_secs) = (v.queue_index, v.duration_secs());
        self.push_started(queue_index, at, pos, duration_secs, speed);
        Ok(pos)
    }

    // ----- settings --------------------------------------------------------------------------

    pub fn set_settings(&mut self, settings: EngineSettings) {
        let shuffle_changed = settings.shuffle != self.settings.shuffle
            || (settings.shuffle && settings.shuffle_mode != self.settings.shuffle_mode);
        self.limiter.set_enabled(settings.limiter);
        let rg_changed = settings.replay_gain != self.settings.replay_gain;
        let stretch_changed =
            settings.speed != self.settings.speed || settings.pitch_semitones != self.settings.pitch_semitones;
        self.settings = settings;
        if stretch_changed {
            // Audio already stretched but not yet output is dropped (a few ms); the track
            // continues from where the source is.
            self.rebuild_stretch();
            let (at, speed) = (self.frames_out, self.speed());
            if let Some((qi, pos, dur)) =
                self.current.as_ref().map(|v| (v.queue_index, v.position_secs(), v.duration_secs()))
            {
                self.push_started(qi, at, pos, dur, speed);
            }
        }
        if shuffle_changed {
            let cur = self.current_queue_index();
            self.rebuild_order(cur);
            if let Some(c) = cur {
                self.cursor = self.order.iter().position(|&i| i == c).unwrap_or(0);
            }
        }
        if rg_changed {
            if let Some(v) = self.current.as_mut() {
                let idx = v.queue_index;
                let g = Self::gain_for(&self.queue, &self.order, self.cursor, &self.settings, idx);
                // Already-decoded audio keeps its old gain; at most ~0.5 s.
                v.gain = g;
            }
        }
    }

    /// The EQ that should be active now: device binding, else the playing track's own EQ,
    /// else the default.
    pub fn active_eq(&self) -> &EqSettings {
        if let Some(d) = &self.settings.device_eq {
            return d;
        }
        self.current
            .as_ref()
            .and_then(|v| self.queue.get(v.queue_index))
            .and_then(|q| q.eq.as_ref())
            .unwrap_or(&self.settings.eq)
    }

    fn refresh_eq(&mut self) {
        if self.eq.settings() != self.active_eq() {
            let eq = self.active_eq().clone();
            self.eq.set_settings(eq);
        }
    }

    pub fn set_eq(&mut self, eq: EqSettings) {
        let mut s = self.settings.clone();
        s.eq = eq;
        self.set_settings(s);
    }

    pub fn set_sleep_timer(&mut self, timer: Option<SleepTimer>) {
        self.sleep = timer.map(|t| SleepState {
            tracks_left: match t {
                SleepTimer::Tracks { count } => count.max(1),
                _ => 0,
            },
            timer: t,
            elapsed: 0,
            fading: None,
            stop_at_boundary: false,
        });
    }

    pub fn sleep_timer(&self) -> Option<SleepTimer> {
        self.sleep.as_ref().map(|s| s.timer)
    }

    /// Seconds until a time-based sleep timer fires.
    pub fn sleep_remaining_secs(&self) -> Option<f64> {
        let s = self.sleep.as_ref()?;
        match s.timer {
            SleepTimer::After { secs, .. } => Some((secs - s.elapsed as f64 / self.fmt.sample_rate as f64).max(0.0)),
            _ => None,
        }
    }

    /// Change the output format (new device). The current track continues from where it was.
    pub fn set_format(&mut self, fmt: AudioFormat) -> Result<()> {
        if fmt == self.fmt {
            return Ok(());
        }
        let resume = self.current.as_ref().map(|v| (v.queue_index, v.position_secs()));
        self.fmt = fmt;
        self.eq.set_format(fmt.sample_rate, fmt.channels as usize);
        self.limiter = Limiter::new(fmt.sample_rate, fmt.channels as usize, -1.0);
        self.limiter.set_enabled(self.settings.limiter);
        self.rebuild_stretch();
        self.outgoing = None;
        self.current = None;
        if let Some((_, pos)) = resume {
            self.start_current()?;
            self.seek(pos)?;
        }
        Ok(())
    }

    fn reset_dsp_state(&mut self) {
        self.eq.reset();
        self.limiter.reset();
        self.reset_stretch_stream();
    }

    /// Current playback speed (1.0 when no stretching is active).
    pub fn speed(&self) -> f64 {
        self.stretch.as_ref().map(|s| s.speed()).unwrap_or(1.0)
    }

    /// Output frame at which source frame `src_frames + offset` will be heard.
    fn event_frame(&self, offset: u64) -> u64 {
        map_frame(self.anchor, self.src_frames + offset)
    }

    /// Drop stretched audio not yet output and restart the stretcher (seek, skip, new queue).
    fn reset_stretch_stream(&mut self) {
        self.st_fifo.clear();
        self.st_drained = false;
        if let Some(st) = self.stretch.as_mut() {
            st.reset();
        }
        self.anchor = (self.src_frames, self.frames_out, self.speed());
    }

    fn rebuild_stretch(&mut self) {
        self.stretch = Stretcher::new(
            self.fmt.channels as usize,
            self.fmt.sample_rate,
            self.settings.speed as f64,
            self.settings.pitch_semitones as f64,
        );
        self.reset_stretch_stream();
    }

    fn gain_for(queue: &[QueueItem], order: &[usize], cursor: usize, settings: &EngineSettings, idx: usize) -> f32 {
        let item = &queue[idx];
        let album_context = !settings.shuffle && {
            let pos = order.iter().position(|&i| i == idx).unwrap_or(cursor);
            let prev = pos.checked_sub(1).and_then(|p| order.get(p)).map(|&i| &queue[i]);
            let next = order.get(pos + 1).map(|&i| &queue[i]);
            prev.map(|p| p.is_followed_on_album_by(item)).unwrap_or(false)
                || next.map(|n| item.is_followed_on_album_by(n)).unwrap_or(false)
        };
        track_gain(&item.replay_gain, &settings.replay_gain, album_context)
    }

    /// Open the track at `cursor`. Tracks that fail to open are skipped with an event.
    fn start_current(&mut self) -> Result<bool> {
        let mut attempts = 0;
        while !self.ended && attempts < self.order.len().max(1) {
            let Some(&idx) = self.order.get(self.cursor) else {
                self.ended = true;
                break;
            };
            let gain = Self::gain_for(&self.queue, &self.order, self.cursor, &self.settings, idx);
            match Voice::open(idx, &self.queue[idx], self.fmt, gain) {
                Ok(mut v) => {
                    let duration_secs = v.duration_secs();
                    // Resume a bookmarked long track (once).
                    let mut offset_secs = 0.0;
                    if let Some(start) = self.queue[idx].start_secs.take().filter(|s| *s > 0.0) {
                        match v.seek(start) {
                            Ok(pos) => offset_secs = pos,
                            Err(e) => log::warn!("bookmark seek failed: {e}"),
                        }
                    }
                    let (at_frame, speed) = (self.event_frame(self.in_render), self.speed());
                    self.push_started(idx, at_frame, offset_secs, duration_secs, speed);
                    self.current = Some(v);
                    self.refresh_eq();
                    return Ok(true);
                }
                Err(e) => {
                    self.events.push(RenderEvent::TrackFailed { queue_index: idx, error: e.to_string() });
                    attempts += 1;
                    match self.next_cursor(true) {
                        Some(c) if c != self.cursor || self.order.len() > 1 => self.cursor = c,
                        _ => self.ended = true,
                    }
                }
            }
        }
        if self.ended {
            self.events.push(RenderEvent::QueueEnded { at_frame: self.event_frame(self.in_render) });
        }
        Ok(false)
    }

    /// Crossfade length for the transition after the current track, in frames (0 = gapless).
    fn crossfade_frames(&self) -> usize {
        if self.settings.crossfade_secs <= 0.0 || self.settings.repeat == RepeatMode::One {
            return 0;
        }
        let Some(cur) = self.current.as_ref() else { return 0 };
        let Some(next_cursor) = self.next_cursor(false) else { return 0 };
        let next_idx = self.order[next_cursor];
        if next_idx == cur.queue_index || self.sleep_stops_after(Some(cur.queue_index), Some(next_cursor)) {
            return 0;
        }
        if self.settings.smart_crossfade
            && !self.settings.shuffle
            && self.queue[cur.queue_index].is_followed_on_album_by(&self.queue[next_idx])
        {
            return 0;
        }
        (self.settings.crossfade_secs.min(12.0) * self.fmt.sample_rate as f32) as usize
    }

    /// Would the sleep timer stop playback at the end of the track `finished_idx`?
    fn sleep_stops_after(&self, finished_idx: Option<usize>, next: Option<usize>) -> bool {
        let Some(s) = self.sleep.as_ref() else { return false };
        match s.timer {
            SleepTimer::After { .. } => s.stop_at_boundary,
            SleepTimer::Tracks { .. } => s.tracks_left <= 1,
            SleepTimer::EndOfAlbum => {
                let fin = finished_idx.map(|i| &self.queue[i]);
                let nxt = next.map(|c| &self.queue[self.order[c]]);
                match (fin, nxt) {
                    (Some(f), Some(n)) => f.album_key.is_none() || f.album_key != n.album_key,
                    _ => true,
                }
            }
        }
    }

    /// Called when a track has fully played (or starts its crossfade tail). Advances the cursor
    /// and returns whether playback continues with another track.
    fn on_track_boundary(&mut self, finished_idx: Option<usize>, at_frame: u64) -> bool {
        let next = self.next_cursor(false);
        if self.sleep.is_some() {
            let stop = self.sleep_stops_after(finished_idx, next);
            if let Some(s) = self.sleep.as_mut() {
                s.tracks_left = s.tracks_left.saturating_sub(1);
            }
            if stop {
                self.sleep = None;
                self.halted = true;
                self.events.push(RenderEvent::SleepTimerFired { at_frame });
                if let Some(c) = next {
                    self.cursor = c;
                } else {
                    self.ended = true;
                }
                return false;
            }
        }
        match next {
            Some(c) => {
                self.cursor = c;
                true
            }
            None => {
                self.ended = true;
                self.events.push(RenderEvent::QueueEnded { at_frame });
                false
            }
        }
    }

    // ----- rendering -------------------------------------------------------------------------

    /// Render interleaved output into `out`. Returns frames written; fewer than requested means
    /// the queue ended or the sleep timer fired (the caller fills the rest with silence).
    pub fn render(&mut self, out: &mut [f32]) -> Result<usize> {
        let ch = self.fmt.channels as usize;
        let want = out.len() / ch;
        let filled = if self.stretch.is_none() {
            self.render_source(out)?
        } else {
            if self.st_drained && self.st_fifo.is_empty() {
                // The stream ended earlier (queue end, sleep timer); playback is resuming.
                self.reset_stretch_stream();
            }
            const BLOCK: usize = 1024;
            let mut src = std::mem::take(&mut self.st_in);
            src.resize(BLOCK * ch, 0.0);
            while self.st_fifo.len() / ch < want && !self.st_drained {
                let n = self.render_source(&mut src)?;
                let st = self.stretch.as_mut().expect("stretcher");
                self.st_tmp.clear();
                st.process(&src[..n * ch], &mut self.st_tmp);
                if n < BLOCK {
                    st.finish(&mut self.st_tmp);
                    self.st_drained = true;
                }
                self.st_fifo.extend(self.st_tmp.iter().copied());
            }
            self.st_in = src;
            let n = (self.st_fifo.len() / ch).min(want);
            for (d, s) in out[..n * ch].iter_mut().zip(self.st_fifo.drain(..n * ch)) {
                *d = s;
            }
            n
        };
        self.post_process(&mut out[..filled * ch]);
        self.frames_out += filled as u64;
        Ok(filled)
    }

    /// Produce frames from the tracks (queue, gapless joins, crossfade, ReplayGain), before
    /// speed/pitch and the output DSP chain.
    fn render_source(&mut self, out: &mut [f32]) -> Result<usize> {
        let ch = self.fmt.channels as usize;
        let want = out.len() / ch;
        let mut filled = 0;

        while filled < want && !self.halted {
            self.in_render = filled as u64;
            if self.current.is_none() && self.outgoing.is_none() && (self.ended || !self.start_current()?) {
                break;
            }

            // ---- crossfade in progress: mix outgoing tail with incoming head ----
            if let Some(mut og) = self.outgoing.take() {
                let n = (want - filled).min((og.total - og.done) as usize);
                self.mix_a.resize(n * ch, 0.0);
                self.mix_b.clear();
                self.mix_b.resize(n * ch, 0.0);
                let got_a = og.voice.pop(&mut self.mix_a, n);
                self.mix_a[got_a * ch..].fill(0.0);
                if let Some(cur) = self.current.as_mut() {
                    if let Err(e) = cur.fill_to(n) {
                        self.events
                            .push(RenderEvent::TrackFailed { queue_index: cur.queue_index, error: e.to_string() });
                        cur.done = true;
                    }
                    cur.pop(&mut self.mix_b, n);
                }
                let dst = &mut out[filled * ch..(filled + n) * ch];
                for f in 0..n {
                    let t = (og.done + f as u64) as f32 / og.total.max(1) as f32;
                    let (ga, gb) = equal_power(t);
                    for c in 0..ch {
                        let i = f * ch + c;
                        dst[i] = self.mix_a[i] * ga + self.mix_b[i] * gb;
                    }
                }
                og.done += n as u64;
                filled += n;
                if og.done < og.total {
                    self.outgoing = Some(og);
                }
                continue;
            }

            let reserve = self.crossfade_frames();
            let (anchor, src_base) = (self.anchor, self.src_frames);
            let cur = self.current.as_mut().expect("current voice");
            if let Err(e) = cur.fill_to(reserve + (want - filled) + 1) {
                self.events.push(RenderEvent::TrackFailed { queue_index: cur.queue_index, error: e.to_string() });
                cur.done = true;
                cur.buf.clear();
            }
            // Hold back `reserve` frames: they may become the crossfade tail.
            let available = cur.buffered().saturating_sub(reserve);
            let n = cur.pop(&mut out[filled * ch..], (want - filled).min(available));
            filled += n;
            let at = map_frame(anchor, src_base + filled as u64);

            if cur.done && reserve > 0 && cur.buffered() > 0 && cur.buffered() <= reserve {
                // Track decoded to the end: its remaining tail fades out under the next track.
                let finishing = self.current.take().expect("current voice");
                let total = finishing.buffered() as u64;
                let cont = self.on_track_boundary(Some(finishing.queue_index), at);
                self.outgoing = Some(Outgoing { voice: finishing, done: 0, total });
                self.in_render = filled as u64;
                if cont {
                    self.start_current()?;
                }
                continue;
            }
            if self.current.as_ref().map(|v| v.finished()).unwrap_or(false) {
                let finished = self.current.take().map(|v| v.queue_index);
                if !self.on_track_boundary(finished, at) {
                    break;
                }
            } else if n == 0 {
                // Decoder produced nothing and isn't done: avoid spinning.
                break;
            }
        }

        self.in_render = 0;
        self.src_frames += filled as u64;
        Ok(filled)
    }

    fn post_process(&mut self, buf: &mut [f32]) {
        let ch = self.fmt.channels as usize;
        channels::apply_balance_mono(buf, ch, self.settings.balance, self.settings.mono);
        self.eq.process(buf);
        // Volume with a 20 ms ramp to avoid zipper noise.
        let target = self.settings.volume.clamp(0.0, 1.0);
        let step = 1.0 / (0.02 * self.fmt.sample_rate as f32);
        for frame in buf.chunks_exact_mut(ch) {
            if self.volume_now != target {
                let d = target - self.volume_now;
                self.volume_now += d.clamp(-step, step);
            }
            // Perceptual curve: cube law is close to how loudness knobs feel.
            let g = self.volume_now * self.volume_now * self.volume_now;
            for s in frame.iter_mut() {
                *s *= g;
            }
        }
        self.limiter.process(buf);
        self.apply_sleep(buf);
        for s in buf.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
    }

    fn apply_sleep(&mut self, buf: &mut [f32]) {
        let ch = self.fmt.channels as usize;
        let rate = self.fmt.sample_rate as f64;
        let frames = (buf.len() / ch) as u64;
        let Some(s) = self.sleep.as_mut() else { return };
        s.elapsed += frames;
        if let SleepTimer::After { secs, finish_track, fade_secs } = s.timer {
            let due = (secs * rate) as u64;
            if s.elapsed >= due && s.fading.is_none() && !s.stop_at_boundary {
                if finish_track {
                    s.stop_at_boundary = true;
                } else {
                    s.fading = Some((0, ((fade_secs * rate) as u64).max(1)));
                }
            }
        }
        if let Some((done, total)) = s.fading.as_mut() {
            for frame in buf.chunks_exact_mut(ch) {
                let g = 1.0 - (*done as f32 / *total as f32).min(1.0);
                for x in frame.iter_mut() {
                    *x *= g * g;
                }
                *done += 1;
            }
            if *done >= *total {
                self.sleep = None;
                self.halted = true;
                self.events.push(RenderEvent::SleepTimerFired { at_frame: self.frames_out + frames });
            }
        }
    }
}

/// Reorder so the same artist doesn't play twice in a row where another choice exists.
/// Position 0 (the current track) never moves.
fn spread_artists(queue: &[QueueItem], order: &mut [usize]) {
    let artist = |i: usize| queue[i].artist.as_deref().map(|a| a.to_lowercase());
    let n = order.len();
    for i in 1..n {
        let prev = artist(order[i - 1]);
        if prev.is_none() || artist(order[i]) != prev {
            continue;
        }
        // Prefer a later track by someone else.
        if let Some(j) = (i + 1..n).find(|&j| artist(order[j]) != prev) {
            order.swap(i, j);
            continue;
        }
        // Near the end: swap with an earlier slot where both tracks fit their new neighbours.
        let here = artist(order[i]);
        let next = order.get(i + 1).and_then(|&x| artist(x));
        let fits = |k: usize, order: &[usize]| {
            let cand = artist(order[k]);
            cand != prev
                && (next.is_none() || cand != next)
                && artist(order[k - 1]) != here
                && artist(order[k + 1]) != here
        };
        if let Some(k) = (1..i.saturating_sub(1)).find(|&k| fits(k, order)) {
            order.swap(i, k);
        }
    }
}

/// Source-timeline frame to output-timeline frame, given the stretch anchor.
fn map_frame((pre0, post0, speed): (u64, u64, f64), pre: u64) -> u64 {
    post0 + (pre.saturating_sub(pre0) as f64 / speed).round() as u64
}
