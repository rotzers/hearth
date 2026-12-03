//! The app-facing facade end to end: scan, play an album, plays recorded, queue restored.

mod common;

use std::time::{Duration, Instant};

use common::have_ffmpeg;
use waveline_core::api::CoreEvent;
use waveline_core::decode::AudioFormat;
use waveline_core::engine::{Backend, PlayerEvent};
use waveline_core::library::{AlbumSort, ScanOptions};
use waveline_core::Core;

fn tone(path: &std::path::Path, title: &str, n: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let src = "sine=frequency=500:sample_rate=44100:duration=1.5".to_string();
    let track = n.to_string();
    let out = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", &src])
        .args(["-metadata", &format!("title={title}"), "-metadata", "artist=Tester", "-metadata", "album=Tones"])
        .args(["-metadata", &format!("track={track}"), "-c:a", "flac"])
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success());
}

#[test]
fn core_scan_play_record_and_resume() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("waveline-core-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let music = dir.join("music");
    tone(&music.join("a.flac"), "First", 1);
    tone(&music.join("b.flac"), "Second", 2);
    let backend = || Some(Backend::Null { format: AudioFormat { sample_rate: 44_100, channels: 2 }, realtime: false });

    {
        let core = Core::open_with(dir.join("data"), backend()).unwrap();
        let mut opts = ScanOptions::new(vec![music.clone()]);
        opts.min_duration_secs = 0.0;
        core.set_scan_options(&opts).unwrap();
        assert_eq!(core.scan().unwrap().added, 2);

        // EQ preset import persists.
        core.import_eq_preset("My HP", "Preamp: -3 dB\nFilter 1: ON PK Fc 100 Hz Gain 3 dB Q 1\n").unwrap();
        assert!(core.eq_presets().unwrap().iter().any(|p| p.name == "My HP"));
        core.update_engine_settings(|s| s.crossfade_secs = 0.0).unwrap();

        let album = core.with_library(|l| l.albums(AlbumSort::Title)).unwrap().remove(0);
        core.play_album(album.id, 0).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut recorded = 0;
        let mut ended = false;
        while Instant::now() < deadline && !(ended && recorded == 2) {
            match core.next_event(Duration::from_millis(100)) {
                Some(CoreEvent::PlayRecorded { completed, .. }) => {
                    assert!(completed);
                    recorded += 1;
                }
                Some(CoreEvent::Player { event: PlayerEvent::QueueEnded }) => ended = true,
                _ => {}
            }
        }
        assert!(ended && recorded == 2, "ended={ended} recorded={recorded}");
        let tracks = core.with_library(|l| l.album_tracks(album.id)).unwrap();
        assert!(tracks.iter().all(|t| t.play_count == 1), "{tracks:?}");

        // Leave a queue paused on the second track for the next launch.
        let items = tracks.iter().map(|t| t.to_queue_item()).collect();
        core.player().set_queue(items, 1, false);
        std::thread::sleep(Duration::from_millis(200));
    }

    let core = Core::open_with(dir.join("data"), backend()).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let s = core.status();
    assert_eq!(s.queue_len, 2);
    assert_eq!(s.queue_index, Some(1));
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bookmarks_and_eq_profiles() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("waveline-core-bm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let music = dir.join("music");
    std::fs::create_dir_all(&music).unwrap();
    let path = music.join("mix.flac");
    let out = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=300:duration=3"])
        .args(["-metadata", "title=Long Mix", "-metadata", "genre=Jazz", "-metadata", "album=Live", "-c:a", "flac"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success());

    let core = Core::open_with(
        dir.join("data"),
        Some(Backend::Null { format: AudioFormat { sample_rate: 44_100, channels: 2 }, realtime: true }),
    )
    .unwrap();
    let mut opts = ScanOptions::new(vec![music.clone()]);
    opts.min_duration_secs = 0.0;
    core.set_scan_options(&opts).unwrap();
    core.scan().unwrap();
    core.set_bookmark_min_secs(2.0).unwrap();
    let id = core.with_library(|l| l.track_by_path(&path)).unwrap().unwrap().id;

    // EQ bindings: genre → preset; the null output device → preset.
    let mut p = waveline_core::api::EqProfiles::default();
    p.genres.insert("jazz".into(), "Bass reducer".into());
    p.devices.insert("null".into(), "Treble boost".into());
    core.set_eq_profiles(&p).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(core.status().settings.device_eq.map(|e| e.name), Some("Treble boost".into()));

    core.play_tracks(&[id], 0).unwrap();
    std::thread::sleep(Duration::from_millis(1_300));
    assert_eq!(core.player().queue()[0].eq.as_ref().map(|e| e.name.as_str()), Some("Bass reducer"));
    core.player().stop();
    std::thread::sleep(Duration::from_millis(400));
    let saved = core.with_library(|l| l.bookmark(id)).unwrap().expect("bookmark saved");
    assert!((1.0..1.8).contains(&saved), "bookmark at {saved}");

    // Playing it again resumes there.
    core.play_tracks(&[id], 0).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    let pos = core.status().position_secs;
    assert!(pos >= saved - 0.05 && pos < saved + 0.6, "resumed at {pos}, bookmark {saved}");
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn replacing_the_queue_credits_the_right_track() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("waveline-core-q-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let music = dir.join("music");
    tone(&music.join("a.flac"), "Alpha", 1);
    tone(&music.join("b.flac"), "Beta", 2);
    let core = Core::open_with(
        dir.join("data"),
        Some(Backend::Null { format: AudioFormat { sample_rate: 44_100, channels: 2 }, realtime: true }),
    )
    .unwrap();
    let mut opts = ScanOptions::new(vec![music.clone()]);
    opts.min_duration_secs = 0.0;
    core.set_scan_options(&opts).unwrap();
    core.scan().unwrap();
    let a = core.with_library(|l| l.track_by_path(&music.join("a.flac"))).unwrap().unwrap().id;
    let b = core.with_library(|l| l.track_by_path(&music.join("b.flac"))).unwrap().unwrap().id;

    core.play_tracks(&[a], 0).unwrap();
    std::thread::sleep(Duration::from_millis(1_100));
    // Start a different one-track queue: same queue position 0, different track.
    core.play_tracks(&[b], 0).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut recorded = None;
    let mut changed_to_b = false;
    while Instant::now() < deadline && (recorded.is_none() || !changed_to_b) {
        match core.next_event(Duration::from_millis(100)) {
            Some(CoreEvent::PlayRecorded { track_id, .. }) => recorded = Some(track_id),
            Some(CoreEvent::Player { event: PlayerEvent::TrackChanged { queue_index: Some(0), .. } }) => {
                changed_to_b = core.status().queue_index == Some(0) && core.player().queue()[0].track_id == Some(b)
            }
            _ => {}
        }
    }
    assert_eq!(recorded, Some(a), "the interrupted track must be credited");
    assert!(changed_to_b, "a new queue must announce a track change even at the same position");
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn library_loudness_scan_writes_values_and_tags() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("waveline-core-rg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let music = dir.join("music");
    tone(&music.join("a.flac"), "One", 1);
    tone(&music.join("b.flac"), "Two", 2);
    let core = Core::open_with(
        dir.join("data"),
        Some(Backend::Null { format: AudioFormat { sample_rate: 44_100, channels: 2 }, realtime: false }),
    )
    .unwrap();
    let mut opts = ScanOptions::new(vec![music.clone()]);
    opts.min_duration_secs = 0.0;
    core.set_scan_options(&opts).unwrap();
    core.scan().unwrap();

    let report = core.scan_loudness(true, true).unwrap();
    assert_eq!((report.tracks_scanned, report.tags_written), (2, 2), "{report:?}");
    let t = core.with_library(|l| l.track_by_path(&music.join("a.flac"))).unwrap().unwrap();
    let gain = t.replay_gain.track_gain_db.expect("gain stored");
    // A 0.125-amplitude sine is about −21 LUFS → roughly +3 dB to reach −18 LUFS.
    assert!((0.0..6.0).contains(&gain), "gain {gain}");
    assert_eq!(t.replay_gain.album_gain_db.is_some(), true);
    // Written into the file too.
    let tags = waveline_core::library::tags::read(&music.join("a.flac"), &Default::default()).unwrap();
    assert!((tags.replay_gain.track_gain_db.unwrap() - gain).abs() < 0.01);
    // Nothing left to do, and a rescan sees no changed files.
    assert_eq!(core.scan_loudness(true, false).unwrap().tracks_scanned, 0);
    assert_eq!(core.scan().unwrap().updated, 0);
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}
