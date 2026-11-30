import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Theme choice: system/light/dark/OLED black, and where colours come from.
enum AppThemeMode { system, light, dark, oled }

enum ColorSource { wallpaper, albumArt, fixed }

class ThemeController extends ChangeNotifier {
  AppThemeMode mode = AppThemeMode.system;
  ColorSource source = ColorSource.albumArt;
  Color seed = const Color(0xFF5B6CFF);

  ColorScheme? _artLight;
  ColorScheme? _artDark;
  Uint8List? _artBytes;

  Future<void> load() async {
    final p = await SharedPreferences.getInstance();
    mode = AppThemeMode.values[p.getInt('theme_mode') ?? 0];
    source = ColorSource.values[p.getInt('color_source') ?? 1];
    seed = Color(p.getInt('seed') ?? seed.toARGB32());
  }

  Future<void> _save() async {
    final p = await SharedPreferences.getInstance();
    await p.setInt('theme_mode', mode.index);
    await p.setInt('color_source', source.index);
    await p.setInt('seed', seed.toARGB32());
  }

  void setMode(AppThemeMode m) {
    mode = m;
    _save();
    notifyListeners();
  }

  void setSource(ColorSource s) {
    source = s;
    _save();
    notifyListeners();
  }

  void setSeed(Color c) {
    seed = c;
    _save();
    notifyListeners();
  }

  /// Derive colour schemes from the current album art.
  Future<void> updateArtwork(Uint8List? bytes) async {
    if (identical(bytes, _artBytes)) return;
    _artBytes = bytes;
    if (bytes == null) {
      _artLight = _artDark = null;
    } else {
      final img = MemoryImage(bytes);
      _artLight = await ColorScheme.fromImageProvider(provider: img, brightness: Brightness.light);
      _artDark = await ColorScheme.fromImageProvider(provider: img, brightness: Brightness.dark);
    }
    if (source == ColorSource.albumArt) notifyListeners();
  }

  ThemeMode get themeMode => switch (mode) {
        AppThemeMode.system => ThemeMode.system,
        AppThemeMode.light => ThemeMode.light,
        _ => ThemeMode.dark,
      };

  ThemeData light(ColorScheme? dynamicScheme) {
    final scheme = _pick(Brightness.light, dynamicScheme);
    return ThemeData(colorScheme: scheme, useMaterial3: true);
  }

  ThemeData dark(ColorScheme? dynamicScheme) {
    var scheme = _pick(Brightness.dark, dynamicScheme);
    if (mode == AppThemeMode.oled) {
      // True black surfaces turn OLED pixels off.
      scheme = scheme.copyWith(
        surface: Colors.black,
        surfaceContainerLowest: Colors.black,
        surfaceContainerLow: const Color(0xFF080808),
        surfaceContainer: const Color(0xFF0E0E0E),
        surfaceContainerHigh: const Color(0xFF151515),
        surfaceContainerHighest: const Color(0xFF1C1C1C),
      );
    }
    return ThemeData(
      colorScheme: scheme,
      useMaterial3: true,
      scaffoldBackgroundColor: mode == AppThemeMode.oled ? Colors.black : null,
    );
  }

  ColorScheme _pick(Brightness b, ColorScheme? dynamicScheme) {
    switch (source) {
      case ColorSource.albumArt:
        final art = b == Brightness.light ? _artLight : _artDark;
        if (art != null) return art;
        return dynamicScheme ?? ColorScheme.fromSeed(seedColor: seed, brightness: b);
      case ColorSource.wallpaper:
        return dynamicScheme ?? ColorScheme.fromSeed(seedColor: seed, brightness: b);
      case ColorSource.fixed:
        return ColorScheme.fromSeed(seedColor: seed, brightness: b);
    }
  }
}
