//! Renderer and player behaviour, rendered offline and compared with reference signals.

mod common;

use std::time::{Duration, Instant};

use common::*;
use hearth_core::decode::{decode_all, AudioFormat};
use hearth_core::dsp::gain::ReplayGainInfo;
use hearth_core::engine::player::PlaybackState;
use hearth_core::engine::{
    Backend, EngineSettings, EnqueuePosition, Player, PlayerConfig, PlayerEvent, PlayerStatus, QueueItem, RenderEvent,
    Renderer, RepeatMode, ShuffleMode, SleepTimer,
};

const CD: AudioFormat = AudioFormat { sample_rate: 44_100, channels: 2 };

/// Settings with nothing that alters samples, so output can be compared exactly.
fn transparent() -> EngineSettings {
    EngineSettings { limiter: false, ..EngineSettings::default() }
}

fn render_all(r: &mut Renderer) -> Vec<f32> {
    let mut out = Vec::new();
    let mut buf = vec![0f32; 4096 * r.format().channels as usize];
    loop {
        let n = r.render(&mut buf).unwrap();
        out.extend_from_slice(&buf[..n * r.format().channels as usize]);
        if n < 4096 {
            break;
        }
    }
    out
}

fn item(path: std::path::PathBuf) -> QueueItem {
    QueueItem::from_path(path)
}

#[test]
fn gapless_flac_pair_is_bit_exact() {
    if !have_ffmpeg() {
        return;
    }
    let (_, reference) = decode_all(reference_wav()).unwrap();
    let (a, b) = split_pair("flac", &["-c:a", "flac"]);
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![item(a), item(b)], 0);
    let out = render_all(&mut r);
    assert_eq!(out.len(), reference.len());
    assert!(rms_diff(&out, &reference) < 1e-7);
    let events = r.take_events();
    assert!(matches!(events[0], RenderEvent::TrackStarted { queue_index: 0, at_frame: 0, .. }));
    assert!(events
        .iter()
        .any(|e| matches!(e, RenderEvent::TrackStarted { queue_index: 1, at_frame, .. } if *at_frame == SPLIT)));
    assert!(events.iter().any(|e| matches!(e, RenderEvent::QueueEnded { at_frame } if *at_frame == TOTAL)));
}

#[test]
fn gapless_with_resampling_keeps_exact_length() {
    if !have_ffmpeg() {
        return;
    }
    let (_, reference48) = decode_all(reference_wav_48k()).unwrap();
    let (a, b) = split_pair("flac", &["-c:a", "flac"]);
    let fmt48 = AudioFormat { sample_rate: 48_000, channels: 2 };
    let mut r = Renderer::new(fmt48, transparent());
    r.set_queue(vec![item(a), item(b)], 0);
    let out = render_all(&mut r);
    // 2 s + 2 s at 48 kHz, each part resampled to exactly 96 000 frames.
    assert_eq!(out.len(), 192_000 * 2);
    let start = 96_000 * 2 - 4_000;
    let end = 96_000 * 2 + 40_000;
    let err = rms_diff(&out[start..end], &reference48[start..end]) / rms(&reference48);
    assert!(err < 0.01, "join error {err}");
}

#[test]
fn mixed_formats_join_cleanly() {
    if !have_ffmpeg() {
        return;
    }
    let (_, reference) = decode_all(reference_wav()).unwrap();
    let (a, _) = split_pair("mp3", &["-c:a", "libmp3lame", "-b:a", "256k"]);
    let (_, b) = split_pair("opus", &["-c:a", "libopus", "-b:a", "192k"]);
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![item(a), item(b)], 0);
    let out = render_all(&mut r);
    assert!((out.len() as i64 - reference.len() as i64).abs() <= 4, "length {}", out.len());
    let s = (SPLIT as usize - 8_000) * 2;
    let e = (SPLIT as usize + 30_000) * 2;
    let err = rms_diff(&out[s..e], &reference[s..e]) / rms(&reference);
    assert!(err < 0.08, "mp3→opus join error {err}");
}

