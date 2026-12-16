import 'dart:io' show Platform;

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'controller.dart';

/// The two lines floating lyrics show: the one being sung and the one after it. Without synced
/// lyrics it falls back to title and artist, so the overlay never sits there empty.
(String, String) floatingLines(PlayerController c) {
  final l = c.lyrics;
  final i = c.lyricLine;
  if (l != null && l.synced && l.lines.isNotEmpty) {
    final line = i >= 0 ? l.lines[i].text.trim() : '♪';
    final next = i + 1 < l.lines.length ? l.lines[i + 1].text.trim() : '';
    return (line.isEmpty ? '♪' : line, next);
  }
  final cur = c.current;
  if (cur == null) return ('', '');
  return (cur.title, cur.artist ?? '');
}

/// Android: lyrics drawn over other apps by FloatingLyrics.kt. Desktop uses the mini lyrics
/// window instead (mini_lyrics.dart).
class FloatingLyricsService extends ChangeNotifier {
  FloatingLyricsService(this._c);

  static const _channel = MethodChannel('io.github.rotzers/floating_lyrics');
  static bool get supported => !kIsWeb && Platform.isAndroid;

  final PlayerController _c;
  bool enabled = false;
  bool locked = false;
  (String, String) _shown = ('', '');

  Future<void> start() async {
    if (!supported) return;
    _channel.setMethodCallHandler((call) async {
      // Long-press on the overlay closes it.
      if (call.method == 'closed') await _setEnabled(false, notifyNative: false);
    });
    final prefs = await SharedPreferences.getInstance();
    locked = prefs.getBool('floating_lyrics_locked') ?? false;
    if (prefs.getBool('floating_lyrics') ?? false) await setEnabled(true);
  }

  /// Returns false when the "Display over other apps" permission is missing; the settings page
  /// for it has been opened and the user can try again after granting it.
  Future<bool> setEnabled(bool on) async {
    if (!supported) return false;
    if (on && !(await _channel.invokeMethod<bool>('canDraw') ?? false)) {
      await _channel.invokeMethod('requestPermission');
      return false;
    }
    await _setEnabled(on);
    return true;
  }

  Future<void> _setEnabled(bool on, {bool notifyNative = true}) async {
    enabled = on;
    (await SharedPreferences.getInstance()).setBool('floating_lyrics', on);
    if (on) {
      await _channel.invokeMethod('setLocked', {'locked': locked});
      await _channel.invokeMethod('show');
      _shown = ('', '');
      _c.addListener(_push);
      _push();
    } else {
      _c.removeListener(_push);
      if (notifyNative) await _channel.invokeMethod('hide');
    }
    notifyListeners();
  }

  /// Locked: touches go through to the app underneath (drag and close stop working).
  Future<void> setLocked(bool value) async {
    locked = value;
    (await SharedPreferences.getInstance()).setBool('floating_lyrics_locked', value);
    if (supported) await _channel.invokeMethod('setLocked', {'locked': value});
    notifyListeners();
  }

  void _push() {
    final lines = floatingLines(_c);
    if (lines == _shown) return;
    _shown = lines;
    _channel.invokeMethod('update', {'line': lines.$1, 'next': lines.$2}).ignore();
  }
}
