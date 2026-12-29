import 'dart:io' show Platform;

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:material_ui/material_ui.dart';

import '../avatar.dart';
import '../desktop/desktop_controller.dart';
import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'common.dart';

/// Desktop left workspace sidebar matching the ZevBot web app's exact floating card layout,
/// navigation hierarchy (Workspace, Business, Bots), and Light / Dark / System theme switcher.
class DesktopSidebar extends StatefulWidget {
  const DesktopSidebar({
    super.key,
    required this.store,
    required this.tab,
    required this.onTab,
    required this.onOpenBot,
    required this.onNewBot,
    required this.onApps,
    required this.onSettings,
    required this.onNotifications,
    required this.onLogout,
    required this.usageLabel,
    this.onCollapse,
    this.collapsed = false,
  });

  static const width = 232.0;

  /// The bar along the top of the sidebar and of the chat, so both line up.
  static const topBar = 48.0;

  /// Room for the Mac's close, minimize and zoom buttons.
  static const macButtons = 80.0;

  final Store store;
  final int tab;
  final ValueChanged<int> onTab;
  final ValueChanged<String> onOpenBot;
  final VoidCallback onNewBot;
  final VoidCallback onApps;
  final ValueChanged<String> onSettings;
  final VoidCallback onNotifications;
  final VoidCallback onLogout;
  final Future<String> Function() usageLabel;
  final VoidCallback? onCollapse;

  /// Only icons, in a strip just wide enough for the Mac's window buttons.
  final bool collapsed;

  @override
  State<DesktopSidebar> createState() => _DesktopSidebarState();
}

class _DesktopSidebarState extends State<DesktopSidebar> {
  String _query = '';
  bool _searching = false;
  final _searchCtrl = TextEditingController();
  final _searchFocus = FocusNode();

  @override
  void dispose() {
    _searchCtrl.dispose();
    _searchFocus.dispose();
    super.dispose();
  }

  String get _shortcutHint {
    if (!kIsWeb && Platform.isMacOS) return '⌘K';
    return 'Ctrl K';
  }

