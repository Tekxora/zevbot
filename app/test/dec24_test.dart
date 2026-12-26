// Dec 24: tables always draw, a finger on a wide table scrolls only it, approvals fold into one
// tag, and talk between bots is a small tag.
// Screenshots: flutter test --run-skipped -t screens test/dec24_test.dart
@Tags(['screens'])
library;

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/markdown.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/list.dart';

import 'dec23c_screens_test.dart' show withTabs;
import 'screens_test.dart' show capture, fixtureStore, frame, loadFonts;

const table = 'Ye raha hisaab:\n| Cheez | Size | Kab | Kisne banaya | Kahan rakha hai |\n|---|---|---|---|---|\n| Frames | 41 GB | Kal | Video Editor |\n\n| Backup | 9 GB | Parson | Zev | Server ke backup folder mein |\nBaqi sab theek hai.';

void main() {
  setUpAll(loadFonts);

  testWidgets('a table without a blank line before it, or with a missing cell, still draws', (tester) async {
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: SizedBox(width: 320, child: Markdown(table)))));
    expect(find.byType(Table), findsOneWidget);
    expect(find.textContaining('---'), findsNothing);
    expect(find.textContaining('|'), findsNothing);
    expect(find.text('Baqi sab theek hai.', findRichText: true), findsOneWidget);
  });

  for (final mode in ['light', 'dark']) {
    testWidgets('approvals, tags and table $mode', (tester) async {
      Z.mode.value = mode;
      tester.view.physicalSize = const Size(804, 1748);
      tester.view.devicePixelRatio = 2;
      tester.view.padding = const FakeViewPadding(top: 100, bottom: 40);
      addTearDown(tester.view.reset);
      late Store s;
      await tester.runAsync(() async => s = await fixtureStore());
      final id = s.activeId!;
      final other = s.bots.firstWhere((b) => b['id'] != id)['id'];
      final now = DateTime.now().millisecondsSinceEpoch;
      Json card(int n, String state, {bool once = false}) => {
        'id': 9000 + n, 'botId': id, 'role': 'approval', 'text': '', 'at': now + n,
        'question': {'type': 'file_approval', 'title': 'Allow this server change?', 'detail': 'rm -rf /srv/old/frames-$n', 'action': 'server', 'state': state, 'once': once},
      };
      s.messages[id] = [
        {'id': 8001, 'botId': id, 'role': 'user', 'text': 'Storage khali karo', 'at': now - 5},
        {'id': 8002, 'botId': id, 'role': 'peer', 'fromBot': other, 'text': 'Do it', 'at': now - 4},
        {'id': 8003, 'botId': id, 'role': 'peer_reply', 'fromBot': other, 'text': 'Done', 'at': now - 3},
        {'id': 8004, 'botId': id, 'role': 'bot', 'text': table, 'at': now - 2},
        card(1, 'approved'), card(2, 'approved'), card(3, 'pending'),
      ];
      await tester.pumpWidget(frame(ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {})));
      for (var i = 0; i < 12; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }
      expect(find.textContaining('3 permission requests'), findsOneWidget);
      expect(find.text('Always allow server changes'), findsOneWidget);
      expect(find.textContaining('Reply to '), findsOneWidget);
      await capture(tester, 'd24-chat-$mode');
      // A drag to the right on the table scrolls it and sets no reply.
      final at = tester.getCenter(find.byType(Table));
      await tester.dragFrom(at, const Offset(-120, 0));
      await tester.pump(const Duration(milliseconds: 300));
      await tester.dragFrom(at, const Offset(150, 0));
      await tester.pump(const Duration(milliseconds: 300));
      expect(find.bySemanticsLabel(RegExp('Cancel reply|Remove reply')), findsNothing);
      await capture(tester, 'd24-scrolled-$mode');
      await tester.tap(find.textContaining('3 permission requests'));
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.textContaining('frames-1'), findsOneWidget);
      await capture(tester, 'd24-open-$mode');
      await tester.pumpWidget(const SizedBox());
      await tester.pump(const Duration(seconds: 1));
    });
  }

  testWidgets('the wave moves with the voice while recording', (tester) async {
    tester.view.physicalSize = const Size(804, 1748);
    tester.view.devicePixelRatio = 2;
    addTearDown(tester.view.reset);
    const channel = MethodChannel('com.zevbot.app/voice_typing');
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'startPcmStream') throw PlatformException(code: 'NO');
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    late Store s;
    await tester.runAsync(() async => s = await fixtureStore());
    await tester.pumpWidget(frame(ChatScreen(store: s, onBack: () {}, onDetails: () {}, onOpenScreen: () {})));
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.bySemanticsLabel(RegExp('voice', caseSensitive: false)).last);
    await tester.pump(const Duration(milliseconds: 100));
    Future<void> native(String method, Object value) =>
        messenger.handlePlatformMessage(channel.name, const StandardMethodCodec().encodeMethodCall(MethodCall(method, value)), (_) {});
    double tallest() => [
      for (final e in find.byType(AnimatedContainer).evaluate())
        if (e.size?.width == 3) e.size!.height,
    ].fold(0, (a, b) => a > b ? a : b);
    await native('onPartial', 'Zev ye kaam kar do');
    for (var i = 0; i < 12; i++) {
      await native('onRms', i.isEven ? .9 : .3);
      await tester.pump(const Duration(milliseconds: 65));
    }
    expect(tester.takeException(), isNull);
    expect(find.text('Zev ye kaam kar do'), findsOneWidget);
    expect(tallest(), greaterThan(12));
    await capture(tester, 'd24-voice');
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('more page', (tester) async {
    tester.view.physicalSize = const Size(804, 1748);
    tester.view.devicePixelRatio = 2;
    tester.view.padding = const FakeViewPadding(top: 100, bottom: 40);
    addTearDown(tester.view.reset);
    late Store s;
    await tester.runAsync(() async => s = await fixtureStore());
    await tester.pumpWidget(frame(withTabs(MorePage(store: s, onTab: (_) {}, onSettings: (_) {}, onApps: () {}, onNotifications: () {}, onLogout: () {}, usageLabel: () async => '12%'), 9)));
    for (var i = 0; i < 12; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    expect(find.text('Articles'), findsOneWidget);
    expect(find.text('Ads'), findsOneWidget);
    expect(find.text('Websites'), findsOneWidget);
    await capture(tester, 'd24-more');
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 1));
  });
}
