// Renders the main screens with fixed test data at phone size (412x915) so they can be
// compared side by side with the web console. Run: flutter test --run-skipped -t screens
@Tags(['screens'])
library;

import 'dart:convert';
import 'dart:io';

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'dart:ui' as ui;
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:image_picker_platform_interface/image_picker_platform_interface.dart';
import 'package:video_player_platform_interface/video_player_platform_interface.dart';
import 'package:zev/api.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/details.dart';
import 'package:zev/ui/dialogs.dart';
import 'package:zev/ui/settings.dart';
import 'package:zev/ui/list.dart';

final base = DateTime.utc(2026, 12, 14, 18);

class FakeBackend implements Backend {
  FakeBackend(this.state, this.messages, this.extra);
  final Json state, extra;
  final Map<String, dynamic> messages;
  @override
  String get origin => 'https://zev.test';
  @override
  Map<String, String> get authHeaders => const {};
  @override
  Future<dynamic> call(String method, String path, [Object? body]) async {
    if (path == '/api/state') return state;
    if (path == '/api/preferences/permissions') return extra['permissions'];
    if (path == '/api/connections') return extra['connections'];
    if (path.startsWith('/api/connections/catalog')) return extra['catalog'];
    if (path == '/api/ai') return extra['ai'];
    if (path == '/api/vault') return extra['vault'];
    if (path == '/api/auth/status') return {'username': 'owner', 'email': '', 'totpEnabled': true, 'recoveryCodesRemaining': 8, 'setupRequired': false};
    if (path == '/api/harnesses/codex/usage') return [{'windowDurationMins': 10080, 'usedPercent': 42, 'resetsAt': base.millisecondsSinceEpoch ~/ 1000 + 86400 * 3}];
    final m = RegExp(r'^/api/bots/([^/]+)/messages$').firstMatch(path);
    if (m != null && method == 'GET') return messages[m[1]] ?? [];
    if (path.endsWith('/routines')) return [{'id': 'r1', 'name': 'Weekly reel batch', 'schedule': 'Wed 17:00', 'enabled': true}];
    if (path.endsWith('/files')) return {'sent': [], 'received': []};
    if (path.endsWith('/models')) return [{'id': 'opus', 'label': 'Claude Opus', 'efforts': ['low', 'medium', 'high']}];
    if (path.endsWith('/screen')) return {'url': null};
    if (path.startsWith('/api/websites/overview')) return extra['websites'] ?? <String, dynamic>{};
    return <String, dynamic>{};
  }

  @override
  Stream<ServerEvent> events() => const Stream.empty();
  @override
  Future<Map<String, dynamic>> uploadFile(String botId, String name, int size, Future<Uint8List> Function(int, int) read, void Function(int) progress) async => {'path': '/files/$name', 'name': name, 'size': size};
  @override
  Future<Uint8List> download(String path) async => Uint8List(0);
  @override
  Future<void> downloadTo(String path, File file, void Function(int, int) progress) async => file.writeAsBytesSync(const [1, 2, 3]);
  @override
  Future<dynamic> putBytes(String path, Uint8List bytes, String type) async => state['me'];
  @override
  Future<dynamic> postBytes(String path, Uint8List bytes, String type) async => <String, dynamic>{};
  @override
  Uri resolve(String path) => Uri.parse(origin).resolve(path);
  @override
  Future<void> logout() async {}
}

Future<Store> fixtureStore({String active = 'zev'}) async {
  final raw = File('test/fixtures/screens.json').readAsStringSync().replaceAllMapped(
        RegExp(r'"NOW-(\d+)"'),
        (m) => '${base.subtract(Duration(minutes: int.parse(m[1]!))).millisecondsSinceEpoch}',
      );
  final fx = jsonDecode(raw) as Map<String, dynamic>;
  final s = Store(FakeBackend(fx['state'] as Json, fx['messages'] as Map<String, dynamic>, fx['extra'] as Json));
  s.activeId = active;
  await s.load();
  return s;
}

