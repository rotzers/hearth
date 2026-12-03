# Home-screen widgets

| Platform | What you get | Setup |
| --- | --- | --- |
| Android | Resizable now-playing widget (home screen and lock screen on tablets): cover, title, artist, current lyric line, previous / play-pause / next. Follows wallpaper colours on Android 12+ | Automatic: `scripts/platform_setup.py` copies it in |
| iOS 17+ | Small, medium and lock-screen widgets with the same content; buttons work without opening the app | One-time Xcode step below |
| Desktop | Use the mini player / floating lyrics window instead | — |

## How it works

- The app writes `title`, `artist`, `playing`, `line` and `art` (path to a 256 px PNG) into
  shared storage whenever one of them changes (`app/lib/src/widget_publisher.dart`, using the
  `home_widget` package), then asks the system to redraw the widget.
- **Android buttons** send media-button key events to audio_service's receiver, the same thing a
  Bluetooth headset does. No Flutter code runs for a tap.
- **iOS buttons** run `TransportIntent`, an `AudioPlaybackIntent`. iOS runs it inside the app's
  process (starting the app in the background if needed). It finds the Rust function
  `waveline_widget_command` at run time and calls it. No bridging header or build flag is needed.

## iOS: add the widget extension (once)

`scripts/bootstrap_app.sh` has already copied the Swift files to `app/ios/NowPlayingWidget/`.

1. Open `app/ios/Runner.xcworkspace` in Xcode.
2. **File → New → Target… → Widget Extension.** Product name `NowPlayingWidget`. Untick
   "Include Live Activity" and "Include Configuration App Intent". Activate the scheme when
   asked.
3. Xcode creates a `NowPlayingWidget` group with template files. Delete the template `.swift`
   files (Move to Trash). Then drag `NowPlayingWidget.swift` and `TransportIntent.swift` from
   `app/ios/NowPlayingWidget/` into that group, with only the **NowPlayingWidget** target
   ticked.
4. Select `TransportIntent.swift`. In the File inspector, also tick the **Runner** target.
   The intent has to exist in the app for iOS to run it there.
5. Set the extension's deployment target to **iOS 17.0**.
6. For both the **Runner** and **NowPlayingWidget** targets, go to **Signing & Capabilities →
   + Capability → App Groups** and add `group.dev.waveline.waveline`. If you change the bundle
   ID, change the group ID too. It must also match `WidgetPublisher.appGroup` in Dart.
7. Build and run. Long-press the home screen → **+** → Waveline.

If the widget only says "Nothing playing", the App Group is usually missing from one of the two
targets.
