# What you need to do, in order

Everything that can be built and tested without a phone, a Mac or a Windows PC has been: the
Rust core, the bridge crate, the remote web page. What's left needs your machines, your
accounts and your decisions. Work top to bottom; each part assumes the one before.

Legend: 🔴 required · 🟡 strongly recommended · ⚪ optional

---

## Part A: Get it running (first week)

### A1. 🔴 Choose the app's name and ID

1. The name is **Hearth**. No music app uses it, but other apps do (Hearth Display's family
   organiser, a home-maintenance tracker, a cookbook), so:
   - Check EUIPO and USPTO for registered "Hearth" marks in class 9 (software) before you build
     a following around it.
   - App store titles must be unique on Apple's store, so list it as **"Hearth Music"** (or
     "Hearth: Music Player"). The name on the home screen can still be just "Hearth".
   - Pick a GitHub repository name and, if you want one, a domain (`hearthmusic.app`, say).
2. ✅ The app ID is **`io.github.rotzers.hearth`** (Android application id, iOS/macOS bundle id;
   iOS App Group `group.io.github.rotzers.hearth`). It's already set in the code.
   **An app ID can never change after the first store release.** To change it before then:
   `python3 scripts/set_app_id.py com.something`.

### A2. 🔴 Put the code on GitHub

1. Create an empty **public** repository named `hearth` at https://github.com/new (no README,
   licence or .gitignore: the project has them). Public is required by F-Droid.
2. Push the existing history:
   ```sh
   git remote add origin https://github.com/rotzers/hearth.git
   git push -u origin main
   ```
3. Open the **Actions** tab. CI runs:
   - the core on Linux, Windows and macOS
   - the bridge crate
   - a licence audit
   - Android and iOS cross-compiles
   - **`flutter analyze` and a Linux build**: the first time the Dart code is compiled anywhere.
4. Expect the Flutter job to fail at first. Fix the errors, or paste the log into a chat with
   me. Most fixes will be small (a misnamed generated binding, a missing import).

### A3. 🔴 Set up a development machine

Needed everywhere:

| Tool | Version | Where |
| --- | --- | --- |
| Rust | 1.85 or newer | https://rustup.rs |
| Flutter | 3.50 or newer | https://docs.flutter.dev/get-started/install |
| Python | 3.8 or newer | for the setup scripts |
| ffmpeg | any recent | only to run the Rust tests |
| clang / LLVM | any recent | speed/pitch feature (libclang) |

Per platform you build for:

| Target | Needs |
| --- | --- |
| Android | Android Studio, plus the **NDK** from SDK Manager → SDK Tools (cargokit compiles Rust with it) |
| iOS, macOS | A Mac with Xcode, and CocoaPods |
| Windows | Visual Studio 2022 with "Desktop development with C++" |
| Linux | `sudo apt install libasound2-dev clang cmake ninja-build pkg-config libgtk-3-dev` |

### A4. 🔴 First build

```sh
./scripts/bootstrap_app.sh        # platform folders, cargokit, manifests, Dart↔Rust bindings
cd app
flutter run -d linux              # or windows / macos / an Android or iOS device id
```

- The first Rust build per platform takes several minutes; later builds are quick.
- **After changing anything in `app/rust/src/api/`**, regenerate the bindings:
  `flutter_rust_bridge_codegen generate`.
- flutter_rust_bridge is pinned to exactly 2.13.0 in three places: `app/rust/Cargo.toml`,
  `app/pubspec.yaml` and the codegen tool. Always upgrade all three together.

### A5. 🔴 iOS widget target (one time, in Xcode)

Follow `docs/WIDGETS.md`: add a Widget Extension target, drop in the two Swift files, and add
the App Group to both targets.

---

## Part B: Test on real hardware

Nothing below could be tested here. Tick each off on a real device.

### B1. 🔴 Phones (Android and iPhone)

- [ ] 30 minutes with the screen locked: no gaps, no stop. On Android, also with battery
      optimisation left at its default.
