import 'dart:convert';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';

import '../app.dart';
import '../rust/api/waveline.dart' as core;
import '../widgets/common.dart';
import 'track_list.dart';

class PlaylistsScreen extends StatelessWidget {
  const PlaylistsScreen({super.key});

  Future<void> _newSmart(BuildContext context) async {
    final result = await showDialog<(String, String)>(context: context, builder: (_) => const _SmartPlaylistDialog());
    if (result == null) return;
    await core.createPlaylist(name: result.$1, rulesJson: result.$2);
    if (context.mounted) AppScope.of(context).controller.libraryVersion.value++;
  }

  Future<void> _import(BuildContext context) async {
    final picked = await FilePicker.platform.pickFiles(type: FileType.custom, allowedExtensions: ['m3u', 'm3u8']);
    final path = picked?.files.single.path;
    if (path == null) return;
    await core.importPlaylistFile(path: path);
    if (context.mounted) AppScope.of(context).controller.libraryVersion.value++;
  }

  @override
  Widget build(BuildContext context) {
    return LibraryFutureBuilder<List<core.PlaylistDto>>(
      load: core.playlists,
      builder: (context, lists) => ListView(children: [
        Padding(
          padding: const EdgeInsets.all(12),
          child: Wrap(spacing: 8, children: [
            FilledButton.tonalIcon(onPressed: () => _newSmart(context), icon: const Icon(Icons.auto_awesome), label: const Text('New smart playlist')),
            OutlinedButton.icon(onPressed: () => _import(context), icon: const Icon(Icons.file_download_outlined), label: const Text('Import M3U')),
          ]),
        ),
        for (final p in lists)
          ListTile(
            leading: Icon(p.isSmart ? Icons.auto_awesome : Icons.queue_music),
            title: Text(p.name),
            subtitle: p.isSmart ? const Text('Smart playlist') : Text('${p.trackCount} tracks'),
            onTap: () => Navigator.of(context).push(MaterialPageRoute(
              builder: (_) => TrackListScreen(
                title: p.name,
                load: () => core.playlistTracks(playlistId: p.id),
                actions: [
                  IconButton(
                    tooltip: 'Export as M3U8',
                    icon: const Icon(Icons.ios_share),
                    onPressed: () async {
                      final dest = await FilePicker.platform.saveFile(fileName: '${p.name}.m3u8');
                      if (dest != null) await core.exportPlaylistFile(playlistId: p.id, path: dest);
                    },
                  ),
                ],
              ),
            )),
            trailing: IconButton(
              tooltip: 'Delete playlist',
              icon: const Icon(Icons.delete_outline),
              onPressed: () async {
                await core.deletePlaylist(playlistId: p.id);
                if (context.mounted) AppScope.of(context).controller.libraryVersion.value++;
              },
            ),
          ),
      ]),
    );
  }
}

/// A compact rule builder: up to three conditions, all or any, sort and limit.
class _SmartPlaylistDialog extends StatefulWidget {
  const _SmartPlaylistDialog();

  @override
  State<_SmartPlaylistDialog> createState() => _SmartPlaylistDialogState();
}

class _Cond {
  String field = 'genre';
  String op = 'is';
  final value = TextEditingController();
}

class _SmartPlaylistDialogState extends State<_SmartPlaylistDialog> {
  final _name = TextEditingController(text: 'My mix');
  final _conds = [_Cond()];
  bool _all = true;
  String _sort = 'random';
  int _limit = 100;

