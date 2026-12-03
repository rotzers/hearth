import 'package:dynamic_color/dynamic_color.dart';
import 'package:flutter/material.dart';

import 'controller.dart';
import 'floating_lyrics.dart';
import 'layout_prefs.dart';
import 'mini_lyrics.dart';
import 'screens/home.dart';
import 'theme.dart';

/// Gives every screen access to the controller and theme without extra packages.
class AppScope extends InheritedWidget {
  const AppScope({
    super.key,
    required this.controller,
    required this.theme,
    required this.floating,
    required this.layout,
    required super.child,
  });

  final PlayerController controller;
  final ThemeController theme;
  final FloatingLyricsService floating;
  final LayoutPrefs layout;

  static AppScope of(BuildContext context) => context.dependOnInheritedWidgetOfExactType<AppScope>()!;

  @override
  bool updateShouldNotify(AppScope oldWidget) => false;
}

class WavelineApp extends StatefulWidget {
  const WavelineApp({super.key, required this.controller, required this.theme, required this.floating, required this.layout});

  final PlayerController controller;
  final ThemeController theme;
  final FloatingLyricsService floating;
  final LayoutPrefs layout;

  @override
  State<WavelineApp> createState() => _WavelineAppState();
}

class _WavelineAppState extends State<WavelineApp> {
  final _messengerKey = GlobalKey<ScaffoldMessengerState>();

  @override
  void initState() {
    super.initState();
    widget.controller.addListener(_onController);
    widget.controller.messages.stream.listen((m) {
      _messengerKey.currentState?.showSnackBar(SnackBar(content: Text(m), duration: const Duration(seconds: 2)));
    });
  }

  void _onController() => widget.theme.updateArtwork(widget.controller.artwork);

  @override
  void dispose() {
    widget.controller.removeListener(_onController);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AppScope(
      controller: widget.controller,
      theme: widget.theme,
      floating: widget.floating,
      layout: widget.layout,
      child: DynamicColorBuilder(
        builder: (lightDynamic, darkDynamic) => ListenableBuilder(
          listenable: Listenable.merge([widget.theme, widget.layout]),
          builder: (context, _) => MaterialApp(
            title: 'Waveline',
            debugShowCheckedModeBanner: false,
            scaffoldMessengerKey: _messengerKey,
            themeMode: widget.theme.themeMode,
            theme: widget.theme.light(lightDynamic),
            darkTheme: widget.theme.dark(darkDynamic),
            home: const HomeScreen(),
            // Desktop mini lyrics replaces the UI but keeps it alive (navigation state intact).
            builder: (context, child) {
              // The user's text size on top of the system's.
              final media = MediaQuery.of(context);
              final factor = media.textScaler.scale(16) / 16 * widget.layout.scale;
              return MediaQuery(
                data: media.copyWith(textScaler: TextScaler.linear(factor)),
                child: ListenableBuilder(
                  listenable: MiniLyricsMode.instance,
                  builder: (context, _) {
                    final mini = MiniLyricsMode.instance.active;
                    return Stack(children: [
                      Offstage(offstage: mini, child: TickerMode(enabled: !mini, child: child!)),
                      if (mini) const Positioned.fill(child: MiniLyricsView()),
                    ]);
                  },
                ),
              );
            },
          ),
        ),
      ),
    );
  }
}
