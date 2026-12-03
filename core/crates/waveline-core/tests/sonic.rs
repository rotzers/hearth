//! Sonic analysis end to end: a small synthetic library is analysed, then used for similar
//! tracks, radio, smart-playlist rules and duplicate detection by sound.

mod common;

use std::path::Path;
use std::process::Command;

use common::have_ffmpeg;
use waveline_core::decode::AudioFormat;
use waveline_core::engine::Backend;
use waveline_core::library::{Rule, RuleField, RuleOp, ScanOptions, SmartRules};
use waveline_core::Core;

const RATE: u32 = 44_100;

/// Kick-like thumps at `bpm` plus a bright noise burst on every beat.
fn drums(bpm: f64, secs: f64, brightness: f32, seed: u32) -> Vec<f32> {
    let n = (secs * RATE as f64) as usize;
    let period = 60.0 / bpm * RATE as f64;
    let mut x = vec![0f32; n];
    let mut s = seed;
    let mut beat = 0.0;
    while (beat as usize) < n {
        let start = beat as usize;
        for i in 0..((0.12 * RATE as f64) as usize).min(n - start) {
            let t = i as f32 / RATE as f32;
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (s >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
            let kick = (2.0 * std::f32::consts::PI * 60.0 * t).sin() * (-t * 25.0).exp();
            x[start + i] += 0.6 * kick + brightness * noise * (-t * 60.0).exp();
        }
        beat += period;
    }
    x
}

/// Soft sustained chords (MIDI note numbers), no beat.
fn pad(chords: &[&[f64]], secs_each: f64) -> Vec<f32> {
    let mut x = Vec::new();
    for notes in chords {
        let n = (secs_each * RATE as f64) as usize;
        for i in 0..n {
            let t = i as f64 / RATE as f64;
            let env = (t * 2.0).min(1.0) * ((secs_each - t) * 2.0).min(1.0);
            let v: f64 = notes
                .iter()
                .map(|&m| (2.0 * std::f64::consts::PI * 440.0 * 2f64.powf((m - 69.0) / 12.0) * t).sin())
                .sum();
            x.push((0.08 * env * v) as f32);
        }
    }
    x
}

fn write(path: &Path, samples: &[f32], title: &str, artist: &str, album: &str, codec: &str) {
    let wav = path.with_extension("tmp.wav");
    let spec =
        hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(&wav, spec).unwrap();
    for s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * 32_000.0) as i16).unwrap();
    }
    w.finalize().unwrap();
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&wav)
        .args(["-metadata", &format!("title={title}"), "-metadata", &format!("artist={artist}")])
        .args(["-metadata", &format!("album={album}"), "-c:a", codec])
        .args(if codec == "libmp3lame" { &["-b:a", "160k"][..] } else { &[][..] })
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::remove_file(wav).unwrap();
}

