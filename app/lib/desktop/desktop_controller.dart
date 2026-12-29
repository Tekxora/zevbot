import 'dart:convert';
import 'dart:io';

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

/// Native Desktop bridge for macOS (Intel & Apple Silicon) and Windows x64.
/// Talks to native runner MethodChannel (tray/menu bar, frameless floating avatar window,
/// global quick-summon hotkey) and local zev-desktop-agent HTTP control API (127.0.0.1:47821).
class DesktopController {
  DesktopController._();
  static final instance = DesktopController._();

  static const _channel = MethodChannel('com.zevbot.app/desktop');
  static const localAgentBase = 'http://127.0.0.1:47821';

  bool get isDesktop => Platform.isMacOS || Platform.isWindows || Platform.isLinux;

  /// The Mac window has no title bar of its own: its three buttons sit on the page, top left.
  bool get macWindow => Platform.isMacOS;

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
        'x': ?x,
        'y': ?y,
      });
    } catch (_) {}
  }

  /// The page's own top bar moves the window, as a title bar would.
  Future<void> startWindowDrag() async {
    if (!macWindow) return;
    try {
      await _channel.invokeMethod('startWindowDrag');
    } catch (_) {}
  }

  Future<void> zoomWindow() async {
    if (!macWindow) return;
    try {
      await _channel.invokeMethod('zoomWindow');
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

  static File? _tokenFile() {
    final env = Platform.environment;
    final dir = Platform.isWindows
        ? (env['APPDATA'] == null ? null : '${env['APPDATA']}\\ZevBot')
        : env['HOME'] == null
        ? null
        : Platform.isMacOS
        ? '${env['HOME']}/Library/Application Support/ZevBot'
        : '${env['HOME']}/.config/zevbot';
    return dir == null ? null : File('$dir${Platform.pathSeparator}agent-token');
  }

  Future<bool> _agent(String path, Map<String, String> body) async {
    final client = HttpClient()..connectionTimeout = const Duration(seconds: 2);
    try {
      final token = await _tokenFile()?.readAsString();
      if (token == null) return false;
      final req = await client.postUrl(Uri.parse('$localAgentBase$path'));
      req.headers.set('X-Zev-Token', token.trim());
      req.headers.contentType = ContentType.json;
      req.write(jsonEncode(body));
      final res = await req.close();
      await res.drain<void>();
      return res.statusCode == 200;
    } catch (_) {
      return false;
    } finally {
      client.close(force: true);
    }
  }

  int _pairing = 0;

  /// Tells the computer control program where the owner is signed in, so bots can reach this
  /// computer under the Computer Control settings. It may still be starting, hence the tries.
  Future<void> pairAgent(String server, String cookie) async {
    if (!isDesktop || cookie.isEmpty || Platform.environment.containsKey('FLUTTER_TEST')) return;
    final turn = ++_pairing;
    for (var i = 0; i < 6 && turn == _pairing; i++) {
      if (await _agent('/connect', {'server': server, 'cookie': cookie})) return;
      await Future<void>.delayed(Duration(seconds: 1 + i));
    }
  }

  Future<void> unpairAgent() async {
    if (!isDesktop || Platform.environment.containsKey('FLUTTER_TEST')) return;
    _pairing++;
    await _agent('/disconnect', const {});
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

/// A strip that moves the window when dragged and zooms it on a double click, like a title bar.
/// Buttons inside it keep their taps.
class WindowDragArea extends StatefulWidget {
  const WindowDragArea({super.key, required this.child});
  final Widget child;

  @override
  State<WindowDragArea> createState() => _WindowDragAreaState();
}

class _WindowDragAreaState extends State<WindowDragArea> {
  Offset? _from;
  DateTime _last = DateTime.fromMillisecondsSinceEpoch(0);

  @override
  Widget build(BuildContext context) {
    final c = DesktopController.instance;
    if (!c.macWindow) return widget.child;
    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: (e) => _from = e.buttons == kPrimaryButton ? e.position : null,
      onPointerMove: (e) {
        final from = _from;
        if (from == null || (e.position - from).distance < 3) return;
        _from = null;
        c.startWindowDrag();
      },
      onPointerUp: (_) => _from = null,
      child: GestureDetector(
        behavior: HitTestBehavior.translucent,
        // No onDoubleTap: it would hold back every tap in the strip for 300 ms.
        onTap: () {
          final now = DateTime.now();
          if (now.difference(_last) < const Duration(milliseconds: 300)) c.zoomWindow();
          _last = now;
        },
        child: widget.child,
      ),
    );
  }
}