  static const _fields = {
    'title': 'Title',
    'artist': 'Artist',
    'album': 'Album',
    'genre': 'Genre',
    'year': 'Year',
    'rating': 'Rating',
    'play_count': 'Play count',
    'skip_count': 'Skip count',
    'last_played': 'Last played (days)',
    'added': 'Added (days)',
    'duration_secs': 'Duration (s)',
    'codec': 'Format',
    'bpm': 'Tempo (BPM)',
    'key': 'Key (e.g. Am, F#, 8A)',
    'energy': 'Energy (0–100)',
    'composer': 'Composer',
    'work': 'Work',
    'conductor': 'Conductor',
  };
  static const _ops = {
    'is': 'is',
    'is_not': 'is not',
    'contains': 'contains',
    'not_contains': 'does not contain',
    'greater_than': 'greater than',
    'less_than': 'less than',
    'in_last_days': 'within the last',
    'not_in_last_days': 'not within the last',
    'compatible_with': 'mixes well with (key)',
  };

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: const Text('Smart playlist'),
      content: SizedBox(
        width: 520,
        child: SingleChildScrollView(
          child: Column(mainAxisSize: MainAxisSize.min, children: [
            TextField(controller: _name, decoration: const InputDecoration(labelText: 'Name')),
            const SizedBox(height: 8),
            Row(children: [
              const Text('Match'),
              const SizedBox(width: 8),
              DropdownButton<bool>(value: _all, onChanged: (v) => setState(() => _all = v!), items: const [
                DropdownMenuItem(value: true, child: Text('all')),
                DropdownMenuItem(value: false, child: Text('any')),
              ]),
              const Text(' of these rules'),
            ]),
            for (final c in _conds)
              Row(children: [
                DropdownButton<String>(
                  value: c.field,
                  onChanged: (v) => setState(() => c.field = v!),
                  items: [for (final e in _fields.entries) DropdownMenuItem(value: e.key, child: Text(e.value))],
                ),
                const SizedBox(width: 8),
                DropdownButton<String>(
                  value: c.op,
                  onChanged: (v) => setState(() => c.op = v!),
                  items: [for (final e in _ops.entries) DropdownMenuItem(value: e.key, child: Text(e.value))],
                ),
                const SizedBox(width: 8),
                Expanded(child: TextField(controller: c.value)),
              ]),
            Align(
              alignment: Alignment.centerLeft,
              child: TextButton.icon(
                onPressed: _conds.length < 6 ? () => setState(() => _conds.add(_Cond())) : null,
                icon: const Icon(Icons.add),
                label: const Text('Add rule'),
              ),
            ),
            Row(children: [
              const Text('Order'),
              const SizedBox(width: 8),
              DropdownButton<String>(value: _sort, onChanged: (v) => setState(() => _sort = v!), items: const [
                DropdownMenuItem(value: 'random', child: Text('Random')),
                DropdownMenuItem(value: 'play_count', child: Text('Most played')),
                DropdownMenuItem(value: 'added', child: Text('Recently added')),
                DropdownMenuItem(value: 'year', child: Text('Year')),
                DropdownMenuItem(value: 'title', child: Text('Title')),
              ]),
              const Spacer(),
              const Text('Limit'),
              const SizedBox(width: 8),
              DropdownButton<int>(value: _limit, onChanged: (v) => setState(() => _limit = v!), items: const [
                DropdownMenuItem(value: 25, child: Text('25')),
                DropdownMenuItem(value: 100, child: Text('100')),
                DropdownMenuItem(value: 500, child: Text('500')),
                DropdownMenuItem(value: 100000, child: Text('No limit')),
              ]),
            ]),
          ]),
        ),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
        FilledButton(
          onPressed: () {
            final rules = {
              'match_all': _all,
              'rules': [
                for (final c in _conds.where((c) => c.value.text.trim().isNotEmpty))
                  {
                    'field': c.field,
                    'op': c.op,
                    // Keys stay text ("8" alone would be read as a key number, not Camelot).
                    'value': c.field == 'key' ? c.value.text.trim() : num.tryParse(c.value.text.trim()) ?? c.value.text.trim(),
                  },
              ],
              'limit': _limit,
              'sort': _sort,
              'descending': _sort == 'play_count' || _sort == 'added',
            };
            Navigator.pop(context, (_name.text.trim(), jsonEncode(rules)));
          },
          child: const Text('Create'),
        ),
      ],
    );
  }
}
