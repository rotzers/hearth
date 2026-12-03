import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';

import '../app.dart';
import '../controller.dart';
import '../floating_lyrics.dart';
import '../rust/api/waveline.dart' as core;
import '../theme.dart';
import 'equalizer.dart';
import 'layout_settings.dart';
import 'sync.dart';
import 'tools.dart';

class SettingsScreen extends StatefulWidget {
  const SettingsScreen({super.key});

  @override
  State<SettingsScreen> createState() => _SettingsScreenState();
}

class _SettingsScreenState extends State<SettingsScreen> {
  core.ScanOptionsDto? _scan;
  bool _onlineLyrics = false;
  bool _lyricsInMeta = false;
  core.RemoteInfoDto? _remote = core.remoteInfo();
  double? _bookmarkMin;

  @override
  void initState() {
    super.initState();
    core.getScanOptions().then((o) => setState(() => _scan = o));
    core.getOnlineLyrics().then((v) => setState(() => _onlineLyrics = v));
    core.getLyricsInMetadata().then((v) => setState(() => _lyricsInMeta = v));
    core.getBookmarkMinSecs().then((v) => setState(() => _bookmarkMin = v));
  }

  Future<void> _saveScan(core.ScanOptionsDto o, {bool rescan = true}) async {
    await core.setScanOptions(options: o);
    setState(() => _scan = o);
    if (rescan) await core.scanLibrary();
  }

  core.ScanOptionsDto _copyScan(
    core.ScanOptionsDto o, {
    List<String>? roots,
    List<String>? hidden,
    double? minDuration,
    List<String>? separators,
    List<String>? exceptions,
  }) =>
      core.ScanOptionsDto(
        roots: roots ?? o.roots,
        hidden: hidden ?? o.hidden,
        minDurationSecs: minDuration ?? o.minDurationSecs,
        respectNomedia: o.respectNomedia,
        artistSeparators: separators ?? o.artistSeparators,
        artistExceptions: exceptions ?? o.artistExceptions,
      );

