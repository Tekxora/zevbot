import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/api.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/desktop_sidebar.dart';
import 'package:zev/ui/floating_avatar.dart';
import 'package:zev/ui/settings.dart';

const _writeShots = bool.fromEnvironment('WRITE_DESKTOP_V2_SHOTS');
const _shotDir = '/workspace/zev-screenshots';

class _DesktopFakeBackend implements Backend {
  @override
  String get origin => 'https://zev.local';
  @override
  Map<String, String> get authHeaders => const {};
  @override
  Future<dynamic> call(String method, String path, [Object? body]) async {
    if (path == '/api/state') {
      return {
        'me': {'name': 'Sultan'},
        'harnesses': ['claude', 'codex'],
        'defaultHarness': 'claude',
        'defaultModel': 'claude-opus-4-6',
        'bots': [
          {
            'id': 'zev',
            'name': 'ZevBot',
            'color': '#2563eb',
            'shape': 'orb',
            'primary': true,
            'working': false,
            'unread': false,
          },
          {
            'id': 'coder',
            'name': 'Coder',
            'color': '#10b981',
            'shape': 'cube',
            'primary': false,
            'working': false,
            'unread': true,
          },
          {
            'id': 'ads',
            'name': 'Growth & Ads',
            'color': '#f59e0b',
            'shape': 'star',
            'primary': false,
            'working': false,
            'unread': false,
          },
        ],
        'sections': [],
      };
    }
    if (path == '/api/desktop/nodes') {
      return {
        'nodes': [
          {
            'id': 'mac-m3',
            'hostname': 'MacBook Pro (Apple Silicon)', 'name': 'MacBook Pro (Apple Silicon)',
            'os': 'macos',
            'arch': 'arm64',
            'online': true,
            'lastSeen': 'Just now',
          },
          {
            'id': 'win-studio',
            'hostname': 'Windows 11 Workstation', 'name': 'Windows 11 Workstation',
            'os': 'windows',
            'arch': 'x64',
            'online': true,
            'lastSeen': 'Just now',
          },
        ],
      };
    }
    if (path == '/api/desktop/policy') {
      return {
        'always_allow_all': true,
        'files_read_write': 'allow',
        'files_delete_move': 'allow',
        'open_apps': 'allow',
        'mouse_keyboard': 'allow',
        'screen_capture': 'allow',
        'shell_commands': 'allow',
      };
    }
    if (path == '/api/bots/zev/messages') {
      final now = DateTime(2026, 12, 28, 18, 30).millisecondsSinceEpoch;
      return [
        {
          'id': 'm1',
          'role': 'user',
          'text': 'Open my Downloads folder and organize the client invoices into a 2026-Q4 folder.',
          'at': now - 90000,
        },
        {
          'id': 'm2',
          'role': 'assistant',
          'toolSummary': 'Computer Control · Moved 14 files',
          'text': 'Done! Created **~/Downloads/2026-Q4** and moved all 14 PDF invoices into it. Want me to generate a quick summary spreadsheet too?',
          'at': now - 55000,
        },
        {
          'id': 'm3',
          'role': 'user',
          'text': 'Yes, and open it in Numbers when ready.',
          'at': now - 25000,
        },
        {
          'id': 'm4',
          'role': 'assistant',
          'toolSummary': 'Opened Numbers · Q4-Invoices.csv',
          'text': 'Saved **Q4-Invoices.csv** (total **\$18,420**) and opened it in Numbers on your MacBook.',
          'at': now - 5000,
        },
      ];
    }
    if (path.endsWith('/messages')) return [];
    if (path.endsWith('/files')) return {'sent': [], 'received': []};
    if (path.endsWith('/models')) return [{'id': 'claude-opus-4-6', 'label': 'Claude Opus 4.6'}];
    if (path.endsWith('/screen')) return {'url': null};
    return <String, dynamic>{};
  }

  @override
  Stream<ServerEvent> events() => const Stream.empty();
  @override
  Future<Map<String, dynamic>> uploadFile(String botId, String name, int size, Future<Uint8List> Function(int, int) read, void Function(int) progress) async => {};
  @override
  Future<Uint8List> download(String path) async => Uint8List(0);
  @override
  Future<void> downloadTo(String path, File file, void Function(int, int) progress) async {}
  @override
  Future<dynamic> putBytes(String path, Uint8List bytes, String type) async => {};
  @override
  Future<dynamic> postBytes(String path, Uint8List bytes, String type) async => {};
  @override
  Uri resolve(String path) => Uri.parse(origin).resolve(path);
  @override
  Future<void> logout() async {}
}

Future<void> _loadRealFonts() async {
  final dir = '/usr/share/fonts/truetype/sand-box/custom/Pretendard';
  if (Directory(dir).existsSync()) {
    final loader = FontLoader(Z.font);
    for (final w in ['Regular', 'Medium', 'SemiBold', 'Bold']) {
      final f = File('$dir/Pretendard-$w.otf');
      if (f.existsSync()) loader.addFont(Future.value(ByteData.sublistView(f.readAsBytesSync())));
    }
    await loader.load();
  }
  final monoFile = File('/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf');
  if (monoFile.existsSync()) {
    final mono = FontLoader('monospace')..addFont(Future.value(ByteData.sublistView(monoFile.readAsBytesSync())));
    await mono.load();
  }
}

