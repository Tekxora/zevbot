import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_svg/flutter_svg.dart';

import 'theme.dart';

class Glass extends StatelessWidget {
  const Glass({
    super.key,
    required this.child,
    this.radius = 999,
    this.padding,
    this.width,
    this.height,
    this.focused = false,
    this.bright = false,
  });
  final Widget child;
  final double radius;
  final EdgeInsetsGeometry? padding;
  final double? width, height;
  final bool focused, bright;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    // A tint without a live blur: several blurs redrawn on every scrolled frame made the whole
    // app stutter, also on good phones.
    final r = BorderRadius.circular(radius);
    return Container(
      width: width,
      height: height,
      decoration: BoxDecoration(
        borderRadius: r,
        boxShadow: [BoxShadow(color: Color(Z.isDark ? 0x33000000 : 0x12000000), blurRadius: 10, offset: const Offset(0, 3))],
      ),
      child: Container(
        padding: padding,
        clipBehavior: Clip.antiAlias,
        decoration: BoxDecoration(
          color: bright ? Z.cardHi : Z.glass,
          borderRadius: r,
          border: Border.all(color: focused ? Z.accentFill : Z.glassEdge, width: focused ? 1.5 : .5),
        ),
        child: child,
      ),
    );
  }
}

class ThemeButton extends StatelessWidget {
  const ThemeButton({super.key, this.onTap});
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<String>(
    valueListenable: Z.mode,
    builder: (context, mode, _) => IconButton(
      tooltip: 'Theme · $mode · Switch to ${Z.nextMode}',
      onPressed: onTap ?? () => Z.toggleTheme(),
      style: IconButton.styleFrom(backgroundColor: Z.cardHi, foregroundColor: Z.text),
      icon: ZIcon(switch (mode) {
        'light' => ZIcons.sun,
        'dark' => ZIcons.moon,
        _ => ZIcons.screen,
      }, size: 20),
    ),
  );
}

/// Every press gives a small, springy squeeze (`button:active { transform: scale(.95) }`).
/// Light, iOS-like haptics. One tick per action: a second one within 80 ms is skipped, so a
/// button that already gives its own feedback never buzzes twice. Never used while scrolling.
class Haptic {
  static DateTime _last = DateTime.fromMillisecondsSinceEpoch(0);
  static bool _due() {
    final now = DateTime.now();
    if (now.difference(_last) < const Duration(milliseconds: 80)) return false;
    _last = now;
    return true;
  }

  /// A tap on a button, tab, chip or row.
  static void tap() {
    if (_due()) HapticFeedback.selectionClick();
  }

  /// Something happened: a message sent, a toggle flipped, a swipe reached its mark.
  static void light() {
    if (_due()) HapticFeedback.lightImpact();
  }

  /// A long press that opens a menu.
  static void medium() {
    if (_due()) HapticFeedback.mediumImpact();
  }
}

/// The soft edge under the header (or above the composer): the page scrolls under it and fades
/// into the background, so the buttons stay readable.
class ClearEdge extends StatelessWidget {
  const ClearEdge({super.key, required this.height, this.bottom = false, this.color, this.hold = .6});
  final double height;
  final bool bottom;
  final Color? color;

  /// How far down the tint stays strong before it fades: higher under a large page title.
  final double hold;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final tint = color ?? Z.bgMain;
    return IgnorePointer(
      child: SizedBox(
        height: height,
        child: DecoratedBox(
          decoration: BoxDecoration(
            gradient: LinearGradient(
              begin: bottom ? Alignment.bottomCenter : Alignment.topCenter,
              end: bottom ? Alignment.topCenter : Alignment.bottomCenter,
              colors: [tint.withValues(alpha: .94), tint.withValues(alpha: .86), tint.withValues(alpha: 0)],
              stops: [0, hold, 1],
            ),
          ),
        ),
      ),
    );
  }
}

class Pressable extends StatefulWidget {
  const Pressable({super.key, required this.child, this.onTap, this.onLongPress, this.scale = .95, this.behavior = HitTestBehavior.opaque, this.semantics, this.haptic = true});
  final Widget child;
  final VoidCallback? onTap, onLongPress;
  final double scale;
  final HitTestBehavior behavior;
  final String? semantics;
  final bool haptic;

  @override
  State<Pressable> createState() => _PressableState();
}

class _PressableState extends State<Pressable> {
  bool _down = false;

  void _set(bool v) {
    if (_down != v) setState(() => _down = v);
  }

