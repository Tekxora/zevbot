import 'package:flutter_test/flutter_test.dart';
import 'package:zev/ui/details.dart';

void main() {
  test('viewerUri appends present=canvas while preserving token', () {
    final uri = Uri.parse('https://zev.example/screen/6901/?token=abc123');
    final out = ScreenPanel.viewerUri(uri);
    expect(out.scheme, 'https');
    expect(out.host, 'zev.example');
    expect(out.path, '/screen/6901/');
    expect(out.queryParameters['token'], 'abc123');
    expect(out.queryParameters['present'], 'canvas');
  });

  test('extractCookieHeader handles Cookie header cleanly', () {
    expect(ScreenPanel.extractCookieHeader(const {}), isNull);
    expect(ScreenPanel.extractCookieHeader(const {'Cookie': '  '}), isNull);
    expect(
      ScreenPanel.extractCookieHeader(const {'Cookie': '__Host-zev_session=tok123'}),
      '__Host-zev_session=tok123',
    );
  });

  test('typing goes to the page letter by letter, corrections too', () {
    const s = '\u200B';
    expect(ScreenPanel.typed(s, '${s}h'), (0, 'h'));
    expect(ScreenPanel.typed('${s}hel', '${s}hell'), (0, 'l'));
    expect(ScreenPanel.typed('${s}teh', '${s}the '), (2, 'he '));
    expect(ScreenPanel.typed('${s}hi', '${s}h'), (1, ''));
    expect(ScreenPanel.typed(s, ''), (1, ''), reason: 'Backspace in an empty field reaches the page');
    expect(ScreenPanel.typed('${s}a😀', '${s}a'), (1, ''), reason: 'an emoji is one character');
  });

  test('the picture only moves up when the keyboard would cover the field', () {
    expect(ScreenPanel.lift(tapped: 100, rest: 600, room: 300), 0);
    expect(ScreenPanel.lift(tapped: 400, rest: 600, room: 300), 250);
    expect(ScreenPanel.lift(tapped: 590, rest: 600, room: 300), 300, reason: 'never past its end');
    expect(ScreenPanel.lift(tapped: 590, rest: 600, room: 600), 0);
  });
}