#[test]
fn crossfade_overlaps_tracks_and_smart_mode_skips_album_neighbours() {
    if !have_ffmpeg() {
        return;
    }
    let a = tone(440, 3.0, "flac");
    let b = tone(660, 3.0, "flac");
    let mut s = transparent();
    s.crossfade_secs = 1.0;

    // Different albums: 3 s + 3 s − 1 s overlap = 5 s.
    let mut r = Renderer::new(CD, s.clone());
    r.set_queue(vec![item(a.clone()), item(b.clone())], 0);
    let out = render_all(&mut r);
    assert_eq!(out.len() / 2, 5 * 44_100);
    // Mid-fade the output carries both tones at roughly equal level (equal-power curve).
    let mid = (2.5 * 44_100.0) as usize * 2;
    assert!(rms(&out[mid - 2000..mid + 2000]) > 0.5 * rms(&out[0..44_100]));

    // Same album, consecutive track numbers: smart crossfade keeps it gapless (6 s).
    let mut ia = item(a);
    let mut ib = item(b);
    ia.album_key = Some("album".into());
    ib.album_key = Some("album".into());
    ia.track_number = Some(1);
    ib.track_number = Some(2);
    let mut r = Renderer::new(CD, s);
    r.set_queue(vec![ia, ib], 0);
    assert_eq!(render_all(&mut r).len() / 2, 6 * 44_100);
}

#[test]
fn crossfade_longer_than_track_still_plays_everything() {
    if !have_ffmpeg() {
        return;
    }
    let short = tone(440, 0.5, "flac");
    let long = tone(660, 3.0, "flac");
    let mut s = transparent();
    s.crossfade_secs = 2.0;
    let mut r = Renderer::new(CD, s);
    r.set_queue(vec![item(long.clone()), item(short), item(long)], 0);
    let out = render_all(&mut r);
    // Each transition overlaps by min(crossfade, what is left of the outgoing track).
    let frames = out.len() / 2;
    assert!(frames > 44_100 * 3 && frames < 44_100 * 7, "frames {frames}");
    assert!(r.take_events().iter().any(|e| matches!(e, RenderEvent::QueueEnded { .. })));
}

#[test]
fn sleep_timer_fades_and_halts() {
    if !have_ffmpeg() {
        return;
    }
    let a = tone(440, 3.0, "flac");
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![item(a.clone()), item(a)], 0);
    r.set_sleep_timer(Some(SleepTimer::After { secs: 1.0, finish_track: false, fade_secs: 0.5 }));
    let out = render_all(&mut r);
    let frames = out.len() / 2;
    assert!((frames as i64 - (1.5 * 44_100.0) as i64).abs() < 4_200, "stopped after {frames} frames");
    // The last 50 ms are nearly silent (faded).
    assert!(rms(&out[out.len() - 4_410..]) < 0.02);
    assert!(r.is_halted());
    assert!(r.take_events().iter().any(|e| matches!(e, RenderEvent::SleepTimerFired { .. })));
}

#[test]
fn sleep_timer_after_tracks_and_end_of_album() {
    if !have_ffmpeg() {
        return;
    }
    let a = tone(440, 1.0, "flac");
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![item(a.clone()), item(a.clone()), item(a.clone())], 0);
    r.set_sleep_timer(Some(SleepTimer::Tracks { count: 2 }));
    assert_eq!(render_all(&mut r).len() / 2, 2 * 44_100);
    // Resuming continues with the third track.
    r.resume();
    assert_eq!(render_all(&mut r).len() / 2, 44_100);

    let mut x = item(a.clone());
    let mut y = item(a.clone());
    let mut z = item(a);
    x.album_key = Some("A".into());
    y.album_key = Some("A".into());
    z.album_key = Some("B".into());
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![x, y, z], 0);
    r.set_sleep_timer(Some(SleepTimer::EndOfAlbum));
    assert_eq!(render_all(&mut r).len() / 2, 2 * 44_100);
}

#[test]
fn repeat_one_loops_gaplessly() {
    if !have_ffmpeg() {
        return;
    }
    let a = tone(440, 1.0, "flac");
    let mut s = transparent();
    s.repeat = RepeatMode::One;
    let mut r = Renderer::new(CD, s);
    r.set_queue(vec![item(a)], 0);
    let mut buf = vec![0f32; 44_100 * 2 * 3];
    let n = r.render(&mut buf).unwrap();
    assert_eq!(n, 44_100 * 3, "repeat-one should never end");
}

