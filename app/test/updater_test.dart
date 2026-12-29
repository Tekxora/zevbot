import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/api.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/about.dart';
import 'package:zev/updater.dart';

class _FakeUpdaterBackend implements Backend {
  _FakeUpdaterBackend({this.updateResponse, this.apkBytes});
  dynamic updateResponse;
  Uint8List? apkBytes;
  int updateCalls = 0;
  int downloadCalls = 0;

  @override
  String get origin => 'https://zev.local';
  @override
  Map<String, String> get authHeaders => const {};
  @override
  Future<dynamic> call(String method, String path, [Object? body]) async {
    if (path == '/api/app/android/update') {
      updateCalls++;
      if (updateResponse is Exception) throw updateResponse as Exception;
      return updateResponse ?? {'enabled': false};
    }
    if (path == '/api/about') {
      return {'version': '0.1.2', 'repository': 'https://github.com/Tekxora/zevbot', 'products': false};
    }
    return <String, dynamic>{};
  }

  @override
  Future<void> downloadTo(String path, File file, void Function(int, int) progress) async {
    downloadCalls++;
    final data = apkBytes ?? Uint8List.fromList([1, 2, 3, 4]);
    await file.writeAsBytes(data);
    progress(data.length, data.length);
  }

  @override
  Stream<ServerEvent> events() => const Stream.empty();
  @override
  Future<Map<String, dynamic>> uploadFile(String botId, String name, int size, Future<Uint8List> Function(int, int) read, void Function(int) progress) async => {};
  @override
  Future<Uint8List> download(String path) async => Uint8List(0);
  @override
  Future<dynamic> putBytes(String path, Uint8List bytes, String type) async => {};
  @override
  Future<dynamic> postBytes(String path, Uint8List bytes, String type) async => {};
  @override
  Uri resolve(String path) => Uri.parse(origin).resolve(path);
  @override
  Future<void> logout() async {}
}

class _FakeBridge implements UpdaterBridge {
  _FakeBridge({required this.info, required this.dir, this.installOutcome});
  InstalledAppInfo info;
  final Directory dir;
  Map<String, dynamic>? installOutcome;
  int installCalls = 0;
  int openSettingsCalls = 0;
  void Function(String, String)? handler;

  @override
  Future<InstalledAppInfo> getAppInfo() async => info;
  @override
  Future<void> openUnknownAppSourcesSettings() async {
    openSettingsCalls++;
  }
  @override
  Future<Map<String, dynamic>> verifyAndInstallApk({
    required String path,
    required int expectedSize,
    required String expectedSha256,
    required String expectedPackageName,
  }) async {
    installCalls++;
    return installOutcome ?? {'status': 'committed', 'message': 'Installing update…'};
  }
  @override
  Future<Directory> tempDir() async => dir;
  @override
  void setInstallResultHandler(void Function(String status, String message)? h) => handler = h;
}