- [ ] Phone call while playing: music pauses, then resumes after the call. If you paused
      **before** the call, it must stay paused afterwards.
- [ ] Unplug wired headphones and turn off Bluetooth headphones: playback pauses.
- [ ] Reconnect the same headphones within 10 minutes: playback resumes. Reconnect after
      pressing play/pause in between: it must not resume.
- [ ] Lock screen and notification: artwork, title, buttons, seek bar. Turn on
      "Lyrics on car and lock-screen displays" and check the lyric line appears.
- [ ] Headset buttons: single press = play/pause; double = next (Android).
- [ ] Gapless: a live album or a continuous DJ mix, with no clicks between tracks.
- [ ] Home-screen widget: add it, use its buttons with the app closed, and check it follows
      track changes.
- [ ] Android floating lyrics: the permission prompt, dragging, double-tap to open, hold to
      close, and lock (touches pass through).
- [ ] A large library (5,000+ tracks): scan time, scrolling, search speed.
- [ ] Sound analysis on the phone: time per track, heat, battery. If it's too heavy, use
      1–2 threads; the bridge's `analyzeLibrary(threads:)` takes this.
- [ ] iOS: copy music in through the Files app (the app's documents folder).

### B2. 🔴 Cars

- [ ] Android Auto: test with the Desktop Head Unit (DHU) from the Android SDK. Builds not
      from Play need "Unknown sources" turned on in Android Auto's developer settings. Browse
      the library and play.
- [ ] CarPlay: only once Apple grants the entitlement (Part D4). Until then, test in Xcode's
      CarPlay simulator.

### B3. 🔴 Desktop

- [ ] Windows: the media overlay (volume keys show it), keyboard media keys, the lyric line in
      the overlay title, and unplug/replug headphones (pause, then resume).
- [ ] macOS: Now Playing in Control Center, media keys, sandbox prompts for music folders.
- [ ] Linux: MPRIS in your desktop's media widget. (PipeWire/PulseAudio move the stream to
      the speakers on unplug, so auto-pause can't trigger there. That's expected.)
- [ ] Mini lyrics window on each OS: frameless, always on top, and "back to full window"
      restores size and position.
- [ ] Default output device changes while playing (e.g. plugging in a USB DAC).

### B4. 🟡 Features to check with real data

- [ ] Remote control: turn it on, then open the address from a phone browser on the same
      Wi-Fi. Windows and macOS ask once whether to allow incoming connections; say yes for
      private networks only.
- [ ] Sync, two ways: a Syncthing folder between phone and PC, and Wi-Fi (Remote control on
      one, "Sync now" on the other). Check play counts, ratings and a playlist containing a
      song only one device has.
- [ ] Sound analysis on music you know: compare BPM and key with what you know or with DJ
      software. It was tuned on synthetic signals.
- [ ] Classical mode on a real classical collection (Layout → Classical mode).
- [ ] Restore a backup from your phone onto your PC, using the folder mapping in the dialog.
- [ ] Online lyrics (Settings → Lyrics) for a few well-known songs.

---

## Part C: Before the first public release

1. 🔴 **App icon and name.** The project still has Flutter's default icon. Make a 1024×1024
   icon and generate all sizes with `flutter_launcher_icons`.
2. 🔴 **Android signing key.** Create a release keystore, keep it out of git, and **back it
   up in two places**. If you lose it, you can never update the app on that channel.
3. 🔴 **Privacy policy.** Every store requires one, even when no data is collected. It
   should say:
   - The library and history stay on the device.
   - Optional online lyrics send artist, title, album and duration to LRCLIB.
   - Remote control and sync only talk to your own devices on your network.
   - There are no analytics, ads or accounts.

   Host it on GitHub Pages.
4. 🔴 **Third-party licences.** MPL-2.0 covers your code. Flutter's licence page lists the
   Dart packages, but **not the Rust crates**. Generate those notices (e.g. with
   `cargo about`) and add them to the licence page (`LicenseRegistry.addLicense`).
