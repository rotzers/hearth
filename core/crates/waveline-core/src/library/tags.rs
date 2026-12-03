//! Reading and writing tags (lofty), with multi-value artist splitting.

use std::collections::BTreeMap;
use std::path::Path;

use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::{Picture, PictureType};
use lofty::tag::{ItemKey, Tag, TagExt};

use crate::dsp::gain::{parse_gain_tag, ReplayGainInfo};
use crate::error::{Error, Result};

/// How multi-artist fields are split.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SplitConfig {
    /// Separators, matched case-insensitively. Words should include their spaces (" feat. ").
    pub separators: Vec<String>,
    /// Names never split, e.g. "AC/DC", "Simon & Garfunkel".
    pub exceptions: Vec<String>,
}

impl Default for SplitConfig {
    fn default() -> Self {
        Self {
            separators: [";", " / ", "/", " feat. ", " feat ", " ft. ", " featuring ", " & ", " x ", " vs. "]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            exceptions: [
                "AC/DC",
                "Simon & Garfunkel",
                "Earth, Wind & Fire",
                "Crosby, Stills, Nash & Young",
                "Hall & Oates",
                "Mumford & Sons",
                "Belle & Sebastian",
                "Sly & the Family Stone",
                "Florence + the Machine",
                "Iron & Wine",
                "Nick Cave & the Bad Seeds",
                "Tom Petty & the Heartbreakers",
                "Bob Marley & the Wailers",
                "Kool & the Gang",
                "Peaches & Herb",
                "Ashford & Simpson",
                "Brooks & Dunn",
                "Big & Rich",
                "Chase & Status",
                "Above & Beyond",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        }
    }
}

/// Split one or more raw tag values into distinct names, preserving first-seen order.
pub fn split_names<'a>(values: impl IntoIterator<Item = &'a str>, cfg: &SplitConfig) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        // Protect exceptions by swapping them for placeholders before splitting.
        let mut work = value.to_string();
        let mut protected = Vec::new();
        for (i, ex) in cfg.exceptions.iter().enumerate() {
            if let Some(pos) = find_ci(&work, ex) {
                let placeholder = format!("\u{1}{i}\u{1}");
                protected.push((placeholder.clone(), work[pos..pos + ex.len()].to_string()));
                work.replace_range(pos..pos + ex.len(), &placeholder);
            }
        }
        let mut parts = vec![work];
        for sep in &cfg.separators {
            parts = parts.into_iter().flat_map(|p| split_ci(&p, sep)).collect();
        }
        for p in parts {
            let mut name = p.trim().to_string();
            for (ph, orig) in &protected {
                name = name.replace(ph, orig);
            }
            if !name.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&name)) {
                out.push(name);
            }
        }
    }
    out
}

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let h = hay.to_lowercase();
    let n = needle.to_lowercase();
    // Only use the match when lowercasing kept byte offsets (ASCII-compatible text).
    if h.len() == hay.len() {
        h.find(&n)
    } else {
        hay.find(needle)
    }
}

fn split_ci(s: &str, sep: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(pos) = find_ci(rest, sep) {
        out.push(rest[..pos].to_string());
        rest = &rest[pos + sep.len()..];
    }
    out.push(rest.to_string());
    out
}

/// Everything the library stores about a file's tags and audio properties.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackTags {
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub album_artists: Vec<String>,
    pub genres: Vec<String>,
    pub composers: Vec<String>,
    pub conductor: Option<String>,
    pub work: Option<String>,
    pub movement: Option<String>,
    #[serde(default)]
    pub movement_no: Option<u32>,
    pub year: Option<i32>,
    pub track_number: Option<u32>,
    pub track_total: Option<u32>,
    pub disc_number: Option<u32>,
    pub disc_total: Option<u32>,
    pub comment: Option<String>,
    pub musicbrainz_id: Option<String>,
    pub replay_gain: ReplayGainInfo,
    pub has_lyrics: bool,
    pub has_artwork: bool,
    pub duration_secs: f64,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
    pub bitrate_kbps: Option<u32>,
    pub channels: Option<u8>,
    pub codec: String,
}

