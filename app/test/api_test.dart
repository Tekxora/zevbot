import 'package:flutter_test/flutter_test.dart';
import 'package:zev/api.dart';

void main() {
  test('normalizes server addresses', () {
    expect(normalizeServer(''), isNull);
    expect(normalizeServer('http://example.test'), isNull);
    expect(normalizeServer('example.test'), 'https://example.test/');
    expect(normalizeServer(' https://example.test/app?x=1 '), 'https://example.test/');
    expect(normalizeServer('https://example.test:8443'), 'https://example.test:8443/');
  });
}
