import 'package:flutter/material.dart';

import '../app.dart';
import '../rust/api/waveline.dart' as core;

/// Write or fix lyrics for one track.
///
/// * **Text**: edit the raw lyrics (LRC or plain).
/// * **Sync**: play the track and tap as each line starts. Tapping stamps the selected line
///   with the playback position (minus your reaction time) and moves to the next one.
///   Nudge buttons shift every line when the whole file is early or late.
class LyricsEditorScreen extends StatefulWidget {
  const LyricsEditorScreen({super.key, required this.trackId, required this.title, this.durationSecs});

  final int trackId;
  final String title;
  final double? durationSecs;

  @override
  State<LyricsEditorScreen> createState() => _LyricsEditorScreenState();
}

class _Line {
  _Line(this.text, [this.time]);
  String text;
  double? time;
}

class _LyricsEditorScreenState extends State<LyricsEditorScreen> with SingleTickerProviderStateMixin {
  late final TabController _tabs = TabController(length: 2, vsync: this);
  final _text = TextEditingController();
  List<_Line> _lines = [];
  int _cursor = 0;
  bool _loading = true;
  bool _dirty = false;
  String? _source;

  /// Typical tap reaction time; subtracted from each stamp.
  double _reaction = 0.15;

  @override
  void initState() {
    super.initState();
    _tabs.addListener(() {
      if (_tabs.indexIsChanging) return;
      // Keep both views in step when switching.
      if (_tabs.index == 1) {
        _linesFromText();
      } else {
        _textFromLines();
      }
    });
    core.lyrics(trackId: widget.trackId).then((l) {
      if (!mounted) return;
      // Fill the text while still "loading" so the change listener ignores it.
      if (l != null) _text.text = l.synced ? core.linesToLrc(lines: l.lines) : (l.plain ?? '');
      setState(() {
        _loading = false;
        _source = l?.source;
        _dirty = false;
      });
    });
    // setState so PopScope.canPop follows typing.
    _text.addListener(() {
      if (!_dirty && !_loading && mounted) setState(() => _dirty = true);
    });
  }

  @override
  void dispose() {
    _tabs.dispose();
    _text.dispose();
    super.dispose();
  }

  void _linesFromText() {
    final parsed = core.parseLyrics(text: _text.text);
    final lines = parsed.synced
        ? [for (final l in parsed.lines) _Line(l.text, l.timeSecs)]
        : [
            for (final t in (parsed.plain ?? '').split('\n'))
              if (t.trim().isNotEmpty) _Line(t.trim())
          ];
    setState(() {
      _lines = lines;
      _cursor = lines.indexWhere((l) => l.time == null);
      if (_cursor < 0) _cursor = 0;
    });
  }

  void _textFromLines() {
    final timed = _lines.every((l) => l.time != null);
    final text = timed
        ? core.linesToLrc(lines: [for (final l in _lines) core.LyricLineDto(timeSecs: l.time!, text: l.text)])
        : _lines.map((l) => l.time == null ? l.text : '[${core.lrcTimestamp(secs: l.time!)}]${l.text}').join('\n');
    // Only a real change counts as an edit (switching tabs alone shouldn't).
    if (text != _text.text) _text.text = text;
  }

  bool get _isOurTrack => core.status().trackId == widget.trackId;

  void _stamp() {
    if (_lines.isEmpty || _cursor >= _lines.length) return;
    final pos = core.status().positionSecs;
    setState(() {
      _lines[_cursor].time = (pos - _reaction).clamp(0.0, double.infinity);
      _cursor = (_cursor + 1).clamp(0, _lines.length);
      _dirty = true;
    });
  }

  void _undo() {
    if (_cursor == 0) return;
    setState(() {
      _cursor--;
      _lines[_cursor].time = null;
    });
    // Replay from a little before the line we're redoing.
    final prev = _cursor > 0 ? _lines[_cursor - 1].time : 0.0;
    if (prev != null && _isOurTrack) core.seek(positionSecs: (prev - 1).clamp(0.0, double.infinity));
  }

  void _shiftAll(double secs) => setState(() {
        for (final l in _lines) {
          if (l.time != null) l.time = (l.time! + secs).clamp(0.0, double.infinity);
        }
        _dirty = true;
      });

