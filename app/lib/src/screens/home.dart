import 'package:flutter/material.dart';

import '../app.dart';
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
  int _index = 0;

  static const _destinations = [
    (Icons.library_music_outlined, Icons.library_music, 'Library'),
    (Icons.search, Icons.search, 'Search'),
    (Icons.queue_music_outlined, Icons.queue_music, 'Playlists'),
    (Icons.settings_outlined, Icons.settings, 'Settings'),
  ];

  Widget _page() => switch (_index) {
        0 => const LibraryScreen(),
        1 => const SearchScreen(),
        2 => const PlaylistsScreen(),
        _ => const SettingsScreen(),
      };

  @override
  Widget build(BuildContext context) {
    final wide = MediaQuery.sizeOf(context).width >= 840;
    final c = AppScope.of(context).controller;
    final body = Column(children: [
      ValueListenableBuilder<String?>(
        valueListenable: c.scanMessage,
        builder: (context, msg, _) => msg == null
            ? const SizedBox.shrink()
            : MaterialBanner(content: Text(msg), actions: const [SizedBox.shrink()]),
      ),
      Expanded(child: _page()),
      const MiniPlayer(),
    ]);
    if (wide) {
      return Scaffold(
        body: Row(children: [
          NavigationRail(
            selectedIndex: _index,
            onDestinationSelected: (i) => setState(() => _index = i),
            labelType: NavigationRailLabelType.all,
            destinations: [
              for (final d in _destinations)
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
        selectedIndex: _index,
        onDestinationSelected: (i) => setState(() => _index = i),
        destinations: [
          for (final d in _destinations) NavigationDestination(icon: Icon(d.$1), selectedIcon: Icon(d.$2), label: d.$3),
        ],
      ),
    );
  }
}
