//! Smart playlists: user rules compiled to parameterised SQL, plus built-in listening mixes.

use rusqlite::types::Value as SqlValue;

use super::db::{Library, Track, TRACK_SELECT};
use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleField {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Composer,
    Genre,
    Path,
    Codec,
    Year,
    DurationSecs,
    Rating,
    Favourite,
    PlayCount,
    SkipCount,
    SampleRate,
    BitDepth,
    BitrateKbps,
    /// Unix time of the last play; use with in_last_days / not_in_last_days.
    LastPlayed,
    /// Unix time the track was added; use with in_last_days / not_in_last_days.
    Added,
    /// From sonic analysis; tracks not analysed yet never match.
    Bpm,
    /// Musical key: "A minor", "Am", "8A"… Use `is`, `is_not` or `compatible_with`.
    Key,
    /// 0–100, from sonic analysis.
    Energy,
    Work,
    Movement,
    Conductor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleOp {
    Is,
    IsNot,
    Contains,
    NotContains,
    StartsWith,
    GreaterThan,
    LessThan,
    Between,
    InLastDays,
    NotInLastDays,
    /// Key only: the key itself, its relative major/minor, or a fifth away (harmonic mixing).
    CompatibleWith,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Rule {
    pub field: RuleField,
    pub op: RuleOp,
    pub value: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value2: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SmartSort {
    #[default]
    Random,
    Title,
    Artist,
    Album,
    Year,
    Added,
    PlayCount,
    LastPlayed,
    Rating,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SmartRules {
    /// true = all rules must match, false = any.
    pub match_all: bool,
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub sort: SmartSort,
    #[serde(default)]
    pub descending: bool,
    /// Nested groups (e.g. all of: genre is Jazz, any of: rating > 7, favourite).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<SmartRules>,
}

const PLAYS: &str = "(SELECT count(*) FROM plays p WHERE p.track_id = t.id AND p.completed = 1)";
const SKIPS: &str = "(SELECT count(*) FROM plays p WHERE p.track_id = t.id AND p.skipped = 1)";
const LAST: &str = "(SELECT max(played_at) FROM plays p WHERE p.track_id = t.id)";

enum Kind {
    Text(&'static str),
    /// Many-to-many text: (table join SQL with `{op}` placeholder for the comparison).
    Related(&'static str),
    Number(&'static str),
    /// A number that is NULL until measured; unmeasured tracks never match.
    Measured(&'static str),
    Key,
    Time(&'static str),
}

fn kind(f: RuleField) -> Kind {
    use RuleField::*;
    match f {
        Title => Kind::Text("t.title"),
        Album => Kind::Text("al.title"),
        AlbumArtist => Kind::Text("al.album_artist"),
        Path => Kind::Text("t.path"),
        Codec => Kind::Text("t.codec"),
        Artist => Kind::Related(
            "EXISTS (SELECT 1 FROM track_artists ta JOIN artists a ON a.id = ta.artist_id WHERE ta.track_id = t.id AND ta.role IN (0, 1) AND a.name {op})",
        ),
        Composer => Kind::Related(
            "EXISTS (SELECT 1 FROM track_artists ta JOIN artists a ON a.id = ta.artist_id WHERE ta.track_id = t.id AND ta.role = 2 AND a.name {op})",
        ),
        Genre => Kind::Related(
            "EXISTS (SELECT 1 FROM track_genres tg JOIN genres g ON g.id = tg.genre_id WHERE tg.track_id = t.id AND g.name {op})",
        ),
        Year => Kind::Number("t.year"),
        DurationSecs => Kind::Number("t.duration"),
        Rating => Kind::Number("coalesce(t.rating, 0)"),
        Favourite => Kind::Number("t.favourite"),
        PlayCount => Kind::Number(PLAYS),
        SkipCount => Kind::Number(SKIPS),
        SampleRate => Kind::Number("t.sample_rate"),
        BitDepth => Kind::Number("t.bit_depth"),
        BitrateKbps => Kind::Number("t.bitrate"),
        LastPlayed => Kind::Time(LAST),
        Added => Kind::Time("t.added_at"),
        Bpm => Kind::Measured("(SELECT f.bpm FROM track_features f WHERE f.track_id = t.id)"),
        Energy => Kind::Measured("(SELECT f.energy * 100 FROM track_features f WHERE f.track_id = t.id)"),
        Key => Kind::Key,
        Work => Kind::Text("t.work"),
        Movement => Kind::Text("t.movement"),
        Conductor => Kind::Text("t.conductor"),
    }
}

fn as_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn as_num(v: &serde_json::Value) -> Result<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64().ok_or_else(|| Error::Other("bad number".into())),
        serde_json::Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        serde_json::Value::String(s) => s.trim().parse().map_err(|_| Error::Other(format!("not a number: {s}"))),
        _ => Err(Error::Other("expected a number".into())),
    }
}

fn like_pattern(prefix: bool, s: &str) -> String {
    let e = super::db::like_escape(s);
    if prefix {
        format!("{e}%")
    } else {
        format!("%{e}%")
    }
}

fn compile_rule(r: &Rule, args: &mut Vec<SqlValue>, now: i64) -> Result<String> {
    let bad = || Error::Other(format!("operator {:?} does not apply to {:?}", r.op, r.field));
    Ok(match kind(r.field) {
        Kind::Text(col) => {
            let v = as_text(&r.value);
            match r.op {
                RuleOp::Is => {
                    args.push(v.into());
                    format!("{col} = ? COLLATE NOCASE")
                }
                RuleOp::IsNot => {
                    args.push(v.into());
                    format!("coalesce({col}, '') <> ? COLLATE NOCASE")
                }
                RuleOp::Contains | RuleOp::StartsWith => {
                    args.push(like_pattern(r.op == RuleOp::StartsWith, &v).into());
                    format!("{col} LIKE ? ESCAPE '\\'")
                }
                RuleOp::NotContains => {
                    args.push(like_pattern(false, &v).into());
                    format!("coalesce({col}, '') NOT LIKE ? ESCAPE '\\'")
                }
                _ => return Err(bad()),
            }
        }
        Kind::Related(tpl) => {
            let v = as_text(&r.value);
            let (cmp, negate, val) = match r.op {
                RuleOp::Is => ("= ? COLLATE NOCASE", false, v),
                RuleOp::IsNot => ("= ? COLLATE NOCASE", true, v),
                RuleOp::Contains => ("LIKE ? ESCAPE '\\'", false, like_pattern(false, &v)),
                RuleOp::StartsWith => ("LIKE ? ESCAPE '\\'", false, like_pattern(true, &v)),
                RuleOp::NotContains => ("LIKE ? ESCAPE '\\'", true, like_pattern(false, &v)),
                _ => return Err(bad()),
            };
            args.push(val.into());
            let e = tpl.replace("{op}", cmp);
            if negate {
                format!("NOT {e}")
            } else {
                e
            }
        }
        Kind::Number(col) => {
            let v = as_num(&r.value)?;
            match r.op {
                RuleOp::Is => {
                    args.push(v.into());
                    format!("{col} = ?")
                }
                RuleOp::IsNot => {
                    args.push(v.into());
                    format!("coalesce({col}, -1e18) <> ?")
                }
                RuleOp::GreaterThan => {
                    args.push(v.into());
                    format!("{col} > ?")
                }
                RuleOp::LessThan => {
                    args.push(v.into());
                    format!("coalesce({col}, 0) < ?")
                }
                RuleOp::Between => {
                    let v2 = as_num(r.value2.as_ref().ok_or_else(|| Error::Other("between needs value2".into()))?)?;
                    args.push(v.min(v2).into());
                    args.push(v.max(v2).into());
                    format!("{col} BETWEEN ? AND ?")
                }
                _ => return Err(bad()),
            }
        }
        Kind::Measured(col) => {
            let v = as_num(&r.value)?;
            let cmp = match r.op {
                RuleOp::Is => "= ?".to_string(),
                RuleOp::IsNot => "<> ?".to_string(),
                RuleOp::GreaterThan => "> ?".to_string(),
                RuleOp::LessThan => "< ?".to_string(),
                RuleOp::Between => {
                    let v2 = as_num(r.value2.as_ref().ok_or_else(|| Error::Other("between needs value2".into()))?)?;
                    args.push(v.min(v2).into());
                    args.push(v.max(v2).into());
                    return Ok(format!("{col} BETWEEN ? AND ?"));
                }
                _ => return Err(bad()),
            };
            args.push(v.into());
            // NULL (not analysed) compares as NULL, which is never true.
            format!("{col} {cmp}")
        }
        Kind::Key => {
            const COL: &str = "(SELECT f.musical_key FROM track_features f WHERE f.track_id = t.id)";
            let key = crate::sonic::parse_key(&as_text(&r.value))
                .ok_or_else(|| Error::Other(format!("not a key: {}", as_text(&r.value))))?;
            match r.op {
                RuleOp::Is => {
                    args.push((key as i64).into());
                    format!("{COL} = ?")
                }
                RuleOp::IsNot => {
                    args.push((key as i64).into());
                    format!("{COL} <> ?")
                }
                RuleOp::CompatibleWith => {
                    let keys = crate::sonic::compatible_keys(key);
                    for k in keys {
                        args.push((k as i64).into());
                    }
                    format!("{COL} IN (?, ?, ?, ?)")
                }
                _ => return Err(bad()),
            }
        }
        Kind::Time(col) => {
            let days = as_num(&r.value)?;
            let cutoff = now - (days * 86_400.0) as i64;
            args.push(cutoff.into());
            match r.op {
                RuleOp::InLastDays => format!("{col} >= ?"),
                RuleOp::NotInLastDays => format!("({col} IS NULL OR {col} < ?)"),
                _ => return Err(bad()),
            }
        }
    })
}

fn compile_group(g: &SmartRules, args: &mut Vec<SqlValue>, now: i64) -> Result<String> {
    let mut parts = Vec::new();
    for r in &g.rules {
        parts.push(compile_rule(r, args, now)?);
    }
    for sub in &g.groups {
        parts.push(format!("({})", compile_group(sub, args, now)?));
    }
    if parts.is_empty() {
        return Ok("1".into());
    }
    Ok(parts.join(if g.match_all { " AND " } else { " OR " }))
}

impl Library {
    pub fn evaluate_rules(&self, rules: &SmartRules) -> Result<Vec<Track>> {
        let now =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let mut args: Vec<SqlValue> = Vec::new();
        let filter = compile_group(rules, &mut args, now)?;
        let dir = if rules.descending { "DESC" } else { "ASC" };
        let order = match rules.sort {
            SmartSort::Random => "random()".to_string(),
            SmartSort::Title => format!("lower(t.title) {dir}"),
            SmartSort::Artist => format!("(SELECT min(a.sort_name) FROM track_artists ta JOIN artists a ON a.id = ta.artist_id WHERE ta.track_id = t.id AND ta.role = 0) {dir}"),
            SmartSort::Album => format!("al.sort_title {dir}, coalesce(t.disc_no, 1), t.track_no"),
            SmartSort::Year => format!("t.year {dir}"),
            SmartSort::Added => format!("t.added_at {dir}"),
            SmartSort::PlayCount => format!("{PLAYS} {dir}"),
            SmartSort::LastPlayed => format!("{LAST} {dir}"),
            SmartSort::Rating => format!("coalesce(t.rating, 0) {dir}"),
        };
        let limit = rules.limit.map(|l| format!(" LIMIT {l}")).unwrap_or_default();
        let sql = format!("{TRACK_SELECT} WHERE {filter} ORDER BY {order}{limit}");
        self.track_query(&sql, rusqlite::params_from_iter(args))
    }

    /// Most-played tracks over the last `days` days.
    pub fn mix_heavy_rotation(&self, days: u32, limit: u32) -> Result<Vec<Track>> {
        let cutoff = now_secs() - days as i64 * 86_400;
        self.track_query(
            &format!(
                "{TRACK_SELECT} JOIN (SELECT track_id, count(*) n FROM plays WHERE completed = 1 AND played_at >= ?1 GROUP BY track_id) r
                 ON r.track_id = t.id ORDER BY r.n DESC LIMIT ?2"
            ),
            rusqlite::params![cutoff, limit],
        )
    }

    /// Loved tracks you haven't heard lately: many plays, none in the last `days` days.
    pub fn mix_forgotten_favourites(&self, days: u32, limit: u32) -> Result<Vec<Track>> {
        let cutoff = now_secs() - days as i64 * 86_400;
        self.track_query(
            &format!(
                "{TRACK_SELECT} WHERE ({PLAYS} >= 5 OR t.favourite = 1 OR coalesce(t.rating, 0) >= 8)
                 AND coalesce({LAST}, 0) < ?1 ORDER BY {PLAYS} DESC, random() LIMIT ?2"
            ),
            rusqlite::params![cutoff, limit],
        )
    }

    pub fn mix_never_played(&self, limit: u32) -> Result<Vec<Track>> {
        self.track_query(
            &format!("{TRACK_SELECT} WHERE NOT EXISTS (SELECT 1 FROM plays p WHERE p.track_id = t.id) ORDER BY random() LIMIT ?1"),
            [limit],
        )
    }

    pub fn mix_recently_added(&self, limit: u32) -> Result<Vec<Track>> {
        self.track_query(&format!("{TRACK_SELECT} ORDER BY t.added_at DESC, t.path LIMIT ?1"), [limit])
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
