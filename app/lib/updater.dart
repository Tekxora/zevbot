import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'api.dart';

enum UpdatePhase {
  idle,
  checking,
  upToDate,
  available,
  downloading,
  verifying,
  readyToInstall,
  needsPermission,
  installing,
  disabled,
  error,
}

class InstalledAppInfo {
  const InstalledAppInfo({
    required this.packageName,
    required this.versionCode,
    required this.versionName,
    required this.canRequestPackageInstalls,
    required this.sdkInt,
  });

  final String packageName;
  final int versionCode;
  final String versionName;
  final bool canRequestPackageInstalls;
  final int sdkInt;
}

class UpdateMetadata {
  const UpdateMetadata({
    required this.packageName,
    required this.versionCode,
    required this.versionName,
    required this.size,
    required this.sha256,
    required this.downloadUrl,
    required this.notes,
  });

  final String packageName;
  final int versionCode;
  final String versionName;
  final int size;
  final String sha256;
  final String downloadUrl;
  final String notes;
}

abstract class UpdaterBridge {
  Future<InstalledAppInfo> getAppInfo();
  Future<void> openUnknownAppSourcesSettings();
  Future<Map<String, dynamic>> verifyAndInstallApk({
    required String path,
    required int expectedSize,
    required String expectedSha256,
    required String expectedPackageName,
  });
  Future<Directory> tempDir();
  void setInstallResultHandler(void Function(String status, String message)? handler);
}

class MethodChannelUpdaterBridge implements UpdaterBridge {
  static const _channel = MethodChannel('com.zevbot.app/app_updater');
  void Function(String status, String message)? _handler;

  MethodChannelUpdaterBridge() {
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'onInstallResult' && call.arguments is Map) {
        final args = Map<String, dynamic>.from(call.arguments as Map);
        _handler?.call('${args['status'] ?? ''}', '${args['message'] ?? ''}');
      }
      return null;
    });
  }

  @override
  void setInstallResultHandler(void Function(String status, String message)? handler) {
    _handler = handler;
  }

  @override
  Future<InstalledAppInfo> getAppInfo() async {
    final raw = Map<String, dynamic>.from(
      (await _channel.invokeMethod<Map>('getAppInfo')) ?? const {},
    );
    return InstalledAppInfo(
      packageName: '${raw['packageName'] ?? ''}',
      versionCode: (raw['versionCode'] as num?)?.toInt() ?? 0,
      versionName: '${raw['versionName'] ?? ''}',
      canRequestPackageInstalls: raw['canRequestPackageInstalls'] == true,
      sdkInt: (raw['sdkInt'] as num?)?.toInt() ?? 0,
    );
  }

  @override
  Future<void> openUnknownAppSourcesSettings() async {
    await _channel.invokeMethod('openUnknownAppSourcesSettings');
  }

  @override
  Future<Map<String, dynamic>> verifyAndInstallApk({
    required String path,
    required int expectedSize,
    required String expectedSha256,
    required String expectedPackageName,
  }) async {
    final raw = await _channel.invokeMethod<Map>('verifyAndInstallApk', {
      'path': path,
      'expectedSize': expectedSize,
      'expectedSha256': expectedSha256,
      'expectedPackageName': expectedPackageName,
    });
    return raw == null ? const {} : Map<String, dynamic>.from(raw);
  }

  @override
  Future<Directory> tempDir() => getTemporaryDirectory();
}

/// Self-hosted Android in-app updater.
/// Completely inactive on web, macOS, Windows, Linux, and iOS.
class AppUpdater extends ChangeNotifier {
  AppUpdater._({UpdaterBridge? bridge, bool? supported, DateTime Function()? clock})
      : _bridge = bridge ?? MethodChannelUpdaterBridge(),
        _supportedOverride = supported,
        _clock = clock ?? DateTime.now {
    _bridge.setInstallResultHandler(_onNativeInstallResult);
  }

  static final AppUpdater instance = AppUpdater._();

  @visibleForTesting
  factory AppUpdater.forTest({
    required UpdaterBridge bridge,
    bool supported = true,
    DateTime Function()? clock,
  }) =>
      AppUpdater._(bridge: bridge, supported: supported, clock: clock);

  static const Duration autoCheckInterval = Duration(minutes: 30);
  static const String _prefLastCheck = 'android_update_last_check_ms';

  final UpdaterBridge _bridge;
  final bool? _supportedOverride;
  final DateTime Function() _clock;

  bool get supported => _supportedOverride ?? (!kIsWeb && Platform.isAndroid);

  UpdatePhase phase = UpdatePhase.idle;
  InstalledAppInfo? installed;
  UpdateMetadata? available;
  double? downloadProgress;
  String message = '';
  String? _downloadedPath;
  DateTime? _lastCheckAt;
  bool _inFlight = false;
  Backend? _lastBackend;

