import 'dart:convert';
import 'dart:io';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:zev/api.dart';

/// A tiny stand-in for the Zev server's owner login rules.
Future<HttpServer> fakeServer() async {
  final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
  final origin = 'http://127.0.0.1:${server.port}';
  server.listen((req) async {
    final res = req.response;
    String? cookie(String name) => req.cookies.where((c) => c.name == name).map((c) => c.value).firstOrNull;
    void json(int status, Object body) {
      res.statusCode = status;
      res.headers.contentType = ContentType.json;
      res.write(jsonEncode(body));
    }

    if (req.method != 'GET' && req.headers.value('origin') != origin) {
      json(403, {'error': 'Same-origin requests are required'});
    } else if (req.uri.path == '/api/auth/login') {
      final body = jsonDecode(await utf8.decoder.bind(req).join());
      if (body['password'] == 'pw') {
        res.headers.add('set-cookie', '__Host-zev_challenge=ch1; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=600');
        json(200, {'secondFactorRequired': true});
      } else {
        json(401, {'error': 'Invalid login'});
      }
    } else if (req.uri.path == '/api/auth/verify') {
      final body = jsonDecode(await utf8.decoder.bind(req).join());
      if (cookie('__Host-zev_challenge') == 'ch1' && body['code'] == '123456') {
        res.headers.add('set-cookie', '__Host-zev_challenge=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0');
        res.headers.add('set-cookie', '__Host-zev_session=s1; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=28800');
        json(200, {'ok': true});
      } else {
        json(401, {'error': 'Invalid code'});
      }
    } else if (cookie('__Host-zev_session') != 's1') {
      json(401, {'error': 'Login required'});
    } else if (req.uri.path == '/api/state') {
      json(200, {
        'bots': [
          {'id': 'b1', 'name': 'Zev'},
        ],
      });
    } else if (req.uri.path == '/api/bots/b1/messages' && req.method == 'POST') {
      json(201, {'ok': true});
    } else if (req.uri.path == '/api/bots/b1/messages') {
      json(200, [
        {'id': 1, 'botId': 'b1', 'role': 'bot', 'text': 'Hi', 'error': false, 'at': 0},
      ]);
    } else {
      json(404, {'error': 'Not found'});
    }
    await res.close();
  });
  return server;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  // flutter_test replaces HttpClient with a fake; use the real one against the local server.
  setUp(() => HttpOverrides.global = null);

  test('owner login, then API calls with the session cookie', () async {
    FlutterSecureStorage.setMockInitialValues({});
    final server = await fakeServer();
    final api = ZevApi('http://127.0.0.1:${server.port}/', const FlutterSecureStorage());

    await expectLater(api.call('GET', '/api/state'), throwsA(isA<LoginRequired>()));
    await expectLater(api.login('owner', 'wrong'), throwsA(isA<ApiException>()));
    expect((await api.login('owner', 'pw'))['secondFactorRequired'], isTrue);
    await expectLater(api.verify('000000'), throwsA(isA<ApiException>()));
    await api.login('owner', 'pw');
    await api.verify('123456');
    expect(api.signedIn, isTrue);

    final state = await api.call('GET', '/api/state');
    expect((state['bots'] as List).first['name'], 'Zev');
    expect((await api.call('GET', '/api/bots/b1/messages')).first['text'], 'Hi');
    await api.call('POST', '/api/bots/b1/messages', {'text': 'hello'});

    final reopened = await ZevApi.open('http://127.0.0.1:${server.port}/', const FlutterSecureStorage());
    expect(reopened.signedIn, isTrue);
    await server.close(force: true);
  });
}
