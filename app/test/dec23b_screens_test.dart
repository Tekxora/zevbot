// Screenshots of the Dec 23 prototype-match redesign: the Chats tab with the glass tab bar,
// a chat, the More tab and a workspace page, in light and dark, at the prototype's size (402x874).
// Run: flutter test --run-skipped -t screens test/dec23b_screens_test.dart
@Tags(['screens'])
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/glass.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/list.dart';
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

  for (final mode in ['light', 'dark']) {
    testWidgets('chats $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-chats-$mode', (s) => withTabs(ChatList(store: s, onOpen: (_) {}, onNewBot: () {}, onNewSection: ([_]) {}, onSettings: (_) {}, onApps: () {}, onNotifications: () {}, onLogout: () {}, usageLabel: () async => '42% this week'), 0));
    });
    testWidgets('chat $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-chat-$mode', (s) => ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {}));
    });
    testWidgets('chat long message $mode', (tester) {
      Z.mode.value = mode;
      return shoot(
        tester,
        'p-chatlong-$mode',
        (s) => ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {}),
        then: () => tester.enterText(find.byType(TextField).last, 'Is hafte ka pura content plan banao: Dawn Bot ke liye 5 reels, Acme ke liye 3 carousel.\nHar post ka caption Roman Urdu me ho.\nPlanner me draft kar do, publish mat karna.\nAur Ads me ad spend ka summary bhi bhej do.'),
      );
    });
    testWidgets('more $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-more-$mode', (s) => withTabs(MorePage(store: s, onTab: (_) {}, onSettings: (_) {}, onApps: () {}, onNotifications: () {}, onLogout: () {}, usageLabel: () async => '42%'), 9));
    });
    testWidgets('planner $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-planner-$mode', (s) => withTabs(WorkspaceScreen(store: s, tab: 2, onOpenBot: (_) {}), 2));
    });
    testWidgets('ads $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-ads-$mode', (s) => withTabs(WorkspaceScreen(store: s, tab: 3, onOpenBot: (_) {}), 3));
    });
    testWidgets('content $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-content-$mode', (s) => withTabs(WorkspaceScreen(store: s, tab: 1, onOpenBot: (_) {}), 1));
    });
    testWidgets('websites $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-websites-$mode', (s) => withTabs(WorkspaceScreen(store: s, tab: 4, onOpenBot: (_) {}), 4));
    });
    testWidgets('articles $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-articles-$mode', (s) => ArticlesPage(store: s));
    });
    testWidgets('planner filter menu $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-plannermenu-$mode', (s) => withTabs(WorkspaceScreen(store: s, tab: 2, onOpenBot: (_) {}), 2), then: () async {
        final f = find.byWidgetPredicate((w) => w is GlassIconButton && w.label == 'Filters');
        if (f.evaluate().isNotEmpty) await tester.tap(f.first);
      });
    });
    testWidgets('ads actions menu $mode', (tester) {
      Z.mode.value = mode;
      return shoot(tester, 'p-adsmenu-$mode', (s) => withTabs(WorkspaceScreen(store: s, tab: 3, onOpenBot: (_) {}), 3), then: () async {
        final f = find.byWidgetPredicate((w) => w is GlassIconButton && w.label == 'Actions');
        if (f.evaluate().isNotEmpty) await tester.tap(f.first);
      });
    });
  }
}
