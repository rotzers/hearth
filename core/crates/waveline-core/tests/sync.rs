//! Sync between two libraries with the same songs at different paths and in different formats.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::have_ffmpeg;
use waveline_core::library::{Library, ScanOptions};

fn song(path: &Path, title: &str, secs: f64, codec: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={secs}"))
        .args(["-metadata", &format!("title={title}"), "-metadata", "artist=The Band"])
        .args(["-metadata", "album=Record", "-c:a", codec])
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

fn library(dir: &Path) -> Library {
    let mut lib = Library::open_in_memory().unwrap();
    let mut opts = ScanOptions::new(vec![dir.to_path_buf()]);
    opts.min_duration_secs = 0.0;
    waveline_core::library::scan(&mut lib, &opts, |_| {}).unwrap();
    lib
}

fn id(lib: &Library, path: &Path) -> i64 {
    lib.track_by_path(path).unwrap().unwrap().id
}

fn plays(lib: &Library, track: i64) -> i64 {
    lib.connection().query_row("SELECT count(*) FROM plays WHERE track_id = ?1", [track], |r| r.get(0)).unwrap()
}

/// Make a change look older or newer than "now" (timestamps are whole seconds).
fn set_time(lib: &Library, sql: &str, args: impl rusqlite::Params) {
    lib.connection().execute(sql, args).unwrap();
}

fn playlist_titles(lib: &Library, name: &str) -> Vec<String> {
    let pl = lib.playlists().unwrap().into_iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no {name}"));
    let mut stmt = lib
        .connection()
        .prepare(
            "SELECT coalesce(t.title, '?' || e.path) FROM playlist_entries e LEFT JOIN tracks t ON t.id = e.track_id
             WHERE e.playlist_id = ?1 ORDER BY e.position",
        )
        .unwrap();
    stmt.query_map([pl.id], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
}

#[test]
fn two_devices_converge() {
    if !have_ffmpeg() {
        return;
    }
    let root = std::env::temp_dir().join(format!("waveline-sync-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let a_dir = root.join("desktop");
    let b_dir = root.join("phone");
    let a_paths: Vec<PathBuf> = ["one", "two", "three"].iter().map(|n| a_dir.join(format!("{n}.flac"))).collect();
    song(&a_paths[0], "One", 3.0, "flac");
    song(&a_paths[1], "Two", 4.0, "flac");
    song(&a_paths[2], "Three", 5.0, "flac");
    // The phone has MP3s in another layout, and no "Three".
    let b_one = b_dir.join("Music/The Band/01 One.mp3");
    let b_two = b_dir.join("Music/The Band/02 Two.mp3");
    song(&b_one, "One", 3.0, "libmp3lame");
    song(&b_two, "Two", 4.0, "libmp3lame");

    let mut a = library(&a_dir);
    let mut b = library(&b_dir);
    a.set_device_name("Desktop").unwrap();
    b.set_device_name("Phone").unwrap();
    assert_ne!(a.device_id().unwrap(), b.device_id().unwrap());
    let (a1, a2, a3) = (id(&a, &a_paths[0]), id(&a, &a_paths[1]), id(&a, &a_paths[2]));
    let (b1, b2) = (id(&b, &b_one), id(&b, &b_two));

    // Desktop: plays, a rating, a favourite, a resume point, a playlist incl. a song the phone
    // lacks, and a smart playlist.
    for _ in 0..3 {
        a.record_play(a1, 3.0, false, None).unwrap();
    }
    a.record_play(a3, 5.0, false, None).unwrap();
    a.set_rating(a1, Some(8)).unwrap();
    a.set_favourite(a2, true).unwrap();
    a.set_bookmark(a2, 1.5).unwrap();
    let road = a.create_playlist("Road trip", None).unwrap();
    a.set_playlist_entries(road, &[a_paths[2].clone(), a_paths[0].clone(), a_paths[1].clone()]).unwrap();
    a.create_playlist("Loved", Some(r#"{"match_all":true,"rules":[{"field":"favourite","op":"is","value":1}]}"#))
        .unwrap();

    // Desktop → phone.
    let r = b.import_sync(&a.export_sync(0).unwrap()).unwrap();
    assert_eq!((r.plays_added, r.plays_unmatched), (3, 1), "{r:?}");
    assert_eq!((r.marks_updated, r.bookmarks_updated, r.playlists_added), (2, 1, 2), "{r:?}");
    assert_eq!(plays(&b, b1), 3);
    let t1 = b.track(b1).unwrap().unwrap();
    assert_eq!(t1.rating, Some(8));
    assert!(b.track(b2).unwrap().unwrap().favourite);
    assert_eq!(b.bookmark(b2).unwrap(), Some(1.5));
    // The phone keeps "Three" in the playlist as a reference it can pass on.
    let road_b = playlist_titles(&b, "Road trip");
    assert_eq!(road_b.len(), 3);
    assert!(road_b[0].starts_with("?sync:"), "{road_b:?}");
    assert_eq!(&road_b[1..], ["One", "Two"]);

    // Same bundle again: nothing changes.
    assert!(!b.import_sync(&a.export_sync(0).unwrap()).unwrap().changed());

    // Phone: a play, rename the playlist (later than the desktop's version), clear the resume
    // point (finished the track).
    b.record_play(b2, 4.0, false, None).unwrap();
    let road_b_id = b.playlists().unwrap().into_iter().find(|p| p.name == "Road trip").unwrap().id;
    b.rename_playlist(road_b_id, "Road trip 2026").unwrap();
    set_time(&b, "UPDATE playlists SET updated_at = updated_at + 10 WHERE id = ?1", [road_b_id]);
    b.clear_bookmark(b2).unwrap();
    set_time(&b, "UPDATE bookmarks SET updated_at = updated_at + 10", []);
    assert_eq!(b.bookmark(b2).unwrap(), None);

    // Phone → desktop: the desktop's own plays don't come back as duplicates.
    let r = a.import_sync(&b.export_sync(0).unwrap()).unwrap();
    assert_eq!(r.plays_added, 1, "{r:?}");
    assert_eq!((plays(&a, a1), plays(&a, a2), plays(&a, a3)), (3, 1, 1));
    assert_eq!(a.bookmark(a2).unwrap(), None, "cleared on the phone, cleared here");
    // The rename arrives, and "Three" (which only the desktop has) is still in it, resolved.
    assert_eq!(playlist_titles(&a, "Road trip 2026"), ["Three", "One", "Two"]);
    assert!(a.playlists().unwrap().iter().all(|p| p.name != "Road trip"));

    // Newest change wins: an older rating from the phone doesn't overwrite a newer one here.
    b.set_rating(b1, Some(4)).unwrap();
    set_time(&b, "UPDATE tracks SET rating_at = rating_at - 100 WHERE id = ?1", [b1]);
    a.set_rating(a1, Some(10)).unwrap();
    a.import_sync(&b.export_sync(0).unwrap()).unwrap();
    assert_eq!(a.track(a1).unwrap().unwrap().rating, Some(10));
    b.import_sync(&a.export_sync(0).unwrap()).unwrap();
    assert_eq!(b.track(b1).unwrap().unwrap().rating, Some(10), "and the phone catches up");

    // Deleting on one device deletes everywhere, and an older copy doesn't bring it back.
    let loved_a = a.playlists().unwrap().into_iter().find(|p| p.name == "Loved").unwrap().id;
    let stale_phone_bundle = b.export_sync(0).unwrap();
    a.delete_playlist(loved_a).unwrap();
    set_time(&a, "UPDATE playlist_tombstones SET deleted_at = deleted_at + 10", []);
    a.import_sync(&stale_phone_bundle).unwrap();
    assert!(a.playlists().unwrap().iter().all(|p| p.name != "Loved"), "not resurrected");
    let r = b.import_sync(&a.export_sync(0).unwrap()).unwrap();
    assert_eq!(r.playlists_deleted, 1);
    assert!(b.playlists().unwrap().iter().all(|p| p.name != "Loved"));

    // Incremental: plays after a cursor only.
    let full = a.export_sync(0).unwrap();
    let inc = a.export_sync(full.plays_through).unwrap();
    assert!(inc.plays.is_empty());
    assert_eq!(inc.plays_through, full.plays_through);

    // A late scan on the phone adds "Three": the waiting playlist entry links up.
    song(&b_dir.join("Music/The Band/03 Three.mp3"), "Three", 5.0, "libmp3lame");
    let mut opts = ScanOptions::new(vec![b_dir.clone()]);
    opts.min_duration_secs = 0.0;
    waveline_core::library::scan(&mut b, &opts, |_| {}).unwrap();
    assert_eq!(b.resolve_synced_entries().unwrap(), 1);
    assert_eq!(playlist_titles(&b, "Road trip 2026"), ["Three", "One", "Two"]);

    // Garbage is refused.
    let mut bad = a.export_sync(0).unwrap();
    bad.format = "something-else".into();
    assert!(b.import_sync(&bad).is_err());
    // A device ignores its own bundle.
    assert!(!a.import_sync(&a.export_sync(0).unwrap()).unwrap().changed());
    let _ = std::fs::remove_dir_all(&root);
}

fn core_for(root: &Path, name: &str, music: &Path) -> waveline_core::Core {
    use waveline_core::decode::AudioFormat;
    use waveline_core::engine::Backend;
    let core = waveline_core::Core::open_with(
        root.join(format!("{name}-data")),
        Some(Backend::Null { format: AudioFormat { sample_rate: 44_100, channels: 2 }, realtime: false }),
    )
    .unwrap();
    let mut opts = ScanOptions::new(vec![music.to_path_buf()]);
    opts.min_duration_secs = 0.0;
    core.set_scan_options(&opts).unwrap();
    core.scan().unwrap();
    core.set_device_name(name).unwrap();
    core
}

fn saw_synced(core: &waveline_core::Core, from: &str) -> bool {
    while let Some(e) = core.next_event(std::time::Duration::from_millis(50)) {
        if let waveline_core::api::CoreEvent::Synced { device_name, .. } = e {
            if device_name == from {
                return true;
            }
        }
    }
    false
}

#[test]
fn sync_through_a_shared_folder_and_over_the_lan() {
    if !have_ffmpeg() {
        return;
    }
    let root = std::env::temp_dir().join(format!("waveline-sync-core-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (ma, mb, mc) = (root.join("a"), root.join("b"), root.join("c"));
    for (dir, codec, ext) in [(&ma, "flac", "flac"), (&mb, "libmp3lame", "mp3"), (&mc, "libopus", "opus")] {
        song(&dir.join(format!("one.{ext}")), "One", 3.0, codec);
    }
    let a = core_for(&root, "Laptop", &ma);
    let b = core_for(&root, "Phone", &mb);
    let c = core_for(&root, "Desktop", &mc);
    let one = |core: &waveline_core::Core, dir: &Path, ext: &str| {
        core.with_library(|l| l.track_by_path(&dir.join(format!("one.{ext}")))).unwrap().unwrap()
    };
    let count = |core: &waveline_core::Core, dir: &Path, ext: &str| one(core, dir, ext).play_count;

    // Shared folder: A plays twice, B once; each syncs (twice, in any order).
    let shared = root.join("Sync");
    a.with_library(|l| {
        let id = l.track_by_path(&ma.join("one.flac"))?.unwrap().id;
        l.record_play(id, 3.0, false, None)?;
        l.record_play(id, 3.0, false, None)
    })
    .unwrap();
    b.with_library(|l| {
        let id = l.track_by_path(&mb.join("one.mp3"))?.unwrap().id;
        l.record_play(id, 3.0, false, None)
    })
    .unwrap();
    assert!(a.sync_folder(&shared).unwrap().is_empty(), "nobody else there yet");
    let got = b.sync_folder(&shared).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, "Laptop");
    assert_eq!(got[0].1.plays_added, 2);
    assert!(saw_synced(&b, "Laptop"));
    a.sync_folder(&shared).unwrap();
    assert_eq!((count(&a, &ma, "flac"), count(&b, &mb, "mp3")), (3, 3));
    // B sees A's rewritten file (it now passes on B's own play) but nothing changes; after that
    // the files are stable and nobody reads anything.
    assert!(b.sync_folder(&shared).unwrap().iter().all(|(_, r)| !r.changed()));
    assert!(a.sync_folder(&shared).unwrap().is_empty());
    assert!(b.sync_folder(&shared).unwrap().is_empty());
    assert_eq!((count(&a, &ma, "flac"), count(&b, &mb, "mp3")), (3, 3));
    // A device that isn't sync-folder material: a broken file is skipped, not fatal.
    std::fs::write(shared.join("deadbeef.waveline-sync.json"), b"{ half a file").unwrap();
    assert!(a.sync_folder(&shared).unwrap().is_empty());

    // Export/import by hand.
    let file = root.join("laptop.json");
    a.export_sync_file(&file).unwrap();
    let r = c.import_sync_file(&file).unwrap();
    assert_eq!(r.plays_added, 3, "A's two plays and B's one, passed on by A");
    assert_eq!(count(&c, &mc, "opus"), 3);

    // LAN: C rates the song and plays it; B syncs with C directly, using C's remote PIN.
    #[cfg(feature = "remote")]
    {
        let c_id = one(&c, &mc, "opus").id;
        c.with_library(|l| {
            l.set_rating(c_id, Some(9))?;
            l.record_play(c_id, 3.0, false, None)
        })
        .unwrap();
        b.with_library(|l| {
            let id = l.track_by_path(&mb.join("one.mp3"))?.unwrap().id;
            l.record_play(id, 3.0, false, None)
        })
        .unwrap();
        let info = c.start_remote(0).unwrap();
        let url = format!("127.0.0.1:{}", info.port);
        assert!(b.sync_with_device(&url, "000000x").is_err(), "wrong PIN refused");
        let r = b.sync_with_device(&url, &info.pin).unwrap();
        assert_eq!(r.device_name, "Desktop");
        assert_eq!(r.received.plays_added, 1, "C's new play; the 3 it got from A are B's or already here");
        assert_eq!(r.received.marks_updated, 1);
        assert_eq!(r.sent.plays_added, 1, "B's new play");
        assert!(saw_synced(&c, "Phone"), "the remote side tells its app");
        assert_eq!(one(&b, &mb, "mp3").rating, Some(9));
        assert_eq!((count(&b, &mb, "mp3"), count(&c, &mc, "opus")), (5, 5));
        // Second time: only what's new travels, and nothing is.
        let r = b.sync_with_device(&format!("http://{url}/"), &info.pin).unwrap();
        assert!(!r.received.changed() && !r.sent.changed(), "{r:?}");
        c.stop_remote();
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn restoring_a_backup_on_another_device_keeps_sync_honest() {
    if !have_ffmpeg() {
        return;
    }
    let root = std::env::temp_dir().join(format!("waveline-restore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let music = root.join("music");
    song(&music.join("one.flac"), "One", 3.0, "flac");
    let a = core_for(&root, "Old phone", &music);
    let id = a.with_library(|l| l.track_by_path(&music.join("one.flac"))).unwrap().unwrap().id;
    a.with_library(|l| {
        l.record_play(id, 3.0, false, None)?;
        l.record_play(id, 3.0, false, None)?;
        l.set_rating(id, Some(6))
    })
    .unwrap();
    let backup = root.join("backup.wlbackup");
    a.backup_to(&backup).unwrap();

    // A new device restores it (music at another path), then restarts.
    let new_music = root.join("new-music");
    std::fs::create_dir_all(&new_music).unwrap();
    std::fs::copy(music.join("one.flac"), new_music.join("one.flac")).unwrap();
    let b = core_for(&root, "New laptop", &new_music);
    assert!(b.stage_restore(&root.join("nope.txt"), &[]).is_err(), "missing file refused");
    std::fs::write(root.join("not-a-backup.db"), b"hello").unwrap();
    assert!(b.stage_restore(&root.join("not-a-backup.db"), &[]).is_err(), "wrong file refused");
    b.stage_restore(&backup, &[(music.display().to_string(), new_music.display().to_string())]).unwrap();
    drop(b);
    let b = waveline_core::Core::open_with(
        root.join("New laptop-data"),
        Some(waveline_core::engine::Backend::Null {
            format: waveline_core::decode::AudioFormat { sample_rate: 44_100, channels: 2 },
            realtime: false,
        }),
    )
    .unwrap();
    let t = b.with_library(|l| l.track_by_path(&new_music.join("one.flac"))).unwrap().expect("path remapped");
    assert_eq!((t.play_count, t.rating), (2, Some(6)));
    let a_id = a.with_library(|l| l.device_id()).unwrap();
    let b_id = b.with_library(|l| l.device_id()).unwrap();
    assert_ne!(a_id, b_id, "the restored copy is a new device");
    assert!(!root.join("New laptop-data/restore-pending.db").exists());

    // Syncing the two doesn't double the history in either direction.
    let file = root.join("b.json");
    b.export_sync_file(&file).unwrap();
    assert_eq!(a.import_sync_file(&file).unwrap().plays_added, 0);
    a.export_sync_file(&file).unwrap();
    assert_eq!(b.import_sync_file(&file).unwrap().plays_added, 0);
    let _ = std::fs::remove_dir_all(&root);
}
