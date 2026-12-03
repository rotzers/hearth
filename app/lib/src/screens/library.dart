import 'package:flutter/material.dart';

import '../app.dart';
import '../layout_prefs.dart';
import '../rust/api/waveline.dart' as core;
import '../widgets/common.dart';
import 'album.dart';
import 'track_list.dart';
import 'works.dart';

class LibraryScreen extends StatelessWidget {
  const LibraryScreen({super.key});

  static Widget _view(String id) => switch (id) {
        'mixes' => const _Mixes(),
        'albums' => const AlbumsGrid(),
        'artists' => const _Artists(),
        'genres' => const _Genres(),
        'works' => const WorksView(),
        _ => const FolderBrowser(),
      };

  @override
  Widget build(BuildContext context) {
    final layout = AppScope.of(context).layout;
    return ListenableBuilder(
      listenable: layout,
      builder: (context, _) {
        final tabs = layout.visibleLibraryTabs;
        return DefaultTabController(
          // A new key when the arrangement changes, so the controller matches the tab count.
          key: ValueKey(tabs.map((t) => t.id).join(',')),
          length: tabs.length,
          child: Column(children: [
            TabBar(
              isScrollable: true,
              tabAlignment: TabAlignment.start,
              tabs: [for (final t in tabs) Tab(text: LayoutPrefs.labels[t.id])],
            ),
            Expanded(child: TabBarView(children: [for (final t in tabs) _view(t.id)])),
          ]),
        );
      },
    );
  }
}

class _Mixes extends StatelessWidget {
  const _Mixes();

  static const mixes = [
    ('recently_added', 'Recently added', Icons.new_releases_outlined),
    ('heavy_rotation', 'Heavy rotation (30 days)', Icons.local_fire_department_outlined),
    ('forgotten_favourites', 'Forgotten favourites', Icons.history),
    ('never_played', 'Never played', Icons.explore_outlined),
  ];

  @override
  Widget build(BuildContext context) {
    return ListView(children: [
      for (final m in mixes)
        ListTile(
          leading: Icon(m.$3),
          title: Text(m.$2),
          trailing: const Icon(Icons.chevron_right),
          onTap: () => Navigator.of(context).push(MaterialPageRoute(
            builder: (_) => TrackListScreen(title: m.$2, load: () => core.mix(kind: m.$1, limit: 200)),
          )),
        ),
      ListTile(
        leading: const Icon(Icons.content_copy_outlined),
        title: const Text('Duplicates'),
        trailing: const Icon(Icons.chevron_right),
        onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const DuplicatesScreen())),
      ),
    ]);
  }
}

class AlbumsGrid extends StatefulWidget {
  const AlbumsGrid({super.key});

  @override
  State<AlbumsGrid> createState() => _AlbumsGridState();
}

class _AlbumsGridState extends State<AlbumsGrid> {
  String _sort = 'artist';

  @override
  Widget build(BuildContext context) {
    return Column(children: [
      Padding(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 0),
        child: Row(children: [
          const Text('Sort by'),
          const SizedBox(width: 8),
          DropdownButton<String>(
            value: _sort,
            onChanged: (v) => setState(() => _sort = v!),
            items: const [
              DropdownMenuItem(value: 'artist', child: Text('Artist')),
              DropdownMenuItem(value: 'title', child: Text('Title')),
              DropdownMenuItem(value: 'year', child: Text('Year')),
              DropdownMenuItem(value: 'added', child: Text('Date added')),
              DropdownMenuItem(value: 'play_count', child: Text('Most played')),
            ],
          ),
        ]),
      ),
      Expanded(
        child: LibraryFutureBuilder<List<core.AlbumDto>>(
          load: () => core.albums(sort: _sort),
          builder: (context, albums) {
            if (albums.isEmpty) {
              return const Center(child: Text('No music yet. Add a folder in Settings.'));
            }
            return GridView.builder(
              padding: const EdgeInsets.all(12),
              gridDelegate: SliverGridDelegateWithMaxCrossAxisExtent(
                maxCrossAxisExtent: AppScope.of(context).layout.albumTileExtent,
                mainAxisSpacing: 12,
                crossAxisSpacing: 12,
                childAspectRatio: 0.78,
              ),
              itemCount: albums.length,
              itemBuilder: (context, i) => AlbumCard(album: albums[i]),
            );
          },
        ),
      ),
    ]);
  }
}

