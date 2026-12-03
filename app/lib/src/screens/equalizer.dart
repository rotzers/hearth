import 'dart:io';
import 'dart:math' as math;

import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';

import '../rust/api/waveline.dart' as core;

class EqualizerScreen extends StatefulWidget {
  const EqualizerScreen({super.key});

  @override
  State<EqualizerScreen> createState() => _EqualizerScreenState();
}

class _EqualizerScreenState extends State<EqualizerScreen> {
  core.EqDto? _eq;
  List<core.EqDto> _presets = const [];
  core.EqProfilesDto? _profiles;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final eq = await core.currentEq();
    final presets = await core.eqPresets();
    final profiles = await core.getEqProfiles();
    setState(() {
      _eq = eq;
      _presets = presets;
      _profiles = profiles;
    });
  }

  core.EqDto _copy(core.EqDto e, {String? name, bool? enabled, double? preampDb, bool? autoPreamp, List<core.EqBandDto>? bands}) => core.EqDto(
        name: name ?? e.name,
        mode: e.mode,
        enabled: enabled ?? e.enabled,
        preampDb: preampDb ?? e.preampDb,
        autoPreamp: autoPreamp ?? e.autoPreamp,
        bands: bands ?? e.bands,
      );

  Future<void> _apply(core.EqDto e) async {
    setState(() => _eq = e);
    await core.setEq(eq: e);
  }

  void _setBand(int i, double gain) {
    final e = _eq!;
    final bands = [
      for (final (j, b) in e.bands.indexed)
        j == i ? core.EqBandDto(kind: b.kind, freq: b.freq, gainDb: gain, q: b.q, enabled: b.enabled) : b,
    ];
    _apply(_copy(e, bands: bands, name: 'Custom'));
  }

  Future<void> _import() async {
    final picked = await FilePicker.platform.pickFiles(type: FileType.custom, allowedExtensions: ['txt']);
    final path = picked?.files.single.path;
    if (path == null) return;
    final name = picked!.files.single.name.replaceAll(RegExp(r'\.txt$'), '');
    try {
      final eq = await core.importEqPreset(name: name, text: await File(path).readAsString());
      await _apply(_copy(eq, enabled: true));
      await _load();
    } catch (e) {
      if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('Could not import: $e')));
    }
  }

  Future<void> _save() async {
    final ctl = TextEditingController(text: _eq!.name == 'Custom' ? '' : _eq!.name);
    final name = await showDialog<String>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Save preset'),
        content: TextField(controller: ctl, autofocus: true, decoration: const InputDecoration(labelText: 'Name')),
        actions: [
          TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
          FilledButton(onPressed: () => Navigator.pop(context, ctl.text.trim()), child: const Text('Save')),
        ],
      ),
    );
    if (name == null || name.isEmpty) return;
    final e = _copy(_eq!, name: name);
    await core.saveEqPreset(eq: e);
    await _apply(e);
    await _load();
  }

  String _freqLabel(double f) => f >= 1000 ? '${(f / 1000).toStringAsFixed(f % 1000 == 0 ? 0 : 1)}k' : f.toStringAsFixed(0);

  @override
  Widget build(BuildContext context) {
    final e = _eq;
    return Scaffold(
      appBar: AppBar(title: const Text('Equalizer'), actions: [
        IconButton(tooltip: 'Import AutoEQ / Equalizer APO file', icon: const Icon(Icons.file_open_outlined), onPressed: _import),
        IconButton(tooltip: 'Save preset', icon: const Icon(Icons.save_outlined), onPressed: e == null ? null : _save),
      ]),
      body: e == null
          ? const Center(child: CircularProgressIndicator())
          : ListView(padding: const EdgeInsets.all(16), children: [
              SwitchListTile(
                title: const Text('Equalizer'),
                value: e.enabled,
                onChanged: (v) => _apply(_copy(e, enabled: v)),
              ),
              DropdownButtonFormField<String>(
                decoration: const InputDecoration(labelText: 'Preset'),
                value: _presets.any((p) => p.name == e.name) ? e.name : null,
                items: [for (final p in _presets) DropdownMenuItem(value: p.name, child: Text(p.name))],
                onChanged: (name) {
                  final p = _presets.firstWhere((p) => p.name == name);
                  _apply(_copy(p, enabled: true));
                },
              ),
              const SizedBox(height: 16),
              ListTile(
                contentPadding: EdgeInsets.zero,
                title: Text('Preamp ${e.preampDb.toStringAsFixed(1)} dB'),
                subtitle: Slider(
                  min: -20,
                  max: 12,
                  divisions: 64,
                  value: e.preampDb.clamp(-20.0, 12.0),
                  onChanged: (v) => _apply(_copy(e, preampDb: v)),
                ),
              ),
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                title: const Text('Automatic headroom'),
                subtitle: const Text('Lowers the preamp by the largest boost so the EQ never clips'),
                value: e.autoPreamp,
                onChanged: (v) => _apply(_copy(e, autoPreamp: v)),
              ),
              const SizedBox(height: 8),
              if (e.mode == 'graphic')
                SizedBox(
                  height: 280,
                  child: Row(children: [
                    for (final (i, b) in e.bands.indexed)
                      Expanded(
                        child: Column(children: [
                          Text('${b.gainDb >= 0 ? '+' : ''}${b.gainDb.toStringAsFixed(1)}', style: Theme.of(context).textTheme.labelSmall),
                          Expanded(
                            child: RotatedBox(
                              quarterTurns: 3,
                              child: Slider(min: -15, max: 15, divisions: 60, value: b.gainDb.clamp(-15.0, 15.0), onChanged: (v) => _setBand(i, v)),
                            ),
                          ),
                          Text(_freqLabel(b.freq), style: Theme.of(context).textTheme.labelSmall),
                        ]),
                      ),
                  ]),
                )
              else
                for (final b in e.bands)
                  ListTile(
                    dense: true,
                    leading: Icon(b.enabled ? Icons.tune : Icons.block),
                    title: Text('${b.kind.replaceAll('_', ' ')} · ${_freqLabel(b.freq)} Hz'),
                    trailing: Text('${b.gainDb >= 0 ? '+' : ''}${b.gainDb.toStringAsFixed(1)} dB · Q ${b.q.toStringAsFixed(2)}'),
                  ),
              const SizedBox(height: 16),
              if (e.mode == 'graphic')
                Row(mainAxisAlignment: MainAxisAlignment.end, children: [
                  TextButton(
                    onPressed: () => _apply(_copy(e,
                        name: 'Flat',
                        bands: [for (final b in e.bands) core.EqBandDto(kind: b.kind, freq: b.freq, gainDb: 0, q: b.q, enabled: b.enabled)])),
                    child: const Text('Reset'),
                  ),
                ]),
              if (_profiles != null) ..._autoSwitch(context, _profiles!),
              Text('Tip: import headphone corrections from AutoEQ (ParametricEQ.txt).',
                  style: Theme.of(context).textTheme.bodySmall),
              SizedBox(height: math.max(0, MediaQuery.paddingOf(context).bottom)),
            ]),
    );
  }

  /// Bind saved presets to the output device (headphones vs speakers) or to a genre.
  /// Device beats album beats genre; nothing bound → the EQ above.
  List<Widget> _autoSwitch(BuildContext context, core.EqProfilesDto p) {
    final device = core.status().device;
    Future<void> save(core.EqProfilesDto n) async {
      await core.setEqProfiles(profiles: n);
      setState(() => _profiles = n);
    }

    core.EqProfilesDto copy({List<core.EqBindingDto>? devices, List<core.EqBindingDto>? genres}) =>
        core.EqProfilesDto(devices: devices ?? p.devices, albums: p.albums, genres: genres ?? p.genres);

    Future<String?> pickPreset() => showDialog<String>(
          context: context,
          builder: (ctx) => SimpleDialog(title: const Text('Preset'), children: [
            for (final pr in _presets) SimpleDialogOption(onPressed: () => Navigator.pop(ctx, pr.name), child: Text(pr.name)),
          ]),
        );

    return [
      const Divider(height: 32),
      Text('Switch automatically', style: Theme.of(context).textTheme.titleSmall),
      Text('Currently using: ${core.eqSource() == 'device' ? 'device preset' : core.eqSource() == 'track' ? 'album/genre preset' : 'the EQ above'}',
          style: Theme.of(context).textTheme.bodySmall),
      for (final (kind, list) in [('Device', p.devices), ('Genre', p.genres), ('Album', p.albums)])
        for (final b in list)
          ListTile(
            contentPadding: EdgeInsets.zero,
            leading: Icon(kind == 'Device' ? Icons.headphones : kind == 'Genre' ? Icons.category_outlined : Icons.album),
            title: Text(b.key),
            subtitle: Text('$kind → ${b.preset}'),
            trailing: IconButton(
              icon: const Icon(Icons.close),
              onPressed: () => save(core.EqProfilesDto(
                devices: [...p.devices]..remove(b),
                albums: [...p.albums]..remove(b),
                genres: [...p.genres]..remove(b),
              )),
            ),
          ),
      if (device != null && _presets.isNotEmpty)
        TextButton.icon(
          icon: const Icon(Icons.headphones),
          label: Text('Use a preset whenever "$device" is the output'),
          onPressed: () async {
            final preset = await pickPreset();
            if (preset == null) return;
            await save(copy(devices: [...p.devices.where((b) => b.key != device), core.EqBindingDto(key: device, preset: preset)]));
          },
        ),
      if (_presets.isNotEmpty)
        TextButton.icon(
          icon: const Icon(Icons.category_outlined),
          label: const Text('Use a preset for a genre'),
          onPressed: () async {
            final ctl = TextEditingController();
            final genre = await showDialog<String>(
              context: context,
              builder: (ctx) => AlertDialog(
                title: const Text('Genre'),
                content: TextField(controller: ctl, autofocus: true),
                actions: [TextButton(onPressed: () => Navigator.pop(ctx, ctl.text.trim()), child: const Text('Next'))],
              ),
            );
            if (genre == null || genre.isEmpty) return;
            final preset = await pickPreset();
            if (preset == null) return;
            await save(copy(genres: [...p.genres.where((b) => b.key != genre), core.EqBindingDto(key: genre, preset: preset)]));
          },
        ),
      const SizedBox(height: 16),
    ];
  }
}