#[test]
fn queue_editing() {
    if !have_ffmpeg() {
        return;
    }
    let t = |f| item(tone(f, 1.0, "flac"));
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![t(440), t(550)], 0);
    r.enqueue(vec![t(660)], EnqueuePosition::Next);
    assert_eq!(r.order(), &[0, 2, 1]);
    r.enqueue(vec![t(770)], EnqueuePosition::End);
    assert_eq!(r.order(), &[0, 2, 1, 3]);
    r.remove(1);
    assert_eq!(r.queue().len(), 3);
    assert_eq!(r.order(), &[0, 1, 2]);
    r.move_item(2, 0);
    assert_eq!(r.queue()[0].path, tone(770, 1.0, "flac"));

    let mut s = transparent();
    s.shuffle = true;
    let mut r = Renderer::new(CD, s);
    r.seed(42);
    r.set_queue((0..20).map(|i| t(400 + i * 10)).collect(), 7);
    assert_eq!(r.order()[0], 7, "shuffle starts with the chosen track");
    let mut sorted = r.order().to_vec();
    sorted.sort();
    assert_eq!(sorted, (0..20).collect::<Vec<_>>());
}

#[test]
fn broken_track_is_skipped() {
    if !have_ffmpeg() {
        return;
    }
    let a = tone(440, 1.0, "flac");
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![item(a.clone()), QueueItem::from_path("/nonexistent/file.flac"), item(a)], 0);
    let out = render_all(&mut r);
    assert_eq!(out.len() / 2, 2 * 44_100);
    assert!(r.take_events().iter().any(|e| matches!(e, RenderEvent::TrackFailed { queue_index: 1, .. })));
}

#[test]
fn seek_renders_from_exact_position() {
    if !have_ffmpeg() {
        return;
    }
    let (_, reference) = decode_all(reference_wav()).unwrap();
    let path = full("flac", &["-c:a", "flac"]);
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![item(path)], 0);
    let pos = r.seek(2.5).unwrap();
    assert!((pos - 2.5).abs() < 1e-9);
    let mut buf = vec![0f32; 8192];
    r.render(&mut buf).unwrap();
    let start = (2.5 * 44_100.0) as usize * 2;
    assert!(rms_diff(&buf, &reference[start..start + 8192]) < 1e-7);
    assert!((r.position_secs() - (2.5 + 4096.0 / 44_100.0)).abs() < 1e-6);
}

#[test]
fn replaygain_and_eq_change_level() {
    if !have_ffmpeg() {
        return;
    }
    let a = tone(1000, 1.0, "flac");
    let mut plain = Renderer::new(CD, transparent());
    plain.set_queue(vec![item(a.clone())], 0);
    let base = rms(&render_all(&mut plain));

    let mut it = item(a.clone());
    it.replay_gain = ReplayGainInfo { track_gain_db: Some(-6.0206), track_peak: Some(0.5), ..Default::default() };
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![it], 0);
    let rg = rms(&render_all(&mut r));
    assert!((rg / base - 0.5).abs() < 0.01, "ratio {}", rg / base);

    let mut s = transparent();
    s.eq.enabled = true;
    s.eq.auto_preamp = false;
    s.eq.bands[5].gain_db = -12.0; // 1 kHz band
    let mut r = Renderer::new(CD, s);
    r.set_queue(vec![item(a)], 0);
    let eq = rms(&render_all(&mut r));
    assert!(eq < base * 0.35, "eq cut gave {}", eq / base);
}