class AlbumCard extends StatelessWidget {
  const AlbumCard({super.key, required this.album});

  final core.AlbumDto album;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    return InkWell(
      borderRadius: BorderRadius.circular(8),
      onTap: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => AlbumScreen(album: album))),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        AspectRatio(aspectRatio: 1, child: Artwork(trackId: album.artworkTrackId)),
        const SizedBox(height: 6),
        Text(album.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: t.titleSmall),
        Text(album.albumArtist, maxLines: 1, overflow: TextOverflow.ellipsis, style: t.bodySmall),
      ]),
    );
  }
}

class _Artists extends StatelessWidget {
  const _Artists();

  @override
  Widget build(BuildContext context) {
    return LibraryFutureBuilder<List<core.ArtistDto>>(
      load: () => core.artists(role: 'artist'),
      builder: (context, artists) => ListView.builder(
        itemCount: artists.length,
        itemBuilder: (context, i) {
          final a = artists[i];
          return ListTile(
            leading: CircleAvatar(child: Text(a.name.isEmpty ? '?' : a.name.characters.first.toUpperCase())),
            title: Text(a.name),
            subtitle: Text('${a.albumCount} albums · ${a.trackCount} tracks'),
            onTap: () => Navigator.of(context).push(MaterialPageRoute(
              builder: (_) => TrackListScreen(title: a.name, load: () => core.artistTracks(artistId: a.id)),
            )),
          );
        },
      ),
    );
  }
}

class _Genres extends StatelessWidget {
  const _Genres();

  @override
  Widget build(BuildContext context) {
    return LibraryFutureBuilder<List<core.GenreDto>>(
      load: core.genres,
      builder: (context, genres) => ListView.builder(
        itemCount: genres.length,
        itemBuilder: (context, i) {
          final g = genres[i];
          return ListTile(
            leading: const Icon(Icons.label_outline),
            title: Text(g.name),
            trailing: Text('${g.trackCount}'),
            onTap: () => Navigator.of(context).push(MaterialPageRoute(
              builder: (_) => TrackListScreen(title: g.name, load: () => core.genreTracks(genreId: g.id)),
            )),
          );
        },
      ),
    );
  }
}

class FolderBrowser extends StatefulWidget {
  const FolderBrowser({super.key});

  @override
  State<FolderBrowser> createState() => _FolderBrowserState();
}

class _FolderBrowserState extends State<FolderBrowser> {
  final List<String> _stack = [];

  @override
  Widget build(BuildContext context) {
    if (_stack.isEmpty) {
      return LibraryFutureBuilder<core.ScanOptionsDto>(
        load: core.getScanOptions,
        builder: (context, o) => ListView(children: [
          for (final r in o.roots)
            ListTile(
              leading: const Icon(Icons.folder_special_outlined),
              title: Text(r),
              onTap: () => setState(() => _stack.add(r)),
            ),
        ]),
      );
    }
    final path = _stack.last;
    final c = AppScope.of(context).controller;
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) setState(() => _stack.removeLast());
      },
      child: LibraryFutureBuilder<core.FolderListing>(
        key: ValueKey(path),
        load: () => core.browseFolder(path: path),
        builder: (context, listing) => ListView(children: [
          ListTile(
            leading: const Icon(Icons.arrow_upward),
            title: Text(path, maxLines: 1, overflow: TextOverflow.ellipsis),
            onTap: () => setState(() => _stack.removeLast()),
          ),
          for (final f in listing.folders)
            ListTile(
              leading: const Icon(Icons.folder_outlined),
              title: Text(f.name),
              trailing: Text('${f.trackCount}'),
              onTap: () => setState(() => _stack.add(f.path)),
            ),
          for (final (i, t) in listing.tracks.indexed)
            TrackTile(track: t, onTap: () => c.playTracks(listing.tracks.map((x) => x.id).toList(), i)),
        ]),
      ),
    );
  }
}
