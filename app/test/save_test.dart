import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/markdown.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/save.dart';

import 'screens_test.dart' show FakeBackend;

void main() {
  late Directory temp;
  final calls = <MethodCall>[];
  bool canOpen = true;

  setUp(() {
    temp = Directory.systemTemp.createTempSync('zev-save');
    calls.clear();
    canOpen = true;
    final m = TestWidgetsFlutterBinding.ensureInitialized().defaultBinaryMessenger;
    m.setMockMethodCallHandler(const MethodChannel('plugins.flutter.io/path_provider'), (_) async => temp.path);
    m.setMockMethodCallHandler(const MethodChannel('com.zevbot.app/files'), (call) async {
      calls.add(call);
      if (call.method == 'open') return canOpen;
      return {'uri': 'content://media/1', 'where': 'Gallery'};
    });
  });
  tearDown(() => temp.deleteSync(recursive: true));

  Future<void> run(WidgetTester tester, Future<void> Function(BuildContext) work) async {
    late BuildContext context;
    await tester.pumpWidget(MaterialApp(home: Builder(builder: (c) {
      context = c;
      return const SizedBox();
    })));
    await tester.runAsync(() => work(context));
    await tester.pump(const Duration(milliseconds: 300));
  }

  final api = FakeBackend(const {}, const {}, const {});

  testWidgets('a video goes straight to the gallery and can be opened from the pill', (tester) async {
    await run(tester, (c) => saveToPhone(c, api, '/f/1', 'reel.mp4'));
    expect(calls.single.method, 'save');
    expect(calls.single.arguments['name'], 'reel.mp4');
    expect(File(calls.single.arguments['path'] as String).lengthSync(), 3);
    expect(find.text('Saved to Gallery'), findsOneWidget);

    await tester.tap(find.text('Open'));
    await tester.pump();
    expect(calls.last.arguments['uri'], 'content://media/1');

    await tester.fling(find.text('Saved to Gallery'), const Offset(0, -60), 800);
    await tester.pump();
    expect(find.text('Saved to Gallery'), findsNothing, reason: 'a swipe up puts it away');
  });

  testWidgets('a file no app can open says so', (tester) async {
    canOpen = false;
    await run(tester, (c) => openElsewhere(c, api, '/f/2', 'contract.docx'));
    expect(find.text('No app on this phone opens DOCX files'), findsOneWidget);
  });

  testWidgets('a .md file keeps its headings, quotes, lists and code without blank lines between', (tester) async {
    const md = '# Plan\nIntro text\n## Steps\n1. One\n   more on one\n2. Two\n> Budget: 40\n- [ ] Todo\n- [x] Done\n---\n```\ncode\n```\nEnd';
    await tester.pumpWidget(const MaterialApp(home: Scaffold(body: SingleChildScrollView(child: Markdown(md, document: true)))));
    double size(String text) => tester.widget<Text>(find.text(text, findRichText: false)).textSpan!.style!.fontSize!;
    expect(size('Plan'), greaterThan(size('Steps')));
    expect(size('Steps'), greaterThan(size('Intro text')));
    expect(find.text('One more on one'), findsOneWidget);
    expect(find.text('Budget: 40'), findsOneWidget);
    expect(find.text('☐ Todo'), findsOneWidget);
    expect(find.text('☑ Done'), findsOneWidget);
    expect(find.text('End'), findsOneWidget);
    expect(find.textContaining('---'), findsNothing);
  });

  test('each kind of file is known by its name', () {
    expect(const SentFile('', 'a.MP4').video, isTrue);
    expect(const SentFile('', 'a.mp3').audio, isTrue);
    expect(const SentFile('', 'a.jpeg').image, isTrue);
    for (final n in ['a.md', 'a.txt', 'a.pdf', 'a.csv', 'a.json', 'a.svg']) {
      expect(readable(n), isTrue, reason: n);
    }
    expect(readable('a.docx'), isFalse);
  });
}
