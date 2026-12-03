# Waveline

A free, open-source music player for local files on Android, iOS, macOS, Windows and Linux.
Gapless by default, with a parametric/graphic EQ, ReplayGain, crossfade, smart playlists and a
real library database. Flutter UI, Rust audio and library core. Licensed MPL-2.0.

> **Status: early development.** The Rust core is implemented and tested. The Flutter app is
> written but has not been compiled yet. Start with [docs/GETTING_STARTED.md](docs/GETTING_STARTED.md);
> what's done and tested is in [docs/STATUS.md](docs/STATUS.md).

## Layout

| Path | What |
| --- | --- |
| `core/crates/waveline-core` | Rust core: decoding, gapless, DSP, playback engine, library, lyrics, app facade |
| `core/crates/waveline-cli` | `waveline` command-line tool for trying the core without the app |
| `app/rust` | flutter_rust_bridge crate: the API the Flutter app calls |
| `app/lib` | Flutter UI |
| `app/native` | Kotlin and Swift that `flutter create` doesn't generate: home-screen widgets, floating lyrics overlay |
| `scripts/set_app_id.py` | Replace the placeholder app ID with yours (run first) |
| `scripts/bootstrap_app.sh` | One-time Flutter setup: platform folders, cargokit, manifests, bindings |
| `scripts/platform_setup.py` | Patches Android/iOS/macOS project files (background audio, Android Auto, …) and copies in `app/native` |
| `docs/GETTING_STARTED.md` | Everything left to do: setup, device testing, release, publishing |
| `docs/STATUS.md` | What's done, what's tested, what's next |
| `docs/WIDGETS.md` | Widgets, including the one-time Xcode step for iOS |

## Core: build and test

Requirements: Rust 1.85+, and ffmpeg on `PATH` for the tests, which generate their own audio
fixtures. On Linux you also need the ALSA headers (`sudo apt install libasound2-dev`).
Speed/pitch (the default `time-stretch` feature) needs libclang (`sudo apt install clang`, or
LLVM on Windows/macOS); build with `--no-default-features --features output-cpal,opus` to skip
it. The MPRIS test needs `dbus-daemon` and `gdbus` and skips itself without them.

```sh
cd core
cargo test --workspace        # 100 tests: gapless per format, engine, library, sonic analysis, lyrics, sync, MPRIS, remote
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check licenses     # no GPL/AGPL dependencies (App Store compatibility)
```

## Try it from the terminal

```sh
cd core && cargo build --release
W=./target/release/waveline

$W play ~/Music/Album/*.flac --crossfade 0 --replaygain smart   # Enter=pause, n/p, +/-, q
$W play a.mp3 b.opus --eq "Bass boost" --sleep-minutes 30
$W play *.flac --eq-file "Sennheiser HD 650 ParametricEQ.txt"   # AutoEQ / Equalizer APO
$W render a.flac b.m4a --crossfade 3 --rate 48000 -o mix.wav    # offline, through the full engine
$W scan ~/Music --db lib.db --hide ~/Music/Audiobooks
$W search "daft lucky" --db lib.db
$W dupes --db lib.db
$W loudness album/*.flac --write                                # EBU R128 → ReplayGain tags
$W play podcast.opus --speed 1.5                                # pitch kept; --pitch -2 for key
$W play album/*.flac --lyrics-in-metadata                       # lyric line in MPRIS/SMTC title
$W check *.flac                                                 # fake-lossless + damaged files
$W analyze *.flac                                               # tempo, key (Camelot), energy
$W play *.flac --remote 0                                       # control from a phone browser (prints URL + PIN)
$W devices
```

## App: first run

Requirements: Flutter 3.50+, Rust, Python 3, and the usual platform toolchains (Android Studio
or the NDK for Android; Xcode for iOS/macOS; Visual Studio C++ for Windows;
`clang cmake ninja-build pkg-config libgtk-3-dev libasound2-dev` on Linux).

```sh
./scripts/bootstrap_app.sh     # once: platform folders, cargokit, manifests, Dart bindings
cd app && flutter run -d linux # or windows, macos, an Android or iOS device
```

After changing `app/rust/src/api/waveline.rs`, regenerate bindings with
`cd app && flutter_rust_bridge_codegen generate`.

## Design notes

- **One output stream, never reopened between tracks.** Tracks change inside the renderer, so
  gapless playback doesn't depend on the OS. Encoder delay/padding is trimmed for MP3 (LAME
  header), Vorbis, Opus (pre-skip), and AAC/ALAC in MP4 (`iTunSMPB` or edit list, parsed by
  Waveline because Symphonia doesn't apply them).
- **The audio callback never blocks.** It only reads a lock-free ring buffer and atomics; pause
  and resume are 10 ms ramps inside the callback.
- **Events are timed to what you hear.** Track-change events fire when the device actually
  reaches the new track, not when it is decoded 300 ms earlier. Play history is recorded from
  exact frame counts.
- **Files are the source of truth for tags.** The SQLite database is an index plus things files
  can't hold (plays, ratings, playlists, settings). Backups are a single SQLite snapshot with
  path remapping on restore.

See the project plan for the full feature list and roadmap.

## License

MPL-2.0. Dependencies are restricted to permissive licences (enforced in CI by cargo-deny), so
builds can ship on F-Droid, Google Play and the App Store.
