//! Stored sonic analysis (see [`crate::sonic`]) and what it's used for: similar tracks, radio,
//! and duplicates found by sound rather than tags.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use rusqlite::{params, OptionalExtension};

use super::db::Library;
use crate::error::Result;
use crate::sonic::{self, SonicFeatures, VECTOR_LEN};

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS track_features (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    analyzed_at INTEGER NOT NULL,
    bpm REAL, bpm_confidence REAL,
    musical_key INTEGER, key_confidence REAL,
    energy REAL, brightness REAL, dynamics REAL, onset_rate REAL,
    vector BLOB NOT NULL,
    fingerprint BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS track_features_bpm ON track_features(bpm);
"#;

/// What the UI shows for a track ("128 BPM · A minor (8A) · energy 72%").
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TrackFeatures {
    /// None when the track has no steady beat.
    pub bpm: Option<f32>,
    pub bpm_confidence: f32,
    pub key: u8,
    pub key_name: String,
    pub camelot: String,
    pub key_confidence: f32,
    pub energy: f32,
    pub brightness_hz: f32,
    pub dynamics_db: f32,
    pub onset_rate: f32,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// One analysed track as the similarity code sees it.
struct Point {
    id: i64,
    album: Option<i64>,
    artist: Option<i64>,
    v: [f32; VECTOR_LEN],
}

/// Per-dimension weights: tempo and energy count most, timbre details least.
fn weights() -> [f32; VECTOR_LEN] {
    let mut w = [0.5f32; VECTOR_LEN];
    w[0] = 2.0; // tempo (log2 BPM)
    w[1] = 2.0; // energy
    w[2] = 1.0; // brightness
    w[3] = 0.5; // dynamics
    w[4] = 1.0; // onset rate
    w[5] = 0.5; // major/minor
    w
}

/// All analysed tracks, standardised (z-scores) so every dimension is comparable.
pub struct SimilarityIndex {
    points: Vec<Point>,
    by_id: HashMap<i64, usize>,
    w: [f32; VECTOR_LEN],
}

impl SimilarityIndex {
    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn contains(&self, id: i64) -> bool {
        self.by_id.contains_key(&id)
    }

    fn dist(&self, a: &[f32; VECTOR_LEN], b: &[f32; VECTOR_LEN]) -> f32 {
        a.iter().zip(b).zip(&self.w).map(|((x, y), w)| w * (x - y) * (x - y)).sum::<f32>().sqrt()
    }

    /// The `n` closest tracks to `id`, closest first (never `id` itself).
    pub fn nearest(&self, id: i64, n: usize) -> Vec<(i64, f32)> {
        let Some(&i) = self.by_id.get(&id) else { return Vec::new() };
        let seed = &self.points[i].v;
        let mut all: Vec<(i64, f32)> =
            self.points.iter().filter(|p| p.id != id).map(|p| (p.id, self.dist(seed, &p.v))).collect();
        all.sort_by(|a, b| a.1.total_cmp(&b.1));
        all.truncate(n);
        all
    }

    /// A radio queue starting at `seed`: each next track is close to the previous one and to the
    /// seed (so it drifts but doesn't wander off), never repeats, never plays the same album twice
    /// in a row, and keeps the same artist at least four tracks apart when there's a choice.
    /// `variety` (0–1) picks among the closest few instead of always the closest.
    pub fn radio(&self, seed: i64, count: usize, variety: f32, rng_seed: u64) -> Vec<i64> {
        let Some(&si) = self.by_id.get(&seed) else { return Vec::new() };
        let mut rng = rng_seed | 1;
        let mut next_rand = move || {
            // xorshift64*
            rng ^= rng >> 12;
            rng ^= rng << 25;
            rng ^= rng >> 27;
            (rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut out = vec![seed];
        let mut used: HashSet<i64> = HashSet::from([seed]);
        let mut recent_artists: VecDeque<Option<i64>> = VecDeque::from([self.points[si].artist]);
        let mut prev = si;
        let pool = 1 + (variety.clamp(0.0, 1.0) * 7.0).round() as usize;
        while out.len() < count {
            let p = &self.points[prev];
            let s = &self.points[si];
            let mut cands: Vec<(usize, f32, bool)> = self
                .points
                .iter()
                .enumerate()
                .filter(|(_, c)| !used.contains(&c.id))
                .filter(|(_, c)| c.album.is_none() || c.album != p.album)
                .map(|(i, c)| {
                    let d = 0.65 * self.dist(&p.v, &c.v) + 0.35 * self.dist(&s.v, &c.v);
                    let repeat_artist = c.artist.is_some() && recent_artists.contains(&c.artist);
                    (i, d, repeat_artist)
                })
                .collect();
            if cands.is_empty() {
                break;
            }
            // Fresh artists first, then by distance.
            cands.sort_by(|a, b| a.2.cmp(&b.2).then(a.1.total_cmp(&b.1)));
            let k = pool.min(cands.len());
            let pick = cands[(next_rand() * k as f64) as usize % k].0;
            let c = &self.points[pick];
            out.push(c.id);
            used.insert(c.id);
            recent_artists.push_back(c.artist);
            if recent_artists.len() > 4 {
                recent_artists.pop_front();
            }
            prev = pick;
        }
        out
    }
}

impl Library {
    /// Tracks never analysed, or analysed by an older version of the analysis.
    pub fn features_candidates(&self) -> Result<Vec<(i64, PathBuf)>> {
        let mut stmt = self.connection().prepare(
            "SELECT t.id, t.path FROM tracks t LEFT JOIN track_features f ON f.track_id = t.id
             WHERE f.track_id IS NULL OR f.version < ?1 ORDER BY t.album_id, t.disc_no, t.track_no",
        )?;
        let rows = stmt.query_map([sonic::VERSION], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_features(&self, track_id: i64, f: &SonicFeatures) -> Result<()> {
        self.connection().execute(
            "INSERT OR REPLACE INTO track_features
             (track_id, version, analyzed_at, bpm, bpm_confidence, musical_key, key_confidence,
              energy, brightness, dynamics, onset_rate, vector, fingerprint)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                track_id,
                sonic::VERSION,
                now(),
                (f.bpm > 0.0).then_some(f.bpm),
                f.bpm_confidence,
                f.key,
                f.key_confidence,
                f.energy,
                f.brightness_hz,
                f.dynamics_db,
                f.onset_rate,
                sonic::f32s_to_bytes(&f.vector),
                sonic::u32s_to_bytes(&f.fingerprint),
            ],
        )?;
        Ok(())
    }

    pub fn track_features(&self, track_id: i64) -> Result<Option<TrackFeatures>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT bpm, bpm_confidence, musical_key, key_confidence, energy, brightness, dynamics, onset_rate
                 FROM track_features WHERE track_id = ?1",
                [track_id],
                |r| {
                    let key: u8 = r.get(2)?;
                    Ok(TrackFeatures {
                        bpm: r.get(0)?,
                        bpm_confidence: r.get(1)?,
                        key,
                        key_name: sonic::key_name(key),
                        camelot: sonic::camelot(key),
                        key_confidence: r.get(3)?,
                        energy: r.get(4)?,
                        brightness_hz: r.get(5)?,
                        dynamics_db: r.get(6)?,
                        onset_rate: r.get(7)?,
                    })
                },
            )
            .optional()?)
    }

    /// (analysed, total) tracks.
    pub fn features_coverage(&self) -> Result<(u32, u32)> {
        Ok(self.connection().query_row(
            "SELECT (SELECT count(*) FROM track_features WHERE version = ?1), (SELECT count(*) FROM tracks)",
            [sonic::VERSION],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    pub fn similarity_index(&self) -> Result<SimilarityIndex> {
        let mut stmt = self.connection().prepare(
            "SELECT f.track_id, t.album_id,
                    (SELECT ta.artist_id FROM track_artists ta WHERE ta.track_id = t.id AND ta.role = 0
                     ORDER BY ta.position LIMIT 1),
                    f.vector
             FROM track_features f JOIN tracks t ON t.id = f.track_id WHERE f.version = ?1",
        )?;
        let rows = stmt.query_map([sonic::VERSION], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Vec<u8>>(3)?))
        })?;
        let mut points = Vec::new();
        for row in rows {
            let (id, album, artist, blob) = row?;
            let v = sonic::bytes_to_f32s(&blob);
            if v.len() != VECTOR_LEN || v.iter().any(|x| !x.is_finite()) {
                continue;
            }
            points.push(Point { id, album, artist, v: std::array::from_fn(|i| v[i]) });
        }
        // Standardise each dimension across the library.
        let n = points.len().max(1) as f32;
        for d in 0..VECTOR_LEN {
            let mean = points.iter().map(|p| p.v[d]).sum::<f32>() / n;
            let var = points.iter().map(|p| (p.v[d] - mean).powi(2)).sum::<f32>() / n;
            let sd = var.sqrt().max(1e-6);
            for p in &mut points {
                p.v[d] = (p.v[d] - mean) / sd;
            }
        }
        let by_id = points.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        Ok(SimilarityIndex { points, by_id, w: weights() })
    }

    /// Groups of tracks that are the same recording (by fingerprint), whatever their tags, format
    /// or bitrate. Compares only tracks whose lengths are within 3 s of each other.
    pub fn acoustic_duplicates(&self) -> Result<Vec<Vec<i64>>> {
        let mut stmt = self.connection().prepare(
            "SELECT f.track_id, t.duration, f.fingerprint FROM track_features f JOIN tracks t ON t.id = f.track_id
             WHERE f.version = ?1 ORDER BY t.duration",
        )?;
        let rows: Vec<(i64, f64, Vec<u32>)> = stmt
            .query_map([sonic::VERSION], |r| {
                Ok((r.get(0)?, r.get(1)?, sonic::bytes_to_u32s(&r.get::<_, Vec<u8>>(2)?)))
            })?
            .collect::<rusqlite::Result<_>>()?;
        // Union-find over matching pairs.
        let mut parent: Vec<usize> = (0..rows.len()).collect();
        fn find(p: &mut [usize], i: usize) -> usize {
            let mut r = i;
            while p[r] != r {
                p[r] = p[p[r]];
                r = p[r];
            }
            r
        }
        for i in 0..rows.len() {
            for j in i + 1..rows.len() {
                if rows[j].1 - rows[i].1 > 3.0 {
                    break;
                }
                if sonic::fingerprint_distance(&rows[i].2, &rows[j].2) < 0.2 {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    parent[a] = b;
                }
            }
        }
        let mut groups: HashMap<usize, Vec<i64>> = HashMap::new();
        for (i, row) in rows.iter().enumerate() {
            let r = find(&mut parent, i);
            groups.entry(r).or_default().push(row.0);
        }
        let mut out: Vec<Vec<i64>> = groups.into_values().filter(|g| g.len() > 1).collect();
        out.iter_mut().for_each(|g| g.sort());
        out.sort();
        Ok(out)
    }
}