  /// The sidebar as icons only.
  Widget _rail(BoxDecoration shell, bool mac, Widget? toggle) {
    final s = widget.store;
    Widget item(String tip, bool active, VoidCallback onTap, Widget child) => Tooltip(
      message: tip,
      waitDuration: const Duration(milliseconds: 250),
      child: Pressable(
        scale: .94,
        onTap: onTap,
        semantics: tip,
        child: Container(
          width: 40,
          height: 38,
          margin: const EdgeInsets.only(bottom: 3),
          alignment: Alignment.center,
          decoration: BoxDecoration(color: active ? Z.accentSoft : Colors.transparent, borderRadius: BorderRadius.circular(10)),
          child: child,
        ),
      ),
    );
    Widget nav(String icon, String label, int tab) =>
        item(label, widget.tab == tab, () => widget.onTab(tab), ZIcon(icon, size: 18, color: widget.tab == tab ? Z.accent : Z.textDim));
    return Container(
      width: mac ? DesktopSidebar.macButtons : 60,
      decoration: shell,
      child: Column(
        children: [
          if (mac) const WindowDragArea(child: SizedBox(height: 34, width: double.infinity)) else const SizedBox(height: 9),
          ?toggle,
          const SizedBox(height: 8),
          Expanded(
            child: ListView(
              padding: const EdgeInsets.only(bottom: 10),
              children: [
                for (final w in [
                  nav(ZIcons.chatNav, 'Chats', 0),
                  nav(ZIcons.contentNav, 'Content Studio', 1),
                  nav(ZIcons.plannerNav, 'Planner', 2),
                  nav(ZIcons.articlesNav, 'Articles', 6),
                  nav(ZIcons.adsNav, 'Ads', 3),
                  nav(ZIcons.websitesNav, 'Websites', 4),
                  nav(ZIcons.routinesNav, 'Routines', 5),
                  item('Apps', false, widget.onApps, ZIcon(ZIcons.apps, size: 18, color: Z.textDim)),
                  item('Settings', false, () => widget.onSettings('general'), ZIcon(ZIcons.gear, size: 18, color: Z.textDim)),
                  Container(width: 28, height: 1, margin: const EdgeInsets.symmetric(vertical: 8), color: Z.line),
                  for (final b in s.bots)
                    item(
                      '${b['name'] ?? 'Bot'}',
                      widget.tab == 0 && '${b['id']}' == s.activeId,
                      () {
                        if (widget.tab != 0) widget.onTab(0);
                        widget.onOpenBot('${b['id']}');
                      },
                      BotAvatar(id: '${b['id'] ?? ''}', color: '${b['color'] ?? '#2563eb'}', shape: b['shape'] as String?, size: 26, working: b['working'] == true),
                    ),
                ])
                  Center(child: w),
              ],
            ),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final s = widget.store;
    final dark = Z.isDark;
    final q = _query.trim().toLowerCase();
    final bots = q.isEmpty
        ? s.bots
        : s.bots.where((b) => '${b['name'] ?? ''}'.toLowerCase().contains(q)).toList();

    final meName = ('${s.me['name'] ?? ''}').trim();
    final displayName = meName.isEmpty ? 'You' : meName;
    final initial = displayName.substring(0, 1).toUpperCase();

    final mac = DesktopController.instance.macWindow;
    final toggle = widget.onCollapse == null
        ? null
        : Tooltip(
            message: widget.collapsed ? 'Show sidebar' : 'Hide sidebar',
            waitDuration: const Duration(milliseconds: 350),
            child: Pressable(
              scale: .92,
              onTap: widget.onCollapse,
              semantics: widget.collapsed ? 'Show sidebar' : 'Hide sidebar',
              child: SizedBox(width: 30, height: 30, child: Center(child: ZIcon(ZIcons.sidebar, size: 17, color: Z.textDim))),
            ),
          );
    final shell = BoxDecoration(
      color: Z.surface,
      border: Border(right: BorderSide(color: dark ? Z.line : const Color(0x140F172A))),
    );
    if (widget.collapsed) return _rail(shell, mac, toggle);

    return Container(
      width: DesktopSidebar.width,
      decoration: shell,
      child: Column(
        children: [
          // Brand header
          WindowDragArea(
            child: SizedBox(
              height: DesktopSidebar.topBar,
              child: Padding(
                padding: EdgeInsets.only(left: mac ? DesktopSidebar.macButtons : 14, right: 8),
                child: Row(
                  children: [
                    if (!mac) ...[
                      Container(
                        width: 24,
                        height: 24,
                        alignment: Alignment.center,
                        decoration: BoxDecoration(color: Z.accent, borderRadius: BorderRadius.circular(7)),
                        child: Text('z', style: Z.t(14, weight: FontWeight.w800, color: Z.ink, height: 1)),
                      ),
                      const SizedBox(width: 8),
                    ],
                    Expanded(
                      child: Text('ZevBot', style: Z.t(14.5, weight: FontWeight.w700, spacing: -.2), overflow: TextOverflow.ellipsis),
                    ),
                    ?toggle,
                  ],
                ),
              ),
            ),
          ),

          // Search pill
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 0, 12, 10),
            child: GestureDetector(
              onTap: () {
                setState(() => _searching = true);
                WidgetsBinding.instance.addPostFrameCallback((_) => _searchFocus.requestFocus());
              },
              child: Container(
                height: 32,
                padding: const EdgeInsets.symmetric(horizontal: 9),
                decoration: BoxDecoration(
                  color: dark ? const Color(0xFF26262A) : const Color(0xFFF1F3F6),
                  borderRadius: BorderRadius.circular(8),
                  border: Border.all(
                    color: _searching ? Z.accent.withValues(alpha: .5) : Colors.transparent,
                  ),
                ),
                child: Row(
                  children: [
                    ZIcon(ZIcons.search, size: 15, color: Z.textFaint),
                    const SizedBox(width: 8),
                    Expanded(
                      child: _searching
                          ? TextField(
                              controller: _searchCtrl,
                              focusNode: _searchFocus,
                              onChanged: (v) => setState(() => _query = v),
                              style: Z.t(13.5),
                              decoration: InputDecoration(
                                isDense: true,
                                border: InputBorder.none,
                                hintText: 'Search bots...',
                                hintStyle: Z.t(13.5, color: Z.textFaint),
                                contentPadding: EdgeInsets.zero,
                              ),
                            )
                          : Text('Search', style: Z.t(13.5, color: Z.textFaint)),
                    ),
                    if (_searching && _query.isNotEmpty)
                      GestureDetector(
                        onTap: () {
                          _searchCtrl.clear();
                          setState(() {
                            _query = '';
                            _searching = false;
                          });
                        },
                        child: ZIcon(ZIcons.close, size: 14, color: Z.textFaint),
                      )
                    else
                      Container(
                        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                        decoration: BoxDecoration(
                          color: Z.surface,
                          borderRadius: BorderRadius.circular(6),
                          border: Border.all(color: Z.line),
                        ),
                        child: Text(
                          _shortcutHint,
                          style: Z.t(10.5, weight: FontWeight.w500, color: Z.textDim),
                        ),
                      ),
                  ],
                ),
              ),
            ),
          ),

          // Scrollable nav + bots
          Expanded(
            child: ListView(
              padding: const EdgeInsets.fromLTRB(10, 4, 10, 10),
              children: [
                const _GroupHeader('Workspace'),
                _NavItem(
                  icon: ZIcons.chatNav,
                  label: 'Chats',
                  active: widget.tab == 0,
                  onTap: () => widget.onTab(0),
                ),
                _NavItem(
                  icon: ZIcons.contentNav,
                  label: 'Content Studio',
                  active: widget.tab == 1,
                  onTap: () => widget.onTab(1),
                ),
                _NavItem(
                  icon: ZIcons.plannerNav,
                  label: 'Planner',
                  active: widget.tab == 2,
                  onTap: () => widget.onTab(2),
                ),
                _NavItem(
                  icon: ZIcons.articlesNav,
                  label: 'Articles',
                  active: widget.tab == 6,
                  onTap: () => widget.onTab(6),
                ),

                const SizedBox(height: 12),
                const _GroupHeader('Business'),
                _NavItem(
                  icon: ZIcons.adsNav,
                  label: 'Ads',
                  active: widget.tab == 3,
                  onTap: () => widget.onTab(3),
                ),
                _NavItem(
                  icon: ZIcons.websitesNav,
                  label: 'Websites',
                  active: widget.tab == 4,
                  onTap: () => widget.onTab(4),
                ),
                _NavItem(
                  icon: ZIcons.routinesNav,
                  label: 'Routines',
                  active: widget.tab == 5,
                  onTap: () => widget.onTab(5),
                ),
                _NavItem(
                  icon: ZIcons.apps,
                  label: 'Apps',
                  active: false,
                  onTap: widget.onApps,
                ),
                _NavItem(
                  icon: ZIcons.gear,
                  label: 'Settings',
                  active: false,
                  onTap: () => widget.onSettings('general'),
                ),

                const SizedBox(height: 12),
                Row(
                  children: [
                    const Expanded(child: _GroupHeader('Bots')),
                    Tooltip(
                      message: 'New bot',
                      waitDuration: const Duration(milliseconds: 350),
                      child: Pressable(
                        scale: .9,
                        onTap: widget.onNewBot,
                        semantics: 'New bot',
                        child: Padding(
                          padding: const EdgeInsets.all(4),
                          child: ZIcon(ZIcons.plus, size: 15, color: Z.textDim),
                        ),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 2),
                for (final b in bots)
                  _BotNavItem(
                    bot: b,
                    active: widget.tab == 0 && '${b['id']}' == s.activeId,
                    onTap: () {
                      if (widget.tab != 0) widget.onTab(0);
                      widget.onOpenBot('${b['id']}');
                    },
                  ),
              ],
            ),
          ),

          // Footer: User profile + Light/Dark/System 3-way theme pill
          Container(
            padding: const EdgeInsets.fromLTRB(12, 10, 10, 12),
            decoration: BoxDecoration(
              border: Border(top: BorderSide(color: Z.line)),
            ),
            child: Row(
              children: [
                Expanded(
                  child: Builder(
                    builder: (ctx) => Pressable(
                      scale: .97,
                      onTap: () => showMenuAt(ctx, rectOf(ctx), [
                        if (s.showsUsage) MenuItem('Usage', () => widget.onSettings('usage')),
                        MenuItem('Notifications', widget.onNotifications),
                        MenuItem('Settings', () => widget.onSettings('general')),
                        MenuItem('Computer Control', () => widget.onSettings('computer')),
                        MenuItem('Sign out', widget.onLogout, danger: true),
                      ]),
                      child: Row(
                        children: [
                          Container(
                            width: 30,
                            height: 30,
                            alignment: Alignment.center,
                            decoration: BoxDecoration(
                              color: Z.accent,
                              shape: BoxShape.circle,
                            ),
                            child: Text(
                              initial,
                              style: Z.t(13, weight: FontWeight.w700, color: Z.ink),
                            ),
                          ),
                          const SizedBox(width: 8),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Text(
                                  displayName,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: Z.t(13, weight: FontWeight.w600, height: 1.15),
                                ),
                                Text(
                                  'Personal',
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: Z.t(11, color: Z.textFaint, height: 1.15),
                                ),
                              ],
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
                const SizedBox(width: 6),
                const _ThemeSegmentedPill(),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _GroupHeader extends StatelessWidget {
  const _GroupHeader(this.title);
  final String title;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(10, 4, 8, 5),
      child: Text(
        title,
        style: Z.t(11.5, weight: FontWeight.w600, color: Z.textFaint),
      ),
    );
  }
}

class _NavItem extends StatefulWidget {
  const _NavItem({
    required this.icon,
    required this.label,
    required this.active,
    required this.onTap,
  });

  final String icon;
  final String label;
  final bool active;
  final VoidCallback onTap;

  @override
  State<_NavItem> createState() => _NavItemState();
}

class _NavItemState extends State<_NavItem> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final active = widget.active;
    return MouseRegion(
      onEnter: (_) => setState(() => _hover = true),
      onExit: (_) => setState(() => _hover = false),
      cursor: SystemMouseCursors.click,
      child: GestureDetector(
        onTap: () {
          Haptic.tap();
          widget.onTap();
        },
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 120),
          margin: const EdgeInsets.only(bottom: 2),
          padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 6.5),
          decoration: BoxDecoration(
            color: active
                ? Z.accentSoft
                : (_hover ? Z.bgHover.withValues(alpha: .65) : Colors.transparent),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            children: [
              ZIcon(
                widget.icon,
                size: 16.5,
                color: active ? Z.accent : Z.textDim,
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  widget.label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: Z.t(
                    13.5,
                    weight: active ? FontWeight.w600 : FontWeight.w500,
                    color: active ? Z.accent : Z.text,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _BotNavItem extends StatefulWidget {
  const _BotNavItem({
    required this.bot,
    required this.active,
    required this.onTap,
  });

  final Json bot;
  final bool active;
  final VoidCallback onTap;

  @override
  State<_BotNavItem> createState() => _BotNavItemState();
}

class _BotNavItemState extends State<_BotNavItem> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final b = widget.bot;
    final unread = b['unread'] == true;
    final active = widget.active;

    return MouseRegion(
      onEnter: (_) => setState(() => _hover = true),
      onExit: (_) => setState(() => _hover = false),
      cursor: SystemMouseCursors.click,
      child: GestureDetector(
        onTap: () {
          Haptic.tap();
          widget.onTap();
        },
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 120),
          margin: const EdgeInsets.only(bottom: 2),
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
          decoration: BoxDecoration(
            color: active
                ? (Z.isDark ? const Color(0xFF2C2C2E) : const Color(0xFFECEEF2))
                : (_hover ? Z.bgHover.withValues(alpha: .55) : Colors.transparent),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            children: [
              BotAvatar(
                id: '${b['id'] ?? ''}',
                color: '${b['color'] ?? '#2563eb'}',
                shape: b['shape'] as String?,
                size: 22,
                working: b['working'] == true,
              ),
              const SizedBox(width: 9),
              Expanded(
                child: Text(
                  '${b['name'] ?? 'Bot'}',
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: Z.t(
                    13.5,
                    weight: active ? FontWeight.w600 : FontWeight.w500,
                    color: Z.text,
                  ),
                ),
              ),
              if (unread)
                Container(
                  width: 7,
                  height: 7,
                  decoration: BoxDecoration(color: Z.accent, shape: BoxShape.circle),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class _ThemeSegmentedPill extends StatelessWidget {
  const _ThemeSegmentedPill();

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return ValueListenableBuilder<String>(
      valueListenable: Z.mode,
      builder: (context, mode, _) {
        final dark = Z.isDark;
        Widget btn(String id, String icon, String tip) {
          final sel = mode == id;
          return Tooltip(
            message: tip,
            waitDuration: const Duration(milliseconds: 350),
            child: GestureDetector(
              onTap: () {
                Haptic.tap();
                Z.setMode(id);
              },
              child: AnimatedContainer(
                duration: const Duration(milliseconds: 140),
                width: 24,
                height: 24,
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  color: sel ? Z.surface : Colors.transparent,
                  shape: BoxShape.circle,
                  boxShadow: sel
                      ? [
                          BoxShadow(
                            color: dark ? const Color(0x44000000) : const Color(0x1A000000),
                            blurRadius: 4,
                            offset: const Offset(0, 1),
                          ),
                        ]
                      : null,
                ),
                child: ZIcon(
                  icon,
                  size: 13,
                  color: sel ? Z.text : Z.textFaint,
                ),
              ),
            ),
          );
        }

        return Container(
          padding: const EdgeInsets.all(2.5),
          decoration: BoxDecoration(
            color: dark ? const Color(0xFF26262A) : const Color(0xFFF1F3F6),
            borderRadius: BorderRadius.circular(999),
            border: Border.all(color: Z.line),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              btn('light', ZIcons.sun, 'Light mode'),
              btn('dark', ZIcons.moon, 'Dark mode'),
              btn('device', ZIcons.screen, 'System theme'),
            ],
          ),
        );
      },
    );
  }
}
