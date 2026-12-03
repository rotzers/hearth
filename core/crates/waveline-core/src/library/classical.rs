//! Classical music: browsing by work rather than by track. A work is identified by its title
//! and the album it's on, so two recordings of the same symphony stay separate performances.

use rusqlite::params;

use super::db::{row_to_track, Library, Track, TRACK_SELECT};
use crate::error::Result;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Work {
    pub title: String,
    pub composer: Option<String>,
    pub album_id: Option<i64>,
    pub album: Option<String>,
    /// Conductor if tagged, otherwise the album artist (usually the orchestra or soloist).
    pub performer: Option<String>,
    pub year: Option<i32>,
    pub movements: u32,
    pub duration_secs: f64,
    /// For artwork.
    pub first_track_id: i64,
}

impl Library {
    /// Every work in the library, optionally only one composer's, sorted by composer then work.
    pub fn works(&self, composer: Option<&str>) -> Result<Vec<Work>> {
        let sql = "
            SELECT g.work, g.album_id, al.title, coalesce(g.conductor, al.album_artist), g.year, g.n, g.dur, g.first_id,
                   (SELECT a.name FROM track_artists ta JOIN artists a ON a.id = ta.artist_id
                     WHERE ta.track_id = g.first_id AND ta.role = 2 ORDER BY ta.position LIMIT 1) AS composer
            FROM (SELECT t.work, t.album_id, max(t.conductor) AS conductor, min(t.year) AS year, count(*) AS n,
                         sum(t.duration) AS dur, min(t.id) AS first_id
                  FROM tracks t WHERE t.work IS NOT NULL AND t.work <> ''
                  GROUP BY t.work, t.album_id) g
            LEFT JOIN albums al ON al.id = g.album_id
            WHERE ?1 IS NULL OR EXISTS (
                SELECT 1 FROM tracks t2 JOIN track_artists ta ON ta.track_id = t2.id AND ta.role = 2
                JOIN artists a ON a.id = ta.artist_id
                WHERE t2.work = g.work AND t2.album_id IS g.album_id AND a.name = ?1 COLLATE NOCASE)
            ORDER BY composer IS NULL, lower(composer), lower(g.work), g.year";
        let mut stmt = self.connection().prepare(sql)?;
        let rows = stmt.query_map(params![composer], |r| {
            Ok(Work {
                title: r.get(0)?,
                album_id: r.get(1)?,
                album: r.get(2)?,
                performer: r.get::<_, Option<String>>(3)?.filter(|s| !s.is_empty()),
                year: r.get(4)?,
                movements: r.get(5)?,
                duration_secs: r.get(6)?,
                first_track_id: r.get(7)?,
                composer: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The movements of one recording of a work, in order.
    pub fn work_tracks(&self, work: &str, album_id: Option<i64>) -> Result<Vec<Track>> {
        let mut stmt = self.connection().prepare(&format!(
            "{TRACK_SELECT} WHERE t.work = ?1 AND t.album_id IS ?2
             ORDER BY t.movement_no IS NULL, t.movement_no, coalesce(t.disc_no, 1), t.track_no, t.path"
        ))?;
        let rows = stmt.query_map(params![work, album_id], row_to_track)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
