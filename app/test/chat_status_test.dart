import 'dart:io' show File;
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:zev/api.dart';
import 'package:zev/store.dart';

class _SilentBackend implements Backend {
  @override
  String get origin => 'https://zev.test';
  @override
  Map<String, String> get authHeaders => const {};
  @override
  Future<dynamic> call(String method, String path, [Object? body]) async => <String, dynamic>{};
  @override
  Stream<ServerEvent> events() => const Stream.empty();
  @override
  Future<Map<String, dynamic>> uploadFile(String botId, String name, int size, Future<Uint8List> Function(int, int) read, void Function(int) progress) async => {};
  @override
  Future<Uint8List> download(String path) async => Uint8List(0);
  @override
  Future<void> downloadTo(String path, File file, void Function(int, int) progress) async => file.writeAsBytesSync(const [1, 2, 3]);
  @override
  Future<dynamic> putBytes(String path, Uint8List bytes, String type) async => {};
  @override
  Future<dynamic> postBytes(String path, Uint8List bytes, String type) async => <String, dynamic>{};
  @override
  Uri resolve(String path) => Uri.parse(origin).resolve(path);
  @override
  Future<void> logout() async {}
}

void main() {
  test('the live line never shows a full assistant sentence', () {
    expect(
      workLabel({
        'activity': 'Brand add ho gaya. Ab Dawn Bot ke Instagram account ko check karta hoon',
        'status': 'Updating planner',
      }),
      'Updating planner',
    );
    expect(workLabel({'activity': 'Adding Dawn Bot', 'status': 'Working'}), 'Adding Dawn Bot');
    expect(workLabel({'activity': '', 'status': 'Checking Instagram'}), 'Checking Instagram');
    expect(
      workLabel({
        'activity': 'Brand add ho gaya. Ab Dawn Bot ke Instagram account ko check karta hoon',
        'status': 'Brand add ho gaya. Ab Dawn Bot ke Instagram account ko check karta hoon',
      }),
      'Working',
    );
    expect(shortLabel('Deleting old brands'), 'Deleting old brands');
    expect(shortLabel('Ho gaya, Boss. Planner mein ab do brands hain'), '');
  });

  test('a saved bot message replaces the draft without dropping the bubble first', () {
    final s = Store(_SilentBackend());
    s.bots = [
      {'id': 'zev', 'name': 'Zev', 'working': true, 'status': 'Updating planner', 'activity': 'Adding Dawn Bot'},
    ];
    s.messages['zev'] = [];
    s.handleEvent({'type': 'draft', 'botId': 'zev', 'text': 'Ho gaya, Boss. Planner mein ab do brands hain.'});
    expect(s.drafts['zev'], isNotEmpty);
    s.handleEvent({'type': 'status', 'botId': 'zev', 'working': false});
    expect(s.drafts['zev'], isNotEmpty, reason: 'working=false must not clear the draft before the saved message');
    s.handleEvent({
      'type': 'message',
      'message': {'id': 9, 'botId': 'zev', 'role': 'bot', 'text': 'Ho gaya, Boss. Planner mein ab do brands hain.'},
    });
    expect(s.drafts.containsKey('zev'), isFalse);
    expect(s.messages['zev']!.single['text'], contains('Ho gaya, Boss'));
  });
}