  Future<void> _artistSplitting(BuildContext context, core.ScanOptionsDto scan) async {
    // Separators are shown with their spaces made visible, since " & " and "&" differ.
    String show(String s) => s.replaceAll(' ', '·');
    String unshow(String s) => s.replaceAll('·', ' ');
    final seps = TextEditingController(text: scan.artistSeparators.map(show).join('\n'));
    final exc = TextEditingController(text: scan.artistExceptions.join('\n'));
    final save = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Multiple artists'),
        content: SingleChildScrollView(
          child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.start, children: [
            const Text('A tag like "Artist A feat. Artist B" lists the track under both artists.'),
            const SizedBox(height: 12),
            TextField(
              controller: seps,
              maxLines: 6,
              decoration: const InputDecoration(
                labelText: 'Split at (one per line, · = space)',
                border: OutlineInputBorder(),
              ),
            ),
            const SizedBox(height: 12),
            TextField(
              controller: exc,
              maxLines: 5,
              decoration: const InputDecoration(
                labelText: 'Never split these names',
                hintText: 'AC/DC\nSimon & Garfunkel',
                border: OutlineInputBorder(),
              ),
            ),
          ]),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(ctx, false), child: const Text('Cancel')),
          FilledButton(onPressed: () => Navigator.pop(ctx, true), child: const Text('Save and re-read tags')),
        ],
      ),
    );
    if (save != true) return;
    await _saveScan(_copyScan(
      scan,
      separators: seps.text.split('\n').map(unshow).where((s) => s.isNotEmpty).toList(),
      exceptions: exc.text.split('\n').map((s) => s.trim()).where((s) => s.isNotEmpty).toList(),
    ), rescan: false);
    await core.rereadAllTags();
  }

  Future<void> _restore(BuildContext context, String musicHere) async {
    final picked = await FilePicker.platform.pickFiles(type: FileType.any);
    final path = picked?.files.single.path;
    if (path == null || !context.mounted) return;
    final from = TextEditingController();
    final to = TextEditingController(text: musicHere);
    final go = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Restore backup?'),
        content: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.start, children: [
          const Text('Your current library, history, playlists and settings here are replaced by the backup\'s. '
              'Back up first if you might want them.'),
          const SizedBox(height: 16),
          const Text('Backup from another device? Say where its music folder is on this one '
              '(leave the first box empty if the paths are the same):'),
          TextField(
            controller: from,
            decoration: const InputDecoration(labelText: 'Music folder in the backup', hintText: '/storage/emulated/0/Music'),
          ),
          TextField(controller: to, decoration: const InputDecoration(labelText: 'Same music on this device')),
        ]),
        actions: [
          TextButton(onPressed: () => Navigator.pop(ctx, false), child: const Text('Cancel')),
          FilledButton(onPressed: () => Navigator.pop(ctx, true), child: const Text('Restore')),
        ],
      ),
    );
    if (go != true || !context.mounted) return;
    try {
      await core.stageRestore(backupPath: path, remap: [core.PathRemapDto(from: from.text.trim(), to: to.text.trim())]);
      if (!context.mounted) return;
      await showDialog<void>(
        context: context,
        builder: (ctx) => AlertDialog(
          title: const Text('Restart to finish'),
          content: const Text('Close Waveline completely and open it again. The backup is applied as it starts.'),
          actions: [TextButton(onPressed: () => Navigator.pop(ctx), child: const Text('OK'))],
        ),
      );
    } catch (e) {
      if (context.mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('$e')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.of(context);
    final c = scope.controller;
    final theme = scope.theme;
    final scan = _scan;
    final t = Theme.of(context).textTheme;
    return ListenableBuilder(
      listenable: Listenable.merge([c, theme]),
      builder: (context, _) {
        final s = c.settings;
        return ListView(children: [
          _Header('Library', t),
          if (scan != null) ...[
            for (final r in scan.roots)
              ListTile(
                leading: const Icon(Icons.folder),
                title: Text(r),
                trailing: IconButton(
                  tooltip: 'Remove folder',
                  icon: const Icon(Icons.close),
                  onPressed: () => _saveScan(_copyScan(scan, roots: [...scan.roots]..remove(r))),
                ),
              ),
            ListTile(
              leading: const Icon(Icons.create_new_folder_outlined),
              title: const Text('Add music folder'),
              onTap: () async {
                final dir = await FilePicker.platform.getDirectoryPath();
                if (dir != null && !scan.roots.contains(dir)) await _saveScan(_copyScan(scan, roots: [...scan.roots, dir]));
              },
            ),
            for (final h in scan.hidden)
              ListTile(
                leading: const Icon(Icons.visibility_off_outlined),
                title: Text(h),
                subtitle: const Text('Hidden folder'),
                trailing: IconButton(
                  tooltip: 'Show again',
                  icon: const Icon(Icons.close),
                  onPressed: () => _saveScan(_copyScan(scan, hidden: [...scan.hidden]..remove(h))),
                ),
              ),
            ListTile(
              leading: const Icon(Icons.visibility_off_outlined),
              title: const Text('Hide a folder'),
              onTap: () async {
                final dir = await FilePicker.platform.getDirectoryPath();
                if (dir != null) await _saveScan(_copyScan(scan, hidden: [...scan.hidden, dir]));
              },
            ),
            ListTile(
              title: Text('Ignore tracks shorter than ${scan.minDurationSecs.round()} s'),
              subtitle: Slider(
                min: 0,
                max: 120,
                divisions: 24,
                value: scan.minDurationSecs.clamp(0.0, 120.0),
                onChanged: (v) => setState(() => _scan = _copyScan(scan, minDuration: v)),
                onChangeEnd: (v) => _saveScan(_copyScan(scan, minDuration: v)),
              ),
            ),
            ListTile(leading: const Icon(Icons.refresh), title: const Text('Rescan library'), onTap: core.scanLibrary),
            ListTile(
              leading: const Icon(Icons.health_and_safety_outlined),
              title: const Text('Library tools'),
              subtitle: const Text('Health report, loudness scan, fake-lossless and damaged-file checks'),
              onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const ToolsScreen())),
            ),
            ListTile(
              leading: const Icon(Icons.backup_outlined),
              title: const Text('Back up library'),
              subtitle: const Text('Play history, ratings, playlists, EQ presets and settings in one file'),
              onTap: () async {
                final dest = await FilePicker.platform.saveFile(fileName: 'waveline.wlbackup');
                if (dest != null) await core.backupLibrary(destPath: dest);
              },
            ),
            ListTile(
              leading: const Icon(Icons.people_outline),
              title: const Text('Multiple artists'),
              subtitle: Text('Split at ${scan.artistSeparators.length} separators; '
                  '${scan.artistExceptions.length} names never split'),
              onTap: () => _artistSplitting(context, scan),
            ),
            ListTile(
              leading: const Icon(Icons.restore),
              title: const Text('Restore from backup…'),
              subtitle: const Text('Replaces this library. Works across devices: point it at where the music is here'),
              onTap: () => _restore(context, scan.roots.isEmpty ? '' : scan.roots.first),
            ),
          ],
          if (s != null) ...[
            _Header('Playback', t),
            ListTile(
              title: Text(s.crossfadeSecs == 0 ? 'Crossfade: off (gapless)' : 'Crossfade: ${s.crossfadeSecs.toStringAsFixed(1)} s'),
              subtitle: Slider(
                min: 0,
                max: 12,
                divisions: 24,
                value: s.crossfadeSecs.clamp(0.0, 12.0),
                onChanged: (v) => c.updateSettings((x) => copySettings(x, crossfadeSecs: v)),
              ),
            ),
            SwitchListTile(
              title: const Text('Smart crossfade'),
              subtitle: const Text('Never crossfade between consecutive tracks of an album'),
              value: s.smartCrossfade,
              onChanged: (v) => c.updateSettings((x) => copySettings(x, smartCrossfade: v)),
            ),
            ListTile(
              title: const Text('Volume normalisation (ReplayGain)'),
              trailing: DropdownButton<String>(
                value: s.replayGainMode,
                onChanged: (v) => c.updateSettings((x) => copySettings(x, replayGainMode: v)),
                items: const [
                  DropdownMenuItem(value: 'off', child: Text('Off')),
                  DropdownMenuItem(value: 'track', child: Text('Track')),
                  DropdownMenuItem(value: 'album', child: Text('Album')),
                  DropdownMenuItem(value: 'smart', child: Text('Smart')),
                ],
              ),
            ),
            ListTile(
              leading: const Icon(Icons.equalizer),
              title: const Text('Equalizer'),
              onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const EqualizerScreen())),
            ),
            SwitchListTile(
              title: const Text('Peak limiter'),
              subtitle: const Text('Prevents clipping from EQ boosts. Adds 2 ms latency'),
              value: s.limiter,
              onChanged: (v) => c.updateSettings((x) => copySettings(x, limiter: v)),
            ),
            ListTile(
              title: Text('Balance ${s.balance == 0 ? 'centre' : s.balance < 0 ? 'left ${(-s.balance * 100).round()}%' : 'right ${(s.balance * 100).round()}%'}'),
              subtitle: Slider(
                min: -1,
                max: 1,
                divisions: 40,
                value: s.balance.clamp(-1.0, 1.0),
                onChanged: (v) => c.updateSettings((x) => copySettings(x, balance: v)),
              ),
            ),
            SwitchListTile(
              title: const Text('Mono'),
              value: s.mono,
              onChanged: (v) => c.updateSettings((x) => copySettings(x, mono: v)),
            ),
            if (_bookmarkMin != null)
              ListTile(
                title: Text(_bookmarkMin! >= 7200
                    ? 'Remember position: off'
                    : 'Remember position in tracks over ${(_bookmarkMin! / 60).round()} min'),
                subtitle: Slider(
                  min: 5,
                  max: 120,
                  divisions: 23,
                  value: (_bookmarkMin! / 60).clamp(5.0, 120.0),
                  onChanged: (v) => setState(() => _bookmarkMin = v >= 120 ? 7200 : v * 60),
                  onChangeEnd: (v) => core.setBookmarkMinSecs(secs: v >= 120 ? 1e9 : v * 60),
                ),
              ),
            SwitchListTile(
              title: const Text('Resume when headphones reconnect'),
              subtitle: const Text('Playback pauses when headphones or Bluetooth disconnect. Within 10 minutes, '
                  'reconnecting the same ones carries on'),
              value: s.resumeOnReconnect,
              onChanged: (v) => c.updateSettings((x) => copySettings(x, resumeOnReconnect: v)),
            ),
            ListTile(
              title: const Text('Shuffle style'),
              trailing: DropdownButton<String>(
                value: s.shuffleMode,
                onChanged: (v) => c.updateSettings((x) => copySettings(x, shuffleMode: v)),
                items: const [
                  DropdownMenuItem(value: 'smart', child: Text('Smart (spread artists)')),
                  DropdownMenuItem(value: 'tracks', child: Text('Truly random')),
                  DropdownMenuItem(value: 'albums', child: Text('Whole albums')),
                ],
              ),
            ),
            ListTile(
              title: Text('Speed ${s.speed.toStringAsFixed(2)}×'),
              subtitle: Slider(
                min: 0.5,
                max: 2,
                divisions: 30,
                value: s.speed.clamp(0.5, 2.0),
                onChanged: (v) => c.updateSettings((x) => copySettings(x, speed: v)),
              ),
              trailing: s.speed == 1 ? null : IconButton(
                tooltip: 'Reset',
                icon: const Icon(Icons.restart_alt),
                onPressed: () => c.updateSettings((x) => copySettings(x, speed: 1)),
              ),
            ),
            ListTile(
              title: Text('Pitch ${s.pitchSemitones == 0 ? 'unchanged' : '${s.pitchSemitones > 0 ? '+' : ''}${s.pitchSemitones.round()} semitones'}'),
              subtitle: Slider(
                min: -12,
                max: 12,
                divisions: 24,
                value: s.pitchSemitones.clamp(-12.0, 12.0),
                onChanged: (v) => c.updateSettings((x) => copySettings(x, pitchSemitones: v)),
              ),
            ),
          ],
          _Header('Lyrics', t),
          SwitchListTile(
            title: const Text('Find lyrics online'),
            subtitle: const Text('Asks LRCLIB for missing lyrics. Sends artist, title, album and length; results are cached'),
            value: _onlineLyrics,
            onChanged: (v) async {
              await core.setOnlineLyrics(enabled: v);
              setState(() => _onlineLyrics = v);
            },
          ),
          if (FloatingLyricsService.supported)
            ListenableBuilder(
              listenable: scope.floating,
              builder: (context, _) => Column(children: [
                SwitchListTile(
                  title: const Text('Floating lyrics'),
                  subtitle: const Text('Over other apps. Drag to move, double-tap to open Waveline, hold to close'),
                  value: scope.floating.enabled,
                  onChanged: (v) => scope.floating.setEnabled(v),
                ),
                SwitchListTile(
                  title: const Text('Lock floating lyrics'),
                  subtitle: const Text('Touches pass through to the app underneath'),
                  value: scope.floating.locked,
                  onChanged: scope.floating.enabled ? scope.floating.setLocked : null,
                ),
              ]),
            ),
          SwitchListTile(
            title: const Text('Lyrics on car and lock-screen displays'),
            subtitle: const Text('Shows the current line as the track title in system media controls'),
            value: _lyricsInMeta,
            onChanged: (v) async {
              await core.setLyricsInMetadata(enabled: v);
              setState(() => _lyricsInMeta = v);
            },
          ),
          _Header('Devices', t),
          ListTile(
            leading: const Icon(Icons.sync),
            title: const Text('Sync between devices'),
            subtitle: const Text('Play counts, ratings, favourites, resume points and playlists. No account or server'),
            onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const SyncScreen())),
          ),
          _Header('Remote control', t),
          SwitchListTile(
            title: const Text('Control from a browser'),
            subtitle: Text(_remote == null
                ? 'Any phone or computer on the same Wi-Fi, with a PIN. Off until you turn it on'
                : 'Open ${_remote!.urls.first} and enter PIN ${_remote!.pin}'),
            value: _remote != null,
            onChanged: (on) async {
              try {
                if (on) {
                  final info = await core.startRemote(port: 8765).catchError((_) => core.startRemote(port: 0));
                  setState(() => _remote = info);
                } else {
                  await core.stopRemote();
                  setState(() => _remote = null);
                }
              } catch (e) {
                if (context.mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('$e')));
              }
            },
          ),
          if (_remote != null)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                SelectableText(_remote!.urls.join('\n'), style: t.bodyLarge),
                const SizedBox(height: 4),
                Text('PIN ${_remote!.pin}', style: t.headlineSmall),
                const SizedBox(height: 4),
                Text('Plain HTTP on your network: others on the same Wi-Fi could see what is playing. '
                    'Turning it off and on makes a new PIN and signs out every browser.', style: t.bodySmall),
              ]),
            ),
          _Header('Appearance', t),
          ListTile(
            title: const Text('Theme'),
            trailing: SegmentedButton<AppThemeMode>(
              segments: const [
                ButtonSegment(value: AppThemeMode.system, label: Text('Auto')),
                ButtonSegment(value: AppThemeMode.light, label: Text('Light')),
                ButtonSegment(value: AppThemeMode.dark, label: Text('Dark')),
                ButtonSegment(value: AppThemeMode.oled, label: Text('OLED')),
              ],
              selected: {theme.mode},
              onSelectionChanged: (v) => theme.setMode(v.first),
            ),
          ),
          ListTile(
            title: const Text('Colours'),
            trailing: DropdownButton<ColorSource>(
              value: theme.source,
              onChanged: (v) => theme.setSource(v!),
              items: const [
                DropdownMenuItem(value: ColorSource.albumArt, child: Text('From album art')),
                DropdownMenuItem(value: ColorSource.wallpaper, child: Text('System / wallpaper')),
                DropdownMenuItem(value: ColorSource.fixed, child: Text('Fixed accent')),
              ],
            ),
          ),
          if (theme.source == ColorSource.fixed)
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: Wrap(spacing: 8, children: [
                for (final col in const [Color(0xFF5B6CFF), Colors.teal, Colors.deepOrange, Colors.pink, Colors.green, Colors.amber])
                  InkWell(
                    onTap: () => theme.setSeed(col),
                    child: CircleAvatar(backgroundColor: col, child: theme.seed.toARGB32() == col.toARGB32() ? const Icon(Icons.check) : null),
                  ),
              ]),
            ),
          ListTile(
            leading: const Icon(Icons.dashboard_customize_outlined),
            title: const Text('Layout'),
            subtitle: const Text('Tabs, Now Playing style, cover shape, text size'),
            onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const LayoutSettingsScreen())),
          ),
          _Header('About', t),
          ListTile(title: const Text('Waveline'), subtitle: Text('Core ${core.coreVersion()} · MPL-2.0')),
        ]);
      },
    );
  }
}

class _Header extends StatelessWidget {
  const _Header(this.text, this.t);

  final String text;
  final TextTheme t;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.fromLTRB(16, 24, 16, 8),
        child: Text(text, style: t.titleSmall?.copyWith(color: Theme.of(context).colorScheme.primary)),
      );
}