#[test]
fn player_plays_queue_and_reports_tracks_in_order() {
    if !have_ffmpeg() {
        return;
    }
    let a = tone(440, 0.5, "flac");
    let b = tone(660, 0.5, "flac");
    let player = Player::new(PlayerConfig {
        backend: Backend::Null { format: CD, realtime: false },
        buffer_ms: 200,
        settings: transparent(),
    })
    .unwrap();
    player.set_queue(vec![item(a), item(b)], 0, true);
    let mut changes = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match player.wait_event(Duration::from_millis(100)) {
            Some(PlayerEvent::TrackChanged { queue_index, previous }) => {
                if let Some(p) = previous {
                    // Each 0.5 s track played to its end.
                    assert!((p.played_secs - 0.5).abs() < 0.01, "{p:?}");
                }
                changes.push(queue_index)
            }
            Some(PlayerEvent::QueueEnded) => break,
            _ => {}
        }
        assert!(Instant::now() < deadline, "timed out; changes so far {changes:?}");
    }
    assert_eq!(changes, vec![Some(0), Some(1), None]);
    assert_eq!(player.status().state, PlaybackState::Stopped);
}

#[test]
fn player_pause_seek_and_skip() {
    if !have_ffmpeg() {
        return;
    }
    let a = tone(440, 3.0, "flac");
    let b = tone(660, 3.0, "flac");
    let player = Player::new(PlayerConfig {
        backend: Backend::Null { format: CD, realtime: true },
        buffer_ms: 250,
        settings: transparent(),
    })
    .unwrap();
    // Sleeps can run long on CI, so wait for each change, then check that playback isn't further
    // on than the time that really passed.
    let t = Instant::now();
    player.set_queue(vec![item(a), item(b)], 0, true);
    let s = wait_for_status(&player, |s| s.position_secs > 0.2);
    assert_eq!(s.state, PlaybackState::Playing);
    assert_eq!(s.queue_index, Some(0));
    assert!(s.position_secs < t.elapsed().as_secs_f64() + 0.1, "position {}", s.position_secs);

    player.pause();
    std::thread::sleep(Duration::from_millis(200));
    let p1 = player.status().position_secs;
    std::thread::sleep(Duration::from_millis(200));
    let p2 = player.status().position_secs;
    assert!((p2 - p1).abs() < 0.02, "position moved while paused: {p1} → {p2}");

    let t = Instant::now();
    player.seek(2.0);
    player.play();
    let pos = wait_for_status(&player, |s| s.position_secs > 2.0).position_secs;
    assert!(pos < 2.0 + t.elapsed().as_secs_f64() + 0.1, "after seek {pos}");

    let t = Instant::now();
    player.next();
    let pos = wait_for_status(&player, |s| s.queue_index == Some(1)).position_secs;
    assert!(pos < t.elapsed().as_secs_f64() + 0.1, "after next {pos}");
}

fn tagged(path: std::path::PathBuf, artist: &str, album: &str, n: u32) -> QueueItem {
    let mut q = QueueItem::from_path(path);
    q.artist = Some(artist.into());
    q.album_key = Some(album.into());
    q.track_number = Some(n);
    q
}

#[test]
fn smart_shuffle_spreads_artists() {
    let artists = ["A", "B", "C", "D"];
    let queue: Vec<QueueItem> =
        (0..20).map(|i| tagged(format!("/x/{i}.flac").into(), artists[i % 4], "x", i as u32)).collect();
    for seed in 1..=25u64 {
        let mut s = transparent();
        s.shuffle = true;
        s.shuffle_mode = ShuffleMode::Smart;
        let mut r = Renderer::new(CD, s);
        r.seed(seed * 7919);
        r.set_queue(queue.clone(), 3);
        let order = r.order().to_vec();
        assert_eq!(order[0], 3);
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
        let clashes = order.windows(2).filter(|w| queue[w[0]].artist == queue[w[1]].artist).count();
        assert_eq!(clashes, 0, "seed {seed}: {order:?}");
    }
}

#[test]
fn album_shuffle_keeps_albums_together() {
    let mut queue = Vec::new();
    for (a, album) in ["X", "Y", "Z", "W"].iter().enumerate() {
        for t in 1..=3 {
            queue.push(tagged(format!("/{album}/{t}.flac").into(), "artist", album, t));
        }
        let _ = a;
    }
    let mut s = transparent();
    s.shuffle = true;
    s.shuffle_mode = ShuffleMode::Albums;
    let mut r = Renderer::new(CD, s);
    r.seed(99);
    r.set_queue(queue.clone(), 4); // album Y, track 2
    let order = r.order().to_vec();
    assert_eq!(&order[..3], &[3, 4, 5], "current album first, in order");
    assert_eq!(r.current_queue_index(), Some(4));
    for chunk in order.chunks(3) {
        let album = &queue[chunk[0]].album_key;
        assert!(chunk.iter().all(|&i| &queue[i].album_key == album));
        assert!(chunk.windows(2).all(|w| w[1] == w[0] + 1));
    }
}

