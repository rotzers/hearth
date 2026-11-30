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
