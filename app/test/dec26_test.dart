// Dec 26: typing into the bot's browser is live, its picture keeps its place while the keyboard is
// open, bookmarks and profiles are menus, a report opens from its card, and the Content page
// shows videos with their shorts.
import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:webview_flutter_platform_interface/webview_flutter_platform_interface.dart';
import 'package:zev/api.dart';
import 'package:zev/store.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/details.dart';
import 'package:zev/ui/previews.dart';
import 'package:zev/ui/report.dart';
import 'package:zev/ui/workspace.dart';

class FakeWeb extends WebViewPlatform {
  final List<String> ran = [];
  final Map<String, void Function(JavaScriptMessage)> channels = {};
  String page = '';
  @override
  PlatformWebViewController createPlatformWebViewController(PlatformWebViewControllerCreationParams p) => _Web(p, this);
  @override
  PlatformNavigationDelegate createPlatformNavigationDelegate(PlatformNavigationDelegateCreationParams p) => _Nav(p);
  @override
  PlatformWebViewWidget createPlatformWebViewWidget(PlatformWebViewWidgetCreationParams p) => _View(p);
  @override
  PlatformWebViewCookieManager createPlatformCookieManager(PlatformWebViewCookieManagerCreationParams p) => _Cookies(p);
}

class _Cookies extends PlatformWebViewCookieManager {
  _Cookies(super.p) : super.implementation();
  @override
  Future<void> setCookie(WebViewCookie cookie) async {}
}

class _Nav extends PlatformNavigationDelegate {
  _Nav(super.p) : super.implementation();
  PageEventCallback? finished;
  @override
  Future<void> setOnPageFinished(PageEventCallback f) async => finished = f;
  @override
  Future<void> setOnNavigationRequest(NavigationRequestCallback f) async {}
  @override
  Future<void> setOnPageStarted(PageEventCallback f) async {}
  @override
  Future<void> setOnProgress(ProgressCallback f) async {}
  @override
  Future<void> setOnHttpError(HttpResponseErrorCallback f) async {}
  @override
  Future<void> setOnWebResourceError(WebResourceErrorCallback f) async {}
  @override
  Future<void> setOnUrlChange(UrlChangeCallback f) async {}
}

class _Web extends PlatformWebViewController {
  _Web(super.p, this.host) : super.implementation();
  final FakeWeb host;
  _Nav? nav;
  @override
  Future<void> setPlatformNavigationDelegate(PlatformNavigationDelegate d) async => nav = d as _Nav;
  @override
  Future<void> addJavaScriptChannel(JavaScriptChannelParams c) async => host.channels[c.name] = c.onMessageReceived;
  @override
  Future<void> runJavaScript(String js) async => host.ran.add(js);
  @override
  Future<Object> runJavaScriptReturningResult(String js) async => true;
  @override
  Future<void> loadRequest(LoadRequestParams p) async => nav?.finished?.call('${p.uri}');
  @override
  Future<void> loadHtmlString(String html, {String? baseUrl}) async {
    host.page = html;
    nav?.finished?.call('about:blank');
  }

  @override
  Future<void> setJavaScriptMode(JavaScriptMode m) async {}
  @override
  Future<void> setBackgroundColor(Color c) async {}
  @override
  Future<void> enableZoom(bool on) async {}
}

class _View extends PlatformWebViewWidget {
  _View(super.p) : super.implementation();
  @override
  Widget build(BuildContext context) => const ColoredBox(key: ValueKey('picture'), color: Color(0xFF102030));
}

class Server implements Backend {
  final List<(String, String, Object?)> calls = [];
  List<Json> bookmarks = [];
  bool typing = false;
  static const at = 1798256519602;
  @override
  String origin = 'https://zev.test';
  Completer<void>? polish;
  @override
  Map<String, String> get authHeaders => const {};
  @override
  Uri resolve(String path) => Uri.parse(origin).resolve(path);
  @override
  Stream<ServerEvent> events() => const Stream.empty();
  @override
  Future<Uint8List> download(String path) async {
    calls.add(('GET', path, null));
    return Uint8List.fromList('<p>report</p>'.codeUnits);
  }

