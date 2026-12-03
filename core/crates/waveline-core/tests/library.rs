//! Library scan, search, rules, duplicates, playlists, tag editing and backup on real files.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::have_ffmpeg;
use waveline_core::library::backup;
use waveline_core::library::m3u::{self, M3uEntry};
use waveline_core::library::{
    scan, AlbumSort, ArtistRole, Library, Rule, RuleField, RuleOp, ScanOptions, SmartRules, SmartSort, TagEdit,
    TagField,
};

fn make(path: &Path, secs: f64, codec: &[&str], meta: &[(&str, &str)]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let src = format!("sine=frequency=440:sample_rate=44100:duration={secs}");
    let mut args: Vec<String> = vec!["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", &src]
        .into_iter()
        .map(String::from)
        .collect();
    for (k, v) in meta {
        args.push("-metadata".into());
        args.push(format!("{k}={v}"));
    }
    args.extend(codec.iter().map(|s| s.to_string()));
    args.push(path.to_string_lossy().into_owned());
    let out = Command::new("ffmpeg").args(&args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

struct Fixture {
    dir: PathBuf,
    music: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("waveline-lib-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let music = dir.join("Music");
    let flac: &[&str] = &["-c:a", "flac"];
    let mp3: &[&str] = &["-c:a", "libmp3lame", "-b:a", "128k"];
    for (i, title) in ["Intro", "One More Time", "Outro"].iter().enumerate() {
        let n = format!("{}/3", i + 1);
        make(
            &music.join(format!("Daft Punk/Discovery/0{} {title}.flac", i + 1)),
            4.0,
            flac,
            &[
                ("title", title),
                ("artist", "Daft Punk"),
                ("album", "Discovery"),
                ("album_artist", "Daft Punk"),
                ("genre", "Electronic"),
                ("date", "2001"),
                ("track", &n),
            ],
        );
    }
    make(
        &music.join("Misc/Get Lucky.flac"),
        4.0,
        flac,
        &[
            ("title", "Get Lucky"),
            ("artist", "Daft Punk feat. Pharrell Williams"),
            ("album", "Random Access Memories"),
            ("genre", "Disco;Funk"),
            ("date", "2013-05-17"),
        ],
    );
    make(
        &music.join("Misc/Get Lucky (128k).mp3"),
        4.0,
        mp3,
        &[("title", "Get Lucky"), ("artist", "Daft Punk"), ("album", "Singles")],
    );
    make(
        &music.join("Rock/Back in Black.flac"),
        4.0,
        flac,
        &[("title", "Back in Black"), ("artist", "AC/DC"), ("genre", "Rock"), ("date", "1980")],
    );
    make(
        &music.join("Jazz/So What.flac"),
        4.0,
        flac,
        &[("title", "So What"), ("artist", "Miles Davis"), ("genre", "Jazz"), ("date", "1959")],
    );
    make(&music.join("Voice/note.mp3"), 1.0, mp3, &[("title", "Voice note")]);
    make(&music.join("Hidden/secret.flac"), 4.0, flac, &[("title", "Secret")]);
    make(&music.join("Ringtones/ring.flac"), 4.0, flac, &[("title", "Ring")]);
    std::fs::write(music.join("Ringtones/.nomedia"), b"").unwrap();
    Fixture { dir, music }
}

fn options(f: &Fixture) -> ScanOptions {
    let mut o = ScanOptions::new(vec![f.music.clone()]);
    o.min_duration_secs = 3.0;
    o.hidden = vec![f.music.join("Hidden")];
    o
}

#[test]
fn scan_browse_search_and_rescan() {
    if !have_ffmpeg() {
        return;
    }
    let f = fixture("scan");
    let mut lib = Library::open(f.dir.join("lib.db")).unwrap();
    let report = scan(&mut lib, &options(&f), |_| {}).unwrap();
    assert_eq!(report.added, 7, "{report:?}");
    assert_eq!(report.skipped_short, 1);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(lib.track_count().unwrap(), 7);

    // Albums and track order.
    let albums = lib.albums(AlbumSort::Title).unwrap();
    let discovery = albums.iter().find(|a| a.title == "Discovery").unwrap();
    assert_eq!(discovery.track_count, 3);
    assert_eq!(discovery.year, Some(2001));
    let tracks = lib.album_tracks(discovery.id).unwrap();
    assert_eq!(tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Intro", "One More Time", "Outro"]);

    // Multi-artist splitting and the AC/DC exception.
    let artists: Vec<String> = lib.artists(ArtistRole::Artist).unwrap().into_iter().map(|a| a.name).collect();
    assert!(artists.contains(&"Pharrell Williams".to_string()), "{artists:?}");
    assert!(artists.contains(&"AC/DC".to_string()));
    assert!(!artists.iter().any(|a| a == "AC" || a == "DC"));
    // Two genres from "Disco;Funk".
    let genres: Vec<String> = lib.genres().unwrap().into_iter().map(|g| g.name).collect();
    assert!(genres.contains(&"Disco".to_string()) && genres.contains(&"Funk".to_string()));

    // Search as you type: prefix and multi-word.
    let r = lib.search("daf luc", 20).unwrap();
    assert_eq!(r.tracks.len(), 2);
    assert!(lib.search("pharr", 20).unwrap().artists.iter().any(|a| a.name == "Pharrell Williams"));
    assert!(lib.search("\"*^:", 20).unwrap().tracks.is_empty());

    // Folder browsing.
    let (folders, tracks) = lib.browse_folder(&f.music).unwrap();
    let names: Vec<&str> = folders.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["Daft Punk", "Jazz", "Misc", "Rock"]);
    assert!(tracks.is_empty());

    // Rescan: nothing changed.
    let again = scan(&mut lib, &options(&f), |_| {}).unwrap();
    assert_eq!((again.added, again.updated, again.removed, again.unchanged), (0, 0, 0, 7));

    // Edit a tag through the writer, delete a file, rescan.
    let so_what = f.music.join("Jazz/So What.flac");
    waveline_core::library::tags::write(
        &so_what,
        &TagEdit::default().set(TagField::Title, "So What (Live)").set(TagField::Genre, "Modal Jazz"),
    )
    .unwrap();
    std::fs::remove_file(f.music.join("Rock/Back in Black.flac")).unwrap();
    // Make sure the mtime differs even on coarse filesystems.
    let t = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options().write(true).open(&so_what).unwrap().set_modified(t).unwrap();
    let r = scan(&mut lib, &options(&f), |_| {}).unwrap();
    assert_eq!((r.updated, r.removed), (1, 1), "{r:?}");
    let edited = lib.track_by_path(&so_what).unwrap().unwrap();
    assert_eq!(edited.title, "So What (Live)");
    assert!(lib.artists(ArtistRole::Artist).unwrap().iter().all(|a| a.name != "AC/DC"), "orphan artist pruned");
}

#[test]
fn rules_mixes_duplicates_playlists_and_backup() {
    if !have_ffmpeg() {
        return;
    }
    let f = fixture("rules");
    let db = f.dir.join("lib.db");
    let mut lib = Library::open(&db).unwrap();
    scan(&mut lib, &options(&f), |_| {}).unwrap();

    // Smart rules: (genre is Electronic AND year >= 2000) OR artist is Miles Davis.
    let rules = SmartRules {
        match_all: false,
        rules: vec![Rule { field: RuleField::Artist, op: RuleOp::Is, value: "miles davis".into(), value2: None }],
        groups: vec![SmartRules {
            match_all: true,
            rules: vec![
                Rule { field: RuleField::Genre, op: RuleOp::Is, value: "Electronic".into(), value2: None },
                Rule { field: RuleField::Year, op: RuleOp::GreaterThan, value: 1999.into(), value2: None },
            ],
            groups: vec![],
            limit: None,
            sort: SmartSort::Random,
            descending: false,
        }],
        limit: Some(10),
        sort: SmartSort::Title,
        descending: false,
    };
    let titles: Vec<String> = lib.evaluate_rules(&rules).unwrap().into_iter().map(|t| t.title).collect();
    assert_eq!(titles, ["Intro", "One More Time", "Outro", "So What"]);

    // Injection-shaped input is just a value.
    let evil = SmartRules {
        match_all: true,
        rules: vec![Rule {
            field: RuleField::Title,
            op: RuleOp::Contains,
            value: "'; DROP TABLE tracks; --".into(),
            value2: None,
        }],
        groups: vec![],
        limit: None,
        sort: SmartSort::Title,
        descending: false,
    };
    assert!(lib.evaluate_rules(&evil).unwrap().is_empty());
    assert_eq!(lib.track_count().unwrap(), 7);

    // Stored smart playlist.
    let pid = lib.create_playlist("Jazz & Electro", Some(&serde_json::to_string(&rules).unwrap())).unwrap();
    assert_eq!(lib.playlist_tracks(pid).unwrap().len(), 4);

    // Plays and mixes.
    let one_more = lib.search("one more time", 5).unwrap().tracks[0].clone();
    for _ in 0..3 {
        lib.record_play(one_more.id, 4.0, false, Some("album")).unwrap();
    }
    lib.record_play(one_more.id, 0.5, true, None).unwrap();
    let t = lib.track(one_more.id).unwrap().unwrap();
    assert_eq!(t.play_count, 3);
    assert_eq!(lib.mix_heavy_rotation(30, 5).unwrap()[0].id, one_more.id);
    assert_eq!(lib.mix_never_played(100).unwrap().len(), 6);
    let skipped = SmartRules {
        match_all: true,
        rules: vec![Rule { field: RuleField::SkipCount, op: RuleOp::GreaterThan, value: 0.into(), value2: None }],
        groups: vec![],
        limit: None,
        sort: SmartSort::PlayCount,
        descending: true,
    };
    assert_eq!(lib.evaluate_rules(&skipped).unwrap().len(), 1);

    // Duplicates: FLAC and MP3 "Get Lucky", lossless first.
    let dupes = lib.find_duplicates().unwrap();
    assert_eq!(dupes.len(), 1, "{dupes:#?}");
    assert!(dupes[0][0].path.extension().unwrap() == "flac");
    lib.record_play(dupes[0][1].id, 4.0, false, None).unwrap();
    lib.merge_duplicates(dupes[0][0].id, &[dupes[0][1].id]).unwrap();
    assert_eq!(lib.track(dupes[0][0].id).unwrap().unwrap().play_count, 1);

    // Static playlist + M3U round trip with relative paths.
    let album = lib.albums(AlbumSort::Title).unwrap().into_iter().find(|a| a.title == "Discovery").unwrap();
    let paths: Vec<PathBuf> = lib.album_tracks(album.id).unwrap().into_iter().map(|t| t.path).collect();
    let sid = lib.create_playlist("Discovery mix", None).unwrap();
    lib.set_playlist_entries(sid, &paths).unwrap();
    let m3u_path = f.dir.join("Playlists/discovery.m3u8");
    std::fs::create_dir_all(m3u_path.parent().unwrap()).unwrap();
    let entries: Vec<M3uEntry> = lib
        .playlist_tracks(sid)
        .unwrap()
        .into_iter()
        .map(|t| M3uEntry { path: t.path, duration_secs: Some(t.duration_secs), title: Some(t.title) })
        .collect();
    m3u::write(&m3u_path, &entries, true).unwrap();
    assert!(std::fs::read_to_string(&m3u_path).unwrap().contains("../Music/Daft Punk/Discovery/01 Intro.flac"));
    assert_eq!(m3u::read(&m3u_path).unwrap().into_iter().map(|e| e.path).collect::<Vec<_>>(), paths);

    // Backup, then restore onto a "different device" where Music lives elsewhere.
    lib.set_setting("eq_preset", "Bass boost").unwrap();
    let bak = f.dir.join("backup.wlbackup");
    backup::create(&lib, &bak).unwrap();
    drop(lib);
    let moved = f.dir.join("Moved");
    std::fs::rename(&f.music, &moved).unwrap();
    let restored_db = f.dir.join("restored.db");
    let report = backup::restore(
        &bak,
        &restored_db,
        &[(f.music.to_string_lossy().into_owned(), moved.to_string_lossy().into_owned())],
    )
    .unwrap();
    assert_eq!(report.tracks, 7);
    assert_eq!(report.missing_files, 0, "{report:?}");
    let lib2 = Library::open(&restored_db).unwrap();
    assert_eq!(lib2.get_setting("eq_preset").unwrap().as_deref(), Some("Bass boost"));
    assert_eq!(lib2.playlist_tracks(sid).unwrap().len(), 3);
    assert!(lib2.playlist_tracks(sid).unwrap()[0].path.starts_with(&moved));
}

#[test]
fn health_report_finds_problems() {
    if !have_ffmpeg() {
        return;
    }
    let f = fixture("health");
    let mut lib = Library::open(f.dir.join("lib.db")).unwrap();
    scan(&mut lib, &options(&f), |_| {}).unwrap();
    // Give one album folder art so it isn't reported.
    std::fs::write(f.music.join("Misc/cover.jpg"), b"\xFF\xD8\xFF").unwrap();
    let r = lib.health_report().unwrap();
    let missing_art: Vec<&str> = r.albums_missing_artwork.iter().map(|a| a.title.as_str()).collect();
    assert!(missing_art.contains(&"Discovery"), "{missing_art:?}");
    assert!(!missing_art.contains(&"Random Access Memories"), "folder art counts: {missing_art:?}");
    let untagged: Vec<&str> = r.tracks_missing_tags.iter().map(|t| t.title.as_str()).collect();
    assert!(untagged.contains(&"So What") && untagged.contains(&"Back in Black"), "{untagged:?}");
    assert!(!untagged.contains(&"Intro"));
    assert_eq!(r.tracks_without_replaygain, 7);
    assert_eq!(r.duplicate_groups, 1);
}

fn classical_file(path: &std::path::Path, meta: &[(&str, &str)]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=330:duration=1"]);
    for (k, v) in meta {
        cmd.args(["-metadata", &format!("{k}={v}")]);
    }
    let out = cmd.arg(path).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn classical_works_from_tags_and_titles() {
    if !common::have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("waveline-classical-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let b = |a: &str| -> Vec<(&'static str, String)> {
        vec![("album", a.to_string()), ("composer", "Ludwig van Beethoven".into())]
    };
    // Tagged properly (WORK / MOVEMENTNAME / MOVEMENT), track numbers deliberately not in
    // movement order (a "highlights" disc).
    for (file, mv, name, track) in
        [("a1.flac", "2", "Andante con moto", "1"), ("a2.flac", "1", "Allegro con brio", "2")]
    {
        let mut m = b("Symphonies (Berlin)");
        m.extend([
            ("title", format!("Symphony No. 5 - {name}")),
            ("WORK", "Symphony No. 5 in C minor, Op. 67".into()),
            ("MOVEMENTNAME", name.into()),
            ("MOVEMENT", mv.into()),
            ("track", track.into()),
            ("artist", "Berliner Philharmoniker".into()),
            ("album_artist", "Berliner Philharmoniker".into()),
        ]);
        let m: Vec<(&str, &str)> = m.iter().map(|(k, v)| (*k, v.as_str())).collect();
        classical_file(&dir.join("berlin").join(file), &m);
    }
    // No work tags: only "Work: I. Movement" titles. Another recording of the same work.
    for (file, title, track) in [
        ("v1.flac", "Symphony No. 5 in C minor, Op. 67: I. Allegro con brio", "1"),
        ("v2.flac", "Symphony No. 5 in C minor, Op. 67: II. Andante con moto", "2"),
        ("v3.flac", "Symphony No. 5 in C minor, Op. 67: III. Scherzo. Allegro", "3"),
    ] {
        let mut m = b("Symphonies (Vienna)");
        m.extend([
            ("title", title.to_string()),
            ("track", track.into()),
            ("artist", "Wiener Philharmoniker".into()),
            ("album_artist", "Wiener Philharmoniker".into()),
            ("CONDUCTOR", "Carlos Kleiber".into()),
        ]);
        let m: Vec<(&str, &str)> = m.iter().map(|(k, v)| (*k, v.as_str())).collect();
        classical_file(&dir.join("vienna").join(file), &m);
    }
    // A pop track with a colon in the title is not a work.
    classical_file(&dir.join("pop.flac"), &[("title", "Interlude: Rain"), ("artist", "Band"), ("album", "Pop")]);

    let mut lib = Library::open_in_memory().unwrap();
    let mut opts = ScanOptions::new(vec![dir.clone()]);
    opts.min_duration_secs = 0.0;
    waveline_core::library::scan(&mut lib, &opts, |_| {}).unwrap();

    let works = lib.works(None).unwrap();
    assert_eq!(works.len(), 2, "{works:#?}");
    for w in &works {
        assert_eq!(w.title, "Symphony No. 5 in C minor, Op. 67");
        assert_eq!(w.composer.as_deref(), Some("Ludwig van Beethoven"));
    }
    let vienna = works.iter().find(|w| w.album.as_deref() == Some("Symphonies (Vienna)")).unwrap();
    assert_eq!(vienna.performer.as_deref(), Some("Carlos Kleiber"), "conductor preferred");
    assert_eq!(vienna.movements, 3);
    let berlin = works.iter().find(|w| w.album.as_deref() == Some("Symphonies (Berlin)")).unwrap();
    assert_eq!(berlin.performer.as_deref(), Some("Berliner Philharmoniker"));

    // Movement order, not track order.
    let t = lib.work_tracks(&berlin.title, berlin.album_id).unwrap();
    let names: Vec<_> = t.iter().map(|t| (t.movement_no, t.movement.clone().unwrap())).collect();
    assert_eq!(names, [(Some(1), "Allegro con brio".to_string()), (Some(2), "Andante con moto".to_string())]);
    let t = lib.work_tracks(&vienna.title, vienna.album_id).unwrap();
    assert_eq!(t[2].movement.as_deref(), Some("Scherzo. Allegro"));
    assert_eq!(t[2].title, "Symphony No. 5 in C minor, Op. 67: III. Scherzo. Allegro", "title kept as tagged");

    assert_eq!(lib.works(Some("ludwig van beethoven")).unwrap().len(), 2);
    assert!(lib.works(Some("Mozart")).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn changing_artist_splitting_applies_after_rereading_tags() {
    if !common::have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("waveline-split-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    classical_file(&dir.join("a.flac"), &[("title", "Song"), ("artist", "Simon & Garfunkel"), ("album", "Bridge")]);
    let mut lib = Library::open_in_memory().unwrap();
    let mut opts = ScanOptions::new(vec![dir.clone()]);
    opts.min_duration_secs = 0.0;
    opts.split.exceptions.clear();
    waveline_core::library::scan(&mut lib, &opts, |_| {}).unwrap();
    let artists = |lib: &Library| lib.track_by_path(&dir.join("a.flac")).unwrap().unwrap().artists;
    assert_eq!(artists(&lib), ["Simon", "Garfunkel"], "split at ' & ' without an exception");
    opts.split.exceptions = vec!["Simon & Garfunkel".into()];
    // Unchanged files aren't re-read...
    waveline_core::library::scan(&mut lib, &opts, |_| {}).unwrap();
    assert_eq!(artists(&lib), ["Simon", "Garfunkel"]);
    // ...until asked to.
    lib.mark_all_for_rescan().unwrap();
    waveline_core::library::scan(&mut lib, &opts, |_| {}).unwrap();
    assert_eq!(artists(&lib), ["Simon & Garfunkel"]);
    let _ = std::fs::remove_dir_all(&dir);
}
