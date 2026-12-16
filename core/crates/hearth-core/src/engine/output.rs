//! Audio output: the real-time callback and the device backends.
//!
//! The callback only pops from a lock-free ring buffer and reads atomics. Pause and resume are
//! 10 ms ramps done in the callback, so they respond instantly regardless of buffer size.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::decode::AudioFormat;
#[cfg_attr(not(feature = "output-cpal"), allow(unused_imports))]
use crate::error::{Error, Result};

/// State shared between the producer thread and the device callback.
#[derive(Debug, Default)]
pub struct OutputShared {
    pub paused: AtomicBool,
    /// Producer asks the callback to discard everything buffered (after seek/skip).
    pub flush: AtomicBool,
    /// Frames the device has consumed (including discarded ones), the playback clock.
    pub played_frames: AtomicU64,
    pub underruns: AtomicU64,
    /// Set by the callback when it output silence because the buffer was empty.
    pub starved: AtomicBool,
    /// Test hook: the null device is "unplugged" (opening it fails).
    pub null_absent: AtomicBool,
}

/// Lives inside the device callback.
pub struct CallbackState {
    consumer: Consumer<f32>,
    shared: Arc<OutputShared>,
    channels: usize,
    ramp: f32,
    ramp_step: f32,
}

impl CallbackState {
    pub fn new(consumer: Consumer<f32>, shared: Arc<OutputShared>, fmt: AudioFormat) -> Self {
        Self {
            consumer,
            shared,
            channels: fmt.channels as usize,
            ramp: 0.0,
            ramp_step: 1.0 / (0.010 * fmt.sample_rate as f32),
        }
    }

    /// Fill one device buffer of interleaved `f32`.
    pub fn fill(&mut self, out: &mut [f32]) {
        let ch = self.channels;
        if self.shared.flush.load(Ordering::Acquire) {
            let n = self.consumer.slots();
            if let Ok(chunk) = self.consumer.read_chunk(n) {
                chunk.commit_all();
            }
            self.shared.played_frames.fetch_add((n / ch) as u64, Ordering::AcqRel);
            self.shared.flush.store(false, Ordering::Release);
        }
        let paused = self.shared.paused.load(Ordering::Acquire);
        if paused && self.ramp <= 0.0 {
            out.fill(0.0);
            return;
        }
        let want = out.len() / ch * ch;
        let n = (self.consumer.slots() / ch * ch).min(want);
        if n > 0 {
            if let Ok(chunk) = self.consumer.read_chunk(n) {
                let (a, b) = chunk.as_slices();
                out[..a.len()].copy_from_slice(a);
                out[a.len()..a.len() + b.len()].copy_from_slice(b);
                chunk.commit_all();
            }
            self.shared.played_frames.fetch_add((n / ch) as u64, Ordering::AcqRel);
        }
        out[n..].fill(0.0);
        let starved = n < want && !paused;
        if starved && !self.shared.starved.swap(true, Ordering::AcqRel) {
            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
        } else if !starved {
            self.shared.starved.store(false, Ordering::Release);
        }
        // Pause / resume ramp.
        let target = if paused { 0.0 } else { 1.0 };
        if self.ramp != target || target < 1.0 {
            for frame in out[..n].chunks_exact_mut(ch) {
                if self.ramp < target {
                    self.ramp = (self.ramp + self.ramp_step).min(1.0);
                } else if self.ramp > target {
                    self.ramp = (self.ramp - self.ramp_step).max(0.0);
                }
                for s in frame.iter_mut() {
                    *s *= self.ramp;
                }
            }
        }
    }
}

/// A running output. Dropping it stops the device.
pub trait OutputHandle: Send {
    fn format(&self) -> AudioFormat;
    fn device_name(&self) -> Option<String>;
}

/// Output backends.
pub struct StartedOutput {
    pub handle: Box<dyn OutputHandle>,
    pub producer: Producer<f32>,
    pub format: AudioFormat,
}

fn ring(fmt: AudioFormat, buffer_ms: u32) -> (Producer<f32>, Consumer<f32>) {
    let frames = (fmt.sample_rate as u64 * buffer_ms.max(50) as u64 / 1000) as usize;
    RingBuffer::new(frames * fmt.channels as usize)
}