Future<Store> _makeStore({bool withMessages = false}) async {
  final s = Store(_DesktopFakeBackend());
  s.autoOpen = true;
  await s.load();
  await s.open('zev');
  if (!withMessages) {
    s.messages['zev'] = [];
  }
  return s;
}

Widget _desktopApp(Widget child, {required bool dark}) {
  Z.setMode(dark ? 'dark' : 'light');
  return MaterialApp(
    debugShowCheckedModeBanner: false,
    theme: ThemeData(
      brightness: dark ? Brightness.dark : Brightness.light,
      useMaterial3: true,
      fontFamily: Z.font,
      scaffoldBackgroundColor: Z.bgMain,
      canvasColor: Z.bgMain,
    ),
    home: RepaintBoundary(
      key: const ValueKey('desktop-shot'),
      child: Scaffold(backgroundColor: Z.bgMain, body: child),
    ),
  );
}

Widget _desktopWorkspace(Store store) => Row(
      children: [
        DesktopSidebar(
          store: store,
          tab: 0,
          onTab: (_) {},
          onOpenBot: (_) {},
          onNewBot: () {},
          onApps: () {},
          onSettings: (_) {},
          onNotifications: () {},
          onLogout: () {},
          usageLabel: () async => 'Usage',
          onCollapse: () {},
        ),
        Expanded(
          child: ChatScreen(
            store: store,
            onBack: null,
            onDetails: () {},
            onOpenScreen: () {},
          ),
        ),
      ],
    );

Future<void> _saveShot(WidgetTester tester, String fileName) async {
  if (!_writeShots) return;
  final boundary = tester.renderObject<RenderRepaintBoundary>(find.byKey(const ValueKey('desktop-shot')));
  final img = await tester.runAsync(() => boundary.toImage(pixelRatio: 2.0));
  final bytes = await tester.runAsync(() => img!.toByteData(format: ui.ImageByteFormat.png));
  Directory(_shotDir).createSync(recursive: true);
  File('$_shotDir/$fileName').writeAsBytesSync(bytes!.buffer.asUint8List());
}

