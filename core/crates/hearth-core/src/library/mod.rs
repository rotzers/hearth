//! The music library: scanning, tags, database, search, playlists and smart mixes.

pub mod backup;
pub mod classical;
pub mod db;
pub mod features;
pub mod m3u;
pub mod rules;
pub mod scan;
pub mod sync;
pub mod tags;

pub use classical::Work;
pub use db::{Album, AlbumSort, Artist, ArtistRole, FolderEntry, Genre, Library, Playlist, SearchResults, Track};
pub use features::{SimilarityIndex, TrackFeatures};
pub use rules::{Rule, RuleField, RuleOp, SmartRules, SmartSort};
pub use scan::{scan, ScanOptions, ScanProgress, ScanReport};
pub use tags::{SplitConfig, TagEdit, TagField, TrackTags};
