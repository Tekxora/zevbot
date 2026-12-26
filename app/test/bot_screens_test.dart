// The working routine frame by frame, idle bots in every shape, and every colour.
// Run: flutter test --run-skipped -t screens test/bot_screens_test.dart
@Tags(['screens'])
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/avatar.dart';

import 'screens_test.dart' show capture, frame;

void main() {
  testWidgets('bots', (tester) async {
    tester.view.physicalSize = const Size(824, 900);
    tester.view.devicePixelRatio = 2;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(frame(Center(
      child: Wrap(spacing: 8, runSpacing: 10, children: [
        for (final s in avatarShapes) ZAvatar(color: '#2563eb', shape: s, size: 42),
        for (final c in botColors) ZAvatar(color: c, size: 36),
        // Seeds 0 to 23 places apart start each copy at a later moment of the routine.
        for (var i = 0; i < 24; i++) BotAvatar(id: String.fromCharCode(0x4000 + i * 58), color: '#ec4899', working: true, size: 40),
      ]),
    )));
    await tester.pump(const Duration(milliseconds: 16));
    await capture(tester, 'app-bots');
    await tester.pumpWidget(const SizedBox());
  });
}