  @override
  Widget build(BuildContext context) {
    final enabled = widget.onTap != null || widget.onLongPress != null;
    Widget w = GestureDetector(
      behavior: widget.behavior,
      onTapDown: enabled ? (_) => _set(true) : null,
      onTapUp: enabled ? (_) => _set(false) : null,
      onTapCancel: enabled ? () => _set(false) : null,
      onLongPressStart: widget.onLongPress == null ? null : (_) => _set(false),
      onTap: widget.onTap == null
          ? null
          : () {
              if (widget.haptic) Haptic.tap();
              widget.onTap!();
            },
      onLongPress: widget.onLongPress == null
          ? null
          : () {
              if (widget.haptic) Haptic.medium();
              widget.onLongPress!();
            },
      child: AnimatedScale(scale: _down ? widget.scale : 1, duration: const Duration(milliseconds: 135), curve: Z.ease, child: widget.child),
    );
    if (enabled) w = MouseRegion(cursor: SystemMouseCursors.click, child: w);
    if (widget.semantics != null) w = Semantics(button: true, label: widget.semantics, child: w);
    return w;
  }
}

/// The web's stroke icons: 24x24 viewBox, 1.8 stroke, round caps and joins, currentColor.
class ZIcons {
  static const agents = '<circle cx="12" cy="7" r="3"/><circle cx="5.5" cy="16.5" r="2.5"/><circle cx="18.5" cy="16.5" r="2.5"/><path d="M10.2 9.6 7 14.2M13.8 9.6l3.2 4.6"/>';
  static const sun = '<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M2 12h2M20 12h2M5 5l1.5 1.5M17.5 17.5L19 19M5 19l1.5-1.5M17.5 6.5L19 5"/>';
  static const moon = '<path d="M20.5 14.5A8.5 8.5 0 0 1 9.5 3.5a8.5 8.5 0 1 0 11 11z"/>';
  static const filters = '<path d="M3 7h4m4 0h10M3 17h10m4 0h4"/><circle cx="9" cy="7" r="2"/><circle cx="15" cy="17" r="2"/>';
  static const search = '<circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4.2-4.2"/>';
  static const plus = '<path d="M12 5v14M5 12h14"/>';
  static const close = '<path d="M6 6l12 12M18 6L6 18"/>';
  static const apps =
      '<rect x="4" y="4" width="6" height="6" rx="1.5"/><rect x="14" y="4" width="6" height="6" rx="1.5"/><rect x="4" y="14" width="6" height="6" rx="1.5"/><path d="M17 14v6M14 17h6"/>';
  static const sidebar = '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M9 5v14"/>';
  static const arrowDown = '<path d="M12 5v14M6 13l6 6 6-6"/>';
  static const send = '<path d="M12 19V5m-6 6 6-6 6 6"/>';
  static const lock = '<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 018 0v4"/>';
  static const usage = '<path d="M4 20V10M10 20V4M16 20v-7M22 20H2"/>';
  static const chip = '<path d="M12 3v4M12 17v4M3 12h4M17 12h4"/><rect x="7" y="7" width="10" height="10" rx="3"/>';
  static const shield = '<path d="M12 3l7 3v5c0 4.5-3 8.4-7 10-4-1.6-7-5.5-7-10V6z"/><path d="M9 12l2 2 4-4"/>';
  static const key = '<circle cx="8" cy="15" r="4"/><path d="M11 12l9-9M17 6l3 3M15 8l2 2"/>';
  static const gear = '<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M4.2 4.2l2.1 2.1M17.7 17.7l2.1 2.1M2 12h3M19 12h3M4.2 19.8l2.1-2.1M17.7 6.3l2.1-2.1"/>';
  static const clock = '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>';
  static const job = '<rect x="4" y="7" width="16" height="12" rx="2"/><path d="M9 7V5.5A1.5 1.5 0 0 1 10.5 4h3A1.5 1.5 0 0 1 15 5.5V7"/>';
  static const chevron = '<path d="M9 6l6 6-6 6"/>';
  static const chevronDown = '<path d="M6 9l6 6 6-6"/>';
  static const trash = '<path d="M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12"/>';
  static const delete = '<path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/>';
  static const download = '<path d="M12 4v11m-5-5 5 5 5-5M5 19h14"/>';
  static const more = '<circle cx="6" cy="12" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="18" cy="12" r="1.2"/>';
  static const stop = '<rect x="7" y="7" width="10" height="10" rx="2"/>';
  static const check = '<path d="M5 12l5 5 9-10"/>';
  static const star = '<path d="M12 4l2.4 4.9 5.4.8-3.9 3.8.9 5.4L12 16.4 7.2 18.9l.9-5.4L4.2 9.7l5.4-.8z"/>';
  static const file = '<path d="M7 3h7l5 5v13H7z"/><path d="M14 3v5h5"/>';
  static const screen = '<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/>';
  static const grip = '<path d="M9 6h.01M15 6h.01M9 12h.01M15 12h.01M9 18h.01M15 18h.01"/>';
  static const back = '<path d="M15 6l-6 6 6 6"/>';
  static const image = '<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><circle cx="9" cy="10" r="1.6"/><path d="M20.5 15.5l-4.5-4.5-9 8.5"/>';
  static const camera = '<path d="M4 8.5A2 2 0 0 1 6 6.5h2l1.5-2h5l1.5 2h2a2 2 0 0 1 2 2V18a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z"/><circle cx="12" cy="13" r="3.5"/>';
  static const play = '<path d="M8 5.5v13l10.5-6.5z"/>';
  static const pause = '<path d="M8.5 5.5v13M15.5 5.5v13"/>';
  static const expand = '<path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"/>';
  static const pin = '<path d="M9 3h6l-1 6 4 4H6l4-4zM12 13v8"/>';
  static const reply = '<path d="M9 7 4 12l5 5M4 12h11a5 5 0 0 1 5 5v1"/>';
  static const copy = '<rect x="8" y="8" width="12" height="12" rx="2.5"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>';
  static const video = '<rect x="3" y="6" width="13" height="12" rx="2.5"/><path d="M16 10.5l5-3v9l-5-3"/>';
  static const mic = '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3M8.5 21h7"/>';
  static const keyboard = '<rect x="2.5" y="5.5" width="19" height="13" rx="2.5"/><path d="M6.5 9.5h.01M10 9.5h.01M13.5 9.5h.01M17 9.5h.01M6.5 12.5h.01M10 12.5h.01M13.5 12.5h.01M17 12.5h.01M8 15.5h8"/>';
  static const comment = '<path d="M5 5h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-7l-4.5 3.500V17H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z"/>';
  static const share = '<path d="M12 15V4m-4 4 4-4 4 4M6 12v6a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2v-6"/>';
  static const person = '<circle cx="12" cy="8.2" r="3.8"/><path d="M4.800 20c.9-3.700 3.800-5.800 7.200-5.800s6.300 2.100 7.200 5.800"/>';
  static const refresh = '<path d="M20 11a8 8 0 1 0 2 5.3"/><path d="M20 4v7h-7"/>';
  static const phone = '<path d="M22 16.9v3a2 2 0 0 1-2.2 2 19.8 19.8 0 0 1-8.6-3.1 19.5 19.5 0 0 1-6-6 19.8 19.8 0 0 1-3.1-8.7A2 2 0 0 1 4.1 2h3a2 2 0 0 1 2 1.7c.1 1 .4 1.9.7 2.8a2 2 0 0 1-.5 2.1L8.1 9.9a16 16 0 0 0 6 6l1.3-1.3a2 2 0 0 1 2.1-.4c.9.3 1.8.6 2.8.7A2 2 0 0 1 22 16.9z"/>';
  static const phoneOff = '<path d="M10.7 13.3a16 16 0 0 0 3.4 2.6l1.3-1.3a2 2 0 0 1 2.1-.4c.9.3 1.8.6 2.8.7A2 2 0 0 1 22 16.9v3a2 2 0 0 1-2.2 2 19.8 19.8 0 0 1-8.6-3.1M14.1 2.1M2 2l20 20M8.1 9.9 6.8 8.6a2 2 0 0 1-.5-2.1c.3-.9.6-1.8.7-2.8A2 2 0 0 0 5.1 2h-3A2 2 0 0 0 2 4.1a19.8 19.8 0 0 0 3.1 8.7"/>';
  static const micOff = '<path d="M2 2l20 20M18.9 13.2A7 7 0 0 1 5 11M12 18v3M8.5 21h7M9 9v2a3 3 0 0 0 5.1 2.1M15 9.3V6a3 3 0 0 0-5.7-1.3"/>';
  static const volume = '<path d="M11 5 6 9H2v6h4l5 4V5zM15.5 8.5a5 5 0 0 1 0 7M19.1 5a10 10 0 0 1 0 14"/>';
  static const captions = '<rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="M7 12h4M13 12h4M7 15.5h6M15 15.5h2"/>';
  static const desktop = '<rect x="2.5" y="4" width="19" height="13" rx="2.5"/><path d="M8 21h8M12 17v4"/>';
  static const chatNav = '<path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/>';
  static const contentNav = '<rect x="3.5" y="4.5" width="17" height="15" rx="3.5"/><path d="m10 9.5 5 2.5-5 2.5z"/>';
  static const plannerNav = '<rect x="3.5" y="5" width="17" height="15.5" rx="3.5"/><path d="M3.5 10h17M8.5 3v4M15.5 3v4"/>';
  static const articlesNav = '<path d="M5 4.5h14a1.5 1.5 0 0 1 1.5 1.5v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5z"/><path d="M7.5 9h9M7.5 13h9M7.5 16.5h5.5"/>';
  static const adsNav = '<path d="M4 10v4h3l7 4V6l-7 4z"/><path d="M17.5 9.5a4 4 0 0 1 0 5"/>';
  static const websitesNav = '<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5a13 13 0 0 1 0 17M12 3.5a13 13 0 0 0 0 17"/>';
  static const routinesNav = '<path d="M17 3l3 3-3 3"/><path d="M4 11V9a3 3 0 0 1 3-3h13M7 21l-3-3 3-3"/><path d="M20 13v2a3 3 0 0 1-3 3H4"/>';
}