  @override
  Future<dynamic> call(String method, String path, [Object? body]) async {
    calls.add((method, path, body));
    if (path == '/api/state') {
      return {
        'me': {'name': 'Owner'},
        'screens': true,
        'bots': [
          {'id': 'b', 'name': 'Zev', 'color': '#30d158'},
        ],
      };
    }
    if (path.endsWith('/messages') && method == 'GET') return <Json>[];
    if (path.endsWith('/screen')) return {'url': '/screen/1/?token=x', 'size': '1280x800'};
    if (path.endsWith('/browser')) {
      if ((body as Map)['action'] == 'field') return {'typing': typing, 'top': 80, 'height': 800};
      return {
        'tabs': [
          {'index': 0, 'title': 'Example', 'url': 'https://example.com/', 'active': true},
        ],
      };
    }
    if (path == '/api/browser/profiles') {
      return {
        'active': 'main',
        'profiles': [
          {'id': 'main', 'name': 'Main', 'active': true},
          {'id': 'work', 'name': 'Work'},
        ],
      };
    }
    if (path == '/api/browser/bookmarks') {
      if (method == 'POST') bookmarks.add({'id': 'k1', ...(body as Map)});
      return {'bookmarks': bookmarks};
    }
    if (path == '/api/content/overview') {
      return {
        'editor': {'id': 'v', 'name': 'Video Editor'},
        'styles': <Json>[],
        'ideas': <Json>[],
        'videos': [
          {'id': 'v1', 'brandId': 'z', 'title': 'Store walkthrough', 'kind': 'long_form', 'durationSec': 750, 'createdAt': at},
          {'id': 'v2', 'brandId': 'z', 'title': 'Loose clip', 'kind': 'reel', 'createdAt': at},
        ],
        'reels': [
          {'id': 'r1', 'brandId': 'z', 'sourceVideoId': 'v1', 'title': 'Hook cut', 'hookText': 'Ruko!', 'status': 'planned', 'botId': 'v', 'createdAt': at},
          {'id': 'r2', 'brandId': 'z', 'title': 'On its own', 'status': 'ready', 'durationSec': 28, 'createdAt': at},
        ],
      };
    }
    if (path == '/api/voice-typing/clean') {
      await polish!.future;
      throw const ApiException('The server is busy');
    }
    if (path.startsWith('/api/planner')) {
      return {
        'brands': [
          {'id': 'z', 'name': 'Zev', 'profiles': <Json>[]},
        ],
        'posts': <Json>[],
      };
    }
    return <String, dynamic>{};
  }

  @override
  dynamic noSuchMethod(Invocation i) => super.noSuchMethod(i);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late FakeWeb web;
  late Server server;
  late Store store;

