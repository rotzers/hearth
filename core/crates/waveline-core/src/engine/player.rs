//! Threaded player: a renderer on a producer thread feeding an audio device.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use parking_lot::Mutex;

use super::output::{self, OutputHandle, OutputShared, StartedOutput};
use super::renderer::{RenderEvent, Renderer};
use super::{EngineSettings, EnqueuePosition, QueueItem, SleepTimer};
use crate::decode::AudioFormat;
use crate::error::Result;

const BLOCK_FRAMES: usize = 1024;

/// Where audio goes.
#[derive(Debug, Clone)]
pub enum Backend {
    /// The system's audio device (cpal). `None` = default device.
    #[cfg(feature = "output-cpal")]
    System { device: Option<String> },
    /// No device. `realtime` paces consumption like a sound card.
    Null { format: AudioFormat, realtime: bool },
}

#[derive(Debug, Clone)]
pub struct PlayerConfig {
    pub backend: Backend,
    /// Ring buffer length. 250–500 ms is a good range.
    pub buffer_ms: u32,
    pub settings: EngineSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

/// Snapshot for the UI and system media controls.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PlayerStatus {
    pub state: PlaybackState,
    pub queue_index: Option<usize>,
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    pub queue_len: usize,
    pub output: Option<AudioFormat>,
    pub device: Option<String>,
    pub settings: EngineSettings,
    pub sleep_timer: Option<SleepTimer>,
    pub sleep_remaining_secs: Option<f64>,
    pub underruns: u64,
}

/// Notifications for the UI, timed to what the listener hears.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum PlayerEvent {
    /// The audible track changed. `previous` says how far the last track got, so play history
    /// can be recorded exactly (not by sampling the position).
    TrackChanged {
        queue_index: Option<usize>,
        previous: Option<PreviousTrack>,
    },
    StateChanged {
        state: PlaybackState,
    },
    TrackFailed {
        queue_index: usize,
        error: String,
    },
    QueueEnded,
    SleepTimerFired,
    /// The device went away (unplugged headphones, Bluetooth off). Playback was paused.
    OutputLost {
        reason: String,
    },
    OutputChanged {
        format: AudioFormat,
        device: Option<String>,
    },
    /// Playback was stopped by the user; how far the track got.
    Stopped {
        previous: Option<PreviousTrack>,
    },
}

/// How much of the track that just stopped being audible was heard.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct PreviousTrack {
    pub queue_index: usize,
    /// Library id of that track (stable even if the queue has since changed).
    pub track_id: Option<i64>,
    pub played_secs: f64,
    pub duration_secs: Option<f64>,
}

enum Command {
    SetQueue { items: Vec<QueueItem>, start: usize, play: bool },
    Enqueue(Vec<QueueItem>, EnqueuePosition),
    Remove(usize),
    Move(usize, usize),
    Play,
    Pause,
    TogglePause,
    Stop,
    Next,
    Previous,
    JumpTo(usize),
    Seek(f64),
    Settings(Box<EngineSettings>),
    Sleep(Option<SleepTimer>),
    SetDevice(Option<String>),
    OutputFailed(String),
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Marker {
    frame: u64,
    queue_index: Option<usize>,
    track_id: Option<i64>,
    speed: f64,
    /// Bumped when the queue is replaced or the playing entry removed, so a new track at the
    /// same queue position still counts as a change.
    generation: u64,
    offset_secs: f64,
    duration_secs: Option<f64>,
}

struct Shared {
    out: Arc<OutputShared>,
    inner: Mutex<SharedInner>,
}

struct SharedInner {
    state: PlaybackState,
    markers: VecDeque<Marker>,
    queue: Vec<QueueItem>,
    order: Vec<usize>,
    settings: EngineSettings,
    output: Option<AudioFormat>,
    device: Option<String>,
    sleep_timer: Option<SleepTimer>,
    sleep_remaining: Option<f64>,
}

impl Shared {
    /// The marker in effect now and the position within that track.
    fn audible_marker(&self, inner: &SharedInner) -> Option<(Marker, f64)> {
        let played = self.out.played_frames.load(Ordering::Acquire);
        let rate = inner.output.map(|f| f.sample_rate).unwrap_or(44_100) as f64;
        let m = *inner.markers.iter().rev().find(|m| m.frame <= played)?;
        let mut pos = m.offset_secs + (played - m.frame) as f64 / rate * m.speed;
        if let Some(d) = m.duration_secs {
            pos = pos.min(d);
        }
        Some((m, pos))
    }