void main() {
  final fakeSha = List.filled(64, 'a').join();

  test('silently stays idle when server has no update source and throttles auto checks', () async {
    final dir = Directory.systemTemp.createTempSync('zev-upd-1-');
    addTearDown(() => dir.deleteSync(recursive: true));
    var now = DateTime(2026, 12, 29, 8, 0);
    final bridge = _FakeBridge(
      info: const InstalledAppInfo(packageName: 'com.zevbot.app', versionCode: 30000063, versionName: '1.0.63', canRequestPackageInstalls: true, sdkInt: 34),
      dir: dir,
    );
    final backend = _FakeUpdaterBackend(updateResponse: {'enabled': false});
    final updater = AppUpdater.forTest(bridge: bridge, clock: () => now);

    await updater.maybeAutoCheck(backend);
    expect(updater.phase, UpdatePhase.idle);
    expect(updater.message, isEmpty);
    expect(backend.updateCalls, 1);

    // Throttled within 30 minutes
    now = now.add(const Duration(minutes: 10));
    await updater.maybeAutoCheck(backend);
    expect(backend.updateCalls, 1);

    // Manual check shows neutral message
    await updater.checkForUpdate(backend, manual: true);
    expect(updater.phase, UpdatePhase.disabled);
    expect(updater.message, contains('No app updates'));
  });

  test('downloads, defers install while busy (call/recording/upload), then installs when idle', () async {
    final dir = Directory.systemTemp.createTempSync('zev-upd-2-');
    addTearDown(() => dir.deleteSync(recursive: true));
    final bridge = _FakeBridge(
      info: const InstalledAppInfo(packageName: 'com.zevbot.app', versionCode: 30000063, versionName: '1.0.63', canRequestPackageInstalls: true, sdkInt: 34),
      dir: dir,
    );
    final backend = _FakeUpdaterBackend(
      updateResponse: {
        'enabled': true,
        'packageName': 'com.zevbot.app',
        'versionCode': 30000064,
        'versionName': '1.0.64',
        'size': 4,
        'sha256': fakeSha,
        'downloadUrl': '/api/app/android/apk',
        'notes': 'Voice and call fixes',
      },
      apkBytes: Uint8List.fromList([1, 2, 3, 4]),
    );
    final updater = AppUpdater.forTest(bridge: bridge);

    // Active call blocks install until call ends
    updater.setBusy('live_call', true);
    await updater.checkForUpdate(backend, manual: true);
    expect(backend.downloadCalls, 1);
    expect(bridge.installCalls, 0);
    expect(updater.phase, UpdatePhase.readyToInstall);

    updater.setBusy('live_call', false);
    await Future<void>.delayed(const Duration(milliseconds: 20));
    expect(bridge.installCalls, 1);
    expect(updater.phase, UpdatePhase.installing);
  });

  test('handles needs_permission and resumes install on resume once granted', () async {
    final dir = Directory.systemTemp.createTempSync('zev-upd-3-');
    addTearDown(() => dir.deleteSync(recursive: true));
    final bridge = _FakeBridge(
      info: const InstalledAppInfo(packageName: 'com.zevbot.app', versionCode: 30000063, versionName: '1.0.63', canRequestPackageInstalls: false, sdkInt: 34),
      dir: dir,
      installOutcome: {'status': 'needs_permission', 'message': 'Allow installs'},
    );
    final backend = _FakeUpdaterBackend(
      updateResponse: {
        'enabled': true,
        'packageName': 'com.zevbot.app',
        'versionCode': 30000064,
        'versionName': '1.0.64',
        'size': 4,
        'sha256': fakeSha,
        'downloadUrl': '/api/app/android/apk',
      },
    );
    final updater = AppUpdater.forTest(bridge: bridge);

    await updater.checkForUpdate(backend, manual: true);
    expect(updater.phase, UpdatePhase.needsPermission);

    // User grants permission and returns to app
    bridge.info = const InstalledAppInfo(packageName: 'com.zevbot.app', versionCode: 30000063, versionName: '1.0.63', canRequestPackageInstalls: true, sdkInt: 34);
    bridge.installOutcome = {'status': 'committed', 'message': 'Installing update…'};
    await updater.maybeAutoCheck(backend);
    expect(updater.phase, UpdatePhase.installing);
    expect(bridge.installCalls, 2);
  });

  testWidgets('AboutPanel renders Android app update card cleanly', (tester) async {
    final dir = Directory.systemTemp.createTempSync('zev-upd-ui-');
    addTearDown(() => dir.deleteSync(recursive: true));
    final bridge = _FakeBridge(
      info: const InstalledAppInfo(packageName: 'com.zevbot.app', versionCode: 30000063, versionName: '1.0.63', canRequestPackageInstalls: true, sdkInt: 34),
      dir: dir,
    );
    final backend = _FakeUpdaterBackend(updateResponse: {'enabled': false});
    final store = Store(backend);
    final updater = AppUpdater.forTest(bridge: bridge, supported: true);

    await tester.pumpWidget(
      MaterialApp(
        theme: ThemeData(brightness: Brightness.dark, useMaterial3: true, fontFamily: Z.font),
        home: Scaffold(body: SingleChildScrollView(child: AboutPanel(store: store, updater: updater))),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Android app'), findsOneWidget);
    expect(find.text('Version 1.0.63 (30000063)'), findsOneWidget);
    expect(find.text('Check for app update'), findsOneWidget);
  });
}
