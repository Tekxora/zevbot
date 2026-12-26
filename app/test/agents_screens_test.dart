// Screenshots of the sub-agents button and sheet (ADR 0043) on a chat, in light and dark.
// Run: flutter test --run-skipped -t screens test/agents_screens_test.dart
@Tags(['screens'])
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/agents.dart';
import 'package:zev/ui/chat.dart';

import 'screens_test.dart' show capture, fixtureStore, frame, loadFonts;

final _running = <Json>[
  {'id': 'a1', 'kind': 'worker', 'title': 'Acme ke liye 5 blog posts likhna', 'step': 'Writing post 3 of 5', 'elapsed': 412, 'canStop': true},
  {'id': 'a2', 'kind': 'render', 'title': 'Video render', 'step': 'Segment 4 of 6', 'elapsed': 95, 'done': 2140, 'total': 3600, 'unit': 'frames', 'left': 64, 'canStop': false},
  {'id': 'host-deploy', 'kind': 'job', 'title': 'Deploy zevbot', 'step': 'Building release', 'elapsed': 180, 'left': 240, 'canStop': false},
];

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
  Future<void> shoot(WidgetTester tester, String name, {bool open = false}) async {
    tester.view.physicalSize = const Size(804, 1748);
    tester.view.devicePixelRatio = 2;
    tester.view.padding = const FakeViewPadding(top: 100, bottom: 40);
    addTearDown(tester.view.reset);
    late Store s;
    await tester.runAsync(() async => s = await fixtureStore());
    s.agents[s.activeId!] = _running;
    await tester.pumpWidget(frame(Stack(children: [
      Positioned.fill(child: ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {})),
      const Positioned(left: 0, right: 0, top: 0, child: _StatusBar()),
    ])));
    for (var i = 0; i < 20; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    expect(find.byType(AgentsButton), findsOneWidget);
    if (open) {
      await tester.tap(find.byType(AgentsButton));
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }
      // Opening the sheet asks the server again, and the fixture server knows no agents.
      s.agents[s.activeId!] = _running;
      await tester.pump(const Duration(milliseconds: 1100));
      expect(find.text('Video render'), findsOneWidget);
    }
    await capture(tester, name);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 1));
  }

  for (final mode in ['light', 'dark']) {
    testWidgets('agents button $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-agents-$mode');
    });
    testWidgets('agents sheet $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-agentsheet-$mode', open: true);
    });
  }
}
