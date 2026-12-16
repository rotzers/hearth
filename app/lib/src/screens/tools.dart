import 'package:flutter/material.dart';

import '../app.dart';
import '../rust/api/hearth.dart' as core;
import '../widgets/common.dart';
import 'album.dart';
import 'track_list.dart';

/// Library maintenance: a health overview plus the slow jobs (loudness, quality, verification).
/// Jobs report progress through the controller's banner ("job_progress" events).
class ToolsScreen extends StatefulWidget {
  const ToolsScreen({super.key});

  @override
  State<ToolsScreen> createState() => _ToolsScreenState();
}

class _ToolsScreenState extends State<ToolsScreen> {
  Future<core.HealthDto>? _health;
  Future<core.CoverageDto>? _coverage;
  String? _running;

  @override
  void initState() {
    super.initState();
    _health = core.healthReport();
    _coverage = core.analysisCoverage();
  }

  Future<void> _run(String name, Future<void> Function() job) async {
    if (_running != null) return;
    setState(() => _running = name);
    try {
      await job();
    } catch (e) {
      if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('$name failed: $e')));
    } finally {
      if (mounted) setState(() => _running = null);
    }
  }

  void _showFindings(String title, String empty, List<core.FindingDto> found) {
    Navigator.of(context).push(MaterialPageRoute(
      builder: (_) => Scaffold(
        appBar: AppBar(title: Text(title)),
        body: found.isEmpty
            ? Center(child: Text(empty))
            : ListView(children: [
                for (final f in found)
                  ListTile(
                    title: Text(f.track.title),
                    subtitle: Text('${f.track.artists.join(', ')}\n${f.detail}'),
                    isThreeLine: true,
                  ),
              ]),
      ),
    ));
  }

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    final busy = _running != null;
    return Scaffold(
      appBar: AppBar(title: const Text('Library tools')),
      body: ListView(children: [
        ValueListenableBuilder<String?>(
          valueListenable: c.scanMessage,
          builder: (_, msg, __) => busy ? ListTile(leading: const CircularProgressIndicator(), title: Text(msg ?? '$_running…')) : const SizedBox.shrink(),
        ),
        FutureBuilder<core.CoverageDto>(
          future: _coverage,
          builder: (context, snap) {
            final cov = snap.data;
            final left = cov == null ? null : cov.total - cov.analyzed;
            final analysing = _running == 'Sound analysis';
            return ListTile(
              leading: const Icon(Icons.multitrack_audio),
              title: const Text('Analyse sound'),
              subtitle: Text([
                'Tempo, key and energy for radio, "sounds like", smart playlists and duplicate finding. '
                    'Runs on this device; nothing is uploaded.',
                if (cov != null) '${cov.analyzed} of ${cov.total} tracks done.',
              ].join(' ')),
              isThreeLine: true,
              enabled: analysing || (!busy && left != 0),
              trailing: analysing
                  ? const TextButton(onPressed: core.cancelJobs, child: Text('Stop'))
                  : null,
              onTap: analysing
                  ? null
                  : () => _run('Sound analysis', () async {
                        final r = await core.analyzeLibrary(threads: 0);
                        if (!mounted) return;
                        ScaffoldMessenger.of(this.context).showSnackBar(SnackBar(
                          content: Text('${r.analyzed} tracks analysed${r.failed.isEmpty ? '' : ', ${r.failed.length} failed'}'),
                        ));
                        setState(() => _coverage = core.analysisCoverage());
                      }),
            );
          },
        ),
        ListTile(
          leading: const Icon(Icons.fingerprint),
          title: const Text('Same recording, different files'),
          subtitle: const Text('Duplicates found by sound, whatever their tags or format (needs sound analysis)'),
          enabled: !busy,
          onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const DuplicatesScreen(bySound: true))),
        ),
        ListTile(
          leading: const Icon(Icons.graphic_eq),
          title: const Text('Measure loudness'),
          subtitle: const Text('Computes ReplayGain for tracks that have none, album by album, and writes the tags'),
          enabled: !busy,
          onTap: () => _run('Loudness scan', () async {
            final r = await core.scanLoudness(onlyMissing: true, writeTags: true);
            if (!mounted) return;
            ScaffoldMessenger.of(this.context).showSnackBar(SnackBar(
              content: Text('${r.tracksScanned} tracks measured, ${r.tagsWritten} tagged'
                  '${r.failed.isEmpty ? '' : ', ${r.failed.length} failed'}'),
            ));
            setState(() => _health = core.healthReport());
          }),
        ),
        ListTile(
          leading: const Icon(Icons.manage_search),
          title: const Text('Find fake lossless files'),
          subtitle: const Text('Spectrum check for FLAC/WAV/ALAC files that were converted from MP3 or AAC'),
          enabled: !busy,
          onTap: () => _run('Quality check', () async {
            final found = await core.findFakeLossless();
            if (mounted) _showFindings('Likely transcodes', 'No suspicious files found', found);
          }),
        ),
        ListTile(
          leading: const Icon(Icons.fact_check_outlined),
          title: const Text('Verify files'),
          subtitle: const Text('Decodes every track to find damaged or truncated files. Slow on large libraries'),
          enabled: !busy,
          onTap: () => _run('Verification', () async {
            final found = await core.verifyLibrary();
            if (mounted) _showFindings('Damaged files', 'Every file decoded cleanly', found);
          }),
        ),
        const Divider(),
        FutureBuilder<core.HealthDto>(
          future: _health,
          builder: (context, snap) {
            final h = snap.data;
            if (h == null) return const Padding(padding: EdgeInsets.all(24), child: Center(child: CircularProgressIndicator()));
            Widget albums(String title, IconData icon, List<core.AlbumDto> list) => ExpansionTile(
                  leading: Icon(icon),
                  title: Text('$title (${list.length})'),
                  children: [
                    for (final a in list)
                      ListTile(
                        title: Text(a.title),
                        subtitle: Text(a.albumArtist),
                        onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => AlbumScreen(album: a))),
                      ),
                  ],
                );
            return Column(children: [
              albums('Albums without artwork', Icons.image_not_supported_outlined, h.albumsMissingArtwork),
              albums('Albums with missing track numbers', Icons.format_list_numbered, h.albumsMissingTrackNumbers),
              ExpansionTile(
                leading: const Icon(Icons.layers_outlined),
                title: Text('Albums mixing formats (${h.albumsMixedFormats.length})'),
                children: [
                  for (final m in h.albumsMixedFormats)
                    ListTile(title: Text(m.album.title), subtitle: Text(m.formats.join(' + '))),
                ],
              ),
              ExpansionTile(
                leading: const Icon(Icons.label_off_outlined),
                title: Text('Tracks missing artist or album (${h.tracksMissingTags.length})'),
                children: [
                  if (h.tracksMissingTags.isNotEmpty)
                    ListTile(
                      leading: const Icon(Icons.edit),
                      title: const Text('Edit tags of all of these'),
                      onTap: () => showTagEditor(context, h.tracksMissingTags),
                    ),
                  for (final tr in h.tracksMissingTags.take(200)) ListTile(title: Text(tr.title), subtitle: Text(tr.path)),
                ],
              ),
              ListTile(leading: const Icon(Icons.volume_up_outlined), title: Text('${h.tracksWithoutReplaygain} tracks without loudness data')),
              ListTile(leading: const Icon(Icons.copy_all_outlined), title: Text('${h.duplicateGroups} groups of duplicates')),
            ]);
          },
        ),
      ]),
    );
  }
}
