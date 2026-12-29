import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/api.dart';
import 'package:zev/glass.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/chat.dart';
import 'package:zev/ui/voice_settings.dart';

Uint8List _fakeWav(int pcmLen) {
  final out = Uint8List(44 + pcmLen);
  out.setRange(0, 4, utf8.encode('RIFF'));
  out.setRange(8, 12, utf8.encode('WAVE'));
  out.setRange(12, 16, utf8.encode('fmt '));
  out.setRange(36, 40, utf8.encode('data'));
  return out;
}

class _FakeBackend implements Backend {
  @override
  String get origin => 'https://zev.local';
  @override
  Map<String, String> get authHeaders => const {};
  @override
  Future<dynamic> call(String method, String path, [Object? body]) async {
    if (path == '/api/state') {
      return {
        'me': {'name': 'Owner'},
        'harnesses': ['claude'],
        'defaultHarness': 'claude',
        'defaultModel': 'claude-opus-4-6',
        'bots': [
          {
            'id': 'zev',
            'name': 'Zev',
            'color': '#10b981',
            'shape': 'orb',
            'primary': true,
            'working': false,
            'unread': false,
          },
        ],
        'sections': [],
      };
    }
    if (path == '/api/bots/zev/messages') {
      final now = DateTime(2026, 12, 29, 7, 50).millisecondsSinceEpoch;
      return [
        {
          'id': 'm1',
          'role': 'assistant',
          'text': 'Everything is up and running with no errors found.',
          'at': now,
        },
      ];
    }
    if (path.endsWith('/files')) return {'sent': [], 'received': []};
    if (path.endsWith('/models')) return [{'id': 'claude-opus-4-6', 'label': 'Claude Opus 4.6'}];
    if (path.endsWith('/screen')) return {'url': null};
    return <String, dynamic>{};
  }

  @override
  Stream<ServerEvent> events() => const Stream.empty();
  @override
  Future<Map<String, dynamic>> uploadFile(String botId, String name, int size, Future<Uint8List> Function(int, int) read, void Function(int) progress) async => {};
  @override
  Future<Uint8List> download(String path) async => Uint8List(0);
  @override
  Future<void> downloadTo(String path, File file, void Function(int, int) progress) async {}
  @override
  Future<dynamic> putBytes(String path, Uint8List bytes, String type) async => {};
  @override
  Future<dynamic> postBytes(String path, Uint8List bytes, String type) async => {};
  @override
  Uri resolve(String path) => Uri.parse(origin).resolve(path);
  @override
  Future<void> logout() async {}
}

void main() {
  test('decodeVoicePreviewPayload decodes JSON audio_base64 into RIFF WAV bytes', () {
    final wav = _fakeWav(96);
    final jsonBytes = Uint8List.fromList(utf8.encode(jsonEncode({
      'voice_name': 'Aoede',
      'mime_type': 'audio/wav',
      'audio_base64': base64Encode(wav),
      'model': 'gemini-3.8-flash-lite-tts',
    })));
    final decoded = decodeVoicePreviewPayload(jsonBytes);
    expect(decoded, isNotNull);
    expect(decoded!.length, wav.length);
    expect(utf8.decode(decoded.sublist(0, 4)), 'RIFF');
    expect(utf8.decode(decoded.sublist(8, 12)), 'WAVE');
  });

  test('decodeVoicePreviewPayload accepts raw RIFF WAV and rejects non-WAV garbage', () {
    final wav = _fakeWav(64);
    expect(decodeVoicePreviewPayload(wav), equals(wav));
    expect(decodeVoicePreviewPayload(Uint8List.fromList(utf8.encode('{"error":"bad"}'))), isNull);
    expect(decodeVoicePreviewPayload(Uint8List.fromList(utf8.encode('not wav at all'))), isNull);
  });

  testWidgets('Phone composer centers + attach button vertically with single-line input pill', (tester) async {
    Z.setMode('dark');

    tester.view.physicalSize = const Size(390 * 2, 844 * 2);
    tester.view.devicePixelRatio = 2.0;
    addTearDown(tester.view.reset);

    final store = Store(_FakeBackend());
    store.autoOpen = true;
    await store.load();
    await store.open('zev');

    await tester.pumpWidget(
      MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: ThemeData(
          brightness: Brightness.dark,
          useMaterial3: true,
          fontFamily: Z.font,
          scaffoldBackgroundColor: Z.bgMain,
          canvasColor: Z.bgMain,
        ),
        home: Scaffold(
            backgroundColor: Z.bgMain,
            body: ChatScreen(
              store: store,
              onBack: () {},
              onDetails: () {},
              onOpenScreen: () {},
          ),
        ),
      ),
    );
    await tester.pump(const Duration(milliseconds: 300));

    final plusFinder = find.byWidgetPredicate(
      (w) => w is GlassIconButton && w.label == 'Add photos, camera or files',
    );
    final fieldFinder = find.byType(TextField);
    expect(plusFinder, findsOneWidget);
    expect(fieldFinder, findsOneWidget);

    final plusRect = tester.getRect(plusFinder);
    final pillFinder = find.ancestor(of: fieldFinder, matching: find.byType(Glass)).first;
    final pillRect = tester.getRect(pillFinder);

    final centerDelta = (plusRect.center.dy - pillRect.center.dy).abs();
    expect(centerDelta, lessThanOrEqualTo(1.0),
        reason: '+ button center (${plusRect.center.dy}) must align with input pill center (${pillRect.center.dy})');

  });
}
