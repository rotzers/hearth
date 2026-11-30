import 'dart:async';

import 'package:flutter/material.dart';

import '../app.dart';
import '../rust/api/waveline.dart' as core;
import '../widgets/common.dart';
import 'library.dart';
import 'track_list.dart';

class SearchScreen extends StatefulWidget {
  const SearchScreen({super.key});

  @override
  State<SearchScreen> createState() => _SearchScreenState();
}

class _SearchScreenState extends State<SearchScreen> {
  final _ctl = TextEditingController();
  Timer? _debounce;
  core.SearchDto? _results;

  void _onChanged(String q) {
    _debounce?.cancel();
    _debounce = Timer(const Duration(milliseconds: 150), () async {
      final r = q.trim().isEmpty ? null : await core.search(query: q);
      if (mounted) setState(() => _results = r);
    });
  }

  @override
  void dispose() {
    _debounce?.cancel();
    _ctl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    final r = _results;
    final t = Theme.of(context).textTheme;
    return Column(children: [
      Padding(
        padding: const EdgeInsets.all(12),
        child: SearchBar(
          controller: _ctl,
          hintText: 'Songs, albums, artists, genres, file names',
          leading: const Icon(Icons.search),
          onChanged: _onChanged,
          autoFocus: false,
        ),
      ),
      Expanded(
        child: r == null
            ? const Center(child: Text('Type to search your library'))
            : ListView(children: [
                if (r.artists.isNotEmpty) Padding(padding: const EdgeInsets.all(12), child: Text('Artists', style: t.titleMedium)),
                for (final a in r.artists.take(8))
                  ListTile(
                    leading: const Icon(Icons.person_outline),
                    title: Text(a.name),
                    onTap: () => Navigator.of(context).push(MaterialPageRoute(
                      builder: (_) => TrackListScreen(title: a.name, load: () => core.artistTracks(artistId: a.id)),
                    )),
                  ),
                if (r.albums.isNotEmpty) Padding(padding: const EdgeInsets.all(12), child: Text('Albums', style: t.titleMedium)),
                if (r.albums.isNotEmpty)
                  SizedBox(
                    height: 220,
                    child: ListView.separated(
                      scrollDirection: Axis.horizontal,
                      padding: const EdgeInsets.symmetric(horizontal: 12),
                      itemCount: r.albums.length,
                      separatorBuilder: (_, __) => const SizedBox(width: 12),
                      itemBuilder: (context, i) => SizedBox(width: 150, child: AlbumCard(album: r.albums[i])),
                    ),
                  ),
                if (r.tracks.isNotEmpty) Padding(padding: const EdgeInsets.all(12), child: Text('Songs', style: t.titleMedium)),
                for (final (i, tr) in r.tracks.indexed)
                  TrackTile(track: tr, onTap: () => c.playTracks(r.tracks.map((x) => x.id).toList(), i)),
              ]),
      ),
    ]);
  }
}
