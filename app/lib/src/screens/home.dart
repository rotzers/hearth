import 'package:flutter/material.dart';

import '../app.dart';
import '../layout_prefs.dart';
import '../widgets/common.dart';
import 'library.dart';
import 'playlists.dart';
import 'search.dart';
import 'settings.dart';

/// Adaptive shell: bottom navigation on phones, a side rail on tablets and desktop.
class HomeScreen extends StatefulWidget {
  const HomeScreen({super.key});

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

class _HomeScreenState extends State<HomeScreen> {
  String _current = 'library';
  LayoutPrefs? _layout;

  // Redraw the bar/rail when tabs are rearranged in Settings → Layout.
  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final l = AppScope.of(context).layout;
    if (!identical(l, _layout)) {
      _layout?.removeListener(_relayout);
      _layout = l..addListener(_relayout);
    }
  }

  void _relayout() => setState(() {});

  @override
  void dispose() {
    _layout?.removeListener(_relayout);
    super.dispose();
  }

  static const _icons = {
    'library': (Icons.library_music_outlined, Icons.library_music),
    'search': (Icons.search, Icons.search),
    'playlists': (Icons.queue_music_outlined, Icons.queue_music),
    'settings': (Icons.settings_outlined, Icons.settings),
  };

  Widget _page(String id) => switch (id) {
        'library' => const LibraryScreen(),
        'search' => const SearchScreen(),
        'playlists' => const PlaylistsScreen(),
        _ => const SettingsScreen(),
      };

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.of(context);
    final layout = scope.layout;
    // Tabs in the user's order; Settings always last.
    final ids = [for (final t in layout.visibleHomeTabs) t.id, 'settings'];
    if (!ids.contains(_current)) _current = ids.first;
    final index = ids.indexOf(_current);
    final destinations = [
      for (final id in ids) (_icons[id]!.$1, _icons[id]!.$2, id == 'settings' ? 'Settings' : LayoutPrefs.labels[id]!),
    ];
    void select(int i) => setState(() => _current = ids[i]);
    final wide = MediaQuery.sizeOf(context).width >= 840;
    final c = scope.controller;
    final body = Column(children: [
      ValueListenableBuilder<String?>(
        valueListenable: c.scanMessage,
        builder: (context, msg, _) => msg == null
            ? const SizedBox.shrink()
            : MaterialBanner(content: Text(msg), actions: const [SizedBox.shrink()]),
      ),
      Expanded(child: _page(_current)),
      const MiniPlayer(),
    ]);
    if (wide) {
      return Scaffold(
        body: Row(children: [
          NavigationRail(
            selectedIndex: index,
            onDestinationSelected: select,
            labelType: NavigationRailLabelType.all,
            destinations: [
              for (final d in destinations)
                NavigationRailDestination(icon: Icon(d.$1), selectedIcon: Icon(d.$2), label: Text(d.$3)),
            ],
          ),
          const VerticalDivider(width: 1),
          Expanded(child: body),
        ]),
      );
    }
    return Scaffold(
      body: SafeArea(bottom: false, child: body),
      bottomNavigationBar: NavigationBar(
        selectedIndex: index,
        onDestinationSelected: select,
        destinations: [
          for (final d in destinations) NavigationDestination(icon: Icon(d.$1), selectedIcon: Icon(d.$2), label: d.$3),
        ],
      ),
    );
  }
}