class ZIcon extends StatelessWidget {
  const ZIcon(this.body, {super.key, this.size = 20, this.color, this.stroke = 1.8, this.fill = false});
  final String body;
  final double size, stroke;
  final Color? color;
  final bool fill;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final color = this.color ?? Z.text;
    final hex = '#${(color.toARGB32() & 0xFFFFFF).toRadixString(16).padLeft(6, '0')}';
    final op = (color.a).toStringAsFixed(3);
    final svg =
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="${fill ? hex : 'none'}" '
        'fill-opacity="$op" stroke="$hex" stroke-opacity="$op" stroke-width="$stroke" stroke-linecap="round" stroke-linejoin="round">$body</svg>';
    return SvgPicture.string(svg, width: size, height: size);
  }
}

/// A round glass icon button (the + button, the apps launcher, the sidebar toggle).
class GlassIconButton extends StatelessWidget {
  const GlassIconButton({super.key, required this.icon, required this.onTap, this.size = 44, this.iconSize = 22, this.label});
  final String icon;
  final VoidCallback onTap;
  final double size, iconSize;
  final String? label;

  @override
  Widget build(BuildContext context) => Pressable(
    onTap: onTap,
    semantics: label,
    child: Glass(
      width: size,
      height: size,
      child: Center(child: ZIcon(icon, size: iconSize)),
    ),
  );
}

