import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' show AnyhowException;
import 'package:shared_preferences/shared_preferences.dart';

import '../rust/api/waveline.dart' as core;

/// Sync listening history, ratings, favourites, resume points and playlists between devices,
/// with no account or server: through a shared folder, directly over Wi-Fi, or by file.
class SyncScreen extends StatefulWidget {
  const SyncScreen({super.key});

  /// Run at app start when a shared folder is set (cheap when nothing changed).
  static Future<void> syncFolderOnStart() async {
    final prefs = await SharedPreferences.getInstance();
    final dir = prefs.getString('sync_folder');
    if (dir == null || !(prefs.getBool('sync_folder_auto') ?? true)) return;
    try {
      await core.syncFolder(dir: dir);
    } catch (e) {
      debugPrint('sync folder: $e');
    }
  }

  @override
  State<SyncScreen> createState() => _SyncScreenState();
}

String describe(core.SyncReportDto r) {
  final parts = [
    if (r.playsAdded > 0) '${r.playsAdded} plays',
    if (r.marksUpdated > 0) '${r.marksUpdated} ratings/favourites',
    if (r.bookmarksUpdated > 0) '${r.bookmarksUpdated} resume points',
    if (r.playlistsAdded > 0) '${r.playlistsAdded} new playlists',
    if (r.playlistsUpdated > 0) '${r.playlistsUpdated} playlists updated',
    if (r.playlistsDeleted > 0) '${r.playlistsDeleted} playlists removed',
  ];
  final s = parts.isEmpty ? 'already up to date' : parts.join(', ');
  return r.playsUnmatched > 0 ? '$s (${r.playsUnmatched} plays of songs not on this device)' : s;
}

class _SyncScreenState extends State<SyncScreen> {
  final _name = TextEditingController();
  final _url = TextEditingController();
  final _pin = TextEditingController();
  String? _folder;
  bool _auto = true;
  bool _busy = false;
  String? _result;

  @override
  void initState() {
    super.initState();
    core.getDeviceName().then((n) => setState(() => _name.text = n));
    SharedPreferences.getInstance().then((p) => setState(() {
          _folder = p.getString('sync_folder');
          _auto = p.getBool('sync_folder_auto') ?? true;
          _url.text = p.getString('sync_peer_url') ?? '';
        }));
  }

  @override
  void dispose() {
    _name.dispose();
    _url.dispose();
    _pin.dispose();
    super.dispose();
  }

