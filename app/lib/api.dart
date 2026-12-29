import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:isolate';
import 'dart:math';

import 'updater.dart';
import 'dart:typed_data';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';

/// Thrown when the server says the owner must log in again.
class LoginRequired implements Exception {
  const LoginRequired();
}

class ApiException implements Exception {
  const ApiException(this.message, [this.status = 0, this.data]);
  final String message;
  final int status;
  final dynamic data;
  @override
  String toString() => message;
}

/// Normalizes a typed address to https://host[:port]/; returns null if unusable.
String? normalizeServer(String input) {
  var text = input.trim();
  if (text.isEmpty) return null;
  if (!text.contains('://')) text = 'https://$text';
  final uri = Uri.tryParse(text);
  if (uri == null || uri.scheme != 'https' || uri.host.isEmpty) return null;
  return Uri(scheme: 'https', host: uri.host, port: uri.hasPort ? uri.port : null, path: '/').toString();
}

/// One server-sent event from /api/events.
class ServerEvent {
  const ServerEvent(this.name, this.data);
  final String name; // "message" for data events, else "hello" or "ping"
  final String data;
}

String sizeText(num bytes) {
  if (bytes < 1024) return '${bytes.round()} B';
  const units = ['KB', 'MB', 'GB', 'TB'];
  var value = bytes.toDouble();
  var unit = -1;
  do {
    value /= 1024;
    unit++;
  } while (value >= 1024 && unit < units.length - 1);
  return '${value >= 100 ? value.round() : value.toStringAsFixed(1)} ${units[unit]}';
}

/// What the app needs from a ZevBot server. The real one is [ZevApi]; tests use a fake.
abstract class Backend {
  String get origin;
  Map<String, String> get authHeaders;
  Future<dynamic> call(String method, String path, [Object? body]);
  Stream<ServerEvent> events();
  Future<Map<String, dynamic>> uploadFile(String botId, String name, int size, Future<Uint8List> Function(int start, int end) read, void Function(int sent) progress);
  Future<Uint8List> download(String path);

  /// Streams a file to [file], so a big video never has to fit in memory. [progress] gets the
  /// bytes so far and the total (-1 when the server does not say).
  Future<void> downloadTo(String path, File file, void Function(int got, int total) progress);

  /// Sends raw bytes (a profile photo) with their content type.
  Future<dynamic> putBytes(String path, Uint8List bytes, String type);
  Future<dynamic> postBytes(String path, Uint8List bytes, String type);
  Uri resolve(String path);
  Future<void> logout();
}

/// Talks to the ZevBot server the same way the web console does: owner login (password, then
/// code), the session cookie, and an Origin header on writes so the same-origin rule accepts them.
class ZevApi implements Backend {
  ZevApi(this.server, this._storage, {this.session});

  static const _serverKey = 'server_url';
  static const _sessionKey = 'session_cookie';
  static const sessionName = '__Host-zev_session';
  static const challengeName = '__Host-zev_challenge';
  static const chunk = 4 * 1024 * 1024;

  final String server;
  final FlutterSecureStorage _storage;
  final HttpClient _http = HttpClient()..connectionTimeout = const Duration(seconds: 15);
  String? session;
  String? _challenge;

  Uri get _base => Uri.parse(server);
  @override
  String get origin => _base.origin;
  bool get signedIn => session != null;

  @override
  Uri resolve(String path) => _base.resolve(path);

  @override
  Map<String, String> get authHeaders => {
        if (session != null) 'Cookie': '$sessionName=$session',
      };

  // The Mac keychain asks before a new build of the app may read what an older one saved. If that
  // is refused, or cannot be asked now, the owner signs in again instead of facing an empty app.
  static Future<String?> _saved(FlutterSecureStorage storage, String key) async {
    try {
      return await storage.read(key: key);
    } catch (_) {
      return null;
    }
  }

  static Future<void> _save(FlutterSecureStorage storage, String key, String value) async {
    try {
      await storage.write(key: key, value: value);
    } catch (_) {
      try {
        await storage.delete(key: key);
        await storage.write(key: key, value: value);
      } catch (_) {} // Signed in for as long as the app is open.
    }
  }

  static Future<void> _forget(FlutterSecureStorage storage, String key) async {
    try {
      await storage.delete(key: key);
    } catch (_) {}
  }

  static Future<String?> savedServer(FlutterSecureStorage storage) => _saved(storage, _serverKey);

  static Future<ZevApi> open(String server, FlutterSecureStorage storage) async {
    if (await _saved(storage, _serverKey) != server) await _save(storage, _serverKey, server);
    return ZevApi(server, storage, session: await _saved(storage, _sessionKey));
  }

  Future<void> forgetServer() async {
    await _forget(_storage, _serverKey);
    await _forget(_storage, _sessionKey);
  }