/// A plain round card button (`.icon-btn`, dialog close buttons).
class CardIconButton extends StatelessWidget {
  const CardIconButton({super.key, required this.icon, required this.onTap, this.size = 40, this.iconSize = 20, this.label});
  final String icon;
  final VoidCallback onTap;
  final double size, iconSize;
  final String? label;

  @override
  Widget build(BuildContext context) => Pressable(
    onTap: onTap,
    semantics: label,
    child: Container(
      width: size,
      height: size,
      decoration: BoxDecoration(
        color: Z.card,
        shape: BoxShape.circle,
        border: Border.all(color: Z.line),
      ),
      child: Center(
        child: ZIcon(icon, size: iconSize, color: Z.text),
      ),
    ),
  );
}

/// `.nb-btn` and `.nb-btn.primary`.
class ZButton extends StatelessWidget {
  const ZButton(this.label, {super.key, this.onTap, this.primary = false, this.danger = false, this.busy = false, this.expand = false});
  final String label;
  final VoidCallback? onTap;
  final bool primary, danger, busy, expand;

  @override
  Widget build(BuildContext context) {
    final off = primary && onTap == null && !busy;
    final fg = off
        ? Z.textDim
        : primary
        ? Z.ink
        : (danger ? Z.bad : Z.text);
    final child = AnimatedOpacity(
      opacity: off ? 1 : (onTap == null || busy ? .5 : 1),
      duration: const Duration(milliseconds: 150),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 22, vertical: 10),
        decoration: BoxDecoration(
          color: off
              ? Z.cardHi
              : primary
              ? Z.accent
              : (danger ? Z.bad.withValues(alpha: .1) : Colors.transparent),
          borderRadius: BorderRadius.circular(999),
          border: Border.all(
            color: off
                ? Z.cardHi
                : primary
                ? Z.accent
                : Z.lineStrong,
          ),
        ),
        child: Row(
          mainAxisSize: expand ? MainAxisSize.max : MainAxisSize.min,
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            if (busy) ...[SizedBox(width: 14, height: 14, child: CircularProgressIndicator(strokeWidth: 2, color: fg)), const SizedBox(width: 8)],
            Text(
              label,
              style: Z.t(16, color: fg, weight: FontWeight.w500),
            ),
          ],
        ),
      ),
    );
    return Pressable(onTap: busy ? null : onTap, child: child);
  }
}


/// The one header row every page uses: an optional back button, the page name on the left
/// (no description under it), and the page's buttons on the right, all in the same row.
class AppHeader extends StatelessWidget {
  const AppHeader({super.key, required this.title, this.onBack, this.trailing = const []});
  final String title;
  final VoidCallback? onBack;
  final List<Widget> trailing;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return SizedBox(
      height: 44,
      child: Row(
        children: [
          if (onBack != null) ...[GlassIconButton(icon: ZIcons.back, label: 'Back', onTap: onBack!), const SizedBox(width: 10)],
          Expanded(child: Text(title, style: Z.t(24, weight: FontWeight.w700, spacing: -.6, height: 1.1), maxLines: 1, overflow: TextOverflow.ellipsis)),
          ...trailing,
        ],
      ),
    );
  }
}