    /// What is audible right now, from the playback clock and the track markers.
    fn audible(&self, inner: &SharedInner) -> (Option<usize>, f64, Option<f64>) {
        match self.audible_marker(inner) {
            Some((m, pos)) => (m.queue_index, pos, m.duration_secs),
            None => (None, 0.0, None),
        }
    }
}

/// Handle to the playback engine. Cheap to share behind an `Arc`; all methods are non-blocking.
pub struct Player {
    tx: Sender<Command>,
    events: Receiver<PlayerEvent>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    pub fn new(config: PlayerConfig) -> Result<Self> {
        let (tx, rx) = unbounded();
        let (ev_tx, ev_rx) = unbounded();
        let out_shared = Arc::new(OutputShared::default());
        out_shared.paused.store(true, Ordering::Release);
        let shared = Arc::new(Shared {
            out: out_shared.clone(),
            inner: Mutex::new(SharedInner {
                state: PlaybackState::Stopped,
                markers: VecDeque::new(),
                queue: Vec::new(),
                order: Vec::new(),
                settings: config.settings.clone(),
                output: None,
                device: None,
                sleep_timer: None,
                sleep_remaining: None,
            }),
        });
        let started = start_output(&config.backend, config.buffer_ms, out_shared, tx.clone())?;
        {
            let mut inner = shared.inner.lock();
            inner.output = Some(started.format);
            inner.device = started.handle.device_name();
        }
        let mut renderer = Renderer::new(started.format, config.settings.clone());
        renderer.seed(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(1),
        );
        let worker = Worker {
            rx,
            tx: tx.clone(),
            events: ev_tx,
            shared: shared.clone(),
            renderer,
            output: Some(started.handle),
            producer: Some(started.producer),
            backend: config.backend,
            buffer_ms: config.buffer_ms,
            state: PlaybackState::Stopped,
            announced: None,
            last_marker: None,
            interrupted: None,
            generation: 0,
            pending_end: None,
            pending_sleep: None,
            retry_output_at: None,
            reconnect: None,
            next_probe: Instant::now(),
            block: vec![0.0; BLOCK_FRAMES * started.format.channels as usize],
        };
        let thread = std::thread::Builder::new()
            .name("waveline-player".into())
            .spawn(move || worker.run())
            .map_err(|e| crate::Error::Other(e.to_string()))?;
        Ok(Self { tx, events: ev_rx, shared, thread: Some(thread) })
    }

    fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }

    pub fn set_queue(&self, items: Vec<QueueItem>, start: usize, play: bool) {
        self.send(Command::SetQueue { items, start, play });
    }
    pub fn enqueue(&self, items: Vec<QueueItem>, pos: EnqueuePosition) {
        self.send(Command::Enqueue(items, pos));
    }
    pub fn remove(&self, queue_index: usize) {
        self.send(Command::Remove(queue_index));
    }
    pub fn move_item(&self, from: usize, to: usize) {
        self.send(Command::Move(from, to));
    }
    pub fn play(&self) {
        self.send(Command::Play);
    }
    pub fn pause(&self) {
        self.send(Command::Pause);
    }
    pub fn toggle_pause(&self) {
        self.send(Command::TogglePause);
    }
    pub fn stop(&self) {
        self.send(Command::Stop);
    }
    pub fn next(&self) {
        self.send(Command::Next);
    }
    pub fn previous(&self) {
        self.send(Command::Previous);
    }
    pub fn jump_to(&self, queue_index: usize) {
        self.send(Command::JumpTo(queue_index));
    }
    pub fn seek(&self, secs: f64) {
        self.send(Command::Seek(secs));
    }
    pub fn set_settings(&self, settings: EngineSettings) {
        self.send(Command::Settings(Box::new(settings)));
    }
    /// Change one setting without racing other changes.
    pub fn update_settings(&self, f: impl FnOnce(&mut EngineSettings)) {
        let mut s = self.shared.inner.lock().settings.clone();
        f(&mut s);
        self.shared.inner.lock().settings = s.clone();
        self.set_settings(s);
    }
    pub fn set_sleep_timer(&self, timer: Option<SleepTimer>) {
        self.send(Command::Sleep(timer));
    }
    /// Switch output device (`None` = system default).
    pub fn set_device(&self, device: Option<String>) {
        self.send(Command::SetDevice(device));
    }