// ----- null output (tests, headless rendering) ------------------------------------------------

struct NullOutput {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    fmt: AudioFormat,
}

impl OutputHandle for NullOutput {
    fn format(&self) -> AudioFormat {
        self.fmt
    }
    fn device_name(&self) -> Option<String> {
        Some("null".into())
    }
}

impl Drop for NullOutput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// When the simulated output should take its next 5 ms of audio. It paces against the clock because
/// sleeps can last much longer than asked (macOS CI runners turn 5 ms into about 20): after a long
/// one it catches up instead of running slow. More than 100 ms behind (a stall, or the computer
/// slept), it drops the backlog and carries on from `now`.
fn next_due(due: Instant, now: Instant) -> Instant {
    let next = due + Duration::from_millis(5);
    if now.saturating_duration_since(next) > Duration::from_millis(100) {
        now
    } else {
        next
    }
}

/// Consumes audio without a device. `realtime` paces it like a sound card; otherwise it pulls as
/// fast as the producer can render (for tests).
pub fn start_null(fmt: AudioFormat, realtime: bool, buffer_ms: u32, shared: Arc<OutputShared>) -> StartedOutput {
    let (producer, consumer) = ring(fmt, buffer_ms);
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let thread = std::thread::Builder::new()
        .name("hearth-null-output".into())
        .spawn(move || {
            let mut cb = CallbackState::new(consumer, shared, fmt);
            let period_frames = (fmt.sample_rate / 200) as usize; // 5 ms
            let mut buf = vec![0f32; period_frames * fmt.channels as usize];
            let mut due = Instant::now();
            while !stop2.load(Ordering::Acquire) {
                cb.fill(&mut buf);
                if realtime {
                    let now = Instant::now();
                    due = next_due(due, now);
                    std::thread::sleep(due.saturating_duration_since(now));
                } else {
                    std::thread::sleep(Duration::from_micros(200));
                }
            }
        })
        .expect("spawn output thread");
    StartedOutput { handle: Box::new(NullOutput { stop, thread: Some(thread), fmt }), producer, format: fmt }
}

// ----- system output through cpal -------------------------------------------------------------

/// Names of the available output devices.
#[cfg(feature = "output-cpal")]
pub fn list_devices() -> Vec<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    host.output_devices()
        .map(|it| it.filter_map(|d| d.description().ok().map(|d| d.to_string())).collect())
        .unwrap_or_default()
}

#[cfg(not(feature = "output-cpal"))]
pub fn list_devices() -> Vec<String> {
    Vec::new()
}

/// Name of the system's current default output device.
#[cfg(feature = "output-cpal")]
pub fn default_device_name() -> Option<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    cpal::default_host().default_output_device().and_then(|d| d.description().ok()).map(|d| d.to_string())
}

#[cfg(not(feature = "output-cpal"))]
pub fn default_device_name() -> Option<String> {
    None
}