fn leading_number(s: &str) -> Option<u32> {
    let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Roman numerals I–XXXIX (movement numbers).
fn roman(s: &str) -> Option<u32> {
    let mut total = 0u32;
    let mut prev = 0u32;
    for c in s.chars().rev() {
        let v = match c.to_ascii_uppercase() {
            'I' => 1,
            'V' => 5,
            'X' => 10,
            _ => return None,
        };
        if v < prev {
            total = total.checked_sub(v)?;
        } else {
            total += v;
            prev = v;
        }
    }
    (1..40).contains(&total).then_some(total)
}

/// "I. Allegro", "3. Menuetto", "IV - Finale" → (number, name).
pub fn movement_number(s: &str) -> Option<(u32, String)> {
    let s = s.trim();
    let end = s.find(|c: char| !c.is_ascii_alphanumeric())?;
    let (head, rest) = s.split_at(end);
    let n = head.parse::<u32>().ok().filter(|n| (1..100).contains(n)).or_else(|| roman(head))?;
    let rest = rest.trim_start();
    let name = rest.strip_prefix('.').or_else(|| rest.strip_prefix('-')).or_else(|| rest.strip_prefix(':'))?;
    let name = name.trim();
    (!name.is_empty()).then(|| (n, name.to_string()))
}

/// Classical titles that name the work and the movement: "Symphony No. 5 in C minor, Op. 67:
/// I. Allegro con brio" → ("Symphony No. 5 in C minor, Op. 67", "Allegro con brio", 1). Needs
/// a numbered movement after the separator, so ordinary titles with a colon are left alone.
pub fn split_work_title(title: &str) -> Option<(String, String, u32)> {
    for sep in [": ", " - ", " – "] {
        if let Some(pos) = title.rfind(sep) {
            let (work, movement) = (title[..pos].trim(), &title[pos + sep.len()..]);
            if work.len() < 3 {
                continue;
            }
            if let Some((n, name)) = movement_number(movement) {
                return Some((work.to_string(), name, n));
            }
        }
    }
    None
}

fn number_total(s: &str) -> (Option<u32>, Option<u32>) {
    match s.split_once('/') {
        Some((a, b)) => (leading_number(a), leading_number(b)),
        None => (leading_number(s), None),
    }
}

fn year_from(s: &str) -> Option<i32> {
    let digits: String = s.trim().chars().take(4).collect();
    digits.parse().ok().filter(|y| (1000..3000).contains(y))
}

/// Read tags and properties. Files without tags still return audio properties.
pub fn read(path: &Path, split: &SplitConfig) -> Result<TrackTags> {
    let file = lofty::read_from_path(path)
        .map_err(|e| Error::Unsupported { path: path.to_path_buf(), reason: e.to_string() })?;
    let props = file.properties();
    let mut t = TrackTags {
        duration_secs: props.duration().as_secs_f64(),
        sample_rate: props.sample_rate(),
        bit_depth: props.bit_depth(),
        bitrate_kbps: props.audio_bitrate().or(props.overall_bitrate()),
        channels: props.channels(),
        codec: format!("{:?}", file.file_type()),
        ..Default::default()
    };
    // Merge all tags, primary first, so e.g. ID3v2 wins over APE but fills gaps from it.
    let mut tags: Vec<&Tag> = file.primary_tag().into_iter().collect();
    tags.extend(file.tags().iter().filter(|x| Some(x.tag_type()) != file.primary_tag().map(|p| p.tag_type())));

    let first = |key: ItemKey| -> Option<String> {
        tags.iter().find_map(|tag| tag.get_string(key).map(|s| s.trim().to_string())).filter(|s| !s.is_empty())
    };
    let all = |key: ItemKey| -> Vec<String> {
        for tag in &tags {
            let v: Vec<String> = tag.get_strings(key).map(|s| s.to_string()).collect();
            if !v.is_empty() {
                return v;
            }
        }
        Vec::new()
    };
    let names = |a: ItemKey, b: Option<ItemKey>| -> Vec<String> {
        let mut raw = all(a);
        if raw.is_empty() {
            if let Some(b) = b {
                raw = all(b);
            }
        }
        split_names(raw.iter().map(|s| s.as_str()), split)
    };

    t.title = first(ItemKey::TrackTitle);
    t.artists = names(ItemKey::TrackArtists, Some(ItemKey::TrackArtist));
    if t.artists.is_empty() {
        t.artists = names(ItemKey::TrackArtist, None);
    }
    t.album = first(ItemKey::AlbumTitle);
    t.album_artists = names(ItemKey::AlbumArtists, Some(ItemKey::AlbumArtist));
    if t.album_artists.is_empty() {
        t.album_artists = names(ItemKey::AlbumArtist, None);
    }
    let genre_split = SplitConfig {
        separators: vec![";".into(), "/".into(), ",".into(), "\0".into()],
        exceptions: vec!["R&B".into(), "Drum & Bass".into()],
    };
    t.genres = split_names(all(ItemKey::Genre).iter().map(|s| s.as_str()), &genre_split);
    t.composers = names(ItemKey::Composer, None);
    t.conductor = first(ItemKey::Conductor);
    t.work = first(ItemKey::Work);
    t.movement = first(ItemKey::Movement);
    t.movement_no = first(ItemKey::MovementNumber).and_then(|s| number_total(&s).0);
    // "I. Allegro" as the movement name: take the number from it, keep the name.
    if let Some((n, name)) = t.movement.as_deref().and_then(movement_number) {
        t.movement_no = t.movement_no.or(Some(n));
        t.movement = Some(name);
    }
    // No work tag: many classical rips put "Work: I. Movement" in the title.
    if t.work.is_none() {
        if let Some((work, movement, n)) = t.title.as_deref().and_then(split_work_title) {
            t.work = Some(work);
            t.movement = t.movement.take().or(Some(movement));
            t.movement_no = t.movement_no.or(Some(n));
        }
    }
    t.year = [ItemKey::Year, ItemKey::RecordingDate, ItemKey::ReleaseDate, ItemKey::OriginalReleaseDate]
        .into_iter()
        .find_map(|k| first(k).and_then(|s| year_from(&s)));
    if let Some(s) = first(ItemKey::TrackNumber) {
        let (n, total) = number_total(&s);
        t.track_number = n;
        t.track_total = total;
    }
    t.track_total = t.track_total.or_else(|| first(ItemKey::TrackTotal).and_then(|s| leading_number(&s)));
    if let Some(s) = first(ItemKey::DiscNumber) {
        let (n, total) = number_total(&s);
        t.disc_number = n;
        t.disc_total = total;
    }
    t.disc_total = t.disc_total.or_else(|| first(ItemKey::DiscTotal).and_then(|s| leading_number(&s)));
    t.comment = first(ItemKey::Comment);
    t.musicbrainz_id = first(ItemKey::MusicBrainzRecordingId);
    t.replay_gain = ReplayGainInfo {
        track_gain_db: first(ItemKey::ReplayGainTrackGain).and_then(|s| parse_gain_tag(&s)),
        track_peak: first(ItemKey::ReplayGainTrackPeak).and_then(|s| s.trim().parse().ok()),
        album_gain_db: first(ItemKey::ReplayGainAlbumGain).and_then(|s| parse_gain_tag(&s)),
        album_peak: first(ItemKey::ReplayGainAlbumPeak).and_then(|s| s.trim().parse().ok()),
    };
    t.has_lyrics = first(ItemKey::Lyrics).is_some() || first(ItemKey::UnsyncLyrics).is_some();
    t.has_artwork = tags.iter().any(|tag| !tag.pictures().is_empty());
    Ok(t)
}

/// Embedded front cover (or first picture): (mime type, bytes).
pub fn embedded_artwork(path: &Path) -> Option<(String, Vec<u8>)> {
    let file = lofty::read_from_path(path).ok()?;
    let pics: Vec<&Picture> = file.tags().iter().flat_map(|t| t.pictures()).collect();
    let pic = pics.iter().find(|p| p.pic_type() == PictureType::CoverFront).or_else(|| pics.first())?;
    let mime = pic.mime_type().map(|m| m.as_str().to_string()).unwrap_or_else(|| "image/jpeg".into());
    Some((mime, pic.data().to_vec()))
}

/// Embedded lyrics text (may be LRC-formatted).
pub fn embedded_lyrics(path: &Path) -> Option<String> {
    let file = lofty::read_from_path(path).ok()?;
    file.tags()
        .iter()
        .find_map(|t| t.get_string(ItemKey::Lyrics).or_else(|| t.get_string(ItemKey::UnsyncLyrics)))
        .map(|s| s.to_string())
}

/// Fields the tag editor can change. `None` in the map clears the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagField {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    TrackNumber,
    TrackTotal,
    DiscNumber,
    DiscTotal,
    Composer,
    Conductor,
    Comment,
    Lyrics,
    Work,
    Movement,
    ReplayGainTrackGain,
    ReplayGainTrackPeak,
    ReplayGainAlbumGain,
    ReplayGainAlbumPeak,
}

