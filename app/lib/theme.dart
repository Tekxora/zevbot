import 'package:flutter/widgets.dart';
import 'package:shared_preferences/shared_preferences.dart';

class Z {
  static final mode = ValueNotifier<String>('device');
  static SharedPreferences? _prefs;
  static bool get isDark => mode.value == 'dark' ||
      (mode.value == 'device' && WidgetsBinding.instance.platformDispatcher.platformBrightness == Brightness.dark);
  static String get nextMode => switch (mode.value) {
    'light' => 'dark',
    'dark' => 'device',
    _ => 'light',
  };

  static void loadTheme(SharedPreferences? prefs) {
    _prefs = prefs;
    final saved = prefs?.getString('zev_theme');
    mode.value = saved == 'light' || saved == 'dark' ? saved! : 'device';
  }

  /// Sets the look (light, dark or device) and remembers it.
  static void setMode(String value) {
    mode.value = value;
    _prefs?.setString('zev_theme', value);
  }

  static void toggleTheme([SharedPreferences? prefs]) {
    mode.value = nextMode;
    (prefs ?? _prefs)?.setString('zev_theme', mode.value);
  }

  // iOS-style palette (Dec 2026 redesign, ADR 0041): grouped grey background, white cards,
  // hairline separators and one green accent, matching the web app.
  static Color get bgSidebar => isDark ? const Color(0xFF000000) : const Color(0xFFF2F2F7);
  static Color get bgMain => isDark ? const Color(0xFF000000) : const Color(0xFFF2F2F7);
  static Color get bgBubble => isDark ? const Color(0xFF1C1C1E) : const Color(0xFFFFFFFF);
  static Color get bgHover => isDark ? const Color(0xFF2C2C2E) : const Color(0xFFE5E5EA);
  static Color get bgActive => isDark ? const Color(0xFF2C2C2E) : const Color(0xFFE5E5EA);
  static Color get surface => isDark ? const Color(0xFF1C1C1E) : const Color(0xFFFFFFFF);
  static Color get card => isDark ? const Color(0xFF1C1C1E) : const Color(0xFFFFFFFF);
  static Color get cardHi => isDark ? const Color(0xFF2C2C2E) : const Color(0xFFEDEDF2);
  static Color get line => isDark ? const Color(0x3D545458) : const Color(0x1F3C3C43);
  static Color get lineStrong => isDark ? const Color(0x66545458) : const Color(0x333C3C43);
  static Color get text => isDark ? const Color(0xFFFFFFFF) : const Color(0xFF0A0A0C);
  static Color get textDim => isDark ? const Color(0xFFAEAEB2) : const Color(0xFF5E5E66);
  static Color get textFaint => isDark ? const Color(0xFF98989F) : const Color(0xFF6E6E76);

  /// One green accent, the same as the web app.
  static Color get blue => isDark ? const Color(0xFF30D158) : const Color(0xFF1F8F43);
  static Color get accent => blue;
  static Color get accentSoft => isDark ? const Color(0x2930D158) : const Color(0xFFE6F4EA);
  static Color get blueDot => blue;
  static Color get white => blue;
  static Color get ink => isDark ? const Color(0xFF03140A) : const Color(0xFFFFFFFF);
  static Color get ok => blue;
  static Color get warn => isDark ? const Color(0xFFFFD60A) : const Color(0xFFC77700);
  static Color get idle => isDark ? const Color(0xFF98989F) : const Color(0xFF6E6E76);
  static Color get bad => isDark ? const Color(0xFFFF453A) : const Color(0xFFD70015);
  static Color get danger => bad;
  static Color get glassTint => isDark ? const Color(0xFF1C1C1E) : const Color(0xFFFFFFFF);

  /// Frosted glass for floating bars and round buttons (the prototype's `--glass`).
  static Color get glass => isDark ? const Color(0xFA1E1E20) : const Color(0xFAFBFBFD);
  static Color get glassEdge => isDark ? const Color(0x1FFFFFFF) : const Color(0x14000000);

  /// The bright green used for fills (tab dots, unread, progress), as `--acc-fill`.
  static Color get accentFill => isDark ? const Color(0xFF30D158) : const Color(0xFF34C759);
  static const dark = Color(0xFF000000);

  static const rSm = 10.0;
  static const rMd = 14.0;
  static const rLg = 20.0;
  static const rXl = 24.0;

  static const Curve ease = Cubic(.22, .8, .24, 1);

  // No bounce: quick ease-out everywhere (he asked for fast, plain motion).
  static const Curve spring = Cubic(.2, .8, .2, 1);

  static List<BoxShadow> get shadowCard => const [];

  static List<BoxShadow> get shadowPop => const [
    BoxShadow(color: Color(0x16000000), offset: Offset(0, 3), blurRadius: 12),
  ];

  static const font = 'Roboto';

  static TextStyle t(double size, {Color? color, FontWeight weight = FontWeight.w500, double? height, double? spacing}) =>
      TextStyle(
        fontFamily: font,
        fontSize: size,
        color: color ?? text,
        fontWeight: weight,
        height: height,
        letterSpacing: spacing ?? size * -0.01,
        decoration: TextDecoration.none,
      );

  static Color mix(Color a, Color b, double p) => Color.lerp(b, a, p)!;

  static Color accentFor(String color) => parse(color) ?? blue;

  static Color? parse(String hex) {
    final m = RegExp(r'^#([0-9a-fA-F]{6})$').firstMatch(hex);
    if (m == null) return null;
    return Color(0xFF000000 | int.parse(m.group(1)!, radix: 16));
  }
}