#[cfg(feature = "output-cpal")]
mod system {
    use super::*;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};
    use crossbeam_channel::{bounded, Sender};

    pub struct CpalOutput {
        // Dropping this sender ends the output thread, which drops the stream.
        _stop: Sender<()>,
        thread: Option<JoinHandle<()>>,
        fmt: AudioFormat,
        name: Option<String>,
    }

    impl OutputHandle for CpalOutput {
        fn format(&self) -> AudioFormat {
            self.fmt
        }
        fn device_name(&self) -> Option<String> {
            self.name.clone()
        }
    }

    impl Drop for CpalOutput {
        fn drop(&mut self) {
            let (tx, _) = bounded::<()>(1);
            self._stop = tx;
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    /// Open the named device (or the default) at its preferred format and start streaming.
    /// `on_error` is called from the audio thread when the device disappears or fails.
    pub fn start(
        device: Option<String>,
        buffer_ms: u32,
        shared: Arc<OutputShared>,
        on_error: impl Fn(String) + Send + 'static,
    ) -> Result<StartedOutput> {
        let (ready_tx, ready_rx) = bounded::<Result<(Producer<f32>, AudioFormat, Option<String>)>>(1);
        let (stop_tx, stop_rx) = bounded::<()>(0);
        let thread = std::thread::Builder::new()
            .name("hearth-output".into())
            .spawn(move || {
                let host = cpal::default_host();
                let dev = match &device {
                    Some(name) => host
                        .output_devices()
                        .ok()
                        .and_then(|mut it| {
                            it.find(|d| d.description().map(|x| &x.to_string() == name).unwrap_or(false))
                        })
                        .or_else(|| host.default_output_device()),
                    None => host.default_output_device(),
                };
                let Some(dev) = dev else {
                    let _ = ready_tx.send(Err(Error::Output("no output device".into())));
                    return;
                };
                let name = dev.description().ok().map(|d| d.to_string());
                let supported = match dev.default_output_config() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = ready_tx.send(Err(Error::Output(e.to_string())));
                        return;
                    }
                };
                let sample_format = supported.sample_format();
                let config: cpal::StreamConfig = supported.into();
                let fmt = AudioFormat { sample_rate: config.sample_rate, channels: config.channels };
                let (producer, consumer) = ring(fmt, buffer_ms);
                let cb = CallbackState::new(consumer, shared, fmt);
                let stream = match sample_format {
                    SampleFormat::F32 => build::<f32>(&dev, config, cb, on_error),
                    SampleFormat::I16 => build::<i16>(&dev, config, cb, on_error),
                    SampleFormat::I32 => build::<i32>(&dev, config, cb, on_error),
                    SampleFormat::U16 => build::<u16>(&dev, config, cb, on_error),
                    SampleFormat::F64 => build::<f64>(&dev, config, cb, on_error),
                    other => Err(Error::Output(format!("unsupported device sample format {other}"))),
                };
                let stream = match stream.and_then(|s| s.play().map(|_| s).map_err(|e| Error::Output(e.to_string()))) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok((producer, fmt, name)));
                // Park until the handle is dropped.
                let _ = stop_rx.recv();
                drop(stream);
            })
            .map_err(|e| Error::Output(e.to_string()))?;
        let (producer, format, name) = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| Error::Output("output device did not start".into()))??;
        Ok(StartedOutput {
            handle: Box::new(CpalOutput { _stop: stop_tx, thread: Some(thread), fmt: format, name }),
            producer,
            format,
        })
    }

    fn build<T>(
        dev: &cpal::Device,
        config: cpal::StreamConfig,
        mut cb: CallbackState,
        on_error: impl Fn(String) + Send + 'static,
    ) -> Result<cpal::Stream>
    where
        T: SizedSample + FromSample<f32>,
    {
        let mut scratch: Vec<f32> = vec![0.0; 16_384];
        dev.build_output_stream(
            config,
            move |data: &mut [T], _| {
                if scratch.len() < data.len() {
                    scratch.resize(data.len(), 0.0);
                }
                let buf = &mut scratch[..data.len()];
                cb.fill(buf);
                for (d, s) in data.iter_mut().zip(buf.iter()) {
                    *d = T::from_sample(*s);
                }
            },
            move |err| {
                use cpal::ErrorKind;
                match err.kind() {
                    ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated | ErrorKind::DeviceChanged => {
                        on_error(err.to_string())
                    }
                    _ => log::warn!("audio stream: {err}"),
                }
            },
            None,
        )
        .map_err(|e| Error::Output(e.to_string()))
    }
}

#[cfg(feature = "output-cpal")]
pub use system::start as start_system;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulated_output_catches_up_but_drops_a_long_backlog() {
        let ms = Duration::from_millis;
        let t = Instant::now();
        assert_eq!(next_due(t, t + ms(1)), t + ms(5), "on time");
        assert_eq!(next_due(t, t + ms(20)), t + ms(5), "a late wake-up is caught up");
        assert_eq!(next_due(t, t + ms(105)), t + ms(5), "100 ms behind is still caught up");
        assert_eq!(next_due(t, t + ms(106)), t + ms(106), "further behind starts again from now");
    }
}