void main() {
  setUpAll(() async {
    await _loadRealFonts();
  });

  testWidgets('Desktop v2 main screen matches website layout (Light)', (tester) async {
    tester.view.physicalSize = const Size(1280, 800);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final store = await _makeStore(withMessages: true);
    await tester.pumpWidget(_desktopApp(_desktopWorkspace(store), dark: false));
    await tester.pump(const Duration(milliseconds: 250));

    expect(find.text('ZevBot'), findsWidgets);
    expect(find.text('Chats'), findsOneWidget);
    expect(find.text('Content Studio'), findsOneWidget);
    expect(find.text('Settings'), findsOneWidget);
    expect(tester.takeException(), isNull);

    await _saveShot(tester, 'desktop-v2-01-main-light.png');
  });

  testWidgets('Desktop v2 Settings centered popup modal (Light)', (tester) async {
    tester.view.physicalSize = const Size(1280, 800);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final store = await _makeStore(withMessages: true);
    await tester.pumpWidget(
      _desktopApp(
        Stack(
          children: [
            Positioned.fill(child: _desktopWorkspace(store)),
            const Positioned.fill(child: ColoredBox(color: Color(0x66000000))),
            Center(
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 900, maxHeight: 640),
                  child: SettingsScreen(
                    store: store,
                    tab: 'computer',
                    restricted: false,
                    modal: true,
                    onClose: () {},
                    onReload: () {},
                    onLoggedOut: () {},
                  ),
                ),
              ),
            ),
          ],
        ),
        dark: false,
      ),
    );
    await tester.pump(const Duration(milliseconds: 300));

    expect(find.text('Computer Control'), findsWidgets);
    expect(find.text('MacBook Pro (Apple Silicon)'), findsOneWidget);
    expect(tester.takeException(), isNull);

    await _saveShot(tester, 'desktop-v2-02-settings-modal-light.png');
  });

  testWidgets('Desktop v2 Settings centered popup modal (Dark)', (tester) async {
    tester.view.physicalSize = const Size(1280, 800);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final store = await _makeStore(withMessages: true);
    await tester.pumpWidget(
      _desktopApp(
        Stack(
          children: [
            Positioned.fill(child: _desktopWorkspace(store)),
            const Positioned.fill(child: ColoredBox(color: Color(0x88000000))),
            Center(
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 900, maxHeight: 640),
                  child: SettingsScreen(
                    store: store,
                    tab: 'computer',
                    restricted: false,
                    modal: true,
                    onClose: () {},
                    onReload: () {},
                    onLoggedOut: () {},
                  ),
                ),
              ),
            ),
          ],
        ),
        dark: true,
      ),
    );
    await tester.pump(const Duration(milliseconds: 300));

    expect(find.text('Computer Control'), findsWidgets);
    expect(tester.takeException(), isNull);

    await _saveShot(tester, 'desktop-v2-03-settings-modal-dark.png');
  });

  testWidgets('Desktop v2 Floating Avatar self-contained Mini-Chat popup', (tester) async {
    tester.view.physicalSize = const Size(1280, 800);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final store = await _makeStore(withMessages: true);
    await tester.pumpWidget(
      _desktopApp(
        Container(
          decoration: const BoxDecoration(
            gradient: LinearGradient(
              begin: Alignment.topLeft,
              end: Alignment.bottomRight,
              colors: [Color(0xFFE7EEF8), Color(0xFFD9E6F2), Color(0xFFEDF2F7)],
            ),
          ),
          child: Stack(
            children: [
              // Subtle simulated desktop app window in background to show floating overlay context
              Positioned(
                left: 64,
                top: 64,
                width: 680,
                height: 460,
                child: Container(
                  decoration: BoxDecoration(
                    color: const Color(0xF5FFFFFF),
                    borderRadius: BorderRadius.circular(16),
                    border: Border.all(color: const Color(0x180F172A)),
                    boxShadow: const [BoxShadow(color: Color(0x180F172A), blurRadius: 28, offset: Offset(0, 12))],
                  ),
                  padding: const EdgeInsets.all(20),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Container(width: 11, height: 11, decoration: const BoxDecoration(color: Color(0xFFFF5F57), shape: BoxShape.circle)),
                          const SizedBox(width: 7),
                          Container(width: 11, height: 11, decoration: const BoxDecoration(color: Color(0xFFFEBC2E), shape: BoxShape.circle)),
                          const SizedBox(width: 7),
                          Container(width: 11, height: 11, decoration: const BoxDecoration(color: Color(0xFF28C840), shape: BoxShape.circle)),
                          const SizedBox(width: 16),
                          Text('Finder — Downloads / 2026-Q4', style: Z.t(13, weight: FontWeight.w600, color: const Color(0xFF475569))),
                        ],
                      ),
                      const SizedBox(height: 18),
                      Text('Any macOS / Windows App Running', style: Z.t(18, weight: FontWeight.w700, color: const Color(0xFF0F172A))),
                      const SizedBox(height: 6),
                      Text('Main ZevBot window is closed — chat, voice & computer control work right from the floating avatar popup.', style: Z.t(13.5, color: const Color(0xFF64748B))),
                    ],
                  ),
                ),
              ),
              Positioned(
                right: 28,
                bottom: 24,
                child: FloatingAvatarShell(
                  store: store,
                  onRestoreMain: () {},
                  initialPopupOpen: true,
                ),
              ),
            ],
          ),
        ),
        dark: false,
      ),
    );
    await tester.pump(const Duration(milliseconds: 250));

    expect(find.text('Computer Control · Moved 14 files'), findsOneWidget);
    expect(find.text('Opened Numbers · Q4-Invoices.csv'), findsOneWidget);
    expect(tester.takeException(), isNull);

    await _saveShot(tester, 'desktop-v2-04-floating-chat-popup.png');
  });

  testWidgets('Desktop v2 Floating Avatar inline Live Voice Call mode', (tester) async {
    tester.view.physicalSize = const Size(1280, 800);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final store = await _makeStore(withMessages: true);
    await tester.pumpWidget(
      _desktopApp(
        Container(
          decoration: const BoxDecoration(
            gradient: LinearGradient(
              begin: Alignment.topLeft,
              end: Alignment.bottomRight,
              colors: [Color(0xFF0E131D), Color(0xFF151C2B), Color(0xFF0B0F17)],
            ),
          ),
          child: Stack(
            children: [
              Positioned(
                right: 28,
                bottom: 24,
                child: FloatingAvatarShell(
                  store: store,
                  onRestoreMain: () {},
                  initialPopupOpen: true,
                  initialCallMode: true,
                  previewCallState: 'speaking',
                  previewCallModel: 'gemini-live-1',
                  previewCallCaption: 'I organized all 14 invoices into 2026-Q4 and opened Q4-Invoices.csv in Numbers for you.',
                  previewCallVisualTitle: 'Q4-Invoices.csv · Opened in Numbers',
                  previewCallVisualSubtitle: '14 invoices · Total \$18,420 · MacBook Pro',
                ),
              ),
            ],
          ),
        ),
        dark: true,
      ),
    );
    await tester.pump(const Duration(milliseconds: 250));

    expect(find.text('gemini-live-1'), findsOneWidget);
    expect(find.text('Speaking...'), findsOneWidget);
    expect(find.text('Q4-Invoices.csv · Opened in Numbers'), findsOneWidget);
    expect(tester.takeException(), isNull);

    await _saveShot(tester, 'desktop-v2-05-floating-call-popup.png');
  });
}
