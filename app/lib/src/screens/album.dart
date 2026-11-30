import 'package:flutter/material.dart';

import '../app.dart';
import '../rust/api/waveline.dart' as core;
import '../widgets/common.dart';

class AlbumScreen extends StatelessWidget {
  const AlbumScreen({super.key, required this.album});

  final core.AlbumDto album;

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    final t = Theme.of(context).textTheme;
    return Scaffold(
      appBar: AppBar(title: Text(album.title)),
      body: Column(children: [
        Expanded(
          child: LibraryFutureBuilder<List<core.TrackDto>>(
            load: () => core.albumTracks(albumId: album.id),
            builder: (context, tracks) {
              final multiDisc = tracks.map((t) => t.discNumber ?? 1).toSet().length > 1;
              return ListView(children: [
                Padding(
                  padding: const EdgeInsets.all(16),
                  child: Row(crossAxisAlignment: CrossAxisAlignment.end, children: [
                    Artwork(trackId: album.artworkTrackId, size: 140),
                    const SizedBox(width: 16),
                    Expanded(
                      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                        Text(album.title, style: t.titleLarge),
                        Text(album.albumArtist, style: t.titleSmall),
                        Text(
                          [if (album.year != null) '${album.year}', '${album.trackCount} tracks', formatDuration(album.durationSecs)].join(' · '),
                          style: t.bodySmall,
                        ),
                        const SizedBox(height: 8),
                        Wrap(spacing: 8, children: [
                          FilledButton.icon(
                            icon: const Icon(Icons.play_arrow),
                            label: const Text('Play'),
                            onPressed: () => c.playAlbum(album.id, 0),
                          ),
                          OutlinedButton.icon(
                            icon: const Icon(Icons.queue),
                            label: const Text('Queue'),
                            onPressed: () => c.enqueue(tracks.map((x) => x.id).toList(), next: false),
                          ),
                          IconButton(
                            tooltip: 'Edit tags for the whole album',
                            icon: const Icon(Icons.edit_outlined),
                            onPressed: () => showTagEditor(context, tracks),
                          ),
                        ]),
                      ]),
                    ),
                  ]),
                ),
                for (final (i, tr) in tracks.indexed) ...[
                  if (multiDisc && (i == 0 || tracks[i - 1].discNumber != tr.discNumber))
                    Padding(
                      padding: const EdgeInsets.fromLTRB(16, 12, 16, 4),
                      child: Text('Disc ${tr.discNumber ?? 1}', style: t.labelLarge),
                    ),
                  TrackTile(track: tr, leadingNumber: tr.trackNumber ?? i + 1, onTap: () => c.playAlbum(album.id, i)),
                ],
              ]);
            },
          ),
        ),
        const MiniPlayer(),
      ]),
    );
  }
}