#[test]
fn start_offset_and_per_track_eq() {
    if !have_ffmpeg() {
        return;
    }
    let a = tone(1000, 1.0, "flac");
    // Bookmark: start 0.5 s into a 1 s track.
    let mut it = item(a.clone());
    it.start_secs = Some(0.5);
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![it], 0);
    assert_eq!(render_all(&mut r).len() / 2, 22_050);
    assert!(
        matches!(r.take_events()[0], RenderEvent::TrackStarted { offset_secs, .. } if (offset_secs - 0.5).abs() < 1e-9)
    );

    // Track 1 carries a -12 dB cut at 1 kHz, track 2 uses the (flat) default.
    let mut cut = transparent().eq;
    cut.enabled = true;
    cut.auto_preamp = false;
    cut.bands[5].gain_db = -12.0;
    let mut first = item(a.clone());
    first.eq = Some(cut.clone());
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![first, item(a.clone())], 0);
    let out = render_all(&mut r);
    let half = out.len() / 2;
    let (q1, q2) = (rms(&out[8_000..half - 8_000]), rms(&out[half + 8_000..out.len() - 8_000]));
    assert!(q1 < q2 * 0.35, "track EQ not applied: {q1} vs {q2}");

    // A device EQ overrides the track's own EQ.
    let mut s = transparent();
    let mut boost = cut.clone();
    boost.bands[5].gain_db = 0.0;
    s.device_eq = Some(boost);
    let mut first = item(a.clone());
    first.eq = Some(cut);
    let mut r = Renderer::new(CD, s);
    r.set_queue(vec![first], 0);
    let level = rms(&render_all(&mut r)[8_000..80_000]);
    assert!((level / q2 - 1.0).abs() < 0.05, "device EQ should win: {level} vs {q2}");
}

