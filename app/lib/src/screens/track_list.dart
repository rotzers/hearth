
import 'package:flutter/material.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' as frb show Int64List;

import '../app.dart';
import '../controller.dart';
import '../rust/api/hearth.dart' as core;
import '../widgets/common.dart';

/// A titled list of tracks: artist, genre, playlist or mix.
class TrackListScreen extends StatelessWidget {
  const TrackListScreen({super.key, required this.title, required this.load, this.actions = const []});

  final String title;
  final Future<List<core.TrackDto>> Function() load;
  final List<Widget> actions;

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    return Scaffold(
      appBar: AppBar(title: Text(title), actions: actions),
      body: Column(children: [
        Expanded(
          child: LibraryFutureBuilder<List<core.TrackDto>>(
            load: load,
            builder: (context, tracks) {
              if (tracks.isEmpty) return const Center(child: Text('Nothing here yet'));
              final ids = tracks.map((t) => t.id).toList();
              return ListView.builder(
                itemCount: tracks.length + 1,
                itemBuilder: (context, i) {
                  if (i == 0) {
                    return Padding(
                      padding: const EdgeInsets.all(12),
                      child: Wrap(spacing: 8, children: [
                        FilledButton.icon(onPressed: () => c.playTracks(ids, 0), icon: const Icon(Icons.play_arrow), label: const Text('Play all')),
                        OutlinedButton.icon(
                          onPressed: () async {
                            await c.updateSettings((s) => copySettings(s, shuffle: true));
                            await c.playTracks(ids, 0);
                          },
                          icon: const Icon(Icons.shuffle),
                          label: const Text('Shuffle'),
                        ),
                      ]),
                    );
                  }
                  return TrackTile(track: tracks[i - 1], onTap: () => c.playTracks(ids, i - 1));
                },
              );
            },
          ),
        ),
        const MiniPlayer(),
      ]),
    );
  }
}

class DuplicatesScreen extends StatelessWidget {
  const DuplicatesScreen({super.key, this.bySound = false});

  /// Same recording found by audio fingerprint (needs sound analysis) instead of by tags.
  final bool bySound;

  /// Best copy first: lossless, then bit depth, sample rate, bitrate.
  static List<core.TrackDto> _bestFirst(List<core.TrackDto> g) {
    const lossless = {'flac', 'alac', 'wav', 'aiff', 'pcm', 'wavpack', 'ape'};
    int score(core.TrackDto t) =>
        (lossless.contains(t.codec.toLowerCase()) ? 1 << 40 : 0) +
        ((t.bitDepth ?? 0) << 32) +
        ((t.sampleRate ?? 0) << 8) +
        (t.bitrateKbps ?? 0);
    return [...g]..sort((a, b) => score(b).compareTo(score(a)));
  }

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    return Scaffold(
      appBar: AppBar(title: Text(bySound ? 'Same recording, different files' : 'Duplicates')),
      body: LibraryFutureBuilder<List<List<core.TrackDto>>>(
        load: bySound
            ? () async => [for (final g in await core.acousticDuplicates()) _bestFirst(g)]
            : core.duplicates,
        builder: (context, groups) {
          if (groups.isEmpty) return const Center(child: Text('No duplicates found'));
          return ListView(children: [
            const Padding(
              padding: EdgeInsets.all(16),
              child: Text('The first copy in each group has the best quality. Merging moves play counts, '
                  'ratings and playlist entries onto it. Files are not deleted.'),
            ),
            for (final g in groups)
              Card(
                margin: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                child: Column(children: [
                  for (final (i, t) in g.indexed)
                    ListTile(
                      leading: Icon(i == 0 ? Icons.star : Icons.content_copy_outlined),
                      title: Text('${t.artists.join(', ')} — ${t.title}'),
                      subtitle: Text('${t.codec} · ${t.path}', maxLines: 2, overflow: TextOverflow.ellipsis),
                    ),
                  Align(
                    alignment: Alignment.centerRight,
                    child: TextButton(
                      onPressed: () async {
                        await core.mergeDuplicates(keep: g.first.id, others: frb.Int64List.fromList(g.skip(1).map((t) => t.id).toList()));
                        c.libraryVersion.value++;
                      },
                      child: const Text('Merge history into best copy'),
                    ),
                  ),
                ]),
              ),
          ]);
        },
      ),
    );
  }
}