impl TagField {
    fn key(self) -> ItemKey {
        match self {
            TagField::Title => ItemKey::TrackTitle,
            TagField::Artist => ItemKey::TrackArtist,
            TagField::Album => ItemKey::AlbumTitle,
            TagField::AlbumArtist => ItemKey::AlbumArtist,
            TagField::Genre => ItemKey::Genre,
            TagField::Year => ItemKey::Year,
            TagField::TrackNumber => ItemKey::TrackNumber,
            TagField::TrackTotal => ItemKey::TrackTotal,
            TagField::DiscNumber => ItemKey::DiscNumber,
            TagField::DiscTotal => ItemKey::DiscTotal,
            TagField::Composer => ItemKey::Composer,
            TagField::Conductor => ItemKey::Conductor,
            TagField::Comment => ItemKey::Comment,
            TagField::Lyrics => ItemKey::Lyrics,
            TagField::Work => ItemKey::Work,
            TagField::Movement => ItemKey::Movement,
            TagField::ReplayGainTrackGain => ItemKey::ReplayGainTrackGain,
            TagField::ReplayGainTrackPeak => ItemKey::ReplayGainTrackPeak,
            TagField::ReplayGainAlbumGain => ItemKey::ReplayGainAlbumGain,
            TagField::ReplayGainAlbumPeak => ItemKey::ReplayGainAlbumPeak,
        }
    }
}

