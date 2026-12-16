// audio_session marks AudioDeviceType as experimental, but it's the only way to tell headphones
// from speakers. If the package changes it, this file stops compiling, which we'd notice.
// ignore_for_file: experimental_member_use

import 'dart:async';

import 'package:audio_session/audio_session.dart';
import 'package:flutter/foundation.dart';

import 'controller.dart';
import 'rust/api/hearth.dart' as core;

/// Mobile audio etiquette (Android, iOS):
///
/// * **Unplugged** headphones or a Bluetooth disconnect pause playback.
/// * **Reconnected** within 10 minutes (the same device, when the system says which one), playback
///   resumes — if "Resume when headphones reconnect" is on and you haven't pressed play/pause
///   since.
/// * **Calls and other interruptions** pause, and resume afterwards only if music was playing
///   when the interruption began.
/// * The audio session is activated whenever playback starts (iOS needs this to keep playing
///   in the background).
class AudioFocus {
  AudioFocus(this._c);

  final PlayerController _c;
  static const _window = Duration(minutes: 10);

  AudioSession? _session;
  DateTime? _unpluggedAt;
  final Set<String> _lostDevices = {};
  bool _pausedForInterruption = false;
  bool _wasPlaying = false;

  static const _personal = {
    AudioDeviceType.wiredHeadphones,
    AudioDeviceType.wiredHeadset,
    AudioDeviceType.bluetoothA2dp,
    AudioDeviceType.bluetoothLe,
    AudioDeviceType.usbAudio,
    AudioDeviceType.hearingAid,
    AudioDeviceType.carAudio,
  };

  bool _isPersonal(AudioDevice d) => d.isOutput && _personal.contains(d.type);

  Future<void> start() async {
    final session = await AudioSession.instance;
    _session = session;
    await session.configure(const AudioSessionConfiguration.music());

    session.becomingNoisyEventStream.listen((_) {
      if (!_c.isPlaying) return;
      core.pause();
      _unpluggedAt = DateTime.now();
    });

    session.devicesChangedEventStream.listen((e) {
      final now = DateTime.now();
      // Remember which device went away (removal and "becoming noisy" arrive close together).
      for (final d in e.devicesRemoved.where(_isPersonal)) {
        _lostDevices
          ..removeWhere((_) => _unpluggedAt == null || now.difference(_unpluggedAt!) > _window)
          ..add(d.id);
      }
      final at = _unpluggedAt;
      if (at == null || now.difference(at) > _window) return;
      final added = e.devicesAdded.where(_isPersonal);
      final same = _lostDevices.isEmpty ? added.isNotEmpty : added.any((d) => _lostDevices.contains(d.id));
      if (same && !_c.isPlaying && (_c.settings?.resumeOnReconnect ?? true)) {
        _unpluggedAt = null;
        _lostDevices.clear();
        core.play();
      }
    });

    session.interruptionEventStream.listen((event) {
      if (event.begin) {
        // Ducking (navigation prompts) is handled by the system; only real interruptions pause.
        if (event.type != AudioInterruptionType.duck && _c.isPlaying) {
          _pausedForInterruption = true;
          core.pause();
        }
      } else {
        if (event.type == AudioInterruptionType.pause && _pausedForInterruption && !_c.isPlaying) {
          core.play();
        }
        _pausedForInterruption = false;
      }
    });

    _c.addListener(_onPlayer);
  }

  void _onPlayer() {
    final playing = _c.isPlaying;
    if (playing && !_wasPlaying) {
      // Started (by the user, a headset button, or us): pending automatic resumes are stale.
      _unpluggedAt = null;
      _lostDevices.clear();
      _pausedForInterruption = false;
      _session?.setActive(true).catchError((Object e) {
        debugPrint('audio session: $e');
        return false;
      });
    }
    _wasPlaying = playing;
  }
}
