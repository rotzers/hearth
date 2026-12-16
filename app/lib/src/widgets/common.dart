import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' show AnyhowException;
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' as frb show Int64List;

import '../app.dart';
import '../rust/api/hearth.dart' as core;
import '../screens/now_playing.dart';
import '../screens/track_list.dart';

String formatDuration(double secs) {
  if (secs.isNaN || secs < 0) secs = 0;
  final total = secs.round();
  final h = total ~/ 3600;
  final m = (total % 3600) ~/ 60;
  final s = (total % 60).toString().padLeft(2, '0');
  return h > 0 ? '$h:${m.toString().padLeft(2, '0')}:$s' : '$m:$s';
}

/// Small LRU cache of cover images keyed by track id.
class _ArtCache {
  // Map literals keep insertion order, which the LRU eviction below relies on.
  static final _map = <int, Future<Uint8List?>>{};

  static Future<Uint8List?> get(int trackId) {
    final hit = _map.remove(trackId);
    final f = hit ?? core.artwork(trackId: trackId);
    _map[trackId] = f;
    while (_map.length > 200) {
      _map.remove(_map.keys.first);
    }
    return f;
  }
}

class Artwork extends StatelessWidget {
  const Artwork({super.key, required this.trackId, this.size, this.radius = 8, this.bytes});

  final int? trackId;
  final double? size;
  final double radius;

  /// Already-loaded bytes (now playing) skip the lookup.
  final Uint8List? bytes;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    Widget placeholder() => Container(
          width: size,
          height: size,
          color: scheme.surfaceContainerHighest,
          child: Icon(Icons.album, color: scheme.onSurfaceVariant, size: (size ?? 64) * 0.5),
        );
    Widget image(Uint8List b) => Image.memory(b, width: size, height: size, fit: BoxFit.cover, gaplessPlayback: true,
        cacheWidth: size == null ? null : (size! * MediaQuery.devicePixelRatioOf(context)).round());
    final child = bytes != null
        ? image(bytes!)
        : trackId == null
            ? placeholder()
            : FutureBuilder<Uint8List?>(
                future: _ArtCache.get(trackId!),
                builder: (context, snap) => snap.data != null ? image(snap.data!) : placeholder(),
              );
    return ClipRRect(borderRadius: BorderRadius.circular(radius), child: child);
  }
}

class TrackTile extends StatelessWidget {
  const TrackTile({super.key, required this.track, required this.onTap, this.showArt = true, this.leadingNumber});

  final core.TrackDto track;
  final VoidCallback onTap;
  final bool showArt;
  final int? leadingNumber;

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    final quality = [
      if (track.bitDepth != null) '${track.bitDepth}-bit',
      if (track.sampleRate != null) '${(track.sampleRate! / 1000).toStringAsFixed(1)} kHz',
    ].join(' / ');
    return ListTile(
      leading: leadingNumber != null
          ? SizedBox(width: 32, child: Center(child: Text('$leadingNumber', style: Theme.of(context).textTheme.bodySmall)))
          : showArt
              ? Artwork(trackId: track.hasArtwork ? track.id : null, size: 48, radius: 6)
              : null,
      title: Text(track.title, maxLines: 1, overflow: TextOverflow.ellipsis),
      subtitle: Text(
        [track.artists.join(', '), if (quality.isNotEmpty) quality].where((s) => s.isNotEmpty).join(' · '),
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
      ),
      trailing: Row(mainAxisSize: MainAxisSize.min, children: [
        Text(formatDuration(track.durationSecs), style: Theme.of(context).textTheme.bodySmall),
        PopupMenuButton<String>(
          onSelected: (v) async {
            switch (v) {
              case 'next':
                await c.enqueue([track.id], next: true);
              case 'queue':
                await c.enqueue([track.id], next: false);
              case 'fav':
                await core.setFavourite(trackId: track.id, favourite: !track.favourite);
                c.libraryVersion.value++;
              case 'tags':
                if (context.mounted) await showTagEditor(context, [track]);
              case 'radio':
                await startRadio(context, track.id);
              case 'similar':
                if (context.mounted) await showSimilar(context, track);
            }
          },
          itemBuilder: (_) => [
            const PopupMenuItem(value: 'next', child: Text('Play next')),
            const PopupMenuItem(value: 'queue', child: Text('Add to queue')),
            PopupMenuItem(value: 'fav', child: Text(track.favourite ? 'Remove favourite' : 'Favourite')),
            const PopupMenuItem(value: 'tags', child: Text('Edit tags…')),
            const PopupMenuItem(value: 'radio', child: Text('Start radio')),
            const PopupMenuItem(value: 'similar', child: Text('Sounds like this…')),
          ],
        ),
      ]),
      onTap: onTap,
    );
  }
}

