//! MPRIS end to end on Linux: a private D-Bus session bus, the player registered on it, and the
//! "desktop" (gdbus) reading metadata and sending Pause/Next. Skipped when the tools are missing.

#![cfg(all(target_os = "linux", feature = "media-controls"))]

mod common;

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use common::{have_ffmpeg, tone};
use waveline_core::decode::AudioFormat;
use waveline_core::engine::{Backend, EngineSettings, PlaybackState, Player, PlayerConfig, QueueItem};
use waveline_core::media_controls::{start, MediaControlsConfig};

fn have(cmd: &str) -> bool {
    Command::new("which").arg(cmd).output().map(|o| o.status.success()).unwrap_or(false)
}

fn gdbus(dest: &str, args: &[&str]) -> String {
    let out = Command::new("gdbus")
        .args(["call", "--session", "--dest", dest, "--object-path", "/org/mpris/MediaPlayer2", "--method"])
        .args(args)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

#[test]
fn mpris_metadata_and_commands() {
    if !have_ffmpeg() || !have("dbus-daemon") || !have("gdbus") {
        eprintln!("dbus-daemon/gdbus/ffmpeg missing; skipping");
        return;
    }
    let out = Command::new("dbus-daemon").args(["--session", "--fork", "--print-address=1"]).output().unwrap();
    let addr = String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or_default().to_string();
    assert!(!addr.is_empty(), "could not start a session bus");
    std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &addr);

    let player = Arc::new(
        Player::new(PlayerConfig {
            backend: Backend::Null { format: AudioFormat { sample_rate: 44_100, channels: 2 }, realtime: true },
            buffer_ms: 200,
            settings: EngineSettings::default(),
        })
        .unwrap(),
    );
    let name = format!("wltest{}", std::process::id());
    let _controls = start(
        player.clone(),
        None,
        MediaControlsConfig {
            dbus_name: name.clone(),
            display_name: "Waveline test".into(),
            cover_dir: std::env::temp_dir().join("wl-mpris-covers"),
            lyrics_cache_dir: None,
            hwnd: None,
            lyrics_in_metadata: false,
        },
    )
    .expect("media controls start");

    let mut a = QueueItem::from_path(tone(440, 3.0, "flac"));
    a.title = Some("First".into());
    a.artist = Some("Tester".into());
    let mut b = QueueItem::from_path(tone(660, 3.0, "flac"));
    b.title = Some("Second".into());
    player.set_queue(vec![a, b], 0, true);
    std::thread::sleep(Duration::from_millis(900));

    let dest = format!("org.mpris.MediaPlayer2.{name}");
    let get =
        |prop: &str| gdbus(&dest, &["org.freedesktop.DBus.Properties.Get", "org.mpris.MediaPlayer2.Player", prop]);
    let meta = get("Metadata");
    assert!(meta.contains("'First'") && meta.contains("Tester"), "metadata: {meta}");
    assert!(get("PlaybackStatus").contains("Playing"));

    gdbus(&dest, &["org.mpris.MediaPlayer2.Player.Pause"]);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(player.status().state, PlaybackState::Paused);

    gdbus(&dest, &["org.mpris.MediaPlayer2.Player.Next"]);
    gdbus(&dest, &["org.mpris.MediaPlayer2.Player.Play"]);
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(player.status().queue_index, Some(1));
    assert!(get("Metadata").contains("'Second'"));
}
