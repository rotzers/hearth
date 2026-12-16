import 'package:flutter/material.dart';

import '../app.dart';
import '../controller.dart';
import '../floating_lyrics.dart';
import '../layout_prefs.dart';
import '../mini_lyrics.dart';
import '../rust/api/hearth.dart' as core;
import '../widgets/common.dart';
import 'equalizer.dart';
import 'lyrics_editor.dart';

class NowPlayingScreen extends StatefulWidget {
  const NowPlayingScreen({super.key});

  @override
  State<NowPlayingScreen> createState() => _NowPlayingScreenState();
}

class _NowPlayingScreenState extends State<NowPlayingScreen> {
  /// Null until toggled: then the layout's default applies (lyrics style shows lyrics).
  bool? _lyricsToggle;
  double? _dragging;
  int _lyricsVersion = 0;

  Future<void> _editLyrics(BuildContext context, core.QueueEntryDto cur, double? duration) async {
    final id = cur.trackId;
    if (id == null) return;
    final controller = AppScope.of(context).controller;
    final saved = await Navigator.of(context).push<bool>(MaterialPageRoute(
      builder: (_) => LyricsEditorScreen(trackId: id, title: cur.title, durationSecs: duration),
    ));
    if (saved == true) {
      await controller.reloadLyrics();
      if (mounted) setState(() => _lyricsVersion++);
    }
  }

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.of(context);
    final c = scope.controller;
    final layout = scope.layout;
    return ListenableBuilder(
      listenable: Listenable.merge([c, layout]),
      builder: (context, _) {
        final showLyrics = _lyricsToggle ?? layout.nowPlaying == NowPlayingStyle.lyrics;
        final cur = c.current;
        final s = c.status;
        final settings = c.settings;
        final duration = s.durationSecs ?? 0;
        final pos = _dragging ?? s.positionSecs;
        return Scaffold(
          appBar: AppBar(
            title: const Text('Now playing'),
            actions: [
              IconButton(
                tooltip: 'Lyrics',
                isSelected: showLyrics,
                icon: const Icon(Icons.lyrics_outlined),
                selectedIcon: const Icon(Icons.lyrics),
                onPressed: () => setState(() => _lyricsToggle = !showLyrics),
              ),
              IconButton(tooltip: 'Queue', icon: const Icon(Icons.queue_music), onPressed: () => _queue(context)),
              PopupMenuButton<String>(
                tooltip: 'More',
                onSelected: (v) async {
                  switch (v) {
                    case 'radio':
                      await startRadio(context, cur!.trackId!);
                    case 'mini':
                      await MiniLyricsMode.instance.enter();
                    case 'floating':
                      final f = AppScope.of(context).floating;
                      final ok = await f.setEnabled(!f.enabled);
                      if (!ok && !f.enabled && context.mounted) {
                        ScaffoldMessenger.of(context).showSnackBar(const SnackBar(
                          content: Text('Allow "Display over other apps" for Hearth, then try again'),
                        ));
                      }
                    case 'edit_lyrics':
                      await _editLyrics(context, cur!, s.durationSecs);
                    case 'eq':
                      await Navigator.of(context).push(MaterialPageRoute(builder: (_) => const EqualizerScreen()));
                    case 'sleep':
                      await _sleepTimer(context);
                  }
                },
                itemBuilder: (context) {
                  final floating = AppScope.of(context).floating;
                  PopupMenuItem<String> item(String v, IconData icon, String label) =>
                      PopupMenuItem(value: v, child: ListTile(leading: Icon(icon), title: Text(label), contentPadding: EdgeInsets.zero));
                  return [
                    if (cur?.trackId != null) item('radio', Icons.radio, 'Start radio from this song'),
                    if (cur?.trackId != null) item('edit_lyrics', Icons.edit_note, 'Edit lyrics'),
                    if (MiniLyricsMode.supported) item('mini', Icons.picture_in_picture_alt_outlined, 'Mini lyrics window'),
                    if (FloatingLyricsService.supported)
                      item('floating', Icons.picture_in_picture_alt_outlined,
                          floating.enabled ? 'Hide floating lyrics' : 'Floating lyrics'),
                    item('eq', Icons.equalizer, 'Equalizer'),
                    item('sleep', s.sleepActive ? Icons.bedtime : Icons.bedtime_outlined,
                        s.sleepActive ? 'Sleep timer (on)' : 'Sleep timer'),
                  ];
                },
              ),
            ],
          ),
          body: cur == null
              ? const Center(child: Text('Nothing playing'))
              : _body(context, c, layout, cur, s, settings, pos, duration, showLyrics),
        );
      },
    );
  }

  Widget _cover(BuildContext context, PlayerController c, LayoutPrefs layout, core.QueueEntryDto cur) =>
      LayoutBuilder(builder: (context, box) {
        final side = box.biggest.shortestSide;
        return Artwork(trackId: cur.trackId, bytes: c.artwork, radius: layout.coverRadius(side.isFinite ? side : 96));
      });

  Widget _lyrics(PlayerController c, core.StatusDto s) => s.trackId == null
      ? const SizedBox.shrink()
      : LyricsView(key: ValueKey(_lyricsVersion), trackId: s.trackId!, position: s.positionSecs, onSeek: c.seek);

  Widget _body(
    BuildContext context,
    PlayerController c,
    LayoutPrefs layout,
    core.QueueEntryDto cur,
    core.StatusDto s,
    core.SettingsDto? settings,
    double pos,
    double duration,
    bool showLyrics,
  ) {
    final t = Theme.of(context).textTheme;
    final scheme = Theme.of(context).colorScheme;
    final upNext = layout.showUpNext && s.queueIndex != null && s.queueIndex! + 1 < c.queue.length
        ? c.queue[s.queueIndex! + 1]
        : null;

    final titles = Column(crossAxisAlignment: CrossAxisAlignment.stretch, mainAxisSize: MainAxisSize.min, children: [
      Text(cur.title, style: t.headlineSmall, textAlign: TextAlign.center, maxLines: 2, overflow: TextOverflow.ellipsis),
      const SizedBox(height: 4),
      Text([cur.artist, cur.album].whereType<String>().join(' — '),
          style: t.titleSmall, textAlign: TextAlign.center, maxLines: 1, overflow: TextOverflow.ellipsis),
    ]);

    final transport = Column(mainAxisSize: MainAxisSize.min, children: [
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
        if (layout.showShuffleRepeat)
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
        if (layout.showShuffleRepeat)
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
      if (upNext != null)
        Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Text('Up next: ${upNext.title}${upNext.artist == null ? '' : ' · ${upNext.artist}'}',
              style: t.bodySmall, textAlign: TextAlign.center, maxLines: 1, overflow: TextOverflow.ellipsis),
        ),
      if (layout.showOutputInfo && cur.trackId != null) _FeaturesLine(trackId: cur.trackId!),
      if (layout.showOutputInfo && s.sampleRate != null)
        Padding(
          padding: const EdgeInsets.only(top: 4),
          child: Text('Output ${(s.sampleRate! / 1000).toStringAsFixed(1)} kHz · ${s.device ?? ''}',
              style: t.labelSmall, textAlign: TextAlign.center),
        ),
    ]);

    /// Small cover with the titles beside it (lyrics and queue styles).
    Widget header(double size) => Row(children: [
          SizedBox.square(dimension: size, child: _cover(context, c, layout, cur)),
          const SizedBox(width: 16),
          Expanded(
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              Text(cur.title, style: t.titleLarge, maxLines: 2, overflow: TextOverflow.ellipsis),
              Text([cur.artist, cur.album].whereType<String>().join(' — '),
                  style: t.titleSmall, maxLines: 2, overflow: TextOverflow.ellipsis),
            ]),
          ),
        ]);

    final Widget content = switch (layout.nowPlaying) {
      NowPlayingStyle.cover => LayoutBuilder(builder: (context, box) {
          final side = box.maxWidth > box.maxHeight * 1.2;
          final art = Center(
            child: AspectRatio(aspectRatio: 1, child: showLyrics ? _lyrics(c, s) : _cover(context, c, layout, cur)),
          );
          final controls = Column(mainAxisAlignment: MainAxisAlignment.center, mainAxisSize: MainAxisSize.min, children: [
            titles,
            const SizedBox(height: 16),
            transport,
          ]);
          return side
              ? Row(children: [Expanded(child: art), const SizedBox(width: 32), Expanded(child: controls)])
              : Column(children: [Expanded(child: art), const SizedBox(height: 16), controls]);
        }),
      NowPlayingStyle.lyrics => Column(children: [
          header(72),
          const SizedBox(height: 16),
          Expanded(child: showLyrics ? _lyrics(c, s) : Center(child: _cover(context, c, layout, cur))),
          const SizedBox(height: 8),
          transport,
        ]),
      NowPlayingStyle.queue => Column(children: [
          header(96),
          const SizedBox(height: 8),
          transport,
          const Divider(height: 24),
          Expanded(child: showLyrics ? _lyrics(c, s) : QueueList(controller: c, fromCurrent: true)),
        ]),
    };

    return DecoratedBox(
      decoration: BoxDecoration(
        gradient: layout.tintedBackground
            ? LinearGradient(
                begin: Alignment.topCenter,
                end: Alignment.bottomCenter,
                colors: [scheme.primaryContainer.withValues(alpha: 0.55), scheme.surface],
              )
            : null,
      ),
      child: Padding(padding: const EdgeInsets.all(24), child: content),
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
          builder: (context, _) => QueueList(controller: c, scroll: scroll),
        ),
      ),
    );
  }
}

