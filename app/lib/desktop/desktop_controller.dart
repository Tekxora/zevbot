import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';

/// Native Desktop bridge for macOS (Intel & Apple Silicon) and Windows x64.
/// Talks to native runner MethodChannel (tray/menu bar, frameless floating avatar window,
/// global quick-summon hotkey) and local zev-desktop-agent HTTP control API (127.0.0.1:47821).
class DesktopController {
  DesktopController._();
  static final instance = DesktopController._();

  static const _channel = MethodChannel('com.zevbot.app/desktop');
  static const localAgentBase = 'http://127.0.0.1:47821';

  bool get isDesktop => Platform.isMacOS || Platform.isWindows || Platform.isLinux;

  void Function()? onQuickSummon;
  void Function(bool floatingMode)? onWindowModeChanged;

  bool _initialized = false;

  Future<void> init() async {
    if (_initialized || !isDesktop) return;
    _initialized = true;
    _channel.setMethodCallHandler((call) async {
      switch (call.method) {
        case 'onQuickSummon':
          onQuickSummon?.call();
          break;
        case 'onFloatingModeChanged':
          onWindowModeChanged?.call(call.arguments == true);
          break;
      }
      return null;
    });
  }

  Future<void> setKeepFloatingAvatarOnClose(bool enabled) async {
    if (!isDesktop) return;
    try {
      await _channel.invokeMethod('setKeepFloatingAvatarOnClose', {'enabled': enabled});
    } catch (_) {}
  }

  Future<void> enterFloatingAvatarMode({double? x, double? y}) async {
    if (!isDesktop) return;
    try {
      await _channel.invokeMethod('enterFloatingAvatarMode', {
        if (x != null) 'x': x,
        if (y != null) 'y': y,
      });
    } catch (_) {}
  }

  Future<void> restoreMainWindow() async {
    if (!isDesktop) return;
    try {
      await _channel.invokeMethod('restoreMainWindow');
    } catch (_) {}
  }

  Future<void> moveFloatingWindow(double dx, double dy) async {
    if (!isDesktop) return;
    try {
      await _channel.invokeMethod('moveFloatingWindow', {'dx': dx, 'dy': dy});
    } catch (_) {}
  }

  Future<void> setFloatingPopupExpanded(bool expanded) async {
    if (!isDesktop) return;
    try {
      await _channel.invokeMethod('setFloatingPopupExpanded', {'expanded': expanded});
    } catch (_) {}
  }

  Future<void> openOsPermissionSettings(String kind) async {
    if (!isDesktop) return;
    try {
      await _channel.invokeMethod('openOsPermissionSettings', {'kind': kind});
    } catch (_) {}
  }

  /// Reads OS permission status (macOS Accessibility & Screen Recording) from local zev-desktop-agent.
  Future<Map<String, dynamic>?> checkLocalOsPermissions() async {
    if (!isDesktop) return null;
    try {
      final client = HttpClient()..connectionTimeout = const Duration(seconds: 2);
      final req = await client.getUrl(Uri.parse('$localAgentBase/permissions'));
      final res = await req.close();
      final body = await res.transform(utf8.decoder).join();
      client.close();
      if (res.statusCode == 200) {
        final decoded = jsonDecode(body) as Map<String, dynamic>;
        return decoded['data'] as Map<String, dynamic>? ?? decoded;
      }
    } catch (_) {}
    return null;
  }
}
