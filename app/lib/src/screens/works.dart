import 'package:flutter/material.dart';

import '../app.dart';
import '../rust/api/waveline.dart' as core;
import '../widgets/common.dart';

const _roman = ['I', 'II', 'III', 'IV', 'V', 'VI', 'VII', 'VIII', 'IX', 'X', 'XI', 'XII', 'XIII', 'XIV', 'XV'];

/// "III. Scherzo. Allegro" for a movement, the plain title otherwise.
String movementLabel(core.TrackDto t) {
  final name = t.movement ?? t.title;
  final n = t.movementNo;
  if (n == null) return name;
  return '${n >= 1 && n <= _roman.length ? _roman[n - 1] : '$n'}. $name';
}

/// Classical works grouped by composer; each recording is its own entry.
class WorksView extends StatelessWidget {
  const WorksView({super.key});

  @override
  Widget build(BuildContext context) {
    return LibraryFutureBuilder<List<core.WorkDto>>(
      load: () => core.works(composer: null),
      builder: (context, works) {
        if (works.isEmpty) {
          return const Center(
            child: Padding(
              padding: EdgeInsets.all(24),
              child: Text('No works found. Works come from WORK / MOVEMENT tags, or titles like '
                  '"Symphony No. 5: I. Allegro con brio".', textAlign: TextAlign.center),
            ),
          );
        }
        final rows = <Widget>[];
        String? composer = '\u0000';
        for (final w in works) {
          if (w.composer != composer) {
            composer = w.composer;
            rows.add(Padding(
              padding: const EdgeInsets.fromLTRB(16, 20, 16, 4),
              child: Text(composer ?? 'Unknown composer',
                  style: Theme.of(context).textTheme.titleSmall?.copyWith(color: Theme.of(context).colorScheme.primary)),
            ));
          }
          rows.add(ListTile(
            leading: Artwork(trackId: w.firstTrackId, size: 48, radius: 6),
            title: Text(w.title, maxLines: 2, overflow: TextOverflow.ellipsis),
            subtitle: Text(
              [w.performer, if (w.year != null) '${w.year}', '${w.movements} mvt. · ${formatDuration(w.durationSecs)}']
                  .whereType<String>()
                  .join(' · '),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
            onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => WorkScreen(work: w))),
          ));
        }
        return ListView(children: rows);
      },
    );
  }
}

class WorkScreen extends StatelessWidget {
  const WorkScreen({super.key, required this.work});

  final core.WorkDto work;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    void play(int start) => core.playWork(work: work.title, albumId: work.albumId, start: start).then((_) {
          if (context.mounted) AppScope.of(context).controller.refreshQueue();
        });
    return Scaffold(
      appBar: AppBar(title: Text(work.composer ?? 'Work')),
      body: Column(children: [
        Expanded(
          child: LibraryFutureBuilder<List<core.TrackDto>>(
            load: () => core.workTracks(work: work.title, albumId: work.albumId),
            builder: (context, tracks) => ListView(children: [
              Padding(
                padding: const EdgeInsets.all(16),
                child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
                  Artwork(trackId: work.firstTrackId, size: 112, radius: 12),
                  const SizedBox(width: 16),
                  Expanded(
                    child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                      Text(work.title, style: t.titleLarge),
                      if (work.performer != null) Text(work.performer!, style: t.titleSmall),
                      Text([work.album, if (work.year != null) '${work.year}'].whereType<String>().join(' · '),
                          style: t.bodySmall),
                      const SizedBox(height: 12),
                      FilledButton.icon(onPressed: () => play(0), icon: const Icon(Icons.play_arrow), label: const Text('Play work')),
                    ]),
                  ),
                ]),
              ),
              for (final (i, tr) in tracks.indexed)
                ListTile(
                  title: Text(movementLabel(tr)),
                  trailing: Text(formatDuration(tr.durationSecs), style: t.bodySmall),
                  onTap: () => play(i),
                ),
            ]),
          ),
        ),
        const MiniPlayer(),
      ]),
    );
  }
}