  /// Step 1: username or email and password. Returns the server's answer:
  /// `secondFactorRequired` (ask for a code) or `setupRequired` (signed in; set up 2FA first).
  Future<Map<String, dynamic>> login(String identifier, String password) async {
    final data = await call('POST', '/api/auth/login', {'identifier': identifier, 'password': password});
    return data is Map ? Map<String, dynamic>.from(data) : {'secondFactorRequired': true};
  }

  /// Step 2: the authenticator or recovery code.
  Future<void> verify(String code) async {
    await call('POST', '/api/auth/verify', {'code': code.trim()});
    if (session == null) throw const ApiException('Login did not finish. Try again.');
  }

  @override
  Future<void> logout() async {
    try {
      await call('POST', '/api/auth/logout', {});
    } catch (_) {}
    await _clearSession();
  }

  Future<void> _clearSession() async {
    session = null;
    await _forget(_storage, _sessionKey);
  }

  Future<HttpClientRequest> _open(String method, String path) async {
    final HttpClientRequest request;
    try {
      request = await _http.openUrl(method, _base.resolve(path));
    } on SocketException {
      throw const ApiException('Could not reach ZevBot. Check your connection.');
    }
    request.followRedirects = false;
    request.cookies.addAll([
      if (session != null) Cookie(sessionName, session!),
      if (_challenge != null) Cookie(challengeName, _challenge!),
    ]);
    if (method != 'GET') request.headers.set('Origin', origin);
    return request;
  }

  Future<void> _keepCookies(HttpClientResponse response) async {
    for (final c in response.cookies) {
      if (c.name == sessionName) {
        if (c.value.isEmpty || c.maxAge == 0) {
          await _clearSession();
        } else {
          session = c.value;
          await _save(_storage, _sessionKey, c.value);
        }
      } else if (c.name == challengeName) {
        _challenge = (c.value.isEmpty || c.maxAge == 0) ? null : c.value;
      }
    }
  }

  Future<dynamic> _read(HttpClientResponse response, String path) async {
    await _keepCookies(response);
    final text = await response.transform(utf8.decoder).join();
    dynamic data;
    try {
      // A long chat is megabytes; reading it here would freeze the screen meanwhile.
      data = text.isEmpty
          ? null
          : text.length > 100000
          ? await Isolate.run(() => jsonDecode(text))
          : jsonDecode(text);
    } on FormatException {
      data = null;
    }
    if (response.statusCode == 401 && !path.startsWith('/api/auth/login') && !path.startsWith('/api/auth/verify')) {
      await _clearSession();
      throw const LoginRequired();
    }
    if (response.statusCode >= 400) {
      final message = data is Map && data['error'] is String ? data['error'] as String : null;
      throw ApiException(message ?? 'HTTP ${response.statusCode}', response.statusCode, data);
    }
    return data;
  }

  @override
  Future<dynamic> call(String method, String path, [Object? body]) async {
    final request = await _open(method, path);
    request.headers.set(HttpHeaders.acceptHeader, 'application/json');
    request.headers.set(HttpHeaders.cacheControlHeader, 'no-store');
    if (body != null) {
      request.headers.contentType = ContentType.json;
      request.add(utf8.encode(jsonEncode(body)));
    }
    final HttpClientResponse response;
    try {
      response = await request.close().timeout(const Duration(seconds: 60));
    } on TimeoutException {
      throw const ApiException('Could not reach ZevBot. Check your connection.');
    } on IOException {
      throw const ApiException('Could not reach ZevBot. Check your connection.');
    }
    return _read(response, path);
  }

  @override
  Stream<ServerEvent> events() async* {
    final request = await _open('GET', '/api/events');
    request.headers.set(HttpHeaders.acceptHeader, 'text/event-stream');
    final response = await request.close();
    if (response.statusCode == 401) {
      await _clearSession();
      throw const LoginRequired();
    }
    if (response.statusCode != 200) throw ApiException('HTTP ${response.statusCode}', response.statusCode);
    var name = 'message';
    final data = StringBuffer();
    await for (final line in response.transform(utf8.decoder).transform(const LineSplitter())) {
      if (line.isEmpty) {
        if (data.isNotEmpty || name != 'message') yield ServerEvent(name, data.toString());
        name = 'message';
        data.clear();
      } else if (line.startsWith(':')) {
        continue;
      } else if (line.startsWith('event:')) {
        name = line.substring(6).trim();
      } else if (line.startsWith('data:')) {
        if (data.isNotEmpty) data.write('\n');
        data.write(line.substring(5).startsWith(' ') ? line.substring(6) : line.substring(5));
      }
    }
  }

