import 'package:flutter/material.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// How Now Playing is arranged.
enum NowPlayingStyle {
  /// Large cover, controls below (or beside on wide screens).
  cover,

  /// Lyrics fill the space; a small cover sits next to the title.
  lyrics,

  /// Small cover and controls on top, the queue underneath.
  queue,
}

enum CoverShape { square, rounded, circle }

enum GridSize { compact, comfortable, large }

/// A reorderable section that can be hidden.
class Section {
  const Section(this.id, this.visible);
  final String id;
  final bool visible;

  Section withVisible(bool v) => Section(id, v);

  String encode() => '${visible ? '+' : '-'}$id';
  static Section decode(String s) => Section(s.substring(1), s.startsWith('+'));
}

/// User-arranged layout: what is where, and what is shown. Persisted in shared preferences.
class LayoutPrefs extends ChangeNotifier {
  static const homeIds = ['library', 'search', 'playlists'];
  static const libraryIds = ['mixes', 'albums', 'artists', 'genres', 'folders', 'works'];

  /// Classical works are opt-in ("classical mode"); everything else starts visible.
  static bool defaultVisible(String id) => id != 'works';

  static const labels = {
    'library': 'Library',
    'search': 'Search',
    'playlists': 'Playlists',
    'mixes': 'For you',
    'albums': 'Albums',
    'artists': 'Artists',
    'genres': 'Genres',
    'folders': 'Folders',
    'works': 'Works',
  };

  /// Bottom bar / side rail. Settings is always last and can't be hidden.
  List<Section> homeTabs = [for (final id in homeIds) Section(id, true)];
  List<Section> libraryTabs = [for (final id in libraryIds) Section(id, defaultVisible(id))];

  NowPlayingStyle nowPlaying = NowPlayingStyle.cover;
  CoverShape coverShape = CoverShape.rounded;

  /// Tint Now Playing's background with the cover's colours.
  bool tintedBackground = true;
  bool showShuffleRepeat = true;
  bool showOutputInfo = true;
  bool showUpNext = true;
  bool miniPlayerProgress = true;
  GridSize albumGrid = GridSize.comfortable;

  /// Whole-interface scale, on top of the system text size (0.85–1.3). Bigger is handy in a car
  /// mount or across the room.
  double scale = 1.0;

  List<Section> get visibleHomeTabs => homeTabs.where((t) => t.visible).toList();
  List<Section> get visibleLibraryTabs {
    final v = libraryTabs.where((t) => t.visible).toList();
    return v.isEmpty ? [libraryTabs.first.withVisible(true)] : v;
  }

  double get albumTileExtent => switch (albumGrid) {
        GridSize.compact => 140,
        GridSize.comfortable => 200,
        GridSize.large => 280,
      };

  double coverRadius(double size) => switch (coverShape) {
        CoverShape.square => 0,
        CoverShape.rounded => 16,
        CoverShape.circle => size / 2,
      };

  /// Keeps saved lists valid when sections are added or removed in a later version.
  static List<Section> _merge(List<String>? saved, List<String> ids) {
    final out = <Section>[];
    for (final s in saved ?? const <String>[]) {
      if (s.length < 2) continue;
      final sec = Section.decode(s);
      if (ids.contains(sec.id) && !out.any((o) => o.id == sec.id)) out.add(sec);
    }
    for (final id in ids) {
      if (!out.any((o) => o.id == id)) out.add(Section(id, defaultVisible(id)));
    }
    return out;
  }

  static T _enum<T extends Enum>(List<T> values, String? name, T fallback) =>
      values.where((v) => v.name == name).firstOrNull ?? fallback;

  Future<void> load() async {
    final p = await SharedPreferences.getInstance();
    homeTabs = _merge(p.getStringList('layout_home'), homeIds);
    libraryTabs = _merge(p.getStringList('layout_library'), libraryIds);
    nowPlaying = _enum(NowPlayingStyle.values, p.getString('layout_now_playing'), nowPlaying);
    coverShape = _enum(CoverShape.values, p.getString('layout_cover'), coverShape);
    albumGrid = _enum(GridSize.values, p.getString('layout_grid'), albumGrid);
    tintedBackground = p.getBool('layout_tint') ?? tintedBackground;
    showShuffleRepeat = p.getBool('layout_shuffle_repeat') ?? showShuffleRepeat;
    showOutputInfo = p.getBool('layout_output_info') ?? showOutputInfo;
    showUpNext = p.getBool('layout_up_next') ?? showUpNext;
    miniPlayerProgress = p.getBool('layout_mini_progress') ?? miniPlayerProgress;
    scale = (p.getDouble('layout_scale') ?? scale).clamp(0.85, 1.3);
  }

  Future<void> _save() async {
    final p = await SharedPreferences.getInstance();
    await p.setStringList('layout_home', [for (final s in homeTabs) s.encode()]);
    await p.setStringList('layout_library', [for (final s in libraryTabs) s.encode()]);
    await p.setString('layout_now_playing', nowPlaying.name);
    await p.setString('layout_cover', coverShape.name);
    await p.setString('layout_grid', albumGrid.name);
    await p.setBool('layout_tint', tintedBackground);
    await p.setBool('layout_shuffle_repeat', showShuffleRepeat);
    await p.setBool('layout_output_info', showOutputInfo);
    await p.setBool('layout_up_next', showUpNext);
    await p.setBool('layout_mini_progress', miniPlayerProgress);
    await p.setDouble('layout_scale', scale);
  }

  /// Classical mode: the Works tab, right after Albums.
  bool get classical => libraryTabs.any((t) => t.id == 'works' && t.visible);

  void setClassical(bool on) => update(() {
        final i = libraryTabs.indexWhere((t) => t.id == 'works');
        final works = libraryTabs.removeAt(i).withVisible(on);
        final albums = libraryTabs.indexWhere((t) => t.id == 'albums');
        libraryTabs.insert(on ? albums + 1 : libraryTabs.length, works);
      });

  /// Change anything, then save and redraw: `prefs.update(() => prefs.scale = 1.1)`.
  void update(VoidCallback change) {
    change();
    _save();
    notifyListeners();
  }

  void reorder(List<Section> list, int from, int to) => update(() {
        if (to > from) to -= 1;
        list.insert(to, list.removeAt(from));
      });

  void toggle(List<Section> list, String id, bool visible) => update(() {
        final i = list.indexWhere((s) => s.id == id);
        if (i >= 0) list[i] = list[i].withVisible(visible);
      });

  void reset() => update(() {
        homeTabs = [for (final id in homeIds) Section(id, true)];
        libraryTabs = [for (final id in libraryIds) Section(id, defaultVisible(id))];
        nowPlaying = NowPlayingStyle.cover;
        coverShape = CoverShape.rounded;
        tintedBackground = true;
        showShuffleRepeat = true;
        showOutputInfo = true;
        showUpNext = true;
        miniPlayerProgress = true;
        albumGrid = GridSize.comfortable;
        scale = 1.0;
      });
}
