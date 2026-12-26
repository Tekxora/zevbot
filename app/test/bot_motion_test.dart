import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/avatar.dart';

Widget _bot({required bool working}) => MediaQuery(
      data: const MediaQueryData(disableAnimations: true),
      child: Directionality(
        textDirection: TextDirection.ltr,
        child: Center(child: BotAvatar(id: 'zev', color: '#2563eb', working: working)),
      ),
    );

void main() {
  testWidgets('a bot moves only while it works', (tester) async {
    await tester.pumpWidget(_bot(working: false));
    await tester.pump(const Duration(milliseconds: 16));
    expect(tester.hasRunningAnimations, isFalse, reason: 'an idle bot is a still picture');

    await tester.pumpWidget(_bot(working: true));
    await tester.pump(const Duration(seconds: 20));
    expect(tester.hasRunningAnimations, isTrue, reason: 'it keeps moving for the whole run, also with reduced motion');

    await tester.pumpWidget(_bot(working: false));
    await tester.pump(const Duration(milliseconds: 16));
    expect(tester.hasRunningAnimations, isFalse);
  });

  test('every colour can be picked once', () {
    expect(botColors.toSet().length, botColors.length);
    expect(botColors.length, 18);
  });
}
