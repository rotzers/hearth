import 'dart:async';

import 'dart:io' show File, Platform;

import 'package:flutter/foundation.dart';
import 'package:path_provider/path_provider.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge.dart' as frb show Int64List;

import 'rust/api/hearth.dart' as core;

/// App-wide playback state. Polls the engine a few times a second (cheap, synchronous) and
/// listens to its event stream for track changes and library updates.
class PlayerController extends ChangeNotifier {
  core.StatusDto status = core.status();
  List<core.QueueEntryDto> queue = const [];
  core.SettingsDto? settings;
  Uint8List? artwork;
  int? _artworkTrackId;

  /// The current artwork as a file, for the lock screen / notification (audio_service wants a
  /// URI). Alternates between two names so the system notices the change.
  Uri? artworkUri;
  int _artworkFlip = 0;

  /// Lyrics of the current track (null while loading or when there are none). Shared by the
  /// lock screen, home-screen widgets and floating lyrics.
  core.LyricsDto? lyrics;
  int? _lyricsTrackId;

  /// Bumped when the library changes so open views can reload.
  final ValueNotifier<int> libraryVersion = ValueNotifier(0);
  final ValueNotifier<String?> scanMessage = ValueNotifier(null);
  final StreamController<String> messages = StreamController.broadcast();

  Timer? _timer;
  StreamSubscription<core.EventDto>? _events;

  Future<void> start() async {
    settings = await core.getSettings();
    queue = await core.queue();
    _events = core.eventStream().listen(_onEvent);
    // Linux (MPRIS) and Windows (SMTC) talk to the system directly from the core; mobile and
    // macOS go through audio_service (media_handler.dart).
    if (Platform.isLinux || Platform.isWindows) {
      core.enableMediaControls().catchError((Object e) => debugPrint('media controls: $e'));
    }
    _timer = Timer.periodic(const Duration(milliseconds: 250), (_) => _poll());
    await _refreshArtwork();
    await _refreshLyrics();
  }

  bool get isPlaying => status.state == 'playing';

  core.QueueEntryDto? get current {
    final i = status.queueIndex;
    if (i == null || i >= queue.length) return null;
    return queue[i];
  }

  void _poll() {
    status = core.status();
    notifyListeners();
  }

  Future<void> _onEvent(core.EventDto e) async {
    switch (e.kind) {
      case 'track_changed':
        queue = await core.queue();
        status = core.status();
        await _refreshArtwork();
        await _refreshLyrics();
      case 'state_changed':
      case 'queue_ended':
        status = core.status();
      case 'track_failed':
        messages.add('Could not play a track: ${e.message ?? ''}');
      case 'output_lost':
        messages.add('Audio output disconnected — paused');
      case 'sleep_timer_fired':
        messages.add('Sleep timer: playback stopped');
      case 'scan_progress':
        scanMessage.value = 'Scanning… ${e.done}/${e.total}';
      case 'job_progress':
        final label = const {'loudness': 'Measuring loudness', 'quality': 'Checking quality', 'verify': 'Verifying files', 'sonic': 'Analysing sound'}[e.message] ?? 'Working';
        scanMessage.value = e.done >= e.total ? null : '$label… ${e.done}/${e.total}';
        if (e.message == 'sonic' && e.done >= e.total) libraryVersion.value++;
      case 'scan_finished':
        scanMessage.value = null;
        libraryVersion.value++;
        messages.add('Library updated: ${e.message ?? ''}');
      case 'play_recorded':
        break;
      case 'synced':
        // Play counts, ratings or playlists changed from another device.
        libraryVersion.value++;
        messages.add('Synced with ${e.message ?? 'another device'}');
    }
    notifyListeners();
  }

  Future<void> _refreshArtwork() async {
    final id = status.trackId;
    if (id == _artworkTrackId) return;
    _artworkTrackId = id;
    artwork = id == null ? null : await core.artwork(trackId: id);
    artworkUri = null;
    final bytes = artwork;
    if (bytes != null && bytes.isNotEmpty) {
      try {
        final dir = await getTemporaryDirectory();
        _artworkFlip ^= 1;
        final f = File('${dir.path}/now_playing_$_artworkFlip.img');
        await f.writeAsBytes(bytes, flush: true);
        if (_artworkTrackId == id) artworkUri = f.uri;
      } catch (_) {}
    }
    notifyListeners();
  }