  Future<void> _run(Future<String> Function() job) async {
    setState(() {
      _busy = true;
      _result = null;
    });
    try {
      final msg = await job();
      setState(() => _result = msg);
    } catch (e) {
      setState(() => _result = e is AnyhowException ? e.message : '$e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<String> _syncFolder() async {
    final got = await core.syncFolder(dir: _folder!);
    if (got.isEmpty) return 'Up to date. Other devices\' changes appear once your sync tool has copied their files.';
    return got.map((d) => '${d.deviceName}: ${describe(d.received)}').join('\n');
  }

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    Widget header(String s) => Padding(
          padding: const EdgeInsets.fromLTRB(16, 24, 16, 8),
          child: Text(s, style: t.titleSmall?.copyWith(color: Theme.of(context).colorScheme.primary)),
        );
    return Scaffold(
      appBar: AppBar(title: const Text('Sync between devices')),
      body: AbsorbPointer(
        absorbing: _busy,
        child: ListView(children: [
          if (_busy) const LinearProgressIndicator(),
          if (_result != null)
            Card(
              margin: const EdgeInsets.all(12),
              child: Padding(padding: const EdgeInsets.all(12), child: Text(_result!)),
            ),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
            child: TextField(
              controller: _name,
              decoration: const InputDecoration(labelText: 'This device\'s name', helperText: 'Shown on your other devices'),
              onSubmitted: (v) => core.setDeviceName(name: v),
              onTapOutside: (_) => core.setDeviceName(name: _name.text),
            ),
          ),
          const Padding(
            padding: EdgeInsets.fromLTRB(16, 16, 16, 0),
            child: Text('Songs are matched by their tags, so different file formats and folder layouts on each '
                'device are fine. Playlists keep songs a device doesn\'t have, ready for when it does.'),
          ),
          header('Shared folder'),
          const Padding(
            padding: EdgeInsets.symmetric(horizontal: 16),
            child: Text('Pick a folder that Syncthing, Nextcloud, Dropbox or similar keeps the same on all your '
                'devices. Each device writes its own file there and reads the others\'.'),
          ),
          ListTile(
            leading: const Icon(Icons.folder_shared_outlined),
            title: Text(_folder ?? 'Choose folder…'),
            onTap: () async {
              final dir = await FilePicker.platform.getDirectoryPath();
              if (dir == null) return;
              (await SharedPreferences.getInstance()).setString('sync_folder', dir);
              setState(() => _folder = dir);
            },
          ),
          SwitchListTile(
            title: const Text('Sync when Waveline starts'),
            value: _auto,
            onChanged: _folder == null
                ? null
                : (v) async {
                    (await SharedPreferences.getInstance()).setBool('sync_folder_auto', v);
                    setState(() => _auto = v);
                  },
          ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: Align(
              alignment: Alignment.centerLeft,
              child: FilledButton.icon(
                onPressed: _folder == null ? null : () => _run(_syncFolder),
                icon: const Icon(Icons.sync),
                label: const Text('Sync now'),
              ),
            ),
          ),
          header('Directly over Wi-Fi'),
          const Padding(
            padding: EdgeInsets.symmetric(horizontal: 16),
            child: Text('On the other device, turn on Settings → Remote control and enter its address and PIN here. '
                'Both devices end up with everything.'),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
            child: Row(children: [
              Expanded(
                flex: 3,
                child: TextField(
                  controller: _url,
                  keyboardType: TextInputType.url,
                  decoration: const InputDecoration(labelText: 'Address', hintText: 'http://192.168.1.20:8765'),
                ),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: TextField(
                  controller: _pin,
                  keyboardType: TextInputType.number,
                  maxLength: 6,
                  decoration: const InputDecoration(labelText: 'PIN', counterText: ''),
                ),
              ),
            ]),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
            child: Align(
              alignment: Alignment.centerLeft,
              child: FilledButton.icon(
                onPressed: () => _run(() async {
                  (await SharedPreferences.getInstance()).setString('sync_peer_url', _url.text.trim());
                  final r = await core.syncWithDevice(url: _url.text, pin: _pin.text);
                  return 'Here, from ${r.deviceName}: ${describe(r.received)}\n'
                      'On ${r.deviceName}: ${r.sent == null ? '—' : describe(r.sent!)}';
                }),
                icon: const Icon(Icons.wifi),
                label: const Text('Sync now'),
              ),
            ),
          ),
          header('By file'),
          ListTile(
            leading: const Icon(Icons.upload_file),
            title: const Text('Save sync file…'),
            subtitle: const Text('Carry it to another device and open it there'),
            onTap: () => _run(() async {
              final dir = await FilePicker.platform.getDirectoryPath();
              if (dir == null) return 'Cancelled';
              final name = _name.text.trim().isEmpty ? 'waveline' : _name.text.trim().replaceAll(RegExp(r'[^\w\- ]'), '_');
              final path = '$dir/$name.waveline-sync.json';
              await core.exportSyncFile(path: path);
              return 'Saved $path';
            }),
          ),
          ListTile(
            leading: const Icon(Icons.download),
            title: const Text('Open sync file…'),
            onTap: () => _run(() async {
              final picked = await FilePicker.platform.pickFiles(type: FileType.any);
              final path = picked?.files.single.path;
              if (path == null) return 'Cancelled';
              return describe(await core.importSyncFile(path: path));
            }),
          ),
          const SizedBox(height: 24),
        ]),
      ),
    );
  }
}
