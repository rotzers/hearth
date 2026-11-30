# Implementation status

As of 30 November 2026. "Core" = implemented in Rust and covered by tests. "App" = Flutter UI
written but **not yet compiled or run** (the development sandbox could not install Flutter).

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
| Lock-screen controls on each platform | Android/iOS/macOS wired via audio_service; Windows SMTC and Linux MPRIS still to do |

## Features from the plan

| Feature | Core | App | Notes |
| --- | --- | --- | --- |
| Playback, queue, shuffle, repeat, resume after restart | Done | Done | Queue editing: play next, add, remove, reorder |
| Gapless | Done | — | |
| Crossfade 0–12 s, smart (skips album neighbours) | Done | Done | |
| Graphic EQ 5/10/15/31 band, parametric EQ, preamp, auto headroom | Done | Done | |
| EQ presets: 14 built-in, user presets, AutoEQ / Equalizer APO import | Done | Done | |
| Per-device / per-genre EQ auto-switching | Not started | — | Phase 2 |
| ReplayGain track/album/smart, on-device R128 scan | Done | Setting only | Scan is CLI-only so far |
| Look-ahead limiter, balance, mono, volume ramp | Done | Done | |
| Speed / pitch | Not started | — | Needs a permissive time-stretch library |
| Sleep timer: time (fade or finish track), N tracks, end of album | Done | Done | |
| Tag editor (single + batch, artwork, ReplayGain) | Done | Basic fields | |
| Multi-artist splitting with exceptions (AC/DC…) | Done | — | |
| Duplicates: find, keep best quality, merge history | Done | Done | Audio fingerprinting not started |
| Hidden folders, `.nomedia`, minimum duration | Done | Done | |
| Browse by folder, artist, album, genre; sort; ignore articles | Done | Done | |
| Full-text search as you type | Done | Done | |
| Smart playlists (rules, nested groups) and listening mixes | Done | Done | |
| M3U/M3U8 import/export, relative paths | Done | Done | |
| One-file backup, path remapping on restore | Done | Backup only | |
| Synced lyrics (LRC, enhanced word timing, sidecar, embedded) | Done | Done | LRCLIB fetch, editor UI, floating window not started |
| Dark / OLED / album-art colours / Material You | — | Done | |
| Android Auto browsing, CarPlay | — | Wired via audio_service | Needs device testing; CarPlay needs Apple entitlement |
| Media buttons, auto-pause on disconnect | Desktop: device-loss auto-pause in core | Mobile via audio_session | |
| Widgets, custom layouts, floating lyrics | Not started | Not started | Phase 3 |
| Device-to-device sync, LAN remote, sonic analysis, classical mode | Not started | — | Phase 4 |

## Next steps

1. Run `scripts/bootstrap_app.sh` on a development machine. Fix whatever the first `flutter run`
   reports. The Dart side has never been compiled.
2. Do the spike's device checks: 30 minutes of locked-screen playback with a phone call
   interruption on Android and iOS.
3. Add Windows SMTC and Linux MPRIS from Rust (the `souvlaki` crate, MIT) so desktop media keys
   and system controls work.
4. Apply for the CarPlay audio entitlement.