/// A player that reports a ready 1:31 1920x1080 video and draws a still frame, so a chat video can be drawn without a device.
class FakeVideo extends VideoPlayerPlatform {
  @override
  Future<void> init() async {}
  @override
  Future<int?> createWithOptions(VideoCreationOptions options) async => 1;
  @override
  Future<int?> create(DataSource dataSource) async => 1;
  @override
  Stream<VideoEvent> videoEventsFor(int playerId) => Stream.value(VideoEvent(eventType: VideoEventType.initialized, duration: const Duration(seconds: 91), size: const Size(1920, 1080)));
  @override
  Future<void> setLooping(int playerId, bool looping) async {}
  @override
  Future<void> setVolume(int playerId, double volume) async {}
  @override
  Future<void> setPlaybackSpeed(int playerId, double speed) async {}
  @override
  Future<void> play(int playerId) async {}
  @override
  Future<void> pause(int playerId) async {}
  @override
  Future<void> seekTo(int playerId, Duration position) async {}
  @override
  Future<Duration> getPosition(int playerId) async => Duration.zero;
  @override
  Future<void> dispose(int playerId) async {}
  @override
  Future<void> setMixWithOthers(bool mixWithOthers) async {}
  @override
  Widget buildViewWithOptions(VideoViewOptions options) => const DecoratedBox(
        decoration: BoxDecoration(gradient: LinearGradient(colors: [Color(0xFF1F2937), Color(0xFF4F46E5)])),
        child: Center(child: Text('Store Dashboard', style: TextStyle(color: Colors.white, fontSize: 18, decoration: TextDecoration.none))),
      );
  @override
  Widget buildView(int playerId) => buildViewWithOptions(VideoViewOptions(playerId: playerId));
}

/// The phone gallery, picking three photos.
class FakePicker extends ImagePickerPlatform {
  FakePicker(this.files);
  final List<XFile> files;
  @override
  Future<List<XFile>> getMedia({required MediaOptions options}) async => files;
}

/// A small gradient photo, made in the test so no image files are needed.
Future<Uint8List> photo(int a, int b) async {
  final rec = ui.PictureRecorder();
  final c = ui.Canvas(rec);
  const r = Rect.fromLTWH(0, 0, 240, 180);
  c.drawRect(r, Paint()..shader = ui.Gradient.linear(r.topLeft, r.bottomRight, [Color(a), Color(b)]));
  c.drawCircle(const Offset(170, 60), 28, Paint()..color = const Color(0xCCFFFFFF));
  final img = await rec.endRecording().toImage(240, 180);
  return (await img.toByteData(format: ui.ImageByteFormat.png))!.buffer.asUint8List();
}

Future<void> loadFonts() async {
  // The screenshot machine has no Roboto; Inter (what the web shows here too) stands in so both sides match.
  final loader = FontLoader(Z.font);
  for (final w in ['Regular', 'Medium', 'SemiBold', 'Bold']) {
    loader.addFont(Future.value(ByteData.sublistView(File('/usr/share/fonts/opentype/inter/Inter-$w.otf').readAsBytesSync())));
  }
  await loader.load();
  final mono = FontLoader('monospace')..addFont(Future.value(ByteData.sublistView(File('/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf').readAsBytesSync())));
  await mono.load();
}

Widget frame(Widget child, {double keyboard = 0}) => MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, fontFamily: Z.font, scaffoldBackgroundColor: Z.bgMain),
      // The boundary wraps the navigator, so menus and dialogs pushed as routes are in the picture too.
      builder: (context, nav) => RepaintBoundary(
        key: const ValueKey('shot'),
        child: Stack(children: [
          Positioned.fill(child: nav!),
          // A stand-in for the on-screen keyboard, drawn where the real one would cover.
          if (keyboard > 0)
            Positioned(left: 0, right: 0, bottom: 0, height: keyboard, child: const ColoredBox(color: Color(0xFF2B2B2E), child: Center(child: Text('Keyboard', style: TextStyle(color: Color(0xFF8A8A8F), fontSize: 18, decoration: TextDecoration.none))))),
        ]),
      ),
      // Like Home: the screen keeps its size and lifts its own controls over the keyboard.
      home: Scaffold(resizeToAvoidBottomInset: keyboard == 0, body: child),
    );

