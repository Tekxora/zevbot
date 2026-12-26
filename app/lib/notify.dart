import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_local_notifications/flutter_local_notifications.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Self-hosted phone notifications for replies and permission requests.
///
/// On Android, a native foreground service (ZevPushService) keeps a connection to your ZevBot
/// server and shows full messages with Direct Reply. When the phone has frozen or closed the
/// app, an encrypted Web Push through Play services wakes it (ZevCloudWake, ADR 0051); the
/// message itself always comes from your server.
class Notifier {
  Notifier._();
  static final instance = Notifier._();

  static const _key = 'notifications_on';
  static const _askedKey = 'notifications_asked';
  static const _batteryKey = 'notifications_battery_asked';
  static const _channel = MethodChannel('zev/push_service');

  final _plugin = FlutterLocalNotificationsPlugin();
  bool _ready = false;
  bool _nativeReady = false;
  bool enabled = false;
  String? _baseUrl;
  String? _sessionCookie;
  Map<String, String> _botNames = const {};
  void Function(String botId)? onOpen;

  static const _details = NotificationDetails(
    android: AndroidNotificationDetails(
      'zev_messages',
      'Replies and requests',
      channelDescription: 'New replies and permission requests from your bots',
      importance: Importance.high,
      priority: Priority.high,
      icon: '@drawable/ic_stat_zev',
    ),
  );

  Future<void> init(SharedPreferences? prefs) async {
    enabled = prefs?.getBool(_key) ?? false;
    if (!kIsWeb && defaultTargetPlatform == TargetPlatform.android) {
      _channel.setMethodCallHandler((call) async {
        if (call.method == 'openBot' && call.arguments is String) {
          final id = call.arguments as String;
          if (id.isNotEmpty) onOpen?.call(id);
        }
      });
    }
    if (_ready || kIsWeb) return;
    try {
      await _plugin.initialize(
        settings: const InitializationSettings(android: AndroidInitializationSettings('@drawable/ic_stat_zev')),
        onDidReceiveNotificationResponse: (r) {
          final id = r.payload;
          if (id != null && id.isNotEmpty) onOpen?.call(id);
        },
      );
      _ready = true;
    } catch (_) {}
  }

  AndroidFlutterLocalNotificationsPlugin? get _android =>
      _plugin.resolvePlatformSpecificImplementation<AndroidFlutterLocalNotificationsPlugin>();

  /// Automatically turns notifications on when Android permission is already granted,
  /// or asks once on first run so background push works out of the box.
  Future<void> ensureAutoEnabled(SharedPreferences? prefs) async {
    if (kIsWeb || !_ready) return;
    final explicitlySet = prefs?.containsKey(_key) ?? false;
    if (explicitlySet) return;
    try {
      var allowed = await _android?.areNotificationsEnabled() ?? false;
      if (!allowed && !(prefs?.getBool(_askedKey) ?? false)) {
        await prefs?.setBool(_askedKey, true);
        allowed = await _android?.requestNotificationsPermission() ?? false;
      }
      if (allowed) {
        enabled = true;
        await prefs?.setBool(_key, true);
        await _pushNativeConfig();
      }
    } catch (_) {}
  }

  Future<void> syncConfig({
    required String? baseUrl,
    required String? sessionCookie,
    SharedPreferences? prefs,
    Map<String, String>? botNames,
  }) async {
    _baseUrl = baseUrl;
    _sessionCookie = sessionCookie;
    if (botNames != null && botNames.isNotEmpty) {
      _botNames = Map<String, String>.from(botNames);
    }
    if (prefs != null && prefs.containsKey(_key)) {
      enabled = prefs.getBool(_key) ?? enabled;
    }
    await _pushNativeConfig();
  }

  /// Whether Android lets the connection run while the phone sleeps.
  Future<bool> batteryFree() async {
    if (kIsWeb || defaultTargetPlatform != TargetPlatform.android) return true;
    try {
      return await _channel.invokeMethod<bool>('batteryFree') ?? true;
    } catch (_) {
      return true;
    }
  }

  /// Android's own yes/no question about running in the background.
  Future<void> askBatteryFree() async {
    try {
      await _channel.invokeMethod<bool>('askBatteryFree');
    } catch (_) {}
  }

  /// Whether this phone has its own list of apps that may start by themselves.
  Future<bool> hasAutostart() async {
    if (kIsWeb || defaultTargetPlatform != TargetPlatform.android) return false;
    try {
      return await _channel.invokeMethod<bool>('hasAutostart') ?? false;
    } catch (_) {
      return false;
    }
  }