  Future<void> _refreshLyrics({bool force = false}) async {
    final id = status.trackId;
    if (id == _lyricsTrackId && !force) return;
    _lyricsTrackId = id;
    lyrics = null;
    if (id == null) return;
    try {
      final l = await core.lyrics(trackId: id);
      if (_lyricsTrackId == id) lyrics = l;
    } catch (_) {}
    notifyListeners();
  }

  /// After the lyrics editor saved.
  Future<void> reloadLyrics() => _refreshLyrics(force: true);

  /// Index of the synced line being sung now, or -1.
  int get lyricLine {
    final l = lyrics;
    if (l == null || !l.synced || _lyricsTrackId != status.trackId) return -1;
    final pos = status.positionSecs;
    var lo = 0, hi = l.lines.length;
    while (lo < hi) {
      final mid = (lo + hi) >> 1;
      if (l.lines[mid].timeSecs <= pos) {
        lo = mid + 1;
      } else {
        hi = mid;
      }
    }
    return lo - 1;
  }

  /// Text of the current synced line, or null (no synced lyrics, before the first line, or an
  /// instrumental gap).
  String? get lyricLineText {
    final i = lyricLine;
    if (i < 0) return null;
    final t = lyrics!.lines[i].text.trim();
    return t.isEmpty ? null : t;
  }

  Future<void> refreshQueue() async {
    queue = await core.queue();
    notifyListeners();
  }

  // ----- actions ------------------------------------------------------------------------------

  Future<void> playTracks(List<int> ids, int start) async {
    await core.playTracks(trackIds: frb.Int64List.fromList(ids), start: start);
    await refreshQueue();
  }

  Future<void> playAlbum(int albumId, int start) async {
    await core.playAlbum(albumId: albumId, start: start);
    await refreshQueue();
  }

  Future<void> enqueue(List<int> ids, {required bool next}) async {
    await core.enqueue(trackIds: frb.Int64List.fromList(ids), next: next);
    await refreshQueue();
    messages.add(next ? 'Playing next' : 'Added to queue');
  }

  void togglePause() => core.togglePause();
  void next() => core.skipNext();
  void previous() => core.skipPrevious();
  void seek(double secs) => core.seek(positionSecs: secs);

  Future<void> updateSettings(core.SettingsDto Function(core.SettingsDto) edit) async {
    final s = settings ?? await core.getSettings();
    final updated = edit(s);
    await core.setSettings(settings: updated);
    settings = updated;
    if (updated.shuffle != s.shuffle || updated.shuffleMode != s.shuffleMode) await refreshQueue();
    notifyListeners();
  }

  @override
  void dispose() {
    _timer?.cancel();
    _events?.cancel();
    messages.close();
    super.dispose();
  }
}

/// Copy helper: the generated DTOs are plain classes without copyWith.
core.SettingsDto copySettings(
  core.SettingsDto s, {
  double? crossfadeSecs,
  bool? smartCrossfade,
  String? replayGainMode,
  double? replayGainPreampDb,
  bool? limiter,
  double? volume,
  double? balance,
  bool? mono,
  String? repeat,
  bool? shuffle,
  String? shuffleMode,
  double? speed,
  double? pitchSemitones,
  bool? resumeOnReconnect,
}) {
  return core.SettingsDto(
    crossfadeSecs: crossfadeSecs ?? s.crossfadeSecs,
    smartCrossfade: smartCrossfade ?? s.smartCrossfade,
    replayGainMode: replayGainMode ?? s.replayGainMode,
    replayGainPreampDb: replayGainPreampDb ?? s.replayGainPreampDb,
    limiter: limiter ?? s.limiter,
    volume: volume ?? s.volume,
    balance: balance ?? s.balance,
    mono: mono ?? s.mono,
    repeat: repeat ?? s.repeat,
    shuffle: shuffle ?? s.shuffle,
    shuffleMode: shuffleMode ?? s.shuffleMode,
    speed: speed ?? s.speed,
    pitchSemitones: pitchSemitones ?? s.pitchSemitones,
    resumeOnReconnect: resumeOnReconnect ?? s.resumeOnReconnect,
  );
}