  @override
  Future<dynamic> putBytes(String path, Uint8List bytes, String type) async {
    final request = await _open('PUT', path);
    request.headers.set(HttpHeaders.acceptHeader, 'application/json');
    request.headers.contentType = ContentType.parse(type);
    request.contentLength = bytes.length;
    request.add(bytes);
    final HttpClientResponse response;
    try {
      response = await request.close().timeout(const Duration(minutes: 2));
    } on TimeoutException {
      throw const ApiException('Could not reach ZevBot. Check your connection.');
    } on IOException {
      throw const ApiException('Could not reach ZevBot. Check your connection.');
    }
    return _read(response, path);
  }

  @override
  Future<dynamic> postBytes(String path, Uint8List bytes, String type) async {
    final request = await _open('POST', path);
    request.headers.set(HttpHeaders.acceptHeader, 'application/json');
    request.headers.contentType = ContentType.parse(type);
    request.contentLength = bytes.length;
    request.add(bytes);
    final HttpClientResponse response;
    try {
      response = await request.close().timeout(const Duration(minutes: 5));
    } on TimeoutException {
      throw const ApiException('Could not reach ZevBot. Check your connection.');
    } on IOException {
      throw const ApiException('Could not reach ZevBot. Check your connection.');
    }
    return _read(response, path);
  }

  /// Files of any size go up in 4 MB pieces; a dropped connection resumes from what the server has.
  @override
  Future<Map<String, dynamic>> uploadFile(String botId, String name, int size, Future<Uint8List> Function(int start, int end) read, void Function(int sent) progress) async {
    AppUpdater.instance.beginBusy('upload');
    try {
    final rnd = Random.secure();
    final upload = List.generate(16, (_) => rnd.nextInt(256).toRadixString(16).padLeft(2, '0')).join();
    final base = '/api/bots/${Uri.encodeComponent(botId)}/files/chunks';
    var offset = 0, failures = 0;
    for (;;) {
      final end = min(offset + chunk, size);
      final query = '?name=${Uri.encodeQueryComponent(name)}&upload=$upload&offset=$offset&total=$size';
      int? status;
      dynamic body;
      try {
        final request = await _open('POST', base + query);
        request.headers.contentType = ContentType.binary;
        final bytes = await read(offset, end);
        request.contentLength = bytes.length;
        request.add(bytes);
        final response = await request.close().timeout(const Duration(minutes: 5));
        status = response.statusCode;
        try {
          body = await _read(response, base);
        } on ApiException catch (e) {
          body = e.data;
        }
      } on LoginRequired {
        rethrow;
      } catch (_) {
        // the connection dropped: resume below
      }
      if (status != null && status < 400) {
        failures = 0;
        offset = (body['received'] as num).toInt();
        progress(offset);
        if (offset >= size) return Map<String, dynamic>.from(body as Map);
        continue;
      }
      if (status == 413) {
        throw ApiException("The server's upload limit stopped $name. The web server in front of ZevBot needs a larger client_max_body_size.");
      }
      if (status != null && status != 409 && status != 408 && status != 429 && status < 500) {
        throw ApiException(body is Map && body['error'] is String ? body['error'] as String : 'Could not upload $name');
      }
      if (++failures > 8) throw ApiException('Could not upload $name: the connection keeps dropping. Try again and it carries on from ${sizeText(offset)}.');
      if (status != 409) await Future<void>.delayed(Duration(milliseconds: min(1000 * pow(2, failures).toInt(), 15000)));
      try {
        final s = status == 409 ? body : await call('GET', '$base?upload=$upload');
        if (s is Map && s['received'] is num) offset = (s['received'] as num).toInt();
      } catch (_) {
        // still offline: the next try asks again
      }
      progress(offset);
    }
    } finally {
      AppUpdater.instance.endBusy('upload');
    }
  }

  @override
  Future<Uint8List> download(String path) async {
    final request = await _open('GET', path);
    final response = await request.close();
    if (response.statusCode >= 400) {
      await _read(response, path);
    }
    final builder = BytesBuilder(copy: false);
    await for (final part in response) {
      builder.add(part);
    }
    return builder.takeBytes();
  }

  @override
  Future<void> downloadTo(String path, File file, void Function(int got, int total) progress) async {
    final request = await _open('GET', path);
    final response = await request.close();
    if (response.statusCode >= 400) {
      await _read(response, path);
    }
    final out = file.openWrite();
    var got = 0;
    try {
      await out.addStream(response.map((part) {
        got += part.length;
        progress(got, response.contentLength);
        return part;
      }));
    } on IOException {
      throw const ApiException('The download stopped. Check your connection and try again.');
    } finally {
      await out.close();
    }
    if (response.contentLength >= 0 && got < response.contentLength) {
      throw const ApiException('The download stopped. Check your connection and try again.');
    }
  }
}
