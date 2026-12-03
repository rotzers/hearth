import 'package:audio_service/audio_service.dart';

import 'controller.dart';
import 'rust/api/waveline.dart' as core;

/// Bridges the system media session (lock screen, notification, headset buttons, Android Auto,
/// CarPlay) to the Rust engine. Audio itself is produced by Rust; this only mirrors state.
class WavelineAudioHandler extends BaseAudioHandler with QueueHandler, SeekHandler {
  WavelineAudioHandler(this._controller) {
    _controller.addListener(_sync);
    _sync();
  }

  final PlayerController _controller;
  int? _lastTrackId;
  String? _lastState;
  int _lastSecond = -1;

  // "Lyrics on car and lock-screen displays": the current synced line replaces the title and
  // "Title — Artist" moves into the artist field, so car head units and watches show it.
  core.LyricsDto? _lyrics;
  int? _lyricsFor;
  int _lastLine = -2;
  bool _lyricsInMeta = false;
  DateTime _flagChecked = DateTime(0);

  Future<void> _loadLyrics(int trackId) async {
    _lyricsFor = trackId;
    _lyrics = null;
    try {
      final l = await core.lyrics(trackId: trackId);
      if (_lyricsFor == trackId) _lyrics = (l != null && l.synced) ? l : null;
    } catch (_) {}
  }

  int _lineAt(double secs) {
    final lines = _lyrics?.lines ?? const <core.LyricLineDto>[];
    var i = -1;
    for (final (j, l) in lines.indexed) {
      if (l.timeSecs > secs) break;
      i = j;
    }
    return i;
  }

  void _sync() {
    final s = _controller.status;
    final cur = _controller.current;
    if (DateTime.now().difference(_flagChecked).inSeconds >= 5) {
      _flagChecked = DateTime.now();
      core.getLyricsInMetadata().then((v) => _lyricsInMeta = v).ignore();
    }
    final changed = cur != null && cur.trackId != _lastTrackId;
    if (changed) {
      _lastTrackId = cur.trackId;
      _lastLine = -2;
      if (_lyricsInMeta && cur.trackId != null) _loadLyrics(cur.trackId!);
    }
    final line = (_lyricsInMeta && cur != null && _lyrics != null && _lyricsFor == cur.trackId) ? _lineAt(s.positionSecs) : -1;
    if (cur != null && (changed || line != _lastLine)) {
      _lastLine = line;
      final text = line >= 0 ? _lyrics!.lines[line].text.trim() : '';
      final showLine = text.isNotEmpty;
      mediaItem.add(MediaItem(
        id: cur.trackId?.toString() ?? cur.path,
        title: showLine ? text : cur.title,
        artist: showLine ? '${cur.title} — ${cur.artist ?? ''}' : cur.artist,
        album: cur.album,
        duration: s.durationSecs == null ? null : Duration(milliseconds: (s.durationSecs! * 1000).round()),
      ));
    } else if (_lyricsInMeta && cur?.trackId != null && _lyricsFor != cur!.trackId) {
      _loadLyrics(cur.trackId!);
    }
    final second = s.positionSecs.floor();
    if (s.state == _lastState && second == _lastSecond) return;
    _lastState = s.state;
    _lastSecond = second;
    playbackState.add(playbackState.value.copyWith(
      controls: [
        MediaControl.skipToPrevious,
        s.state == 'playing' ? MediaControl.pause : MediaControl.play,
        MediaControl.skipToNext,
      ],
      systemActions: const {MediaAction.seek, MediaAction.skipToQueueItem},
      androidCompactActionIndices: const [0, 1, 2],
      processingState: s.state == 'stopped' ? AudioProcessingState.idle : AudioProcessingState.ready,
      playing: s.state == 'playing',
      updatePosition: Duration(milliseconds: (s.positionSecs * 1000).round()),
      queueIndex: s.queueIndex,
    ));
  }

  @override
  Future<void> play() async => core.play();

  @override
  Future<void> pause() async => core.pause();

  @override
  Future<void> stop() async {
    core.pause();
    await core.saveSession();
    await super.stop();
  }

  @override
  Future<void> skipToNext() async => core.skipNext();

  @override
  Future<void> skipToPrevious() async => core.skipPrevious();

  @override
  Future<void> seek(Duration position) async => core.seek(positionSecs: position.inMilliseconds / 1000);

  @override
  Future<void> skipToQueueItem(int index) async => core.jumpTo(queueIndex: index);

  // ----- Android Auto / CarPlay browsing --------------------------------------------------------

  static const _root = 'root';

  @override
  Future<List<MediaItem>> getChildren(String parentMediaId, [Map<String, dynamic>? options]) async {
    if (parentMediaId == AudioService.browsableRootId || parentMediaId == _root) {
      return const [
        MediaItem(id: 'albums', title: 'Albums', playable: false),
        MediaItem(id: 'mix:recently_added', title: 'Recently added', playable: false),
        MediaItem(id: 'mix:heavy_rotation', title: 'Heavy rotation', playable: false),
        MediaItem(id: 'mix:forgotten_favourites', title: 'Forgotten favourites', playable: false),
      ];
    }
    if (parentMediaId == 'albums') {
      final albums = await core.albums(sort: 'artist');
      return albums
          .take(500)
          .map((a) => MediaItem(id: 'album:${a.id}', title: a.title, artist: a.albumArtist, playable: false))
          .toList();
    }
    if (parentMediaId.startsWith('album:')) {
      final tracks = await core.albumTracks(albumId: int.parse(parentMediaId.substring(6)));
      return tracks.map(_trackItem).toList();
    }
    if (parentMediaId.startsWith('mix:')) {
      final tracks = await core.mix(kind: parentMediaId.substring(4), limit: 100);
      return tracks.map(_trackItem).toList();
    }
    return const [];
  }

  MediaItem _trackItem(core.TrackDto t) => MediaItem(
        id: 'track:${t.id}',
        title: t.title,
        artist: t.artists.join(', '),
        album: t.album,
        duration: Duration(milliseconds: (t.durationSecs * 1000).round()),
      );

  @override
  Future<void> playFromMediaId(String mediaId, [Map<String, dynamic>? extras]) async {
    if (mediaId.startsWith('album:')) {
      await _controller.playAlbum(int.parse(mediaId.substring(6)), 0);
    } else if (mediaId.startsWith('track:')) {
      await _controller.playTracks([int.parse(mediaId.substring(6))], 0);
    }
  }

  @override
  Future<void> playFromSearch(String query, [Map<String, dynamic>? extras]) async {
    final r = await core.search(query: query);
    if (r.albums.isNotEmpty) {
      await _controller.playAlbum(r.albums.first.id, 0);
    } else if (r.tracks.isNotEmpty) {
      await _controller.playTracks(r.tracks.map((t) => t.id).toList(), 0);
    }
  }
}
