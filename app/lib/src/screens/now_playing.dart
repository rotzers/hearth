import 'package:flutter/material.dart';

import '../app.dart';
import '../controller.dart';
import '../rust/api/waveline.dart' as core;
import '../widgets/common.dart';
import '../floating_lyrics.dart';
import '../mini_lyrics.dart';
import 'equalizer.dart';
import 'lyrics_editor.dart';

class NowPlayingScreen extends StatefulWidget {
  const NowPlayingScreen({super.key});

  @override
  State<NowPlayingScreen> createState() => _NowPlayingScreenState();
}

class _NowPlayingScreenState extends State<NowPlayingScreen> {
  bool _showLyrics = false;
  double? _dragging;
  int _lyricsVersion = 0;

  Future<void> _editLyrics(BuildContext context, core.QueueEntryDto cur, double? duration) async {
    final id = cur.trackId;
    if (id == null) return;
    final saved = await Navigator.of(context).push<bool>(MaterialPageRoute(
      builder: (_) => LyricsEditorScreen(trackId: id, title: cur.title, durationSecs: duration),
    ));
    if (saved == true) {
      await AppScope.of(context).controller.reloadLyrics();
      setState(() => _lyricsVersion++);
    }
  }

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    return ListenableBuilder(
      listenable: c,
      builder: (context, _) {
        final cur = c.current;
        final s = c.status;
        final settings = c.settings;
        final t = Theme.of(context).textTheme;
        final duration = s.durationSecs ?? 0;
        final pos = _dragging ?? s.positionSecs;
        return Scaffold(
          appBar: AppBar(
            title: const Text('Now playing'),
            actions: [
              IconButton(
                tooltip: 'Lyrics',
                isSelected: _showLyrics,
                icon: const Icon(Icons.lyrics_outlined),
                selectedIcon: const Icon(Icons.lyrics),
                onPressed: () => setState(() => _showLyrics = !_showLyrics),
              ),
              if (MiniLyricsMode.supported)
                IconButton(
                  tooltip: 'Mini lyrics window (stays on top)',
                  icon: const Icon(Icons.picture_in_picture_alt_outlined),
                  onPressed: MiniLyricsMode.instance.enter,
                )
              else if (FloatingLyricsService.supported)
                ListenableBuilder(
                  listenable: AppScope.of(context).floating,
                  builder: (context, _) {
                    final f = AppScope.of(context).floating;
                    return IconButton(
                      tooltip: 'Floating lyrics over other apps',
                      isSelected: f.enabled,
                      icon: const Icon(Icons.picture_in_picture_alt_outlined),
                      selectedIcon: const Icon(Icons.picture_in_picture_alt),
                      onPressed: () async {
                        final ok = await f.setEnabled(!f.enabled);
                        if (!ok && !f.enabled && context.mounted) {
                          ScaffoldMessenger.of(context).showSnackBar(const SnackBar(
                            content: Text('Allow "Display over other apps" for Waveline, then tap again'),
                          ));
                        }
                      },
                    );
                  },
                ),
              if (_showLyrics && cur?.trackId != null)
                IconButton(
                  tooltip: 'Edit lyrics',
                  icon: const Icon(Icons.edit_note),
                  onPressed: () => _editLyrics(context, cur!, s.durationSecs),
                ),
              IconButton(
                tooltip: 'Equalizer',
                icon: const Icon(Icons.equalizer),
                onPressed: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const EqualizerScreen())),
              ),
              IconButton(
                tooltip: 'Sleep timer',
                icon: Icon(s.sleepActive ? Icons.bedtime : Icons.bedtime_outlined),
                onPressed: () => _sleepTimer(context),
              ),
              IconButton(tooltip: 'Queue', icon: const Icon(Icons.queue_music), onPressed: () => _queue(context)),
            ],
          ),
          body: cur == null
              ? const Center(child: Text('Nothing playing'))
              : LayoutBuilder(builder: (context, box) {
                  final side = box.maxWidth > box.maxHeight * 1.2;
                  final art = Center(
                    child: AspectRatio(
                      aspectRatio: 1,
                      child: _showLyrics && s.trackId != null
                          ? LyricsView(
                              key: ValueKey(_lyricsVersion),
                              trackId: s.trackId!,
                              position: s.positionSecs,
                              onSeek: c.seek,
                            )
                          : Artwork(trackId: cur.trackId, bytes: c.artwork, radius: 16),
                    ),
                  );
                  final controls = Column(mainAxisAlignment: MainAxisAlignment.center, children: [
                    Text(cur.title, style: t.headlineSmall, textAlign: TextAlign.center, maxLines: 2, overflow: TextOverflow.ellipsis),
                    const SizedBox(height: 4),
                    Text([cur.artist, cur.album].whereType<String>().join(' — '),
                        style: t.titleSmall, textAlign: TextAlign.center, maxLines: 1, overflow: TextOverflow.ellipsis),
                    const SizedBox(height: 16),
                    Slider(
                      value: duration > 0 ? pos.clamp(0.0, duration) : 0,
                      max: duration > 0 ? duration : 1,
                      onChanged: duration > 0 ? (v) => setState(() => _dragging = v) : null,
                      onChangeEnd: (v) {
                        c.seek(v);
                        setState(() => _dragging = null);
                      },
                    ),
                    Padding(
                      padding: const EdgeInsets.symmetric(horizontal: 24),
                      child: Row(mainAxisAlignment: MainAxisAlignment.spaceBetween, children: [
                        Text(formatDuration(pos), style: t.bodySmall),
                        if (s.sleepRemainingSecs != null) Text('Sleep in ${formatDuration(s.sleepRemainingSecs!)}', style: t.bodySmall),
                        Text(formatDuration(duration), style: t.bodySmall),
                      ]),
                    ),
                    const SizedBox(height: 8),
                    Row(mainAxisAlignment: MainAxisAlignment.center, children: [
                      IconButton(
                        tooltip: 'Shuffle',
                        isSelected: settings?.shuffle ?? false,
                        icon: const Icon(Icons.shuffle),
                        onPressed: () => c.updateSettings((x) => copySettings(x, shuffle: !x.shuffle)),
                      ),
                      IconButton(iconSize: 40, tooltip: 'Previous', icon: const Icon(Icons.skip_previous_rounded), onPressed: c.previous),
                      IconButton.filled(
                        iconSize: 48,
                        tooltip: c.isPlaying ? 'Pause' : 'Play',
                        icon: Icon(c.isPlaying ? Icons.pause_rounded : Icons.play_arrow_rounded),
                        onPressed: c.togglePause,
                      ),
                      IconButton(iconSize: 40, tooltip: 'Next', icon: const Icon(Icons.skip_next_rounded), onPressed: c.next),
                      IconButton(
                        tooltip: 'Repeat',
                        isSelected: (settings?.repeat ?? 'off') != 'off',
                        icon: Icon(settings?.repeat == 'one' ? Icons.repeat_one : Icons.repeat),
                        onPressed: () => c.updateSettings((x) => copySettings(x,
                            repeat: switch (x.repeat) {
                              'off' => 'all',
                              'all' => 'one',
                              _ => 'off',
                            })),
                      ),
                    ]),
                    if (s.sampleRate != null)
                      Padding(
                        padding: const EdgeInsets.only(top: 8),
                        child: Text('Output ${(s.sampleRate! / 1000).toStringAsFixed(1)} kHz · ${s.device ?? ''}',
                            style: t.labelSmall, textAlign: TextAlign.center),
                      ),
                  ]);
                  return Padding(
                    padding: const EdgeInsets.all(24),
                    child: side
                        ? Row(children: [Expanded(child: art), const SizedBox(width: 32), Expanded(child: controls)])
                        : Column(children: [Expanded(child: art), const SizedBox(height: 16), controls]),
                  );
                }),
        );
      },
    );
  }

  Future<void> _sleepTimer(BuildContext context) async {
    final choice = await showModalBottomSheet<String>(
      context: context,
      builder: (context) => SafeArea(
        child: Column(mainAxisSize: MainAxisSize.min, children: [
          const ListTile(title: Text('Stop playback…')),
          for (final m in [15, 30, 45, 60, 90]) ListTile(title: Text('In $m minutes'), onTap: () => Navigator.pop(context, 'm$m')),
          ListTile(title: const Text('In 30 minutes, after the current track'), onTap: () => Navigator.pop(context, 'f30')),
          ListTile(title: const Text('After 3 tracks'), onTap: () => Navigator.pop(context, 't3')),
          ListTile(title: const Text('At the end of this album'), onTap: () => Navigator.pop(context, 'album')),
          ListTile(title: const Text('Cancel sleep timer'), onTap: () => Navigator.pop(context, 'off')),
        ]),
      ),
    );
    if (choice == null) return;
    if (choice == 'off') {
      await core.setSleepTimer(minutes: null, tracks: null, endOfAlbum: false, finishTrack: false, fadeSecs: 0);
    } else if (choice == 'album') {
      await core.setSleepTimer(minutes: null, tracks: null, endOfAlbum: true, finishTrack: false, fadeSecs: 0);
    } else if (choice.startsWith('t')) {
      await core.setSleepTimer(minutes: null, tracks: int.parse(choice.substring(1)), endOfAlbum: false, finishTrack: false, fadeSecs: 0);
    } else {
      await core.setSleepTimer(
        minutes: double.parse(choice.substring(1)),
        tracks: null,
        endOfAlbum: false,
        finishTrack: choice.startsWith('f'),
        fadeSecs: 15,
      );
    }
  }

  Future<void> _queue(BuildContext context) async {
    final c = AppScope.of(context).controller;
    await c.refreshQueue();
    if (!context.mounted) return;
    await showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (context) => DraggableScrollableSheet(
        expand: false,
        initialChildSize: 0.7,
        builder: (context, scroll) => ListenableBuilder(
          listenable: c,
          builder: (context, _) => ReorderableListView.builder(
            scrollController: scroll,
            itemCount: c.queue.length,
            onReorder: (from, to) async {
              if (to > from) to -= 1;
              core.moveInQueue(from: from, to: to);
              await c.refreshQueue();
            },
            itemBuilder: (context, i) {
              final e = c.queue[i];
              final playing = i == c.status.queueIndex;
              return Dismissible(
                key: ValueKey('${e.path}#$i'),
                direction: DismissDirection.endToStart,
                onDismissed: (_) async {
                  core.removeFromQueue(queueIndex: i);
                  await c.refreshQueue();
                },
                background: Container(color: Theme.of(context).colorScheme.errorContainer),
                child: ListTile(
                  leading: playing ? const Icon(Icons.graphic_eq) : Text('${i + 1}'),
                  title: Text(e.title, maxLines: 1, overflow: TextOverflow.ellipsis),
                  subtitle: Text(e.artist ?? '', maxLines: 1, overflow: TextOverflow.ellipsis),
                  selected: playing,
                  onTap: () => core.jumpTo(queueIndex: i),
                ),
              );
            },
          ),
        ),
      ),
    );
  }
}