  Future<void> show(WidgetTester tester, Widget Function() page) async {
    web = FakeWeb();
    WebViewPlatform.instance = web;
    server = Server();
    store = Store(server)..activeId = 'b';
    tester.view.physicalSize = const Size(780, 1688);
    tester.view.devicePixelRatio = 2;
    addTearDown(tester.view.reset);
    await store.load();
    await tester.pumpWidget(MaterialApp(home: Scaffold(resizeToAvoidBottomInset: false, body: page())));
    for (var i = 0; i < 20; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
  }

  Future<void> done(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 3));
  }

  List<String> edits() => [for (final js in web.ran) if (js.contains('__zevEdit && ')) RegExp(r'__zevEdit\((.*)\);').firstMatch(js)![1]!];
  List<String> keys() => [for (final js in web.ran) if (js.contains('window.__zevKey && ')) RegExp(r"__zevKey\((.*)\);?").firstMatch(js)![1]!];

  testWidgets('a tap in a field opens the keyboard, and typing arrives letter by letter', (tester) async {
    await show(tester, () => ScreenPanel(store: store, onClose: () {}));
    await tester.tap(find.text('Take over'));
    await tester.pump();
    final before = tester.getSize(find.byKey(const ValueKey('picture')));
    server.typing = true;
    web.channels['ZevTouch']!(const JavaScriptMessage(message: 'tap:300.0:0.9000'));
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pump(const Duration(milliseconds: 400));
    expect(find.text('Select all'), findsOneWidget, reason: 'the keys row is there');
    // The phone's keyboard comes up: the picture keeps its size, so its zoom cannot jump.
    tester.view.viewInsets = const FakeViewPadding(bottom: 600);
    await tester.pump(const Duration(milliseconds: 300));
    expect(tester.getSize(find.byKey(const ValueKey('picture'))), before);
    web.ran.clear();
    const s = '\u200B';
    for (final (text, from) in [('h', 0), ('he', 0), ('hel', 0)]) {
      // Gboard keeps the word it is writing underlined; it must show in the page all the same.
      tester.testTextInput.updateEditingValue(TextEditingValue(text: '$s$text', selection: TextSelection.collapsed(offset: text.length + 1), composing: TextRange(start: from + 1, end: text.length + 1)));
      await tester.pump();
    }
    tester.testTextInput.updateEditingValue(const TextEditingValue(text: '${s}hal ', selection: TextSelection.collapsed(offset: 5)));
    tester.testTextInput.updateEditingValue(const TextEditingValue(text: '${s}hal', selection: TextSelection.collapsed(offset: 4)));
    expect(edits(), ['0, "h"', '0, "e"', '0, "l"', '2, "al "', '1, ""']);
    // A tap elsewhere closes the keyboard again.
    server.typing = false;
    web.channels['ZevTouch']!(const JavaScriptMessage(message: 'tap:100.0:0.5000'));
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pump(const Duration(milliseconds: 400));
    expect(find.text('Select all'), findsNothing);
    await done(tester);
  });

  testWidgets('the address bar types into the browser at once, and Enter goes there', (tester) async {
    await show(tester, () => ScreenPanel(store: store, onClose: () {}));
    final bar = find.byType(TextField).first;
    await tester.tap(bar);
    await tester.pump(const Duration(milliseconds: 100));
    web.ran.clear();
    await tester.enterText(bar, 'c');
    await tester.enterText(bar, 'ca');
    await tester.enterText(bar, 'cat');
    expect(edits(), ['0, "c"', '0, "a"', '0, "t"']);
    expect(keys().first, contains('KeyL'), reason: 'the first letter replaces the old address');
    server.calls.clear();
    await tester.testTextInput.receiveAction(TextInputAction.go);
    await tester.pump(const Duration(milliseconds: 100));
    expect(keys().last, contains('Enter'));
    expect(server.calls.where((c) => '${c.$3}'.contains('go')), isEmpty, reason: 'it is typed there already');
    await tester.pump(const Duration(seconds: 2));
    await done(tester);
  });

  testWidgets('bookmarks and profiles are menus', (tester) async {
    await show(tester, () => ScreenPanel(store: store, onClose: () {}));
    await tester.tap(find.bySemanticsLabel('Bookmarks'));
    await tester.pumpAndSettle(const Duration(milliseconds: 50), EnginePhase.sendSemanticsUpdate, const Duration(seconds: 3));
    await tester.tap(find.text('Bookmark this page'));
    await tester.pump(const Duration(seconds: 1));
    expect(server.bookmarks.single['url'], 'https://example.com/');
    await tester.pump(const Duration(seconds: 4));
    await tester.tap(find.bySemanticsLabel(RegExp('^Browser profile')));
    await tester.pump(const Duration(milliseconds: 100));
    await tester.pump(const Duration(milliseconds: 400));
    await tester.tap(find.text('Work'));
    await tester.pump(const Duration(milliseconds: 500));
    expect(server.calls.map((c) => c.$2), contains('/api/browser/profiles/work/switch'));
    await tester.pump(const Duration(seconds: 4));
    await done(tester);
  });

  testWidgets('a report opens from its card and answers go to its bot with the quote', (tester) async {
    final message = <String, dynamic>{
      'id': 7, 'botId': 'b', 'role': 'bot', 'text': 'x', 'at': Server.at,
      'shown': {'text': '', 'files': <Json>[], 'report': {'id': 'rep1', 'title': 'SEO audit', 'intro': 'What **changed**.', 'contents': ['Summary', 'Trend']}},
    };
    expect(wordsOf(message), 'SEO audit\n\nWhat **changed**.');
    await show(tester, () => Builder(builder: (context) => ReportCard(report: reportOf(message)!, onOpen: () => openReport(context, store, message))));
    expect(find.text('On this page'), findsOneWidget);
    await tester.tap(find.text('What changed.'));
    await tester.pump(const Duration(seconds: 1));
    await tester.pump(const Duration(seconds: 1));
    expect(web.page, contains('report'));
    web.channels['ZevReport']!(const JavaScriptMessage(message: '{"type":"section","title":"Trend"}'));
    await tester.tap(find.bySemanticsLabel('Comment'));
    await tester.pump();
    await tester.enterText(find.byType(TextField), 'Isko samjhao');
    await tester.tap(find.bySemanticsLabel('Send'));
    await tester.pump(const Duration(milliseconds: 200));
    final sent = server.calls.lastWhere((c) => c.$1 == 'POST' && c.$2 == '/api/bots/b/messages');
    expect((sent.$3 as Map)['text'], '> **Report: SEO audit**\n> Trend\n\nIsko samjhao');
    await done(tester);
  });

  testWidgets('Content shows videos with their shorts, and a new short goes to the editor', (tester) async {
    await show(tester, () => ContentPage(store: store, onAsk: (_) {}));
    expect(find.text('Store walkthrough'), findsOneWidget);
    expect(find.text('12:30'), findsOneWidget);
    expect(find.text('Being made'), findsOneWidget);
    expect(find.text('On its own'), findsNothing, reason: 'it promotes no video, so it is under Shorts');
    await tester.tap(find.text('Add short').first);
    await tester.pump(const Duration(milliseconds: 100));
    await tester.pump(const Duration(milliseconds: 500));
    await tester.tap(find.text('Send to Video Editor'));
    await tester.pump(const Duration(milliseconds: 500));
    final body = server.calls.lastWhere((c) => c.$1 == 'POST' && c.$2 == '/api/content/reels').$3 as Map;
    expect((body['sourceVideoId'], body['make'], body['title']), ('v1', true, 'Short: Store walkthrough'));
    await tester.pump(const Duration(seconds: 6));
    await tester.tap(find.text('Shorts'));
    await tester.pump(const Duration(milliseconds: 500));
    expect(find.text('On its own'), findsOneWidget);
    expect(find.text('Loose clip'), findsOneWidget);
    expect(tester.takeException(), isNull);
    await done(tester);
  });

  // --- voice typing ---------------------------------------------------------------------

  const voice = MethodChannel('com.zevbot.app/voice_typing');
  Future<void> phone(WidgetTester tester, String method, Object? value) => tester.binding.defaultBinaryMessenger
      .handlePlatformMessage(voice.name, const StandardMethodCodec().encodeMethodCall(MethodCall(method, value)), (_) {});

  List<double> wave(WidgetTester tester) => [
    for (final e in find.descendant(of: find.byKey(const ValueKey('voice-wave')), matching: find.byType(AnimatedContainer)).evaluate())
      e.size!.height,
  ];

  Widget chat() => ChatScreen(store: store, onBack: () {}, onDetails: () {}, onOpenScreen: () {});

  testWidgets('the wave moves while speaking and lies flat after, and a long dictation is never lost', (tester) async {
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(voice, (call) async {
      if (call.method == 'startPcmStream') throw MissingPluginException();
      if (call.method == 'stopLiveSpeech') return 'yaar kal wali video dobara banao';
      return true;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(voice, null));
    await show(tester, chat);
    server.polish = Completer<void>();
    await tester.tap(find.bySemanticsLabel('Voice typing'));
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byKey(const ValueKey('voice-wave')), findsOneWidget);
    for (var i = 0; i < 30; i++) {
      await phone(tester, 'onRms', .1);
      await tester.pump(const Duration(milliseconds: 70));
    }
    final quiet = wave(tester).reduce((a, b) => a > b ? a : b);
    // This phone reports no sound level at all; the words alone must move the wave.
    for (var i = 0; i < 12; i++) {
      await phone(tester, 'onPartial', 'yaar kal wali video ${'bohot ' * i}');
      await tester.pump(const Duration(milliseconds: 140));
    }
    final loud = wave(tester).reduce((a, b) => a > b ? a : b);
    expect(loud, greaterThan(quiet + 8), reason: 'quiet $quiet, speaking $loud');
    expect(find.textContaining('yaar kal wali video'), findsOneWidget, reason: 'the words show while speaking');

    await tester.tap(find.bySemanticsLabel('Finish voice typing'));
    await tester.pump(const Duration(milliseconds: 200));
    expect(find.text('Writing…'), findsOneWidget);
    for (var i = 0; i < 6; i++) {
      await tester.pump(const Duration(milliseconds: 100));
      expect(wave(tester).toSet(), {4.0}, reason: 'nothing moves once the user stopped speaking');
    }
    server.polish!.complete(); // The polishing fails: the words stay.
    await tester.pump(const Duration(milliseconds: 200));
    final kept = tester.widget<TextField>(find.byType(TextField).first).controller!.text;
    expect(kept, startsWith('yaar kal wali video bohot'), reason: 'the longer of what was heard stays');
    await done(tester);
  });

  testWidgets('live voice typing shows the words as they come and keeps them when the line breaks', (tester) async {
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(voice, (call) async => switch (call.method) {
      'startPcmStream' => 'voice.wav',
      'stopPcmStream' => null,
      _ => true,
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(voice, null));
    await show(tester, chat);
    final old = HttpOverrides.current;
    HttpOverrides.global = null;
    addTearDown(() => HttpOverrides.global = old);
    final asked = <Object?>[];
    WebSocket? line;
    late HttpServer http;
    await tester.runAsync(() async {
      http = await HttpServer.bind('127.0.0.1', 0);
      http.listen((r) async {
        final ws = line = await WebSocketTransformer.upgrade(r);
        ws.add(jsonEncode({'type': 'ready'}));
        ws.listen((m) {
          asked.add(m);
          if (m is String && m.contains('stop')) ws.add(jsonEncode({'type': 'done', 'text': 'Server ko deploy karo.'}));
        });
      });
    });
    server.origin = 'http://127.0.0.1:${http.port}';
    Future<void> wait() async {
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 150)));
      await tester.pump(const Duration(milliseconds: 100));
    }

    Future<void> begin() async {
      await tester.tap(find.bySemanticsLabel('Voice typing'));
      line = null;
      for (var i = 0; i < 30 && line == null; i++) {
        await wait();
      }
      await wait();
      await phone(tester, 'onPcm', Uint8List(3200));
      line!.add(jsonEncode({'type': 'interim', 'text': 'server ko dip'}));
      await wait();
      await wait();
      expect(find.text('server ko dip'), findsOneWidget);
      line!.add(jsonEncode({'type': 'final', 'seq': 1, 'text': 'server ko dip loye karo'}));
      line!.add(jsonEncode({'type': 'clean', 'seq': 1, 'text': 'Server ko deploy karo.'}));
      await wait();
      expect(find.text('Server ko deploy karo.'), findsOneWidget);
    }

    Future<void> finish() async {
      await tester.tap(find.bySemanticsLabel('Finish voice typing'));
      for (var i = 0; i < 4; i++) {
        await wait();
      }
    }

    await begin();
    await finish();
    expect(asked.whereType<List<int>>(), isNotEmpty, reason: 'the sound went out');
    expect(find.widgetWithText(TextField, 'Server ko deploy karo.'), findsOneWidget);

    tester.widget<TextField>(find.byType(TextField).first).controller!.clear();
    for (var i = 0; i < 4; i++) {
      await wait();
    }
    await begin();
    await tester.runAsync(() async => line!.close());
    await wait();
    await wait();
    await finish();
    expect(find.widgetWithText(TextField, 'Server ko deploy karo.'), findsOneWidget, reason: 'the line broke, the words stayed');
    await tester.runAsync(() => http.close(force: true));
    await done(tester);
  });
}