/// Batch tag editor: fields left empty are unchanged.
Future<void> showTagEditor(BuildContext context, List<core.TrackDto> tracks) async {
  final single = tracks.length == 1 ? tracks.first : null;
  final fields = <String, TextEditingController>{
    'title': TextEditingController(text: single?.title ?? ''),
    'artist': TextEditingController(text: single?.artists.join('; ') ?? ''),
    'album': TextEditingController(text: single?.album ?? ''),
    'album_artist': TextEditingController(),
    'genre': TextEditingController(),
    'year': TextEditingController(text: single?.year?.toString() ?? ''),
    'track_number': TextEditingController(text: single?.trackNumber?.toString() ?? ''),
  };
  final labels = {
    'title': 'Title',
    'artist': 'Artist(s)',
    'album': 'Album',
    'album_artist': 'Album artist',
    'genre': 'Genre',
    'year': 'Year',
    'track_number': 'Track number',
  };
  final ok = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text(single != null ? 'Edit tags' : 'Edit ${tracks.length} tracks'),
      content: SizedBox(
        width: 420,
        child: SingleChildScrollView(
          child: Column(mainAxisSize: MainAxisSize.min, children: [
            if (single == null)
              const Padding(
                padding: EdgeInsets.only(bottom: 8),
                child: Text('Only fields you fill in are changed.'),
              ),
            for (final e in fields.entries)
              if (single != null || e.key != 'title' && e.key != 'track_number')
                TextField(controller: e.value, decoration: InputDecoration(labelText: labels[e.key])),
          ]),
        ),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.pop(context, false), child: const Text('Cancel')),
        FilledButton(onPressed: () => Navigator.pop(context, true), child: const Text('Save')),
      ],
    ),
  );
  if (ok != true) return;
  final changes = <core.TagChangeDto>[];
  fields.forEach((key, ctl) {
    final v = ctl.text.trim();
    final original = switch (key) {
      'title' => single?.title,
      'artist' => single?.artists.join('; '),
      'album' => single?.album,
      'year' => single?.year?.toString(),
      'track_number' => single?.trackNumber?.toString(),
      _ => null,
    };
    if (v.isNotEmpty && v != original) changes.add(core.TagChangeDto(field: key, value: v));
  });
  if (changes.isEmpty) return;
  try {
    await core.editTags(trackIds: frb.Int64List.fromList(tracks.map((t) => t.id).toList()), changes: changes);
    if (context.mounted) AppScope.of(context).controller.libraryVersion.value++;
  } catch (e) {
    if (context.mounted) {
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('Could not save tags: $e')));
    }
  }
}

class MiniPlayer extends StatelessWidget {
  const MiniPlayer({super.key});

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.of(context);
    final c = scope.controller;
    return ListenableBuilder(
      listenable: Listenable.merge([c, scope.layout]),
      builder: (context, _) {
        final cur = c.current;
        if (cur == null) return const SizedBox.shrink();
        final s = c.status;
        final progress = (s.durationSecs ?? 0) > 0 ? (s.positionSecs / s.durationSecs!).clamp(0.0, 1.0) : 0.0;
        return Material(
          color: Theme.of(context).colorScheme.surfaceContainerHigh,
          child: InkWell(
            onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const NowPlayingScreen())),
            child: Column(mainAxisSize: MainAxisSize.min, children: [
              if (scope.layout.miniPlayerProgress) LinearProgressIndicator(value: progress, minHeight: 2),
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 8, 4, 8),
                child: Row(children: [
                  Artwork(trackId: cur.trackId, bytes: c.artwork, size: 44, radius: 6),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                      Text(cur.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: Theme.of(context).textTheme.titleSmall),
                      Text(cur.artist ?? '', maxLines: 1, overflow: TextOverflow.ellipsis, style: Theme.of(context).textTheme.bodySmall),
                    ]),
                  ),
                  IconButton(
                    icon: Icon(c.isPlaying ? Icons.pause_rounded : Icons.play_arrow_rounded),
                    iconSize: 32,
                    tooltip: c.isPlaying ? 'Pause' : 'Play',
                    onPressed: c.togglePause,
                  ),
                  IconButton(icon: const Icon(Icons.skip_next_rounded), tooltip: 'Next', onPressed: c.next),
                ]),
              ),
            ]),
          ),
        );
      },
    );
  }
}

/// Reloads its future whenever the library changes.
class LibraryFutureBuilder<T> extends StatelessWidget {
  const LibraryFutureBuilder({super.key, required this.load, required this.builder});

  final Future<T> Function() load;
  final Widget Function(BuildContext, T) builder;

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    return ValueListenableBuilder<int>(
      valueListenable: c.libraryVersion,
      builder: (context, version, _) => FutureBuilder<T>(
        key: ValueKey(version),
        future: load(),
        builder: (context, snap) {
          if (snap.hasError) return Center(child: Text('Error: ${snap.error}'));
          if (!snap.hasData) return const Center(child: CircularProgressIndicator());
          return builder(context, snap.data as T);
        },
      ),
    );
  }
}


/// Replace the queue with tracks that sound like this one.
Future<void> startRadio(BuildContext context, int trackId) async {
  final c = AppScope.of(context).controller;
  final messenger = ScaffoldMessenger.of(context);
  try {
    final n = await core.playRadio(trackId: trackId, count: 50);
    await c.refreshQueue();
    messenger.showSnackBar(SnackBar(content: Text('Radio: $n tracks')));
  } catch (e) {
    messenger.showSnackBar(SnackBar(content: Text(e is AnyhowException ? e.message : '$e')));
  }
}

Future<void> showSimilar(BuildContext context, core.TrackDto track) => Navigator.of(context).push(MaterialPageRoute(
      builder: (_) => TrackListScreen(
        title: 'Sounds like ${track.title}',
        load: () => core.similarTracks(trackId: track.id, limit: 50),
      ),
    ));

/// "128 BPM · A minor (8A) · energy 72 %", or null before analysis.
String? featuresLine(core.TrackFeaturesDto? f) {
  if (f == null) return null;
  return [
    f.bpm == null ? 'no steady beat' : '${f.bpm!.round()} BPM',
    '${f.keyName} (${f.camelot})',
    'energy ${(f.energy * 100).round()} %',
  ].join(' · ');
}
