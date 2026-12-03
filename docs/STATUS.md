# Implementation status

As of 3 December 2026 (Phases 1–4 written). "Core" = implemented in Rust and covered by tests. "App" = Flutter UI
written but **not yet compiled or run** (the development sandbox could not install Flutter).
The same goes for the Kotlin and Swift files in `app/native` (widgets, floating lyrics).

## Month-1 spike (go/no-go gate)

| Check | Result |
| --- | --- |
| Rust decode of FLAC, WAV, AIFF, ALAC, MP3, AAC, Vorbis, Opus | Done; all 8 formats tested |
| Gapless join, two halves of one signal | Exact frame counts for all 8 formats; bit-exact for lossless |
| Gapless with resampling (44.1 → 48 kHz) | Exact output length, join error < 1% |
| Sample-accurate seek (lossless) | Done |
| Output through cpal | Verified on Linux (ALSA); Windows/macOS/Android/iOS compile in CI only |
| Flutter ↔ Rust bridge on 5 platforms | Bridge crate compiles; app not yet built |
| Background playback, locked screen (Android/iOS) | **Not verified.** Needs a device |
| Lock-screen controls on each platform | Linux MPRIS verified end to end over D-Bus (automated test). Windows SMTC compiles, not run. Android/iOS/macOS wired via audio_service, not run |

## Features from the plan

| Feature | Core | App | Notes |
| --- | --- | --- | --- |
| Playback, queue, shuffle, repeat, resume after restart | Done | Done | Queue editing: play next, add, remove, reorder |
| Shuffle styles: random, smart (no same artist twice running), whole albums | Done | Done | |
| Audiobook/podcast bookmarks (resume long tracks where you left off) | Done | Automatic; threshold in Settings | |
| Gapless | Done | — | |
| Crossfade 0–12 s, smart (skips album neighbours) | Done | Done | |
| Graphic EQ 5/10/15/31 band, parametric EQ, preamp, auto headroom | Done | Done | |
| EQ presets: 14 built-in, user presets, AutoEQ / Equalizer APO import | Done | Done | |
| Per-device / per-album / per-genre EQ auto-switching | Done | Done | Device beats album beats genre |
| ReplayGain track/album/smart, on-device R128 scan | Done | Done | Scan writes tags; Library tools screen |
| Look-ahead limiter, balance, mono, volume ramp | Done | Done | |
| Speed 0.5–2× (pitch kept), pitch ±12 semitones | Done | Done | Signalsmith Stretch (MIT); stays gapless; build needs libclang |
| Sleep timer: time (fade or finish track), N tracks, end of album | Done | Done | |
| Tag editor (single + batch, artwork, ReplayGain) | Done | Basic fields | |
| Multi-artist splitting with exceptions (AC/DC…) | Done | Settings → Multiple artists (re-reads tags) | |
| Duplicates: find, keep best quality, merge history | Done | Done | Also by sound, below |
| Library health: missing art/tags/track numbers, mixed formats | Done | Done | |
| Fake-lossless detection (spectral cutoff) and damaged-file check | Done | Done | |
| Hidden folders, `.nomedia`, minimum duration | Done | Done | |
| Browse by folder, artist, album, genre; sort; ignore articles | Done | Done | |
| Full-text search as you type | Done | Done | |
| Smart playlists (rules, nested groups) and listening mixes | Done | Done | |
| M3U/M3U8 import/export, relative paths | Done | Done | |
| One-file backup, restore with path remapping | Done | Done | Restore applies on next start; the device gets a new sync identity |
| Synced lyrics (LRC, enhanced word timing, sidecar, embedded) | Done | Done | |
| Lyrics editor: tap-to-sync, shift all, save as .lrc or in tags | Done (tested for FLAC, MP3, M4A, Opus) | Done | |
| Floating lyrics | — | Android overlay (native); desktop mini lyrics window | |
| Online lyrics (LRCLIB, opt-in, cached) | Done | Done | |
| Lyric line on car/watch/lock-screen displays | Done (desktop, verified on MPRIS) | Done (mobile, audio_service) | |
| Dark / OLED / album-art colours / Material You | — | Done | |
| Custom layouts: tab order/visibility, Now Playing style (cover/lyrics/queue), cover shape, text size | — | Done | |
| Home-screen widgets | C entry points for iOS (tested) | Android done; iOS sources + Xcode guide (docs/WIDGETS.md) | |
| Lock-screen artwork | — | Done | Was missing before |
| Android Auto browsing, CarPlay | — | Wired via audio_service | Needs device testing; CarPlay needs Apple entitlement |
| Media buttons | Desktop: MPRIS/SMTC | Mobile: audio_service | |
| Auto-pause on disconnect, auto-resume on reconnect | Done: resumes only when the *same* device returns, within 10 min, unless you pressed play/pause | Mobile: audio_session (unplug, Bluetooth, calls) | Linux with PipeWire/PulseAudio moves the stream to the speakers instead of failing, so neither triggers there |
| Sonic analysis: tempo, key (+ Camelot), energy, timbre, fingerprint | Done (synthetic-signal tests) | Library tools | On-device; nothing uploaded |
| Radio from a song, "sounds like this" | Done | Done | |
| Smart rules: BPM, key, "mixes well with" key, energy, work, conductor | Done | Done | |
| Duplicates by sound (same recording, any tags/format) | Done (FLAC vs MP3 tested) | Done | |
| Classical mode: works per recording, movement order, work/movement from titles | Done | Works tab (opt-in) | |
| LAN remote: browser control with PIN | Done (HTTP + headless-browser tested) | Settings | Plain HTTP on the LAN |
| Device-to-device sync: plays, ratings, favourites, resume points, playlists | Done (merge rules, folder, file and LAN tested) | Settings → Sync between devices | No account or server; shared folder, Wi-Fi (remote PIN) or file |

## Next steps

1. Push to GitHub: the CI's "Flutter app" job runs `flutter analyze` and a Linux build, the
   first time the Dart side is compiled anywhere. Then run `scripts/bootstrap_app.sh` locally
   and fix whatever the first `flutter run` reports. See docs/GETTING_STARTED.md.
2. Do the spike's device checks: 30 minutes of locked-screen playback with a phone call
   interruption on Android and iOS.
3. Check Windows media controls (SMTC) on a real Windows machine: media overlay, keyboard media
   keys, lyric line.
4. Apply for the CarPlay audio entitlement.
5. Flutter 3.50 deprecated the built-in Material library in favour of a separate package; move
   the imports over before it is removed.
6. Check sonic analysis on real music: tempo and key were tuned on synthetic signals, which are
   cleaner than recordings (`waveline analyze *.flac` prints what it finds).
7. Try sync between two real devices with different file layouts; matching relies on tags, so
   badly tagged files only sync if they're tagged the same everywhere.
