//! Fake-lossless detection and integrity checks on generated files.

mod common;

use std::path::PathBuf;
use std::process::Command;

use common::{fixtures_dir, have_ffmpeg};
use waveline_core::analysis::{spectrum, verify, Bandwidth};

fn ff(args: &[&str]) {
    let out = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-y"]).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

fn make(name: &str, build: impl Fn(&str)) -> PathBuf {
    let p = fixtures_dir().join(name);
    if !p.exists() {
        build(p.to_str().unwrap());
    }
    p
}

#[test]
fn detects_lossy_transcodes_but_not_mellow_masters() {
    if !have_ffmpeg() {
        return;
    }
    let real =
        make("noise_real.flac", |p| ff(&["-f", "lavfi", "-i", "anoisesrc=c=pink:a=0.3:d=20:r=44100", "-ac", "2", p]));
    let mp3 = make("noise_128k.mp3", |p| ff(&["-i", real.to_str().unwrap(), "-c:a", "libmp3lame", "-b:a", "128k", p]));
    let fake = make("noise_fake.flac", |p| ff(&["-i", mp3.to_str().unwrap(), "-c:a", "flac", p]));
    let mellow = make("noise_mellow.flac", |p| {
        ff(&["-i", real.to_str().unwrap(), "-af", "lowpass=f=6000,lowpass=f=6000", "-c:a", "flac", p])
    });

    let r = spectrum(&real).unwrap();
    println!("real   {r:?}");
    assert_eq!(r.bandwidth, Bandwidth::FullBand);
    assert!(!r.suspect_transcode);

    let f = spectrum(&fake).unwrap();
    println!("fake   {f:?}");
    assert_eq!(f.bandwidth, Bandwidth::LossyCutoff);
    assert!(f.suspect_transcode);
    assert!((15_000.0..19_000.0).contains(&f.cutoff_hz), "cutoff {}", f.cutoff_hz);

    // The MP3 itself has the same cutoff, but lossy files aren't "suspect".
    let m = spectrum(&mp3).unwrap();
    assert_eq!(m.bandwidth, Bandwidth::LossyCutoff);
    assert!(!m.suspect_transcode);

    // A gentle analogue-style rolloff must not be mistaken for an encoder lowpass.
    let w = spectrum(&mellow).unwrap();
    println!("mellow {w:?}");
    assert_ne!(w.bandwidth, Bandwidth::LossyCutoff);
}

#[test]
fn verify_flags_corruption() {
    if !have_ffmpeg() {
        return;
    }
    let good = make("verify_good.flac", |p| ff(&["-f", "lavfi", "-i", "anoisesrc=c=white:a=0.2:d=6:r=44100", p]));
    let check = verify(&good);
    assert!(check.ok, "{check:?}");

    let bad = fixtures_dir().join("verify_bad.flac");
    let mut bytes = std::fs::read(&good).unwrap();
    let mid = bytes.len() / 2;
    for b in &mut bytes[mid..mid + 20_000] {
        *b = 0x5A;
    }
    std::fs::write(&bad, bytes).unwrap();
    let check = verify(&bad);
    println!("{check:?}");
    assert!(!check.ok, "corruption not detected: {check:?}");

    let missing = verify(&fixtures_dir().join("does-not-exist.flac"));
    assert!(!missing.ok && missing.error.is_some());
}
