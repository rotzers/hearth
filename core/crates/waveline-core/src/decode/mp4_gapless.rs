//! Gapless information for MP4/M4A files (AAC, ALAC).
//!
//! Symphonia's MP4 reader parses edit lists but does not apply them, and its AAC decoder
//! does no gapless trimming. This module reads the two common sources of truth:
//!
//! 1. The iTunes `iTunSMPB` tag (written by iTunes, Apple Music, qaac, fdkaac):
//!    `" 00000000 00000840 000001C0 0000000000A1B2C3 ..."` = delay, padding, valid frames.
//! 2. The `elst` edit list (written by ffmpeg and most other muxers): `media_time` is the
//!    encoder delay in media timescale units, `segment_duration` the valid length in
//!    movie timescale units.
//!
//! `iTunSMPB` wins when both exist because it is frame-exact.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Frames to drop at the start, and the number of valid frames after that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GaplessInfo {
    pub delay: u64,
    pub valid_frames: Option<u64>,
}

#[derive(Default, Debug)]
struct Found {
    smpb: Option<GaplessInfo>,
    movie_timescale: Option<u32>,
    /// Per audio track: (media timescale, media duration, elst media_time, elst segment_duration).
    media_timescale: Option<u32>,
    elst_media_time: Option<i64>,
    elst_segment_duration: Option<u64>,
    is_audio_track_seen: bool,
}

/// Read gapless info from an MP4 file. Returns `None` when the file has neither source.
pub fn read(path: &Path) -> Option<GaplessInfo> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut found = Found::default();
    walk(&mut file, 0, len, &mut found, 0).ok()?;

    if let Some(smpb) = found.smpb {
        return Some(smpb);
    }
    let media_time = found.elst_media_time?;
    if media_time < 0 {
        return None;
    }
    let delay = media_time as u64;
    let valid_frames = match (found.elst_segment_duration, found.movie_timescale, found.media_timescale) {
        (Some(seg), Some(mts), Some(ats)) if mts > 0 && seg > 0 => {
            Some(((seg as u128 * ats as u128 + mts as u128 / 2) / mts as u128) as u64)
        }
        _ => None,
    };
    if delay == 0 && valid_frames.is_none() {
        return None;
    }
    Some(GaplessInfo { delay, valid_frames })
}

/// Parse an `iTunSMPB` value string.
pub fn parse_itunsmpb(value: &str) -> Option<GaplessInfo> {
    let fields: Vec<&str> = value.split_whitespace().collect();
    if fields.len() < 4 {
        return None;
    }
    let delay = u64::from_str_radix(fields[1], 16).ok()?;
    let _padding = u64::from_str_radix(fields[2], 16).ok()?;
    let valid = u64::from_str_radix(fields[3], 16).ok()?;
    Some(GaplessInfo { delay, valid_frames: if valid > 0 { Some(valid) } else { None } })
}

const CONTAINERS: &[&[u8; 4]] = &[b"moov", b"trak", b"mdia", b"edts", b"udta", b"ilst", b"minf", b"stbl"];

fn read_u32(f: &mut File) -> std::io::Result<u32> {
    let mut b = [0u8; 4];
    f.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}

fn read_u64(f: &mut File) -> std::io::Result<u64> {
    let mut b = [0u8; 8];
    f.read_exact(&mut b)?;
    Ok(u64::from_be_bytes(b))
}

