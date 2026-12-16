import 'dart:async';
import 'dart:io' show Platform;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:home_widget/home_widget.dart';

import 'controller.dart';

/// Keeps the home-screen widgets (Android AppWidget, iOS WidgetKit) in step with playback.
///
/// Widgets can't call into the app, so everything they show is copied into shared storage:
/// `title`, `artist`, `playing`, `line` (current synced lyric, may be empty) and `art` (path to
/// a small PNG). Buttons on the widgets talk to the engine directly (media-button intents on
/// Android, an AudioPlaybackIntent on iOS), so this only has to publish state.
class WidgetPublisher {
  WidgetPublisher(this._c);

  static const appGroup = 'group.io.github.rotzers.hearth';
  static const androidProvider = 'io.github.rotzers.hearth.NowPlayingWidget';
  static const iosKind = 'NowPlayingWidget';

  static bool get supported => !kIsWeb && (Platform.isAndroid || Platform.isIOS);

  final PlayerController _c;
  String _published = '';
  int? _artFor;
  Timer? _debounce;

  Future<void> start() async {
    if (!supported) return;
    if (Platform.isIOS) await HomeWidget.setAppGroupId(appGroup);
    _c.addListener(_changed);
    _changed();
  }

  void dispose() {
    _c.removeListener(_changed);
    _debounce?.cancel();
  }

  void _changed() {
    // Coalesce bursts (track change fires several notifications in a row).
    _debounce?.cancel();
    _debounce = Timer(const Duration(milliseconds: 150), _publish);
  }

  Future<void> _publish() async {
    final cur = _c.current;
    final title = cur?.title ?? '';
    final artist = cur?.artist ?? '';
    final playing = _c.isPlaying;
    final line = _c.lyricLineText ?? '';
    final trackId = cur?.trackId;
    final key = '$title\u0000$artist\u0000$playing\u0000$line\u0000$trackId\u0000${_c.artwork?.length}';
    if (key == _published) return;
    _published = key;
    try {
      await HomeWidget.saveWidgetData<String>('title', title);
      await HomeWidget.saveWidgetData<String>('artist', artist);
      await HomeWidget.saveWidgetData<bool>('playing', playing);
      await HomeWidget.saveWidgetData<String>('line', line);
      if (trackId != _artFor || _c.artwork == null) {
        _artFor = trackId;
        final png = await _thumbnail(_c.artwork);
        if (png == null) {
          await HomeWidget.saveWidgetData<String>('art', null);
        } else {
          await HomeWidget.saveFile('art', png, extension: 'png');
        }
      }
      await HomeWidget.updateWidget(qualifiedAndroidName: androidProvider, iOSName: iosKind);
    } catch (e) {
      debugPrint('widget update failed: $e');
    }
  }

  /// Covers can be several MB; widgets get a 256 px PNG (RemoteViews and WidgetKit both have
  /// tight memory limits).
  static Future<Uint8List?> _thumbnail(Uint8List? bytes) async {
    if (bytes == null || bytes.isEmpty) return null;
    try {
      final codec = await ui.instantiateImageCodec(bytes, targetWidth: 256);
      final frame = await codec.getNextFrame();
      final data = await frame.image.toByteData(format: ui.ImageByteFormat.png);
      frame.image.dispose();
      return data?.buffer.asUint8List();
    } catch (_) {
      return null;
    }
  }
}
