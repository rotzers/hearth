import 'package:flutter/material.dart';

import '../app.dart';
import '../layout_prefs.dart';

/// Settings → Layout: tab order and visibility, Now Playing arrangement, sizes.
class LayoutSettingsScreen extends StatelessWidget {
  const LayoutSettingsScreen({super.key});

  @override
  Widget build(BuildContext context) {
    final l = AppScope.of(context).layout;
    final t = Theme.of(context).textTheme;
    final primary = Theme.of(context).colorScheme.primary;
    Widget header(String s) => Padding(
          padding: const EdgeInsets.fromLTRB(16, 24, 16, 8),
          child: Text(s, style: t.titleSmall?.copyWith(color: primary)),
        );

    Widget sections(List<Section> list, {required int minVisible}) => ReorderableListView(
          shrinkWrap: true,
          physics: const NeverScrollableScrollPhysics(),
          buildDefaultDragHandles: false,
          onReorder: (from, to) => l.reorder(list, from, to),
          children: [
            for (final (i, s) in list.indexed)
              ListTile(
                key: ValueKey(s.id),
                leading: ReorderableDragStartListener(index: i, child: const Icon(Icons.drag_handle)),
                title: Text(LayoutPrefs.labels[s.id]!),
                trailing: Checkbox(
                  value: s.visible,
                  // Keep at least `minVisible` shown so the screen is never empty.
                  onChanged: !s.visible || list.where((x) => x.visible).length > minVisible
                      ? (v) => l.toggle(list, s.id, v ?? true)
                      : null,
                ),
              ),
          ],
        );

    return Scaffold(
      appBar: AppBar(
        title: const Text('Layout'),
        actions: [TextButton(onPressed: l.reset, child: const Text('Reset'))],
      ),
      body: ListenableBuilder(
        listenable: l,
        builder: (context, _) => ListView(children: [
          header('Navigation tabs'),
          const Padding(
            padding: EdgeInsets.symmetric(horizontal: 16),
            child: Text('Drag to reorder; untick to hide. Settings always stays at the end.'),
          ),
          sections(l.homeTabs, minVisible: 1),
          SwitchListTile(
            title: const Text('Classical mode'),
            subtitle: const Text('A Works tab that groups movements by composer and recording'),
            value: l.classical,
            onChanged: l.setClassical,
          ),
          header('Library tabs'),
          sections(l.libraryTabs, minVisible: 1),
          header('Now playing'),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: SegmentedButton<NowPlayingStyle>(
              segments: const [
                ButtonSegment(value: NowPlayingStyle.cover, icon: Icon(Icons.album), label: Text('Cover')),
                ButtonSegment(value: NowPlayingStyle.lyrics, icon: Icon(Icons.lyrics), label: Text('Lyrics')),
                ButtonSegment(value: NowPlayingStyle.queue, icon: Icon(Icons.queue_music), label: Text('Queue')),
              ],
              selected: {l.nowPlaying},
              onSelectionChanged: (v) => l.update(() => l.nowPlaying = v.first),
            ),
          ),
          ListTile(
            title: const Text('Cover shape'),
            trailing: SegmentedButton<CoverShape>(
              showSelectedIcon: false,
              segments: const [
                ButtonSegment(value: CoverShape.square, icon: Icon(Icons.crop_square)),
                ButtonSegment(value: CoverShape.rounded, icon: Icon(Icons.rounded_corner)),
                ButtonSegment(value: CoverShape.circle, icon: Icon(Icons.circle_outlined)),
              ],
              selected: {l.coverShape},
              onSelectionChanged: (v) => l.update(() => l.coverShape = v.first),
            ),
          ),
          SwitchListTile(
            title: const Text('Tint background with cover colours'),
            value: l.tintedBackground,
            onChanged: (v) => l.update(() => l.tintedBackground = v),
          ),
          SwitchListTile(
            title: const Text('Shuffle and repeat buttons'),
            value: l.showShuffleRepeat,
            onChanged: (v) => l.update(() => l.showShuffleRepeat = v),
          ),
          SwitchListTile(
            title: const Text('"Up next" line'),
            value: l.showUpNext,
            onChanged: (v) => l.update(() => l.showUpNext = v),
          ),
          SwitchListTile(
            title: const Text('Output format and device'),
            value: l.showOutputInfo,
            onChanged: (v) => l.update(() => l.showOutputInfo = v),
          ),
          header('Everywhere'),
          SwitchListTile(
            title: const Text('Progress bar on the mini player'),
            value: l.miniPlayerProgress,
            onChanged: (v) => l.update(() => l.miniPlayerProgress = v),
          ),
          ListTile(
            title: const Text('Album grid'),
            trailing: SegmentedButton<GridSize>(
              segments: const [
                ButtonSegment(value: GridSize.compact, label: Text('S')),
                ButtonSegment(value: GridSize.comfortable, label: Text('M')),
                ButtonSegment(value: GridSize.large, label: Text('L')),
              ],
              selected: {l.albumGrid},
              onSelectionChanged: (v) => l.update(() => l.albumGrid = v.first),
            ),
          ),
          ListTile(
            title: Text('Text size ${(l.scale * 100).round()}%'),
            subtitle: Slider(
              min: 0.85,
              max: 1.3,
              divisions: 9,
              value: l.scale,
              onChanged: (v) => l.update(() => l.scale = v),
            ),
          ),
          const SizedBox(height: 24),
        ]),
      ),
    );
  }
}
