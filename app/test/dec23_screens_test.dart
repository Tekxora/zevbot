// Screenshots of the Dec 23 redesign: the text-file reader (Markdown, CSV) and the PDF reader,
// in light and dark. The PDF shot needs page pictures in ZEV_PDF_PAGES (page-1.png, page-2.png).
// Run: flutter test --run-skipped -t screens test/dec23_screens_test.dart
@Tags(['screens'])
library;

import 'dart:convert';
import 'dart:io' show File, Platform;
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/pdf_reader.dart';

import 'screens_test.dart' show capture, frame, loadFonts;

void main() {
  setUpAll(loadFonts);
  const files = {
    'notes.md': '# Hafte ka plan\n\n- **Mon:** Reel API tip\n- **Tue:** Carousel\n\n| Brand | Posts |\n|---|---|\n| Dawn Bot | 5 |\n| Acme | 3 |\n',
    'ads.csv': 'campaign,spend,clicks\nReel boost,1200,340\nStore setup,800,120\n',
  };
  for (final mode in ['light', 'dark']) {
    for (final e in files.entries) {
      testWidgets('reader ${e.key} $mode', (tester) async {
        Z.mode.value = mode;
        tester.view.physicalSize = const Size(824, 1830);
        tester.view.devicePixelRatio = 2;
        addTearDown(tester.view.reset);
        await tester.pumpWidget(frame(FileReader(name: e.key, load: () async => Uint8List.fromList(utf8.encode(e.value)), onDownload: () {})));
        for (var i = 0; i < 5; i++) {
          await tester.pump(const Duration(milliseconds: 100));
        }
        await capture(tester, 'dec23-reader-${e.key.split('.').last}-$mode');
      });
    }
  }

  final dir = Platform.environment['ZEV_PDF_PAGES'];
  for (final mode in ['light', 'dark']) {
    testWidgets('reader pdf $mode', (tester) async {
      Z.mode.value = mode;
      tester.view.physicalSize = const Size(824, 1830);
      tester.view.devicePixelRatio = 2;
      addTearDown(tester.view.reset);
      final pages = _FilePages(dir ?? '');
      await tester.pumpWidget(frame(PdfReader(name: 'ads-report.pdf', load: () async => Uint8List(10), onDownload: () {}, pages: pages)));
      await tester.pump();
      for (var i = 0; i < 6; i++) {
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 150)));
        await tester.pump(const Duration(milliseconds: 100));
      }
      for (final e in tester.elementList(find.byType(Image))) {
        await tester.runAsync(() => precacheImage((e.widget as Image).image, e));
      }
      await tester.pump();
      await capture(tester, 'dec23-reader-pdf-$mode');
    }, skip: dir == null);
  }
}

class _FilePages extends PdfPages {
  _FilePages(this.dir);
  final String dir;
  @override
  Future<int> open(Uint8List bytes) async => 2;
  @override
  Future<Uint8List> page(int index, int width) async => File('$dir/page-${index + 1}.png').readAsBytesSync();
}
