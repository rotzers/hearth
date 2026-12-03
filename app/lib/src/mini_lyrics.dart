import 'dart:io' show Platform;

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:window_manager/window_manager.dart';

import 'app.dart';
import 'floating_lyrics.dart' show floatingLines;

/// Desktop "floating lyrics": the main window turns into a small frameless strip that stays on
/// top of other windows, showing the current and next line. Hover for controls; the expand
/// button brings the full window back where it was.
class MiniLyricsMode extends ChangeNotifier {
  MiniLyricsMode._();
  static final instance = MiniLyricsMode._();

  static bool get supported => !kIsWeb && (Platform.isLinux || Platform.isWindows || Platform.isMacOS);

  bool active = false;
  Rect? _savedBounds;
  Size? _savedMinimum;

  Window? get _window => WindowManager.instance.getCurrent();

  Future<void> enter() async {
    final w = _window;
    if (!supported || active || w == null) return;
    _savedBounds = w.bounds.toRect();
    _savedMinimum = w.minimumSize.toSize();
    active = true;
    notifyListeners();
    w.titleBarStyle = TitleBarStyle.hidden;
    w.setFrameless(true);
    w.minimumSize = const Size(280, 72).toNative();
    w.setSize(const Size(560, 128).toNative(), false);
    w.isAlwaysOnTop = true;
  }

  Future<void> exit() async {
    final w = _window;
    if (!active || w == null) return;
    w.isAlwaysOnTop = false;
    w.setFrameless(false);
    w.titleBarStyle = TitleBarStyle.normal;
    if (_savedMinimum != null) w.minimumSize = _savedMinimum!.toNative();
    if (_savedBounds != null) w.bounds = _savedBounds!.toNative();
    active = false;
    notifyListeners();
  }
}

/// Shown instead of the app while [MiniLyricsMode] is active.
class MiniLyricsView extends StatefulWidget {
  const MiniLyricsView({super.key});

  @override
  State<MiniLyricsView> createState() => _MiniLyricsViewState();
}

class _MiniLyricsViewState extends State<MiniLyricsView> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final c = AppScope.of(context).controller;
    final scheme = Theme.of(context).colorScheme;
    return Material(
      color: scheme.surface,
      child: MouseRegion(
        onEnter: (_) => setState(() => _hover = true),
        onExit: (_) => setState(() => _hover = false),
        child: DragToResizeArea(
          child: DragToMoveArea(
            child: ListenableBuilder(
              listenable: c,
              builder: (context, _) {
                final (line, next) = floatingLines(c);
                return Stack(children: [
                  Positioned.fill(
                    child: Padding(
                      padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 8),
                      child: Column(mainAxisAlignment: MainAxisAlignment.center, children: [
                        Flexible(
                          flex: 3,
                          child: FittedBox(
                            fit: BoxFit.scaleDown,
                            child: Text(
                              line.isEmpty ? 'Nothing playing' : line,
                              maxLines: 2,
                              textAlign: TextAlign.center,
                              style: TextStyle(fontSize: 26, fontWeight: FontWeight.w700, color: scheme.primary),
                            ),
                          ),
                        ),
                        if (next.isNotEmpty)
                          Flexible(
                            flex: 2,
                            child: FittedBox(
                              fit: BoxFit.scaleDown,
                              child: Text(next, maxLines: 1, style: TextStyle(fontSize: 18, color: scheme.onSurfaceVariant)),
                            ),
                          ),
                      ]),
                    ),
                  ),
                  if (_hover)
                    Positioned(
                      right: 4,
                      top: 4,
                      child: Card(
                        margin: EdgeInsets.zero,
                        child: Row(mainAxisSize: MainAxisSize.min, children: [
                          IconButton(
                            iconSize: 20,
                            tooltip: 'Previous',
                            icon: const Icon(Icons.skip_previous),
                            onPressed: c.previous,
                          ),
                          IconButton(
                            iconSize: 20,
                            tooltip: c.isPlaying ? 'Pause' : 'Play',
                            icon: Icon(c.isPlaying ? Icons.pause : Icons.play_arrow),
                            onPressed: c.togglePause,
                          ),
                          IconButton(iconSize: 20, tooltip: 'Next', icon: const Icon(Icons.skip_next), onPressed: c.next),
                          IconButton(
                            iconSize: 20,
                            tooltip: 'Back to full window',
                            icon: const Icon(Icons.open_in_full),
                            onPressed: MiniLyricsMode.instance.exit,
                          ),
                        ]),
                      ),
                    ),
                ]);
              },
            ),
          ),
        ),
      ),
    );
  }
}