/// Synced lyrics that follow playback; tap a line to jump there.
class LyricsView extends StatefulWidget {
  const LyricsView({super.key, required this.trackId, required this.position, required this.onSeek});

  final int trackId;
  final double position;
  final void Function(double) onSeek;

  @override
  State<LyricsView> createState() => _LyricsViewState();
}

class _LyricsViewState extends State<LyricsView> {
  late Future<core.LyricsDto?> _lyrics = core.lyrics(trackId: widget.trackId);
  final _scroll = ScrollController();
  int _lastLine = -1;
  static const _lineHeight = 44.0;

  @override
  void didUpdateWidget(LyricsView old) {
    super.didUpdateWidget(old);
    if (old.trackId != widget.trackId) {
      _lyrics = core.lyrics(trackId: widget.trackId);
      _lastLine = -1;
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return FutureBuilder<core.LyricsDto?>(
      future: _lyrics,
      builder: (context, snap) {
        final l = snap.data;
        if (snap.connectionState != ConnectionState.done) return const Center(child: CircularProgressIndicator());
        if (l == null) return const Center(child: Text('No lyrics found for this track'));
        if (!l.synced) return SingleChildScrollView(padding: const EdgeInsets.all(16), child: Text(l.plain ?? ''));
        var line = -1;
        for (var i = 0; i < l.lines.length; i++) {
          if (l.lines[i].timeSecs <= widget.position) line = i;
        }
        if (line != _lastLine && _scroll.hasClients) {
          _lastLine = line;
          final target = (line * _lineHeight - 120).clamp(0.0, _scroll.position.maxScrollExtent);
          _scroll.animateTo(target, duration: const Duration(milliseconds: 300), curve: Curves.easeOut);
        }
        return ListView.builder(
          controller: _scroll,
          itemExtent: _lineHeight,
          itemCount: l.lines.length,
          itemBuilder: (context, i) => InkWell(
            onTap: () => widget.onSeek(l.lines[i].timeSecs),
            child: Align(
              alignment: Alignment.centerLeft,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 12),
                child: Text(
                  l.lines[i].text,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    fontSize: i == line ? 20 : 17,
                    fontWeight: i == line ? FontWeight.w700 : FontWeight.w400,
                    color: i == line ? scheme.primary : scheme.onSurfaceVariant,
                  ),
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}