/// The play queue: drag to reorder, swipe to remove, tap to jump.
class QueueList extends StatelessWidget {
  const QueueList({super.key, required this.controller, this.scroll, this.fromCurrent = false});

  final PlayerController controller;
  final ScrollController? scroll;

  /// Start at the playing track (inline "up next" list) instead of the top of the queue.
  final bool fromCurrent;

  @override
  Widget build(BuildContext context) {
    final c = controller;
    final first = fromCurrent ? (c.status.queueIndex ?? 0) : 0;
    final count = (c.queue.length - first).clamp(0, c.queue.length);
    return ReorderableListView.builder(
      scrollController: scroll,
      itemCount: count,
      onReorder: (from, to) async {
        if (to > from) to -= 1;
        core.moveInQueue(from: from + first, to: to + first);
        await c.refreshQueue();
      },
      itemBuilder: (context, j) {
        final i = j + first;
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

/// "128 BPM · A minor (8A) · energy 72 %" once the track has been analysed.
class _FeaturesLine extends StatelessWidget {
  const _FeaturesLine({required this.trackId});

  final int trackId;

  @override
  Widget build(BuildContext context) => FutureBuilder<core.TrackFeaturesDto?>(
        key: ValueKey(trackId),
        future: core.trackFeatures(trackId: trackId),
        builder: (context, snap) {
          final line = featuresLine(snap.data);
          if (line == null) return const SizedBox.shrink();
          return Padding(
            padding: const EdgeInsets.only(top: 4),
            child: Text(line, style: Theme.of(context).textTheme.labelSmall, textAlign: TextAlign.center),
          );
        },
      );
}