Future<void> capture(WidgetTester tester, String name) async {
  final boundary = tester.renderObject<RenderRepaintBoundary>(find.byKey(const ValueKey('shot')));
  await tester.runAsync(() async {
    final image = await boundary.toImage(pixelRatio: 2);
    final png = await image.toByteData(format: ui.ImageByteFormat.png);
    Directory('build/screens').createSync(recursive: true);
    File('build/screens/$name.png').writeAsBytesSync(png!.buffer.asUint8List());
  });
}

void main() {
  setUpAll(loadFonts);

  Future<void> shoot(WidgetTester tester, String name, Widget Function(Store s) build, {String active = 'zev', double keyboard = 0, Future<void> Function(WidgetTester, Future<void> Function(String))? act}) async {
    tester.view.physicalSize = const Size(824, 1830);
    tester.view.devicePixelRatio = 2;
    if (keyboard > 0) tester.view.viewInsets = FakeViewPadding(bottom: keyboard * 2);
    addTearDown(tester.view.reset);
    late Store s;
    await tester.runAsync(() async => s = await fixtureStore(active: active));
    await tester.pumpWidget(frame(build(s), keyboard: keyboard));
    for (var i = 0; i < 30; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    await tester.runAsync(() => precacheImage(const AssetImage('assets/brand/zev.png'), tester.element(find.byType(Scaffold).first)));
    await tester.pump(const Duration(milliseconds: 100));
    if (act != null) {
      await act(tester, (frame) => capture(tester, frame));
    } else {
      await capture(tester, name);
    }
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 1));
  }

  testWidgets('chat list', (tester) => shoot(tester, 'app-list', (s) => ChatList(
        store: s,
        onOpen: (_) {},
        onNewBot: () {},
        onNewSection: ([_]) {},
        onSettings: (_) {},
        onApps: () {},
        onNotifications: () {},
        onLogout: () {},
        usageLabel: () async => 'Weekly usage · 42% used',
      )));

  testWidgets('chat', (tester) => shoot(tester, 'app-chat', (s) => ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {})));

  testWidgets('chat with a video', (tester) {
    VideoPlayerPlatform.instance = FakeVideo();
    return shoot(tester, 'app-chat-video', (s) => ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {}), active: 'video');
  });

  testWidgets('chat with keyboard', (tester) => shoot(tester, 'app-chat-keyboard', (s) => ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {}), keyboard: 320));
  testWidgets('details', (tester) => shoot(tester, 'app-details', (s) => DetailsPanel(store: s, onClose: () {}, onOpenScreen: () {})));

  for (final tab in ['general', 'security', 'usage', 'permissions', 'vault']) {
    testWidgets('settings $tab', (tester) => shoot(tester, 'app-settings-$tab', (s) => SettingsScreen(store: s, tab: tab, restricted: false, onClose: () {}, onReload: () {}, onLoggedOut: () {})));
  }

  Widget overlay(Widget dialog) => Stack(children: [const ColoredBox(color: Color(0x8C000000), child: SizedBox.expand()), dialog]);
  testWidgets('new bot', (tester) => shoot(tester, 'app-newbot', (s) => overlay(NewBotDialog(store: s, onCreated: (_) {}))));
  testWidgets('apps', (tester) => shoot(tester, 'app-apps', (s) => overlay(AppsDialog(store: s))));
  testWidgets('notifications', (tester) => shoot(tester, 'app-notifications', (s) => overlay(NotificationsDialog(store: s))));
  testWidgets('section', (tester) => shoot(tester, 'app-section', (s) => overlay(SectionDialog(store: s))));

  // Motion: the details tabs' highlight sliding from Activity to Library, frame by frame.
  testWidgets('pills slide', (tester) => shoot(tester, 'app-pills', (s) => DetailsPanel(store: s, onClose: () {}, onOpenScreen: () {}), act: (tester, cap) async {
        await tester.tap(find.text('Library').first);
        for (var i = 0; i < 5; i++) {
          await cap('app-pills-$i');
          await tester.pump(const Duration(milliseconds: 50));
        }
        await tester.pump(const Duration(milliseconds: 400));
        await cap('app-pills-5');
      }));

  // The composer's + opens Photos & videos, Camera and Files.
  testWidgets('attach menu', (tester) => shoot(tester, 'app-attach', (s) => ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {}), act: (tester, cap) async {
        await tester.tap(find.bySemanticsLabel('Add photos, camera or files'));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 400));
        expect(find.text('Camera'), findsOneWidget);
        await cap('app-attach');
      }));

  ChatScreen chat(Store s) => ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {});

  // A pinned message shows in the bar under the header and with a lighter edge.
  testWidgets('pinned', (tester) => shoot(tester, 'app-pinned', (s) {
        s.messages['zev']![1]['pinned'] = true;
        return chat(s);
      }));

  // Another bot's message is a small tag; tapping it opens the sheet with Reply, Pin and Copy.
  testWidgets('message sheet', (tester) => shoot(tester, 'app-sheet', chat, act: (tester, cap) async {
        await tester.tap(find.textContaining('Message from Developer'));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 500));
        expect(find.text('Reply'), findsOneWidget);
        await cap('app-sheet');
        await tester.tap(find.text('Reply'));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 500));
        await cap('app-reply');
      }));

  // A long prompt: the field goes full width and the buttons move to a row below.
  testWidgets('long prompt', (tester) => shoot(tester, 'app-long-prompt', chat, keyboard: 320, act: (tester, cap) async {
        await tester.enterText(find.byType(TextField), 'Developer ko bolo ke Zev app ki chat screen check kare aur');
        for (var i = 0; i < 6; i++) {
          await tester.pump(const Duration(milliseconds: 80));
        }
        await cap('app-prompt-1');
        await tester.enterText(find.byType(TextField), 'Developer ko bolo ke Zev app ki chat screen check kare aur keyboard, attachments aur long prompts sab theek se kaam karein, phir mujhe screenshots bheje.');
        for (var i = 0; i < 6; i++) {
          await tester.pump(const Duration(milliseconds: 80));
        }
        await cap('app-long-prompt');
      }));

  // Photos from the gallery show as thumbnails in the composer; tapping one opens it large.
  testWidgets('attachments', (tester) async {
    late List<XFile> files;
    await tester.runAsync(() async => files = [
          XFile.fromData(await photo(0xFF3B6FD8, 0xFF9B4BD1), name: 'beach.png', path: 'beach.png', length: 4000),
          XFile.fromData(await photo(0xFFE0703A, 0xFFD8B43B), name: 'sunset.png', path: 'sunset.png', length: 4000),
          XFile.fromData(await photo(0xFF2FA37A, 0xFF1D5C8C), name: 'hills.png', path: 'hills.png', length: 4000),
          XFile.fromData(utf8.encode('%PDF-1.4'), name: 'report.pdf', path: 'report.pdf', length: 8),
        ]);
    ImagePickerPlatform.instance = FakePicker(files);
    await shoot(tester, 'app-attachments', chat, keyboard: 320, act: (tester, cap) async {
      await tester.tap(find.byType(TextField));
      await tester.pump();
      await tester.tap(find.bySemanticsLabel('Add photos, camera or files'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      await cap('app-attach-keyboard');
      await tester.tap(find.text('Photos & videos'));
      await tester.pump();
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 300)));
      for (var i = 0; i < 8; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }
      await tester.runAsync(() async {
        for (final e in find.byType(Image).evaluate()) {
          await precacheImage((e.widget as Image).image, e);
        }
      });
      await tester.pump(const Duration(milliseconds: 100));
      await cap('app-attachments');
      await tester.tap(find.bySemanticsLabel('sunset.png'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 500));
      await tester.runAsync(() async {
        for (final e in find.byType(Image).evaluate()) {
          await precacheImage((e.widget as Image).image, e);
        }
      });
      await tester.pump(const Duration(milliseconds: 100));
      await cap('app-gallery');
    });
  });
}