/// A set of tag changes for one or many files.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TagEdit {
    pub fields: BTreeMap<TagField, Option<String>>,
    /// Replace the front cover: (mime type, bytes). `Some((_, empty))` removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<(String, Vec<u8>)>,
}

impl TagEdit {
    pub fn set(mut self, f: TagField, v: impl Into<String>) -> Self {
        self.fields.insert(f, Some(v.into()));
        self
    }
    pub fn clear(mut self, f: TagField) -> Self {
        self.fields.insert(f, None);
        self
    }
}

/// Apply an edit to a file's primary tag (creating one if needed) and save it.
pub fn write(path: &Path, edit: &TagEdit) -> Result<()> {
    let mut file = lofty::read_from_path(path).map_err(|e| Error::Other(format!("{}: {e}", path.display())))?;
    let tag_type = file.primary_tag_type();
    if file.primary_tag().is_none() {
        file.insert_tag(Tag::new(tag_type));
    }
    let tag = file.primary_tag_mut().ok_or_else(|| Error::Other("no writable tag".into()))?;
    for (field, value) in &edit.fields {
        let mut key = field.key();
        if *field == TagField::Lyrics {
            // ID3v2 has no generic lyrics item: USLT is `UnsyncLyrics` in lofty, and it is where
            // other players store LRC text as well.
            tag.remove_key(ItemKey::Lyrics);
            tag.remove_key(ItemKey::UnsyncLyrics);
            if tag_type == lofty::tag::TagType::Id3v2 {
                key = ItemKey::UnsyncLyrics;
            }
        }
        tag.remove_key(key);
        if let Some(v) = value.as_ref().filter(|v| !v.is_empty()) {
            tag.insert_text(key, v.clone());
        }
    }
    if let Some((mime, data)) = &edit.cover {
        tag.remove_picture_type(PictureType::CoverFront);
        if !data.is_empty() {
            let mime = lofty::picture::MimeType::from_str(mime);
            let pic = Picture::unchecked(data.clone()).pic_type(PictureType::CoverFront).mime_type(mime).build();
            tag.push_picture(pic);
        }
    }
    tag.save_to_path(path, WriteOptions::default()).map_err(|e| Error::Other(format!("saving {}: {e}", path.display())))
}

