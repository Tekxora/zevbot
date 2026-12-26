// Screenshots of the Dec 18 app changes: the bot list with the floating bottom nav, the
// chat composer and swipe-to-reply, and a chart read by pressing on it, in light and dark.
// Run: flutter test --run-skipped -t screens test/dec18_screens_test.dart
@Tags(['screens'])
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/list.dart';
import 'package:zev/ui/workspace.dart';

import 'screens_test.dart' show FakeBackend, capture, fixtureStore, frame, loadFonts;

Map<String, dynamic> websites() {
  final days = <Map<String, dynamic>>[];
  for (var i = 0; i < 28; i++) {
    final d = DateTime.utc(2026, 11, 20).add(Duration(days: i));
    days.add({
      'date': '${d.year}-${'${d.month}'.padLeft(2, '0')}-${'${d.day}'.padLeft(2, '0')}',
      'clicks': 40 + (i * 7) % 23 + i * 2,
      'impressions': 900 + (i * 53) % 400 + i * 30,
      'position': 12.0 - i * .15,
    });
  }
  return {
    'sites': [
      {'id': 's1', 'domain': 'example.com'},
    ],
    'active': {'id': 's1', 'domain': 'example.com'},
    'stats': {'clicks': 2210, 'impressions': 41200, 'avgPosition': 9.4, 'visitors': 5120},
    'daily': days,
    'health': [],
    'blogIdeas': [],
  };
}

void main() {
  setUpAll(loadFonts);

  Future<Store> open(WidgetTester tester, String mode) async {
    Z.mode.value = mode;
    tester.view.physicalSize = const Size(824, 1830);
    tester.view.devicePixelRatio = 2;
    addTearDown(tester.view.reset);
    late Store s;
    await tester.runAsync(() async => s = await fixtureStore());
    (s.api as FakeBackend).extra['websites'] = websites();
    return s;
  }

  Future<void> settle(WidgetTester tester) async {
    for (var i = 0; i < 20; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
  }

  for (final mode in ['light', 'dark']) {
    testWidgets('home $mode', (tester) async {
      final s = await open(tester, mode);
      await tester.pumpWidget(frame(Builder(builder: (context) {
        final mq = MediaQuery.of(context);
        return Stack(children: [
          Positioned.fill(
            child: MediaQuery(
              data: mq.copyWith(padding: mq.padding.copyWith(bottom: 64 + 12 + mq.padding.bottom)),
              child: ChatList(
                store: s,
                onOpen: (_) {},
                onNewBot: () {},
                onNewSection: ([_]) {},
                onSettings: (_) {},
                onApps: () {},
                onNotifications: () {},
                onLogout: () {},
                usageLabel: () async => 'Weekly usage · 42% used',
              ),
            ),
          ),
          Positioned(left: 0, right: 0, bottom: 0, child: WorkspaceTabs(tab: 0, onTab: (_) {})),
        ]);
      })));
      await settle(tester);
      await capture(tester, 'dec18-home-$mode');
    });

    testWidgets('chat swipe $mode', (tester) async {
      final s = await open(tester, mode);
      await tester.pumpWidget(frame(ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {})));
      await settle(tester);
      await capture(tester, 'dec18-chat-$mode');
      final target = find.textContaining('Developer ko bolo', findRichText: true).first;
      final g = await tester.startGesture(tester.getCenter(target) - const Offset(60, 0));
      for (var i = 0; i < 8; i++) {
        await g.moveBy(const Offset(10, 0));
        await tester.pump(const Duration(milliseconds: 16));
      }
      await capture(tester, 'dec18-chat-swiping-$mode');
      await g.up();
      await settle(tester);
      await capture(tester, 'dec18-chat-replying-$mode');
    });

    testWidgets('websites chart $mode', (tester) async {
      final s = await open(tester, mode);
      await tester.pumpWidget(frame(WebsitesPage(store: s, onAsk: (_) {})));
      await settle(tester);
      final chart = find.text('Search clicks');
      expect(chart, findsOneWidget);
      final box = tester.getRect(find.ancestor(of: chart, matching: find.byType(Column)).first);
      final g = await tester.startGesture(Offset(box.left + box.width * .62, box.bottom - 60));
      await tester.pump(const Duration(milliseconds: 50));
      await g.moveBy(const Offset(14, 0));
      await settle(tester);
      await capture(tester, 'dec18-websites-chart-$mode');
      await g.up();
    });
  }
}
