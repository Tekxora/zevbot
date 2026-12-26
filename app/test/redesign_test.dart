import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:zev/theme.dart';
import 'package:zev/markdown.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:zev/ui/bot_character.dart';
import 'package:zev/ui/workspace.dart';
import 'package:zev/ui/chat.dart' show FileReader, textViewable, readable;
import 'package:zev/ui/pdf_reader.dart';
import 'dart:convert';
import 'dart:typed_data';

void main() {
  testWidgets('Numeric cards keep labels and units on narrow phones', (tester) async {
    for (final kind in ['pie', 'line', 'bar']) {
      final card = '```zev-card\n{"title":"Usage","chart":"$kind","unit":"GB","items":[{"title":"A","value":3},{"title":"B","value":2}]}\n```';
      await tester.pumpWidget(MaterialApp(home: Scaffold(body: SizedBox(width: 280, child: Markdown(card)))));
      expect(find.text('3 GB'), findsOneWidget);
      expect(find.text('2 GB'), findsOneWidget);
      expect(tester.takeException(), isNull);
    }
  });

  testWidgets('BotCharacter renders all 8 glowing shapes in idle and working states', (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final sh in botCharacterShapes)
                BotCharacter(color: '#059669', shape: sh, size: 48, working: sh == 'orb'),
            ],
          ),
        ),
      ),
    );
    await tester.pump(const Duration(milliseconds: 200));
    expect(find.byType(BotCharacter), findsNWidgets(8));
    expect(tester.takeException(), isNull);
  });

  testWidgets('Theme follows the device only in device mode', (tester) async {
    tester.platformDispatcher.platformBrightnessTestValue = Brightness.light;
    addTearDown(tester.platformDispatcher.clearPlatformBrightnessTestValue);
    Z.loadTheme(null);
    expect(Z.mode.value, 'device');
    Z.toggleTheme();
    expect(Z.mode.value, 'light');
    expect(Z.isDark, isFalse);
    expect(Z.bgMain, const Color(0xFFF2F2F7));

    Z.toggleTheme();
    expect(Z.isDark, isTrue);
    expect(Z.bgMain, const Color(0xFF000000));

    Z.toggleTheme();
    expect(Z.mode.value, 'device');
    expect(Z.isDark, isFalse);
    tester.platformDispatcher.platformBrightnessTestValue = Brightness.dark;
    expect(Z.isDark, isTrue);
    Z.toggleTheme();
    expect(Z.isDark, isFalse);
  });

  testWidgets('Theme choice survives reopening the app', (tester) async {
    SharedPreferences.setMockInitialValues({'zev_theme': 'dark'});
    final prefs = await SharedPreferences.getInstance();
    Z.loadTheme(prefs);
    expect(Z.isDark, isTrue);
    Z.toggleTheme();
    Z.loadTheme(prefs);
    expect(Z.mode.value, 'device');
    Z.toggleTheme();
    expect(prefs.getString('zev_theme'), 'light');
    Z.loadTheme(null);
  });

  testWidgets('Chat renders a table and an actionable card at phone width', (tester) async {
    String? reply;
    const message = """
| Step | Result |
| --- | --- |
| Login | Passed |

```zev-card
{"title":"Review","items":[{"title":"Login"}],"actions":[{"label":"Next","reply":"Continue"}]}
```
""";
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: SizedBox(
      width: 300,
      child: Markdown(message, onReply: (value) => reply = value),
    ))));
    expect(find.byType(Table), findsOneWidget);
    await tester.tap(find.text('Next'));
    expect(reply, 'Continue');
    expect(tester.takeException(), isNull);
  });

  for (final size in [const Size(360, 780), const Size(390, 844)]) {
    testWidgets('Floating glass tab bar (Chats, Content, Planner, Websites, More) has zero overflow at ${size.width.toInt()}x${size.height.toInt()}', (tester) async {
      tester.view.physicalSize = size;
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);

      int active = 0;
      await tester.pumpWidget(
        MaterialApp(
          home: StatefulBuilder(
            builder: (context, setState) => Scaffold(
              backgroundColor: Z.bgMain,
              body: const Center(child: Text('Zev Mobile')),
              bottomNavigationBar: WorkspaceTabs(
                tab: active,
                onTab: (i) => setState(() => active = i),
              ),
            ),
          ),
        ),
      );
      await tester.pump(const Duration(milliseconds: 100));
      for (final label in ['Chats', 'Content', 'Planner', 'Websites', 'More']) {
        expect(find.text(label), findsOneWidget);
      }
      expect(tester.takeException(), isNull);

      // Tap More, then Content, and verify state updates cleanly
      await tester.tap(find.text('More'));
      await tester.pump(const Duration(milliseconds: 100));
      expect(active, 9);
      await tester.tap(find.text('Content'));
      await tester.pump(const Duration(milliseconds: 100));
      expect(active, 1);
      // Tap Content tab and verify state updates cleanly
      await tester.tap(find.text('Content'));
      await tester.pump(const Duration(milliseconds: 100));
      expect(active, 1);
      expect(tester.takeException(), isNull);
    });
  }

  testWidgets('Text files open in the reader: CSV as a table, text as text', (tester) async {
    expect(textViewable('notes.md'), isTrue);
    expect(textViewable('ADS.CSV'), isTrue);
    expect(textViewable('photo.png'), isFalse);
    expect(textViewable('report.pdf'), isFalse);
    await tester.pumpWidget(MaterialApp(home: FileReader(name: 'ads.csv', load: () async => Uint8List.fromList(utf8.encode('a,b\n"x, y",2\n')), onDownload: () {})));
    await tester.pump();
    await tester.pump();
    expect(find.byType(Table), findsOneWidget);
    expect(find.text('x, y'), findsOneWidget);
    await tester.pumpWidget(MaterialApp(home: FileReader(key: const ValueKey('log'), name: 'log.txt', load: () async => Uint8List.fromList(utf8.encode('line one')), onDownload: () {})));
    await tester.pump();
    await tester.pump();
    expect(find.text('line one'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('PDFs open in the in-app reader with a page count', (tester) async {
    expect(readable('Report.PDF'), isTrue);
    expect(pdfViewable('Report.PDF') && !pdfViewable('report.pdf.zip'), isTrue);
    final pages = _FakePages(3);
    await tester.pumpWidget(MaterialApp(home: PdfReader(name: 'report.pdf', load: () async => Uint8List(4), onDownload: () {}, pages: pages)));
    await tester.pump();
    await tester.pump();
    expect(find.text('1 / 3'), findsOneWidget);
    expect(pages.asked, isNotEmpty);
    expect(pages.asked.every((i) => i >= 0 && i < 3), isTrue);
    await tester.pumpWidget(const SizedBox());
    expect(pages.closed, isTrue);
    expect(tester.takeException(), isNull);
  });
}

class _FakePages extends PdfPages {
  _FakePages(this.count);
  final int count;
  final asked = <int>[];
  bool closed = false;
  // A 1x1 white PNG.
  static final _png = base64Decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=');
  @override
  Future<int> open(Uint8List bytes) async => count;
  @override
  Future<Uint8List> page(int index, int width) async {
    asked.add(index);
    return _png;
  }
  @override
  void close() => closed = true;
}