#[cfg(test)]
mod tests {

    #[test]
    fn classical_titles_split_into_work_and_movement() {
        assert_eq!(
            split_work_title("Symphony No. 5 in C minor, Op. 67: I. Allegro con brio"),
            Some(("Symphony No. 5 in C minor, Op. 67".into(), "Allegro con brio".into(), 1))
        );
        assert_eq!(
            split_work_title("Cello Suite No. 1 in G major, BWV 1007 - IV. Sarabande"),
            Some(("Cello Suite No. 1 in G major, BWV 1007".into(), "Sarabande".into(), 4))
        );
        assert_eq!(split_work_title("Piano Sonata No. 14: 3. Presto agitato").unwrap().2, 3);
        // Ordinary titles stay whole.
        assert_eq!(split_work_title("Interlude: Rain"), None);
        assert_eq!(split_work_title("Mix - Live"), None);
        assert_eq!(split_work_title("Track 1"), None);
        assert_eq!(movement_number("XIV. Fuga"), Some((14, "Fuga".into())));
        assert_eq!(movement_number("Dixie: something"), None);
    }

    use super::*;

    #[test]
    fn splits_common_separators() {
        let cfg = SplitConfig::default();
        assert_eq!(split_names(["Daft Punk feat. Pharrell Williams"], &cfg), vec!["Daft Punk", "Pharrell Williams"]);
        assert_eq!(split_names(["A; B ;C"], &cfg), vec!["A", "B", "C"]);
        assert_eq!(split_names(["Jay-Z & Kanye West"], &cfg), vec!["Jay-Z", "Kanye West"]);
    }

    #[test]
    fn keeps_exceptions_whole() {
        let cfg = SplitConfig::default();
        assert_eq!(split_names(["AC/DC"], &cfg), vec!["AC/DC"]);
        assert_eq!(split_names(["Simon & Garfunkel feat. X"], &cfg), vec!["Simon & Garfunkel", "X"]);
        assert_eq!(split_names(["ac/dc"], &cfg), vec!["ac/dc"]);
    }

    #[test]
    fn dedupes_across_values() {
        let cfg = SplitConfig::default();
        assert_eq!(split_names(["A & B", "b", "C"], &cfg), vec!["A", "B", "C"]);
    }

    #[test]
    fn parses_numbers_and_years() {
        assert_eq!(number_total("3/12"), (Some(3), Some(12)));
        assert_eq!(number_total("07"), (Some(7), None));
        assert_eq!(year_from("1999-04-01"), Some(1999));
        assert_eq!(year_from("n/a"), None);
    }
}