5. 🔴 **Version and tags.** Set `version:` in `app/pubspec.yaml`, and tag every release in
   git (`v0.1.0`). F-Droid builds from tags.
6. 🟡 **Release workflow.** A GitHub Actions job that builds the Android APKs (per CPU type),
   Linux (AppImage or tarball), Windows (zip/MSIX) and macOS (dmg) on every tag, and attaches
   them to the GitHub release. (Not written yet; I can write it.)
7. 🟡 **Store material.** Screenshots (phone, tablet, desktop), a short and a long
   description, and a feature graphic for Play. For F-Droid, put the descriptions in
   `fastlane/metadata/android/en-US/` in the repo.
8. 🟡 **Material migration.** Flutter 3.50 deprecated the built-in Material library. It still
   works; move to the separate package before Flutter removes it.
9. ⚪ Translations, an accessibility pass (TalkBack/VoiceOver), tablet layouts.

---

## Part D: Publishing (each channel is independent)

### D1. 🔴 GitHub Releases (Android APK, Windows, macOS, Linux)

- **Android:** Google now requires developer verification even for apps installed outside
  Play.
  - Register your app ID in the Android Developer Console (government ID, $25), so your APK
    installs normally.
  - Without it, users on certified phones must go through Google's "advanced flow", which
    includes a 24-hour wait.
  - Rollout: four countries since 30 September 2026, worldwide from January 2027.
- **Windows:** unsigned builds trigger SmartScreen warnings. The Microsoft Store (D5) avoids
  this for free.
- **macOS outside the App Store:** needs a Developer ID signature and notarization (Apple
  Developer account, D4). Otherwise Gatekeeper blocks the app.

### D2. 🔴 F-Droid

1. Requirements: public source, a FOSS licence (MPL-2.0 ✓), FOSS dependencies only (✓; no
   Firebase or Google Play Services anywhere), and a git tag per release.
2. Add `fastlane/metadata/android/en-US/` (descriptions, screenshots, changelogs) to the repo.
3. Open a merge request to `fdroiddata` on GitLab with a build recipe. Flutter apps have a
   template, and Rust is allowed through rustup.
4. 🟡 Make the build reproducible, so F-Droid can ship your own signed APK. That also keeps
   your verified developer identity (D1) on the F-Droid build.

### D3. 🟡 Google Play

1. Developer account: $25 once, plus government ID.
2. **Personal accounts must run a closed test with at least 12 testers for 14 consecutive
   days** before production. Organisation accounts are exempt but need a D-U-N-S number.
   Line up testers early.
3. Play Console forms:
   - data safety (no data collected)
   - content rating
   - the foreground service type ("media playback")
   - Android Auto declaration (car apps get an extra review)

### D4. 🟡 Apple (iOS App Store, Mac App Store, CarPlay)

1. Apple Developer Program: $99 per year.
2. **Request the CarPlay audio entitlement early**: developer.apple.com/contact/carplay.
   Approval takes weeks, and there's no status page.
3. App Store Connect:
   - privacy label "Data Not Collected"
   - export compliance: the app only uses standard HTTPS, so set
     `ITSAppUsesNonExemptEncryption` to `false`
4. The Mac App Store build uses the sandbox entitlements that `platform_setup.py` adds.

### D5. 🟡 Microsoft Store

Free for individual developers. Package as MSIX (e.g. the `msix` Flutter package); the Store
signs and hosts it.

### D6. ⚪ Linux stores

Flathub (best reach; needs a Flatpak manifest with offline Rust and Flutter builds), Snap,
AUR.

---

## Part E: Ongoing

- Update dependencies about monthly: `cargo update`, `flutter pub upgrade`. CI's licence
  audit catches any GPL dependency creeping in.
- Upgrade flutter_rust_bridge in all three places at once (A4).
- Keep signing keys and store passwords in a password manager, with an offline backup.
- Watch Google's developer verification and F-Droid's response; the rules were still
  changing in late 2026.
