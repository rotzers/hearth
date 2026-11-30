//! Decoding two halves of one continuous signal back to back must reproduce the signal.

mod common;

use common::*;
use waveline_core::decode::{decode_all, Decoder};

#[test]
fn halves_join_without_gap_or_offset() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not found; skipping");
        return;
    }
    let (_, reference44) = decode_all(reference_wav()).unwrap();
    let (_, reference48) = decode_all(reference_wav_48k()).unwrap();
    let mut failures = Vec::new();

    for (ext, codec) in formats() {
        let (a, b) = split_pair(ext, &codec);
        let (fa, mut pa) = decode_all(&a).unwrap();
        let (fb, pb) = decode_all(&b).unwrap();
        let (rate, reference) = if ext == "opus" { (48_000u32, &reference48) } else { (RATE, &reference44) };
        let split = SPLIT * rate as u64 / RATE as u64;
        let total = TOTAL * rate as u64 / RATE as u64;
        let signal_rms = rms(reference);
        assert_eq!(fa.sample_rate, rate, "{ext}: rate");
        assert_eq!(fa.channels, 2, "{ext}: channels");
        assert_eq!(fb.channels, 2);
        let len_a = pa.len() as u64 / 2;
        let len_b = pb.len() as u64 / 2;
        pa.extend_from_slice(&pb);

        // Error in the second half after the join, relative to the signal level. A gap or an
        // offset of even one frame at the join shifts the phase and makes this large.
        let start = (split as usize + 2048) * 2;
        let end = (total as usize - 2048) * 2;
        let err = rms_diff(&pa[start..end.min(pa.len())], &reference[start..end]) / signal_rms;
        let lossless = ["wav", "flac", "aiff", "alac.m4a"].contains(&ext);
        let tolerance = if lossless { 1e-6 } else { 0.06 };
        println!("{ext:9} part1={len_a} part2={len_b} total={} relative_error={err:.6}", len_a + len_b);
        if len_a.abs_diff(split) > 1 || len_b.abs_diff(total - split) > 1 || (lossless && len_a != split) {
            failures.push(format!("{ext}: lengths {len_a}+{len_b}"));
        }
        if err > tolerance {
            failures.push(format!("{ext}: relative error {err:.4} > {tolerance}"));
        }
    }
    assert!(failures.is_empty(), "gapless failures: {failures:#?}");
}

#[test]
fn seek_is_sample_accurate_for_lossless() {
    if !have_ffmpeg() {
        return;
    }
    let (_, reference) = decode_all(reference_wav()).unwrap();
    for (ext, codec) in formats().into_iter().filter(|(e, _)| ["wav", "flac", "alac.m4a", "aiff"].contains(e)) {
        let path = full(ext, &codec);
        let mut dec = Decoder::open(&path).unwrap();
        assert_eq!(dec.info().total_frames, Some(TOTAL), "{ext}: total frames");
        for target in [0.5f64, 1.2345, 3.0] {
            dec.seek(target).unwrap();
            let mut buf = vec![0f32; 2048];
            let n = dec.read(&mut buf).unwrap();
            assert_eq!(n, 2048);
            let frame = (target * RATE as f64).round() as usize;
            let expected = &reference[frame * 2..frame * 2 + 2048];
            let err = rms_diff(&buf, expected);
            assert!(err < 1e-6, "{ext}: seek to {target}s off (err {err})");
        }
    }
}
