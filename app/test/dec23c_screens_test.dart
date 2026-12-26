// Screenshots for the clear header (content scrolled under it), the + inside a tall input,
// and the one-line input, in light and dark.
// Run: flutter test --run-skipped -t screens test/dec23c_screens_test.dart
@Tags(['screens'])
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/workspace.dart';

import 'screens_test.dart' show capture, fixtureStore, frame, loadFonts;

Widget withTabs(Widget page, int tab) => Builder(
      builder: (context) {
        final mq = MediaQuery.of(context);
        return Stack(children: [
          Positioned.fill(child: MediaQuery(data: mq.copyWith(padding: mq.padding.copyWith(bottom: 64 + 12 + mq.padding.bottom)), child: page)),
          Positioned(left: 0, right: 0, bottom: 0, child: WorkspaceTabs(tab: tab, onTab: (_) {}, unread: true)),
        ]);
      },
    );

/// A plain iOS-like status bar (clock, signal, battery) so the shots show where the phone's own
/// bar sits above the header.
class _StatusBar extends StatelessWidget {
  const _StatusBar();
  @override
  Widget build(BuildContext context) {
    final h = MediaQuery.of(context).padding.top;
    return IgnorePointer(
      child: SizedBox(
        height: h,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(30, 0, 26, 6),
          child: Row(crossAxisAlignment: CrossAxisAlignment.end, children: [
            Text('9:41', style: Z.t(16, weight: FontWeight.w600)),
            const Spacer(),
            for (final hgt in [5.0, 7.5, 10.0, 12.5]) Container(width: 3.5, height: hgt, margin: const EdgeInsets.only(left: 2), decoration: BoxDecoration(color: Z.text, borderRadius: BorderRadius.circular(1))),
            const SizedBox(width: 8),
            Container(width: 24, height: 12, decoration: BoxDecoration(border: Border.all(color: Z.textDim), borderRadius: BorderRadius.circular(4)), padding: const EdgeInsets.all(1.5), child: Container(decoration: BoxDecoration(color: Z.text, borderRadius: BorderRadius.circular(2)))),
          ]),
        ),
      ),
    );
  }
}

void main() {
  setUpAll(loadFonts);
  Future<void> shoot(WidgetTester tester, String name, Widget Function(Store s) build, {Future<void> Function()? then}) async {
    tester.view.physicalSize = const Size(804, 1748);
    tester.view.devicePixelRatio = 2;
    tester.view.padding = const FakeViewPadding(top: 100, bottom: 40);
    addTearDown(tester.view.reset);
    late Store s;
    await tester.runAsync(() async => s = await fixtureStore());
    await tester.pumpWidget(frame(Stack(children: [Positioned.fill(child: build(s)), const Positioned(left: 0, right: 0, top: 0, child: _StatusBar())])));
    for (var i = 0; i < 20; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    if (then != null) {
      await then();
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }
    }
    await capture(tester, name);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 1));
  }

  Widget chat(Store s) => ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {});
  Future<void> scrollUp(WidgetTester tester, Finder f, double by) async {
    if (f.evaluate().isEmpty) return;
    await tester.drag(f.first, Offset(0, by));
  }

  for (final mode in ['light', 'dark']) {
    testWidgets('one line $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'c-oneline-$mode', chat, then: () => tester.enterText(find.byType(TextField).last, 'Salam'));
    });
    testWidgets('tall input $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'c-tall-$mode', chat, then: () => tester.enterText(find.byType(TextField).last, 'Yar ye kaam jaldi karo aur Zev ka APK GitHub par daal do, phir website ka header bhi check karna aur batana kya hua'));
    });
    testWidgets('chat scrolled $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'c-chatscroll-$mode', chat, then: () => scrollUp(tester, find.byType(Scrollable), 260));
    });
    testWidgets('planner scrolled $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'c-plannerscroll-$mode', (s) => withTabs(WorkspaceScreen(store: s, tab: 2, onOpenBot: (_) {}), 2), then: () => scrollUp(tester, find.byType(Scrollable), -220));
    });
    testWidgets('ads scrolled $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'c-adsscroll-$mode', (s) => withTabs(WorkspaceScreen(store: s, tab: 3, onOpenBot: (_) {}), 3), then: () => scrollUp(tester, find.byType(Scrollable), -260));
    });
  }
}
