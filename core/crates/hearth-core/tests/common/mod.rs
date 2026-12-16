//! Test fixtures generated with ffmpeg. Tests that need them are skipped when ffmpeg is missing.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

pub const RATE: u32 = 44_100;
pub const SPLIT: u64 = 88_200; // 2.0 s
pub const TOTAL: u64 = 176_400; // 4.0 s

pub fn have_ffmpeg() -> bool {
    Command::new("ffmpeg").arg("-version").output().map(|o| o.status.success()).unwrap_or(false)
}

pub fn fixtures_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hearth-fixtures");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run ffmpeg writing to a temporary name, then rename into place, so parallel tests that need
/// the same fixture never see a half-written file.
fn ffmpeg(args: &[&str]) {
    let (out_path, rest) = args.split_last().expect("output path");
    let out = Path::new(out_path);
    if out.exists() {
        return;
    }
    let ext = out.extension().and_then(|e| e.to_str()).unwrap_or("bin");
    let tmp = out.with_extension(
        format!("tmp{}-{:?}.{ext}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""),
    );
    let mut full: Vec<&str> = rest.to_vec();
    let tmp_s = tmp.to_string_lossy().into_owned();
    full.push(&tmp_s);
    run_ffmpeg(&full);
    if let Err(e) = std::fs::rename(&tmp, out) {
        // Windows can't replace a file that's open: another test made this fixture first and is
        // reading it. Theirs is complete, so use it.
        let _ = std::fs::remove_file(&tmp);
        assert!(out.exists(), "could not create {}: {e}", out.display());
    }
}

fn run_ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-y"]).args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// The reference: a stereo sine, 997 Hz left and 1499 Hz right (non-integer periods make any
/// sample offset visible), 4 s at 44.1 kHz, 16-bit.
pub fn reference_wav() -> PathBuf {
    let path = fixtures_dir().join("reference.wav");
    if !path.exists() {
        ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=997:sample_rate=44100:duration=4",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1499:sample_rate=44100:duration=4",
            "-filter_complex",
            "[0:a][1:a]join=inputs=2:channel_layout=stereo,volume=4[a]",
            "-map",
            "[a]",
            "-c:a",
            "pcm_s16le",
            path.to_str().unwrap(),
        ]);
    }
    path
}

/// The reference resampled to 48 kHz (Opus always decodes at 48 kHz).
pub fn reference_wav_48k() -> PathBuf {
    let path = fixtures_dir().join("reference48k.wav");
    if !path.exists() {
        let src = reference_wav();
        ffmpeg(&["-i", src.to_str().unwrap(), "-ar", "48000", "-c:a", "pcm_f32le", path.to_str().unwrap()]);
    }
    path
}

/// Encoder settings per format: (extension, codec args).
pub fn formats() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("wav", vec!["-c:a", "pcm_s16le"]),
        ("flac", vec!["-c:a", "flac"]),
        ("aiff", vec!["-c:a", "pcm_s16be"]),
        ("alac.m4a", vec!["-c:a", "alac"]),
        ("mp3", vec!["-c:a", "libmp3lame", "-b:a", "256k"]),
        ("aac.m4a", vec!["-c:a", "aac", "-b:a", "256k"]),
        ("ogg", vec!["-c:a", "libvorbis", "-q:a", "8"]),
        ("opus", vec!["-c:a", "libopus", "-b:a", "192k"]),
    ]
}

/// Split the reference into two files at exactly `SPLIT` frames and encode both halves.
pub fn split_pair(ext: &str, codec: &[&str]) -> (PathBuf, PathBuf) {
    let dir = fixtures_dir();
    let a = dir.join(format!("part1.{ext}"));
    let b = dir.join(format!("part2.{ext}"));
    let reference = reference_wav();
    if !a.exists() || !b.exists() {
        for (path, filter) in [
            (&a, format!("atrim=end_sample={SPLIT}")),
            (&b, format!("atrim=start_sample={SPLIT},asetpts=PTS-STARTPTS")),
        ] {
            let mut args: Vec<&str> = vec!["-i", reference.to_str().unwrap(), "-af", &filter];
            args.extend_from_slice(codec);
            args.push(path.to_str().unwrap());
            ffmpeg(&args);
        }
    }
    (a, b)
}

/// Encode the full reference in a format (for seek tests).
pub fn full(ext: &str, codec: &[&str]) -> PathBuf {
    let path = fixtures_dir().join(format!("full.{ext}"));
    if !path.exists() {
        let reference = reference_wav();
        let mut args: Vec<&str> = vec!["-i", reference.to_str().unwrap()];
        args.extend_from_slice(codec);
        args.push(path.to_str().unwrap());
        ffmpeg(&args);
    }
    path
}

/// Root-mean-square of `a - b` over a range of interleaved samples.
pub fn rms_diff(a: &[f32], b: &[f32]) -> f64 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let s: f64 = a[..n].iter().zip(&b[..n]).map(|(x, y)| ((x - y) as f64).powi(2)).sum();
    (s / n as f64).sqrt()
}

pub fn rms(a: &[f32]) -> f64 {
    if a.is_empty() {
        return 0.0;
    }
    (a.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / a.len() as f64).sqrt()
}

/// A mono-in-stereo sine tone file of `secs` at 44.1 kHz.
pub fn tone(freq: u32, secs: f64, ext: &str) -> PathBuf {
    let path = fixtures_dir().join(format!("tone{freq}_{secs}.{ext}"));
    if !path.exists() {
        let src = format!("sine=frequency={freq}:sample_rate=44100:duration={secs}");
        let codec: &[&str] = match ext {
            "mp3" => &["-c:a", "libmp3lame", "-b:a", "192k"],
            "opus" => &["-c:a", "libopus", "-b:a", "128k"],
            _ => &["-c:a", "flac"],
        };
        let mut args: Vec<&str> = vec!["-f", "lavfi", "-i", &src, "-ac", "2", "-af", "volume=4"];
        args.extend_from_slice(codec);
        args.push(path.to_str().unwrap());
        ffmpeg(&args);
    }
    path
}