fn walk(f: &mut File, start: u64, end: u64, found: &mut Found, depth: u32) -> std::io::Result<()> {
    if depth > 12 {
        return Ok(());
    }
    let mut pos = start;
    while pos + 8 <= end {
        f.seek(SeekFrom::Start(pos))?;
        let size32 = read_u32(f)?;
        let mut kind = [0u8; 4];
        f.read_exact(&mut kind)?;
        let (size, header) = match size32 {
            1 => (read_u64(f)?, 16u64),
            0 => (end - pos, 8u64),
            s => (s as u64, 8u64),
        };
        if size < header || pos + size > end {
            break;
        }
        let body = pos + header;
        let body_end = pos + size;
        match &kind {
            b"trak" => {
                // Only the first audio track's media timescale/edit list matter. Track type is
                // known from `hdlr`, which comes after `edts`, so collect into a scratch value.
                let mut scratch = Found::default();
                walk(f, body, body_end, &mut scratch, depth + 1)?;
                if scratch.is_audio_track_seen && found.media_timescale.is_none() {
                    found.media_timescale = scratch.media_timescale;
                    found.elst_media_time = scratch.elst_media_time;
                    found.elst_segment_duration = scratch.elst_segment_duration;
                }
            }
            k if CONTAINERS.contains(&k) => walk(f, body, body_end, found, depth + 1)?,
            b"meta" => walk(f, body + 4, body_end, found, depth + 1)?, // full box: skip version/flags
            b"mvhd" => {
                f.seek(SeekFrom::Start(body))?;
                let version = read_u32(f)? >> 24;
                if version == 1 {
                    f.seek(SeekFrom::Current(16))?;
                } else {
                    f.seek(SeekFrom::Current(8))?;
                }
                found.movie_timescale = Some(read_u32(f)?);
            }
            b"mdhd" => {
                f.seek(SeekFrom::Start(body))?;
                let version = read_u32(f)? >> 24;
                if version == 1 {
                    f.seek(SeekFrom::Current(16))?;
                } else {
                    f.seek(SeekFrom::Current(8))?;
                }
                found.media_timescale = Some(read_u32(f)?);
            }
            b"hdlr" => {
                f.seek(SeekFrom::Start(body + 8))?;
                let mut handler = [0u8; 4];
                f.read_exact(&mut handler)?;
                if &handler == b"soun" {
                    found.is_audio_track_seen = true;
                }
            }
            b"elst" => {
                f.seek(SeekFrom::Start(body))?;
                let version = read_u32(f)? >> 24;
                let count = read_u32(f)?;
                // Skip empty edits (media_time == -1), take the first real one.
                for _ in 0..count.min(8) {
                    let (seg, media_time) = if version == 1 {
                        (read_u64(f)?, read_u64(f)? as i64)
                    } else {
                        (read_u32(f)? as u64, read_u32(f)? as i32 as i64)
                    };
                    let _rate = read_u32(f)?;
                    if media_time >= 0 {
                        found.elst_media_time = Some(media_time);
                        found.elst_segment_duration = Some(seg);
                        break;
                    }
                }
            }
            b"----" => {
                if let Some(v) = read_freeform(f, body, body_end)? {
                    if let Some(info) = parse_itunsmpb(&v) {
                        found.smpb = Some(info);
                    }
                }
            }
            _ => {}
        }
        pos = body_end;
    }
    Ok(())
}

/// Read an iTunes freeform atom (`mean`, `name`, `data`). Returns the data string when the
/// name is `iTunSMPB`.
fn read_freeform(f: &mut File, start: u64, end: u64) -> std::io::Result<Option<String>> {
    let mut pos = start;
    let mut name = None;
    let mut data = None;
    while pos + 8 <= end {
        f.seek(SeekFrom::Start(pos))?;
        let size = read_u32(f)? as u64;
        let mut kind = [0u8; 4];
        f.read_exact(&mut kind)?;
        if size < 8 || pos + size > end {
            break;
        }
        match &kind {
            b"name" if size >= 12 => {
                f.seek(SeekFrom::Current(4))?;
                let mut buf = vec![0u8; (size - 12) as usize];
                f.read_exact(&mut buf)?;
                name = Some(String::from_utf8_lossy(&buf).into_owned());
            }
            b"data" if (16..4096).contains(&size) => {
                f.seek(SeekFrom::Current(8))?;
                let mut buf = vec![0u8; (size - 16) as usize];
                f.read_exact(&mut buf)?;
                data = Some(String::from_utf8_lossy(&buf).into_owned());
            }
            _ => {}
        }
        pos += size;
    }
    Ok(match name.as_deref() {
        Some("iTunSMPB") => data,
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_itunsmpb() {
        let v = " 00000000 00000840 000001C0 00000000000AC440 00000000 00000000 00000000 00000000";
        let info = parse_itunsmpb(v).unwrap();
        assert_eq!(info.delay, 0x840);
        assert_eq!(info.valid_frames, Some(0xAC440));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_itunsmpb("hello").is_none());
    }
}