  Future<void> _save(String target) async {
    if (_tabs.index == 1) _textFromLines();
    final parsed = core.parseLyrics(text: _text.text);
    final problems = parsed.synced ? core.checkLyricsTiming(lines: parsed.lines, durationSecs: widget.durationSecs) : <String>[];
    if (problems.isNotEmpty) {
      final go = await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          title: const Text('Timing problems'),
          content: Text(problems.join('\n')),
          actions: [
            TextButton(onPressed: () => Navigator.pop(ctx, false), child: const Text('Keep editing')),
            TextButton(onPressed: () => Navigator.pop(ctx, true), child: const Text('Save anyway')),
          ],
        ),
      );
      if (go != true) return;
    }
    try {
      final saved = await core.saveLyrics(trackId: widget.trackId, text: _text.text, target: target);
      setState(() => _dirty = false);
      if (!mounted) return;
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(
        content: Text(saved == null
            ? 'Lyrics removed'
            : target == 'embedded'
                ? 'Saved in the file\'s tags'
                : 'Saved as a .lrc file next to the track'),
      ));
      Navigator.pop(context, true);
    } catch (e) {
      if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('Could not save: $e')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    return PopScope(
      canPop: !_dirty,
      onPopInvokedWithResult: (didPop, _) async {
        if (didPop) return;
        final leave = await showDialog<bool>(
          context: context,
          builder: (ctx) => AlertDialog(
            title: const Text('Discard changes?'),
            actions: [
              TextButton(onPressed: () => Navigator.pop(ctx, false), child: const Text('Cancel')),
              TextButton(onPressed: () => Navigator.pop(ctx, true), child: const Text('Discard')),
            ],
          ),
        );
        if (leave == true && context.mounted) {
          _dirty = false;
          Navigator.pop(context);
        }
      },
      child: Scaffold(
        appBar: AppBar(
          title: Text(widget.title),
          bottom: TabBar(controller: _tabs, tabs: const [Tab(text: 'Text'), Tab(text: 'Sync')]),
          actions: [
            PopupMenuButton<String>(
              icon: const Icon(Icons.save_outlined),
              tooltip: 'Save',
              onSelected: _save,
              itemBuilder: (_) => [
                PopupMenuItem(
                  value: 'sidecar',
                  child: ListTile(
                    title: const Text('Save as .lrc file'),
                    subtitle: Text(_source == 'sidecar' ? 'Replaces the current .lrc' : 'Works with every format'),
                  ),
                ),
                const PopupMenuItem(
                  value: 'embedded',
                  child: ListTile(title: Text('Save in file tags'), subtitle: Text('Travels with the file')),
                ),
              ],
            ),
          ],
        ),
        body: _loading
            ? const Center(child: CircularProgressIndicator())
            : TabBarView(controller: _tabs, physics: const NeverScrollableScrollPhysics(), children: [
                Padding(
                  padding: const EdgeInsets.all(12),
                  child: TextField(
                    controller: _text,
                    maxLines: null,
                    expands: true,
                    textAlignVertical: TextAlignVertical.top,
                    style: const TextStyle(fontFamily: 'monospace'),
                    decoration: InputDecoration(
                      border: const OutlineInputBorder(),
                      hintText: 'Paste lyrics here, one line per line.\nThen open Sync to time them.',
                      helperText: _source == null ? null : 'Loaded from: $_source',
                    ),
                  ),
                ),
                ListenableBuilder(listenable: c, builder: (context, _) => _syncView(context)),
              ]),
      ),
    );
  }

  Widget _syncView(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final s = core.status();
    final ours = s.trackId == widget.trackId;
    // Line currently heard, for the preview highlight.
    var heard = -1;
    if (ours) {
      for (var i = 0; i < _lines.length; i++) {
        final t = _lines[i].time;
        if (t != null && t <= s.positionSecs) heard = i;
      }
    }
    return Column(children: [
      if (!ours)
        MaterialBanner(
          content: const Text('Play this track to time the lines.'),
          actions: [
            TextButton(
              onPressed: () => AppScope.of(context).controller.playTracks([widget.trackId], 0),
              child: const Text('Play'),
            ),
          ],
        ),
      Expanded(
        child: _lines.isEmpty
            ? const Center(child: Text('No lines yet. Add text in the Text tab.'))
            : ListView.builder(
                itemCount: _lines.length,
                itemBuilder: (context, i) {
                  final l = _lines[i];
                  final selected = i == _cursor;
                  return ListTile(
                    dense: true,
                    selected: selected,
                    selectedTileColor: scheme.primaryContainer,
                    leading: SizedBox(
                      width: 72,
                      child: Text(l.time == null ? '--:--.--' : core.lrcTimestamp(secs: l.time!),
                          style: const TextStyle(fontFamily: 'monospace')),
                    ),
                    title: Text(
                      l.text,
                      style: TextStyle(fontWeight: i == heard ? FontWeight.w700 : null, color: i == heard ? scheme.primary : null),
                    ),
                    onTap: () {
                      setState(() => _cursor = i);
                      if (l.time != null && ours) core.seek(positionSecs: l.time!);
                    },
                    onLongPress: () => setState(() {
                      l.time = null;
                      _dirty = true;
                    }),
                  );
                },
              ),
      ),
      const Divider(height: 1),
      Padding(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 4),
        child: Row(children: [
          const Text('Shift all'),
          for (final d in const [-0.5, -0.1, 0.1, 0.5])
            TextButton(onPressed: () => _shiftAll(d), child: Text('${d > 0 ? '+' : ''}${d.toStringAsFixed(1)}s')),
          const Spacer(),
          Tooltip(
            message: 'Reaction time subtracted from each tap',
            child: DropdownButton<double>(
              value: _reaction,
              onChanged: (v) => setState(() => _reaction = v!),
              items: [for (final r in const [0.0, 0.1, 0.15, 0.25, 0.35]) DropdownMenuItem(value: r, child: Text('−${r.toStringAsFixed(2)}s'))],
            ),
          ),
        ]),
      ),
      SafeArea(
        top: false,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(12, 0, 12, 12),
          child: Row(children: [
            IconButton(
              tooltip: 'Back 3 s',
              icon: const Icon(Icons.replay),
              onPressed: ours ? () => core.seek(positionSecs: (s.positionSecs - 3).clamp(0.0, double.infinity)) : null,
            ),
            IconButton(
              tooltip: s.state == 'playing' ? 'Pause' : 'Play',
              icon: Icon(s.state == 'playing' ? Icons.pause : Icons.play_arrow),
              onPressed: ours ? core.togglePause : null,
            ),
            IconButton(tooltip: 'Undo last tap', icon: const Icon(Icons.undo), onPressed: _cursor > 0 ? _undo : null),
            const SizedBox(width: 8),
            Expanded(
              child: FilledButton.icon(
                style: FilledButton.styleFrom(minimumSize: const Size.fromHeight(56)),
                icon: const Icon(Icons.touch_app),
                label: Text(_cursor < _lines.length ? 'Tap: line ${_cursor + 1}' : 'All lines timed'),
                onPressed: ours && s.state == 'playing' && _cursor < _lines.length ? _stamp : null,
              ),
            ),
          ]),
        ),
      ),
    ]);
  }
}
