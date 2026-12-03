//! Waveline core: decoding, DSP, the playback engine and the music library.
//!
//! The Flutter app talks to this crate through [`api`]; the CLI in `waveline-cli` uses the same
//! modules directly.

pub mod analysis;
pub mod api;
pub mod decode;
pub mod dsp;
pub mod engine;
pub mod error;
pub mod library;
pub mod lyrics;
pub mod lyrics_online;
pub mod media_controls;
#[cfg(feature = "remote")]
pub mod remote;
pub mod sonic;

pub use api::Core;
pub use error::{Error, Result};

/// Version of the core library.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