#[test]
fn speed_keeps_tracks_gapless_and_positions_right() {
    if !have_ffmpeg() {
        return;
    }
    let (a, b) = split_pair("flac", &["-c:a", "flac"]);
    let mut s = transparent();
    s.speed = 1.25;
    let mut r = Renderer::new(CD, s);
    r.set_queue(vec![item(a), item(b)], 0);
    let out = render_all(&mut r);
    let frames = out.len() / 2;
    let expected = (TOTAL as f64 / 1.25) as i64;
    assert!((frames as i64 - expected).abs() <= 4, "{frames} vs {expected}");
    // No dip in level around the join (a gap would show as near-silence).
    let join = (SPLIT as f64 / 1.25) as usize * 2;
    let overall = rms(&out[4_000..out.len() - 4_000]);
    let profile: Vec<String> =
        (join - 8_820..join + 8_820).step_by(882).map(|w| format!("{:.2}", rms(&out[w..w + 882]) / overall)).collect();
    println!("level around join: {}", profile.join(" "));
    for w in (join - 8_820..join + 8_820).step_by(882) {
        assert!(rms(&out[w..w + 882]) > overall * 0.6, "dip near the join at sample {w}");
    }
    let events = r.take_events();
    let starts: Vec<(u64, f64)> = events
        .iter()
        .filter_map(|e| match e {
            RenderEvent::TrackStarted { at_frame, speed, .. } => Some((*at_frame, *speed)),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 2);
    assert!(starts.iter().all(|(_, sp)| (*sp - 1.25).abs() < 1e-9));
    assert!((starts[1].0 as i64 - (SPLIT as f64 / 1.25) as i64).abs() <= 2, "second track at {}", starts[1].0);
}

#[test]
fn speed_change_mid_track() {
    if !have_ffmpeg() {
        return;
    }
    let path = full("flac", &["-c:a", "flac"]);
    let mut r = Renderer::new(CD, transparent());
    r.set_queue(vec![item(path)], 0);
    let mut buf = vec![0f32; 44_100]; // 0.5 s
    r.render(&mut buf).unwrap();
    r.take_events();
    let mut s = r.settings().clone();
    s.speed = 2.0;
    s.pitch_semitones = 3.0;
    r.set_settings(s);
    let ev = r.take_events();
    assert!(
        matches!(ev[0], RenderEvent::TrackStarted { offset_secs, speed, .. } if (offset_secs - 0.5).abs() < 1e-6 && speed == 2.0),
        "{ev:?}"
    );
    r.render(&mut buf).unwrap(); // another 0.5 s of output = 1 s of track
    assert!((r.position_secs() - 1.5).abs() < 0.01, "position {}", r.position_secs());
}

#[test]
fn player_clock_follows_speed() {
    if !have_ffmpeg() {
        return;
    }
    let path = tone(440, 30.0, "flac");
    let mut s = transparent();
    s.speed = 2.0;
    let player = Player::new(PlayerConfig {
        backend: Backend::Null { format: CD, realtime: true },
        buffer_ms: 200,
        settings: s,
    })
    .unwrap();
    player.set_queue(vec![item(path)], 0, true);
    let p0 = wait_for_status(&player, |s| s.position_secs > 0.1).position_secs;
    let t = Instant::now();
    std::thread::sleep(Duration::from_millis(1500));
    let p1 = player.status().position_secs;
    // Measured, not assumed: the sleep can run long. The simulated output may be up to 0.1 s
    // behind at either reading, which is 0.2 s of track.
    let (advanced, real) = (p1 - p0, t.elapsed().as_secs_f64());
    assert!((advanced - 2.0 * real).abs() < 0.3, "advanced {advanced} s in {real} s at 2x");
}

/// Poll until `ok`, and return the status that passed.
fn wait_for_status(player: &Player, ok: impl Fn(&PlayerStatus) -> bool) -> PlayerStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = player.status();
        if ok(&s) {
            return s;
        }
        assert!(Instant::now() < deadline, "timed out; last status: {s:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for(player: &Player, want: PlaybackState, within: Duration) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if player.status().state == want {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    player.status().state == want
}

#[test]
fn pauses_on_disconnect_and_resumes_when_the_same_device_returns() {
    if !have_ffmpeg() {
        return;
    }
    let make = |resume: bool| {
        let mut settings = transparent();
        settings.resume_on_reconnect = resume;
        let p = Player::new(PlayerConfig {
            backend: Backend::Null { format: CD, realtime: true },
            buffer_ms: 200,
            settings,
        })
        .unwrap();
        p.set_queue(vec![item(tone(440, 30.0, "flac"))], 0, true);
        assert!(wait_for(&p, PlaybackState::Playing, Duration::from_secs(2)));
        p
    };

    // Unplugged: pause, and stay paused while it's gone (no music from "the speakers").
    let p = make(true);
    p.simulate_null_device(false);
    p.simulate_output_lost();
    assert!(wait_for(&p, PlaybackState::Paused, Duration::from_secs(1)));
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(p.status().state, PlaybackState::Paused);
    // Plugged back in: resumes by itself.
    p.simulate_null_device(true);
    assert!(wait_for(&p, PlaybackState::Playing, Duration::from_secs(4)), "resumed");
    let pos = p.status().position_secs;
    std::thread::sleep(Duration::from_millis(400));
    assert!(p.status().position_secs > pos, "and the clock moves");

    // Pausing by hand in between cancels the automatic resume.
    let p = make(true);
    p.simulate_null_device(false);
    p.simulate_output_lost();
    assert!(wait_for(&p, PlaybackState::Paused, Duration::from_secs(1)));
    p.pause();
    p.simulate_null_device(true);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(p.status().state, PlaybackState::Paused);

    // Setting off: stays paused.
    let p = make(false);
    p.simulate_null_device(false);
    p.simulate_output_lost();
    assert!(wait_for(&p, PlaybackState::Paused, Duration::from_secs(1)));
    p.simulate_null_device(true);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(p.status().state, PlaybackState::Paused);
    // …but the output came back, so pressing play works.
    p.play();
    assert!(wait_for(&p, PlaybackState::Playing, Duration::from_secs(2)));
}