  final Map<String, int> _busyCounts = {};
  final Set<String> _busyFlags = {};

  bool get isBusy => _busyFlags.isNotEmpty || _busyCounts.values.any((c) => c > 0);

  void beginBusy(String tag) {
    _busyCounts[tag] = (_busyCounts[tag] ?? 0) + 1;
  }

  void endBusy(String tag) {
    final cur = (_busyCounts[tag] ?? 0) - 1;
    if (cur <= 0) {
      _busyCounts.remove(tag);
    } else {
      _busyCounts[tag] = cur;
    }
    _maybeResumeDeferredInstall();
  }

  void setBusy(String tag, bool active) {
    if (active) {
      _busyFlags.add(tag);
    } else {
      _busyFlags.remove(tag);
      _maybeResumeDeferredInstall();
    }
  }

  void _maybeResumeDeferredInstall() {
    if (!supported || isBusy || _inFlight) return;
    if (phase == UpdatePhase.readyToInstall && _downloadedPath != null && available != null) {
      unawaited(installDownloaded());
    }
  }

  Future<void> loadInstalledInfo() async {
    if (!supported || installed != null) return;
    try {
      installed = await _bridge.getAppInfo();
      notifyListeners();
    } catch (_) {}
  }

  /// Called on app launch and resume. Throttled, silent when disabled, never interrupts busy work.
  Future<void> maybeAutoCheck(Backend backend, {SharedPreferences? prefs}) async {
    if (!supported) return;
    _lastBackend = backend;

    if (phase == UpdatePhase.needsPermission && _downloadedPath != null && available != null) {
      try {
        installed = await _bridge.getAppInfo();
        if (installed!.canRequestPackageInstalls && !isBusy) {
          await installDownloaded();
          return;
        }
      } catch (_) {}
    }

    if (isBusy || _inFlight) return;

    final now = _clock();
    final lastMs = _lastCheckAt?.millisecondsSinceEpoch ?? prefs?.getInt(_prefLastCheck) ?? 0;
    if (lastMs > 0 && now.millisecondsSinceEpoch - lastMs < autoCheckInterval.inMilliseconds) {
      return;
    }

    await checkForUpdate(backend, manual: false, autoDownloadAndInstall: true, prefs: prefs);
  }

  /// Checks the connected server for an Android APK update.
  Future<void> checkForUpdate(
    Backend backend, {
    required bool manual,
    bool autoDownloadAndInstall = true,
    SharedPreferences? prefs,
  }) async {
    if (!supported || _inFlight) return;
    _lastBackend = backend;
    _inFlight = true;
    final now = _clock();
    _lastCheckAt = now;
    try {
      await prefs?.setInt(_prefLastCheck, now.millisecondsSinceEpoch);
    } catch (_) {}

    if (manual) {
      phase = UpdatePhase.checking;
      message = 'Checking for updates…';
      notifyListeners();
    }

    try {
      final info = await _bridge.getAppInfo();
      installed = info;

      dynamic raw;
      try {
        raw = await backend.call('GET', '/api/app/android/update');
      } on ApiException catch (e) {
        if (e.status == 404 || e.status == 501) {
          _markDisabled(manual);
          return;
        }
        rethrow;
      }

      final map = raw is Map ? Map<String, dynamic>.from(raw) : const <String, dynamic>{};
      if (map['enabled'] != true) {
        _markDisabled(manual);
        return;
      }

      final meta = UpdateMetadata(
        packageName: '${map['packageName'] ?? ''}'.trim(),
        versionCode: (map['versionCode'] as num?)?.toInt() ?? 0,
        versionName: '${map['versionName'] ?? ''}'.trim(),
        size: (map['size'] as num?)?.toInt() ?? 0,
        sha256: '${map['sha256'] ?? ''}'.trim().toLowerCase(),
        downloadUrl: '${map['downloadUrl'] ?? '/api/app/android/apk'}',
        notes: '${map['notes'] ?? ''}'.trim(),
      );

      if (meta.packageName != info.packageName ||
          meta.versionCode <= info.versionCode ||
          meta.sha256.length != 64) {
        available = null;
        _downloadedPath = null;
        phase = UpdatePhase.upToDate;
        message = manual ? 'You have the newest version.' : '';
        notifyListeners();
        return;
      }

      available = meta;
      phase = UpdatePhase.available;
      message = 'Version ${meta.versionName} is available.';
      notifyListeners();

      if (autoDownloadAndInstall) {
        await _downloadAndInstall(backend, meta, manual: manual);
      }
    } catch (e) {
      if (manual) {
        phase = UpdatePhase.error;
        message = e is ApiException ? e.message : 'Update check failed.';
        notifyListeners();
      } else {
        phase = UpdatePhase.idle;
        message = '';
      }
    } finally {
      _inFlight = false;
    }
  }