  Future<void> openAutostart() async {
    try {
      await _channel.invokeMethod<bool>('openAutostart');
    } catch (_) {}
  }

  /// Asks once, after notifications are on: a sleeping phone would otherwise deliver them late.
  Future<void> askBatteryOnce(SharedPreferences? prefs) async {
    if (!enabled || (prefs?.getBool(_batteryKey) ?? false) || await batteryFree()) return;
    await prefs?.setBool(_batteryKey, true);
    await askBatteryFree();
  }

  Future<void> clearSession(SharedPreferences? prefs) async {
    _sessionCookie = '';
    await _pushNativeConfig(forceDisabled: true);
    if (_ready) {
      try {
        await _plugin.cancelAll();
      } catch (_) {}
    }
  }

  Future<void> _pushNativeConfig({bool forceDisabled = false}) async {
    if (kIsWeb || defaultTargetPlatform != TargetPlatform.android) return;
    try {
      await _channel.invokeMethod<bool>('configure', {
        'baseUrl': _baseUrl,
        'sessionCookie': _sessionCookie,
        'enabled': !forceDisabled && enabled,
        'botNames': _botNames,
      });
      _nativeReady = true;
    } catch (_) {
      _nativeReady = false;
    }
  }

  Future<void> setForegroundState({required bool foreground, String? activeBotId}) async {
    if (kIsWeb || defaultTargetPlatform != TargetPlatform.android) return;
    try {
      await _channel.invokeMethod<bool>('setForegroundState', {
        'foreground': foreground,
        'activeBotId': activeBotId,
      });
    } catch (_) {}
  }

  Future<void> markNotified(String key) async {
    if (key.isEmpty || kIsWeb || defaultTargetPlatform != TargetPlatform.android) return;
    try {
      await _channel.invokeMethod<bool>('markNotified', {'key': key});
    } catch (_) {}
  }

  Future<String?> consumeInitialBotId() async {
    if (kIsWeb || defaultTargetPlatform != TargetPlatform.android) return null;
    try {
      final id = await _channel.invokeMethod<String>('consumeInitialBotId');
      return (id != null && id.isNotEmpty) ? id : null;
    } catch (_) {
      return null;
    }
  }

  /// Asks Android for permission and turns self-hosted background notifications on for this device.
  Future<String> enable(SharedPreferences? prefs) async {
    if (!_ready) return 'Notifications are not available on this device.';
    final allowed = await _android?.requestNotificationsPermission() ?? true;
    if (!allowed) return 'Notifications are blocked. Allow them for ZevBot in your phone settings.';
    enabled = true;
    await prefs?.setBool(_key, true);
    await _pushNativeConfig();
    return 'Notifications are on for this phone.';
  }

  Future<String> disable(SharedPreferences? prefs) async {
    enabled = false;
    await prefs?.setBool(_key, false);
    await _pushNativeConfig(forceDisabled: true);
    if (_ready) await _plugin.cancelAll();
    return 'Notifications are off for this device.';
  }

  Future<String> test() async {
    if (!_ready || !enabled) return 'Enable notifications first.';
    if (!kIsWeb && defaultTargetPlatform == TargetPlatform.android) {
      try {
        await _channel.invokeMethod<bool>('sendTest');
        return 'Test sent. Check your notification shade.';
      } catch (_) {}
    }
    await _plugin.show(
      id: 1,
      title: 'ZevBot',
      body: 'Self-hosted push notifications and Direct Reply are working!',
      notificationDetails: _details,
    );
    return 'Test sent. Check this device.';
  }

  int _next = 100;
  Future<void> show(String botId, String title, String body) async {
    if (!_ready || !enabled) return;
    // When the native Android Foreground Service is active, it already delivers
    // full-message + Direct Reply notifications over SSE without duplicates.
    if (_nativeReady && defaultTargetPlatform == TargetPlatform.android) return;
    try {
      final details = NotificationDetails(
        android: AndroidNotificationDetails(
          'zev_messages',
          'Replies and requests',
          channelDescription: 'New replies and permission requests from your bots',
          importance: Importance.high,
          priority: Priority.high,
          icon: '@drawable/ic_stat_zev',
          styleInformation: BigTextStyleInformation(body),
        ),
      );
      await _plugin.show(id: _next++, title: title, body: body, notificationDetails: details, payload: botId);
    } catch (_) {}
  }
}