    /// Test hook: the output device disappears (as the system backend reports it).
    #[doc(hidden)]
    pub fn simulate_output_lost(&self) {
        self.send(Command::OutputFailed("simulated".into()));
    }

    /// Test hook: unplug/replug the null device.
    #[doc(hidden)]
    pub fn simulate_null_device(&self, present: bool) {
        self.shared.out.null_absent.store(!present, Ordering::Relaxed);
    }

    /// Events since the last call (non-blocking).
    pub fn poll_events(&self) -> Vec<PlayerEvent> {
        self.events.try_iter().collect()
    }

    /// Block up to `timeout` for the next event.
    pub fn wait_event(&self, timeout: Duration) -> Option<PlayerEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    pub fn events(&self) -> &Receiver<PlayerEvent> {
        &self.events
    }

    pub fn queue(&self) -> Vec<QueueItem> {
        self.shared.inner.lock().queue.clone()
    }

    /// Queue indices in play order (differs from queue order when shuffled).
    pub fn play_order(&self) -> Vec<usize> {
        self.shared.inner.lock().order.clone()
    }

    pub fn status(&self) -> PlayerStatus {
        let inner = self.shared.inner.lock();
        let (queue_index, position_secs, duration_secs) = self.shared.audible(&inner);
        PlayerStatus {
            state: inner.state,
            queue_index,
            position_secs,
            duration_secs,
            queue_len: inner.queue.len(),
            output: inner.output,
            device: inner.device.clone(),
            settings: inner.settings.clone(),
            sleep_timer: inner.sleep_timer,
            sleep_remaining_secs: inner.sleep_remaining,
            underruns: self.shared.out.underruns.load(Ordering::Relaxed),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn start_output(
    backend: &Backend,
    buffer_ms: u32,
    shared: Arc<OutputShared>,
    tx: Sender<Command>,
) -> Result<StartedOutput> {
    match backend {
        #[cfg(feature = "output-cpal")]
        Backend::System { device } => output::start_system(device.clone(), buffer_ms, shared, move |reason| {
            let _ = tx.send(Command::OutputFailed(reason));
        }),
        Backend::Null { format, realtime } => {
            let _ = tx;
            if shared.null_absent.load(Ordering::Relaxed) {
                return Err(crate::error::Error::Output("null device unplugged".into()));
            }
            Ok(output::start_null(*format, *realtime, buffer_ms, shared))
        }
    }
}

struct Worker {
    rx: Receiver<Command>,
    tx: Sender<Command>,
    events: Sender<PlayerEvent>,
    shared: Arc<Shared>,
    renderer: Renderer,
    output: Option<Box<dyn OutputHandle>>,
    producer: Option<rtrb::Producer<f32>>,
    backend: Backend,
    buffer_ms: u32,
    state: PlaybackState,
    announced: Option<(Option<usize>, u64)>,
    /// The marker of what is audible now (to measure how long it played).
    last_marker: Option<Marker>,
    /// Track cut short by a skip/stop flush.
    interrupted: Option<PreviousTrack>,
    generation: u64,
    /// Output frame at which the queue ended, once rendered.
    pending_end: Option<u64>,
    pending_sleep: Option<u64>,
    retry_output_at: Option<Instant>,
    /// Paused because this device disappeared at this time; resume if it comes back.
    reconnect: Option<(String, Instant)>,
    next_probe: Instant,
    block: Vec<f32>,
}

/// How long after a disconnect a returning device still resumes playback.
const RECONNECT_WINDOW: Duration = Duration::from_secs(600);

impl Worker {
    fn run(mut self) {
        loop {
            // 1. Commands.
            loop {
                match self.rx.try_recv() {
                    Ok(Command::Shutdown) => return,
                    Ok(cmd) => self.handle(cmd),
                    Err(_) => break,
                }
            }
            // 2. Render if there is room.
            let rendered = self.render_block();
            // 3. Bookkeeping: what's audible, end of queue, sleep timer.
            self.update_audible();
            if let Some(at) = self.retry_output_at {
                if Instant::now() >= at {
                    self.reopen_output(None);
                }
            }
            self.check_reconnect();
            // 4. Wait for a command or for buffer space.
            if !rendered {
                match self.rx.recv_timeout(Duration::from_millis(5)) {
                    Ok(Command::Shutdown) => return,
                    Ok(cmd) => self.handle(cmd),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }

    fn render_block(&mut self) -> bool {
        if self.state != PlaybackState::Playing || self.renderer.is_ended() || self.renderer.is_halted() {
            return false;
        }
        let Some(producer) = self.producer.as_mut() else { return false };
        if producer.slots() < self.block.len() {
            return false;
        }
        let frames = match self.renderer.render(&mut self.block) {
            Ok(n) => n,
            Err(e) => {
                log::error!("render: {e}");
                0
            }
        };
        let ch = self.renderer.format().channels as usize;
        let samples = frames * ch;
        if samples > 0 {
            if let Ok(mut chunk) = producer.write_chunk(samples) {
                let (a, b) = chunk.as_mut_slices();
                let split = a.len();
                a.copy_from_slice(&self.block[..split]);
                b.copy_from_slice(&self.block[split..samples]);
                chunk.commit_all();
            }
        }
        self.drain_render_events();
        frames > 0
    }

    fn drain_render_events(&mut self) {
        for ev in self.renderer.take_events() {
            match ev {
                RenderEvent::TrackStarted { queue_index, at_frame, offset_secs, duration_secs, speed } => {
                    let mut inner = self.shared.inner.lock();
                    let track_id = self.renderer.queue().get(queue_index).and_then(|q| q.track_id);
                    inner.markers.push_back(Marker {
                        frame: at_frame,
                        queue_index: Some(queue_index),
                        track_id,
                        speed,
                        generation: self.generation,
                        offset_secs,
                        duration_secs,
                    });
                }
                RenderEvent::TrackFailed { queue_index, error } => {
                    let _ = self.events.send(PlayerEvent::TrackFailed { queue_index, error });
                }
                RenderEvent::QueueEnded { at_frame } => {
                    self.shared.inner.lock().markers.push_back(Marker {
                        frame: at_frame,
                        queue_index: None,
                        track_id: None,
                        speed: 1.0,
                        generation: self.generation,
                        offset_secs: 0.0,
                        duration_secs: None,
                    });
                    self.pending_end = Some(at_frame);
                }
                RenderEvent::SleepTimerFired { at_frame } => self.pending_sleep = Some(at_frame),
            }
        }
    }

    fn update_audible(&mut self) {
        let played = self.shared.out.played_frames.load(Ordering::Acquire);
        let (marker, rate) = {
            let mut inner = self.shared.inner.lock();
            // Keep only the newest marker at or before the playback clock.
            while inner.markers.len() > 1 && inner.markers[1].frame <= played {
                inner.markers.pop_front();
            }
            inner.sleep_timer = self.renderer.sleep_timer();
            inner.sleep_remaining = self.renderer.sleep_remaining_secs();
            let rate = inner.output.map(|f| f.sample_rate).unwrap_or(44_100) as f64;
            (inner.markers.iter().rev().find(|m| m.frame <= played).copied(), rate)
        };
        let Some(m) = marker else { return };
        if self.last_marker == Some(m) {
            return;
        }
        let key = (m.queue_index, m.generation);
        let changed = self.announced != Some(key);
        if changed && (m.queue_index.is_some() || matches!(self.announced, Some((Some(_), _)))) {
            let previous = self.interrupted.take().or_else(|| {
                self.last_marker.and_then(|old| {
                    let i = old.queue_index?;
                    let mut p = old.offset_secs + m.frame.saturating_sub(old.frame) as f64 / rate * old.speed;
                    if let Some(d) = old.duration_secs {
                        p = p.min(d);
                    }
                    Some(PreviousTrack {
                        queue_index: i,
                        track_id: old.track_id,
                        played_secs: p,
                        duration_secs: old.duration_secs,
                    })
                })
            });
            self.announced = Some(key);
            let _ = self.events.send(PlayerEvent::TrackChanged { queue_index: m.queue_index, previous });
        } else if !changed {
            // Same track after a flush: it was a seek, not a change.
            self.interrupted = None;
        }
        self.last_marker = Some(m);
        if let Some(at) = self.pending_end {
            if played >= at {
                self.pending_end = None;
                self.set_state(PlaybackState::Stopped);
                let _ = self.events.send(PlayerEvent::QueueEnded);
            }
        }
        if let Some(at) = self.pending_sleep {
            if played >= at {
                self.pending_sleep = None;
                self.set_state(PlaybackState::Paused);
                let _ = self.events.send(PlayerEvent::SleepTimerFired);
            }
        }
    }

    fn set_state(&mut self, state: PlaybackState) {
        if self.state == state {
            return;
        }
        self.state = state;
        self.shared.out.paused.store(state != PlaybackState::Playing, Ordering::Release);
        self.shared.inner.lock().state = state;
        let _ = self.events.send(PlayerEvent::StateChanged { state });
    }

    /// Drop buffered audio so a seek/skip is heard immediately.
    fn flush(&mut self) {
        let out = &self.shared.out;
        out.flush.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_millis(300);
        while out.flush.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut inner = self.shared.inner.lock();
        if let Some((m, pos)) = self.shared.audible_marker(&inner) {
            if let (Some(i), None) = (m.queue_index, self.interrupted) {
                self.interrupted = Some(PreviousTrack {
                    queue_index: i,
                    track_id: m.track_id,
                    played_secs: pos,
                    duration_secs: m.duration_secs,
                });
            }
        }
        // Realign the playback clock with the renderer.
        out.played_frames.store(self.renderer.frames_out(), Ordering::Release);
        inner.markers.clear();
        self.last_marker = None;
        self.pending_end = None;
        self.pending_sleep = None;
    }

    fn publish_queue(&self) {
        let mut inner = self.shared.inner.lock();
        inner.queue = self.renderer.queue().to_vec();
        inner.order = self.renderer.order().to_vec();
    }

    fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::SetQueue { items, start, play } => {
                self.reconnect = None;
                self.flush();
                self.generation += 1;
                self.renderer.set_queue(items, start);
                self.publish_queue();
                self.announced = None;
                if play {
                    self.set_state(PlaybackState::Playing);
                } else {
                    self.set_state(PlaybackState::Paused);
                    // Open the track so the UI shows it.
                    let _ = self.renderer.seek(0.0);
                    self.drain_render_events();
                }
            }
            Command::Enqueue(items, pos) => {
                let was_ended = self.renderer.is_ended();
                self.renderer.enqueue(items, pos);
                self.publish_queue();
                if was_ended && self.state == PlaybackState::Stopped {
                    self.set_state(PlaybackState::Playing);
                }
            }
            Command::Remove(i) => {
                let playing = self.renderer.current_queue_index() == Some(i);
                if playing {
                    self.flush();
                    self.generation += 1;
                }
                self.renderer.remove(i);
                self.publish_queue();
            }
            Command::Move(a, b) => {
                self.renderer.move_item(a, b);
                let remap = |i: usize| -> usize {
                    if i == a {
                        b
                    } else if a < b && i > a && i <= b {
                        i - 1
                    } else if a > b && i >= b && i < a {
                        i + 1
                    } else {
                        i
                    }
                };
                {
                    let mut inner = self.shared.inner.lock();
                    for m in inner.markers.iter_mut() {
                        m.queue_index = m.queue_index.map(remap);
                    }
                }
                if let Some(m) = self.last_marker.as_mut() {
                    m.queue_index = m.queue_index.map(remap);
                }
                if let Some((Some(i), g)) = self.announced {
                    self.announced = Some((Some(remap(i)), g));
                }
                self.publish_queue();
            }
            Command::Play => {
                self.reconnect = None;
                if self.renderer.is_ended() || self.renderer.is_halted() {
                    self.renderer.resume();
                }
                if !self.renderer.queue().is_empty() {
                    self.set_state(PlaybackState::Playing);
                }
            }
            Command::Pause => {
                self.reconnect = None;
                if self.state == PlaybackState::Playing {
                    self.set_state(PlaybackState::Paused);
                }
            }
            Command::TogglePause => {
                let cmd = if self.state == PlaybackState::Playing { Command::Pause } else { Command::Play };
                self.handle(cmd);
            }
            Command::Stop => {
                self.reconnect = None;
                self.flush();
                let previous = self.interrupted.take();
                let _ = self.events.send(PlayerEvent::Stopped { previous });
                self.set_state(PlaybackState::Stopped);
                let _ = self.renderer.seek(0.0);
                self.drain_render_events();
            }
            Command::Next => {
                self.flush();
                self.renderer.next();
                if self.renderer.is_ended() {
                    self.set_state(PlaybackState::Stopped);
                }
                self.prime_paused();
            }
            Command::Previous => {
                self.flush();
                self.renderer.previous();
                self.prime_paused();
            }
            Command::JumpTo(i) => {
                self.flush();
                self.renderer.jump_to(i);
                if self.state == PlaybackState::Stopped {
                    self.set_state(PlaybackState::Playing);
                }
                self.prime_paused();
            }
            Command::Seek(secs) => {
                self.flush();
                if let Err(e) = self.renderer.seek(secs) {
                    log::warn!("seek: {e}");
                }
                self.drain_render_events();
            }
            Command::Settings(s) => {
                self.shared.inner.lock().settings = (*s).clone();
                self.renderer.set_settings(*s);
                self.publish_queue();
            }
            Command::Sleep(t) => self.renderer.set_sleep_timer(t),
            Command::SetDevice(dev) => {
                #[cfg(feature = "output-cpal")]
                if let Backend::System { device } = &mut self.backend {
                    *device = dev.clone();
                }
                let _ = dev;
                self.reopen_output(None);
            }
            Command::OutputFailed(reason) => {
                // Auto-pause on disconnect, then try the (new) default device.
                if self.state == PlaybackState::Playing {
                    self.set_state(PlaybackState::Paused);
                    let lost = self.shared.inner.lock().device.clone();
                    if let (Some(lost), true) = (lost, self.renderer.settings().resume_on_reconnect) {
                        self.reconnect = Some((lost, Instant::now()));
                        self.next_probe = Instant::now() + Duration::from_millis(500);
                    }
                }
                let _ = self.events.send(PlayerEvent::OutputLost { reason: reason.clone() });
                self.output = None;
                self.producer = None;
                self.retry_output_at = Some(Instant::now() + Duration::from_millis(500));
            }
            Command::Shutdown => {}
        }
    }

    /// When paused, open the new current track so status shows it without playing.
    fn prime_paused(&mut self) {
        if self.state == PlaybackState::Paused && !self.renderer.is_ended() {
            let _ = self.renderer.seek(0.0);
        }
        self.drain_render_events();
    }

    /// Is the device we lost available again?
    fn device_is_back(&self, lost: &str) -> bool {
        match &self.backend {
            #[cfg(feature = "output-cpal")]
            Backend::System { device: None } => output::default_device_name().as_deref() == Some(lost),
            #[cfg(feature = "output-cpal")]
            Backend::System { device: Some(name) } => name == lost && output::list_devices().iter().any(|d| d == lost),
            Backend::Null { .. } => lost == "null" && !self.shared.out.null_absent.load(Ordering::Relaxed),
        }
    }

    /// Resume after a disconnect once the same device is back (not on whatever replaced it,
    /// so unplugging headphones never ends with music from the speakers).
    fn check_reconnect(&mut self) {
        let Some((lost, at)) = self.reconnect.clone() else { return };
        let now = Instant::now();
        if now < self.next_probe {
            return;
        }
        self.next_probe = now + Duration::from_secs(1);
        if now.duration_since(at) > RECONNECT_WINDOW || self.state != PlaybackState::Paused {
            self.reconnect = None;
            return;
        }
        if !self.device_is_back(&lost) {
            return;
        }
        if self.output.is_none() || self.shared.inner.lock().device.as_deref() != Some(lost.as_str()) {
            self.reopen_output(None);
        }
        if self.output.is_some() && self.shared.inner.lock().device.as_deref() == Some(lost.as_str()) {
            self.reconnect = None;
            log::info!("{lost} is back: resuming");
            self.set_state(PlaybackState::Playing);
        }
    }

    fn reopen_output(&mut self, _reason: Option<String>) {
        let position = self.renderer.position_secs();
        self.output = None;
        self.producer = None;
        match start_output(&self.backend, self.buffer_ms, self.shared.out.clone(), self.tx.clone()) {
            Ok(started) => {
                self.retry_output_at = None;
                let fmt = started.format;
                let device = started.handle.device_name();
                self.output = Some(started.handle);
                self.producer = Some(started.producer);
                self.block = vec![0.0; BLOCK_FRAMES * fmt.channels as usize];
                if let Err(e) = self.renderer.set_format(fmt) {
                    log::warn!("format change: {e}");
                }
                let _ = self.renderer.seek(position);
                self.shared.out.played_frames.store(self.renderer.frames_out(), Ordering::Release);
                {
                    let mut inner = self.shared.inner.lock();
                    inner.output = Some(fmt);
                    inner.device = device.clone();
                    inner.markers.clear();
                }
                self.last_marker = None;
                self.drain_render_events();
                let _ = self.events.send(PlayerEvent::OutputChanged { format: fmt, device });
            }
            Err(e) => {
                log::warn!("output unavailable: {e}");
                self.retry_output_at = Some(Instant::now() + Duration::from_secs(2));
            }
        }
    }
}
