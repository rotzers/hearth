import 'dart:io';

import 'package:audio_service/audio_service.dart';
import 'package:audio_session/audio_session.dart';
import 'package:flutter/material.dart';
import 'package:path_provider/path_provider.dart';

import 'src/app.dart';
import 'src/controller.dart';
import 'src/floating_lyrics.dart';
import 'src/layout_prefs.dart';
import 'src/screens/sync.dart';
import 'src/media_handler.dart';
import 'src/rust/api/waveline.dart' as core;
import 'src/rust/frb_generated.dart';
import 'src/theme.dart';
import 'src/widget_publisher.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await RustLib.init();

  final dataDir = await getApplicationSupportDirectory();
  await core.open(dataDir: dataDir.path);

  final controller = PlayerController();
  await controller.start();

  // Mobile: audio focus, interruptions (calls), and pause when headphones are unplugged.
  if (Platform.isAndroid || Platform.isIOS) {
    final session = await AudioSession.instance;
    await session.configure(const AudioSessionConfiguration.music());
    session.becomingNoisyEventStream.listen((_) => core.pause());
    session.interruptionEventStream.listen((event) {
      if (event.begin) {
        if (event.type != AudioInterruptionType.duck) core.pause();
      } else if (event.type == AudioInterruptionType.pause) {
        core.play();
      }
    });
  }

  // Lock screen, notification, headset buttons, Android Auto and CarPlay browsing.
  if (Platform.isAndroid || Platform.isIOS || Platform.isMacOS) {
    await AudioService.init(
      builder: () => WavelineAudioHandler(controller),
      config: const AudioServiceConfig(
        androidNotificationChannelId: 'dev.waveline.playback',
        androidNotificationChannelName: 'Playback',
        androidNotificationOngoing: true,
        androidStopForegroundOnPause: true,
      ),
    );
  }

  // Home-screen widgets (Android, iOS).
  await WidgetPublisher(controller).start();

  // Lyrics over other apps (Android). Desktop has the mini lyrics window instead.
  final floating = FloatingLyricsService(controller);
  await floating.start();

  // Shared-folder sync, if set up (not awaited: never delays startup).
  SyncScreen.syncFolderOnStart();

  final theme = ThemeController();
  await theme.load();
  final layout = LayoutPrefs();
  await layout.load();
  runApp(WavelineApp(controller: controller, theme: theme, floating: floating, layout: layout));
}