  void _markDisabled(bool manual) {
    available = null;
    if (manual) {
      phase = UpdatePhase.disabled;
      message = 'No app updates configured on this server.';
      notifyListeners();
    } else {
      phase = UpdatePhase.idle;
      message = '';
    }
  }

  Future<void> _downloadAndInstall(Backend backend, UpdateMetadata meta, {required bool manual}) async {
    final dir = await _bridge.tempDir();
    final target = File('${dir.path}/zev-update-${meta.versionCode}.apk');

    final alreadyHave = target.existsSync() && (meta.size <= 0 || target.lengthSync() == meta.size);
    if (!alreadyHave) {
      phase = UpdatePhase.downloading;
      downloadProgress = 0;
      message = 'Downloading ${meta.versionName}…';
      notifyListeners();
      try {
        await backend.downloadTo(meta.downloadUrl, target, (got, total) {
          final denom = total > 0 ? total : meta.size;
          if (denom > 0) {
            final next = (got / denom).clamp(0.0, 1.0);
            if (downloadProgress == null || (next - downloadProgress!).abs() >= 0.02 || next >= 1.0) {
              downloadProgress = next;
              notifyListeners();
            }
          }
        });
      } catch (e) {
        try {
          if (target.existsSync()) target.deleteSync();
        } catch (_) {}
        if (manual) {
          phase = UpdatePhase.error;
          message = e is ApiException ? e.message : 'Download failed.';
          notifyListeners();
        } else {
          phase = UpdatePhase.idle;
          message = '';
        }
        return;
      }
    }

    _downloadedPath = target.path;
    downloadProgress = null;

    if (isBusy) {
      phase = UpdatePhase.readyToInstall;
      message = 'Update ${meta.versionName} ready. Will install once idle.';
      notifyListeners();
      return;
    }

    await _runVerifyAndInstall(meta, target.path, manual: manual);
  }

  Future<void> installDownloaded() async {
    if (!supported) return;
    final meta = available;
    final path = _downloadedPath;
    if (meta == null || path == null || !File(path).existsSync()) {
      final b = _lastBackend;
      if (b != null) await checkForUpdate(b, manual: true, autoDownloadAndInstall: true);
      return;
    }
    if (isBusy) {
      phase = UpdatePhase.readyToInstall;
      message = 'Finish the active call, recording, or upload before installing.';
      notifyListeners();
      return;
    }
    _inFlight = true;
    try {
      await _runVerifyAndInstall(meta, path, manual: true);
    } finally {
      _inFlight = false;
    }
  }

  Future<void> openInstallPermissionSettings() async {
    if (!supported) return;
    try {
      await _bridge.openUnknownAppSourcesSettings();
    } catch (_) {}
  }

  Future<void> _runVerifyAndInstall(UpdateMetadata meta, String path, {required bool manual}) async {
    phase = UpdatePhase.verifying;
    message = 'Verifying update…';
    notifyListeners();

    final res = await _bridge.verifyAndInstallApk(
      path: path,
      expectedSize: meta.size,
      expectedSha256: meta.sha256,
      expectedPackageName: meta.packageName,
    );
    final status = '${res['status'] ?? 'error'}';
    final msg = '${res['message'] ?? ''}';
    switch (status) {
      case 'committed':
        phase = UpdatePhase.installing;
        message = msg.isNotEmpty ? msg : 'Installing update…';
        break;
      case 'needs_permission':
        phase = UpdatePhase.needsPermission;
        message = msg.isNotEmpty ? msg : 'Allow app installs in Android Settings.';
        break;
      case 'up_to_date':
        _downloadedPath = null;
        phase = UpdatePhase.upToDate;
        message = manual ? 'You have the newest version.' : '';
        break;
      default:
        _downloadedPath = null;
        phase = manual ? UpdatePhase.error : UpdatePhase.idle;
        message = manual ? (msg.isNotEmpty ? msg : 'Verification failed.') : '';
        break;
    }
    notifyListeners();
  }

  void _onNativeInstallResult(String status, String msg) {
    switch (status) {
      case 'prompted':
        phase = UpdatePhase.installing;
        message = msg.isNotEmpty ? msg : 'Confirm installation to finish updating.';
        break;
      case 'success':
        _downloadedPath = null;
        available = null;
        phase = UpdatePhase.upToDate;
        message = 'Update installed.';
        break;
      case 'cancelled':
        phase = UpdatePhase.readyToInstall;
        message = 'Installation cancelled.';
        break;
      default:
        _downloadedPath = null;
        phase = UpdatePhase.error;
        message = msg.isNotEmpty ? msg : 'Installation failed.';
        break;
    }
    notifyListeners();
  }
}
