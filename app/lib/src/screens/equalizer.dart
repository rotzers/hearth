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

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final eq = await core.currentEq();
    final presets = await core.eqPresets();
    setState(() {
      _eq = eq;
      _presets = presets;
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
              Text('Tip: import headphone corrections from AutoEQ (ParametricEQ.txt).',
                  style: Theme.of(context).textTheme.bodySmall),
              SizedBox(height: math.max(0, MediaQuery.paddingOf(context).bottom)),
            ]),
    );
  }
}