#[test]
fn analysis_drives_similarity_radio_rules_and_duplicates() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("waveline-sonic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let music = dir.join("music");
    std::fs::create_dir_all(&music).unwrap();

    let c_major: &[&[f64]] = &[&[60.0, 64.0, 67.0], &[65.0, 69.0, 72.0], &[67.0, 71.0, 74.0], &[60.0, 64.0, 67.0]];
    let a_minor: &[&[f64]] = &[&[57.0, 60.0, 64.0], &[62.0, 65.0, 69.0], &[64.0, 68.0, 71.0], &[57.0, 60.0, 64.0]];
    let fast = drums(172.0, 25.0, 0.5, 1);
    write(&music.join("fast.flac"), &fast, "Fast", "Drummer", "Fast album", "flac");
    // The same recording again as MP3, in another album with other tags.
    write(&music.join("fast_copy.mp3"), &fast, "Totally different title", "Someone else", "Compilation", "libmp3lame");
    write(&music.join("fast2.flac"), &drums(168.0, 25.0, 0.45, 2), "Fast two", "Other drummer", "Second", "flac");
    write(&music.join("mid.flac"), &drums(100.0, 25.0, 0.2, 3), "Mid", "Groove", "Third", "flac");
    write(&music.join("pad_c.flac"), &pad(c_major, 6.0), "Calm C", "Ambient", "Calm", "flac");
    write(&music.join("pad_am.flac"), &pad(a_minor, 6.0), "Calm Am", "Ambient two", "Calm two", "flac");

    let core = Core::open_with(
        dir.join("data"),
        Some(Backend::Null { format: AudioFormat { sample_rate: 44_100, channels: 2 }, realtime: false }),
    )
    .unwrap();
    let mut opts = ScanOptions::new(vec![music.clone()]);
    opts.min_duration_secs = 0.0;
    core.set_scan_options(&opts).unwrap();
    core.scan().unwrap();
    let id = |name: &str| core.with_library(|l| l.track_by_path(&music.join(name))).unwrap().unwrap().id;

    assert_eq!(core.analysis_coverage().unwrap(), (0, 6));
    let report = core.analyze_library(0).unwrap();
    assert_eq!(report.analyzed, 6, "{:?}", report.failed);
    assert_eq!(core.analysis_coverage().unwrap(), (6, 6));
    // Nothing left to do on a second run.
    assert_eq!(core.analyze_library(0).unwrap().analyzed, 0);

    let f = core.track_features(id("fast.flac")).unwrap().unwrap();
    assert!((f.bpm.unwrap() - 172.0).abs() < 1.5, "fast bpm {:?}", f.bpm);
    let m = core.track_features(id("mid.flac")).unwrap().unwrap();
    assert!((m.bpm.unwrap() - 100.0).abs() < 1.5, "mid bpm {:?}", m.bpm);
    assert_eq!(core.track_features(id("pad_c.flac")).unwrap().unwrap().bpm, None, "a pad has no beat");
    assert_eq!(core.track_features(id("pad_c.flac")).unwrap().unwrap().key_name, "C major");
    assert_eq!(core.track_features(id("pad_am.flac")).unwrap().unwrap().key_name, "A minor");
    let calm = core.track_features(id("pad_c.flac")).unwrap().unwrap();
    assert!(f.energy > calm.energy + 0.2, "energy fast {} vs calm {}", f.energy, calm.energy);

    // Similar: the other fast drum tracks come before the pads.
    let similar: Vec<String> = core.similar_tracks(id("fast.flac"), 5).unwrap().into_iter().map(|t| t.title).collect();
    let pos = |t: &str| similar.iter().position(|s| s == t).unwrap();
    assert!(pos("Fast two") < pos("Calm C") && pos("Totally different title") < pos("Calm Am"), "{similar:?}");

    // Duplicates by sound: the FLAC and the MP3 of the same recording, nothing else.
    let dupes = core.acoustic_duplicates().unwrap();
    let titles: Vec<Vec<String>> = dupes.iter().map(|g| g.iter().map(|t| t.title.clone()).collect()).collect();
    assert_eq!(titles.len(), 1, "{titles:?}");
    let mut g = titles[0].clone();
    g.sort();
    assert_eq!(g, vec!["Fast".to_string(), "Totally different title".to_string()]);

    // Rules.
    let titles_for = |rule: Rule| -> Vec<String> {
        let mut t: Vec<String> = core
            .with_library(|l| {
                l.evaluate_rules(&SmartRules {
                    match_all: true,
                    rules: vec![rule],
                    limit: None,
                    sort: Default::default(),
                    descending: false,
                    groups: vec![],
                })
            })
            .unwrap()
            .into_iter()
            .map(|t| t.title)
            .collect();
        t.sort();
        t
    };
    let fast_ones =
        titles_for(Rule { field: RuleField::Bpm, op: RuleOp::GreaterThan, value: 150.into(), value2: None });
    assert_eq!(fast_ones, ["Fast", "Fast two", "Totally different title"]);
    // Beatless pads have no BPM, so they don't match "BPM below 120" either.
    let slow = titles_for(Rule { field: RuleField::Bpm, op: RuleOp::LessThan, value: 120.into(), value2: None });
    assert_eq!(slow, ["Mid"]);
    let harmonic = titles_for(Rule {
        field: RuleField::Key,
        op: RuleOp::CompatibleWith,
        value: "8B".into(), // C major
        value2: None,
    });
    assert!(harmonic.contains(&"Calm C".to_string()) && harmonic.contains(&"Calm Am".to_string()), "{harmonic:?}");
    let energetic = titles_for(Rule {
        field: RuleField::Energy,
        op: RuleOp::GreaterThan,
        value: (calm.energy * 100.0 + 10.0).into(),
        value2: None,
    });
    assert!(energetic.contains(&"Fast".to_string()) && !energetic.contains(&"Calm C".to_string()), "{energetic:?}");

    // Radio: seed first, no repeats, no album twice in a row.
    let n = core.play_radio(id("fast.flac"), 6).unwrap();
    assert_eq!(n, 6);
    // The player applies a new queue on its own thread.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut q = core.player().queue();
    while q.len() < 6 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
        q = core.player().queue();
    }
    assert_eq!(q[0].title.as_deref(), Some("Fast"));
    let mut seen: Vec<&str> = q.iter().map(|i| i.path.to_str().unwrap()).collect();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 6);
    for w in q.windows(2) {
        assert!(w[0].album.is_none() || w[0].album != w[1].album);
    }

    // Deleting a track deletes its features (foreign key cascade).
    std::fs::remove_file(music.join("mid.flac")).unwrap();
    core.scan().unwrap();
    assert_eq!(core.analysis_coverage().unwrap(), (5, 5));
    let _ = std::fs::remove_dir_all(&dir);
}
