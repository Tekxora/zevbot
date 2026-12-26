import 'dart:async';
import 'dart:math';

import 'package:image_picker/image_picker.dart';
import 'package:intl/intl.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../api.dart';
import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'bot_character.dart';
import 'common.dart' show ZSwitch;
import 'previews.dart' show PlayBadge;
import 'save.dart' show saveToPhone;
import 'video.dart';

/// The workspace beside the chats (ADR 0028, redesigned in ADR 0031): Content, Planner, Ads,
/// Websites and Routines; Stats and Projects open one level down. Drawn from the
/// same APIs as the web's workspace.js. Each page reloads when the server sends a `workspace` event.

const workspaceTabs = ['Chats', 'Content', 'Planner', 'Ads', 'Sites', 'Routines', 'Articles'];
const workspaceLabels = ['Chat', 'Content', 'Planner', 'Ads', 'Websites', 'Routines', 'Articles'];
const workspaceIcons = [
  '<path d="M5 5h14v10H9l-4 4z"/>',
  '<rect x="4" y="4" width="16" height="16" rx="3"/><path d="m10 9 5 3-5 3z"/>',
  '<rect x="4" y="5" width="16" height="15" rx="3"/><path d="M4 10h16M9 3v4M15 3v4"/>',
  '<path d="M4 10v4h3l7 4V6l-7 4z"/><path d="M17.5 9.5a4 4 0 0 1 0 5"/>',
  '<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5a13 13 0 0 1 0 17M12 3.5a13 13 0 0 0 0 17"/>',
  '<path d="M17 3l3 3-3 3"/><path d="M4 11V9a3 3 0 0 1 3-3h13M7 21l-3-3 3-3"/><path d="M20 13v2a3 3 0 0 1-3 3H4"/>',
  '<path d="M5 4.5h14a1.5 1.5 0 0 1 1.5 1.5v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5z"/><path d="M7.5 9h9M7.5 12.5h9M7.5 16h5"/>',
];

/// Pages a phone opens from More.
const moreTabs = {3, 5, 6};

// ---- colours shared with the web's workspace layer ----
class _C {
  static Color get panel => Z.card;
  static Color get raised => Z.cardHi;
  static Color get border => Z.line;
  static Color get border2 => Z.lineStrong;
  static Color get accent => Z.blue;
  static Color get ok => Z.ok;
  static Color get idle => Z.idle;
  static Color get warn => Z.warn;
  static Color get bad => Z.bad;
}

const _platform = {
  'youtube': ('YT', 'YouTube', Color(0xFF2A2A2B)),
  'instagram': ('IG', 'Instagram', Color(0xFF2A2A2B)),
  'facebook': ('f', 'Facebook', Color(0xFF2A2A2B)),
  'x': ('X', 'X', Color(0xFF2A2A2B)),
  'tiktok': ('TT', 'TikTok', Color(0xFF2A2A2B)),
  'linkedin': ('in', 'LinkedIn', Color(0xFF2A2A2B)),
};
Map<String, (String, Color)> get _postStatus => {
  'draft': ('Draft', Z.textDim),
  'approval': ('Needs approval', _C.warn),
  'scheduled': ('Scheduled', _C.idle),
  'publishing': ('Publishing', _C.warn),
  'published': ('Published', _C.ok),
  'failed': ('Failed', _C.bad),
};
const _stages = {
  'inbox': 'Inbox',
  'research': 'Research',
  'prototype': 'Prototype',
  'approval': 'Your approval',
  'building': 'Building',
  'review': 'Review',
  'live': 'Live',
  'resolved': 'Resolved',
};

String _num(dynamic v) {
  if (v == null) return '–';
  final n = (v as num).toDouble();
  if (n.abs() >= 1e6) return '${(n / 1e6).toStringAsFixed(n.abs() >= 1e7 ? 0 : 1)}M';
  if (n.abs() >= 1e4) return '${(n / 1e3).toStringAsFixed(n.abs() >= 1e5 ? 0 : 1)}K';
  return NumberFormat.decimalPattern().format(n.round());
}

String _money(dynamic v, String currency) {
  if (v == null) return '–';
  return NumberFormat.simpleCurrency(name: currency).format(v as num);
}

String _ago(dynamic at) {
  if (at == null) return '';
  final d = DateTime.now().difference(DateTime.fromMillisecondsSinceEpoch((at as num).toInt()));
  if (d.inMinutes < 1) return 'just now';
  if (d.inMinutes < 60) return '${d.inMinutes} min ago';
  if (d.inHours < 24) return '${d.inHours} h ago';
  return DateFormat('d MMM').format(DateTime.now().subtract(d));
}

DateTime _at(dynamic ms) => DateTime.fromMillisecondsSinceEpoch((ms as num).toInt());
String _time(dynamic ms) => DateFormat.jm().format(_at(ms));
String _dayLabel(DateTime d) {
  final now = DateTime.now();
  final today = DateTime(now.year, now.month, now.day);
  final diff = DateTime(d.year, d.month, d.day).difference(today).inDays;
  final date = DateFormat('EEEE, d MMMM').format(d);
  if (diff == 0) return 'Today · $date';
  if (diff == 1) return 'Tomorrow · $date';
  if (diff == -1) return 'Yesterday · $date';
  return date;
}

Color _hex(dynamic s, [Color? fallback]) => Z.parse('${s ?? ''}') ?? (fallback ?? _C.idle);

/// One workspace page by its tab index (1 to 6).
class WorkspaceScreen extends StatelessWidget {
  const WorkspaceScreen({super.key, required this.store, required this.tab, required this.onOpenBot, this.onAsk, this.onBack});
  final Store store;
  final int tab;

  /// Back to More (Ads, Routines and Articles on a phone).
  final VoidCallback? onBack;
  final void Function(String botId) onOpenBot;

  /// Opens ZevBot's chat with [text] in the composer (every page's "Ask ZevBot").
  final ValueChanged<String>? onAsk;

  void _ask(String text) => onAsk?.call(text);

  @override
  Widget build(BuildContext context) {
    final page = _page();
    return onBack == null ? page : PageBack(onBack: onBack!, child: page);
  }

  Widget _page() => switch (tab) {
    1 => ContentPage(key: const ValueKey('content'), store: store, onAsk: _ask),
    2 => PlannerPage(key: const ValueKey('planner'), store: store),
    3 => AdsPage(key: const ValueKey('ads'), store: store, onOpenBot: onOpenBot),
    4 => WebsitesPage(key: const ValueKey('websites'), store: store, onAsk: _ask),
    6 => ArticlesPage(key: const ValueKey('articles'), store: store),
    _ => RoutinesPage(key: const ValueKey('routines'), store: store, onAsk: _ask),
  };
}

/// The tab bar: a bottom bar on phones, a row of tabs on wide screens.
class WorkspaceTabs extends StatelessWidget {
  const WorkspaceTabs({
    super.key,
    required this.tab,
    required this.onTab,
    this.wide = false,
    this.onToggleTheme,
    this.unread = false,
  });
  final int tab;
  final ValueChanged<int> onTab;
  final bool wide;

  /// A green dot on Chats when a bot has something unread.
  final bool unread;
  final VoidCallback? onToggleTheme;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    if (wide) {
      return Container(
        height: 58,
        padding: const EdgeInsets.symmetric(horizontal: 20),
        decoration: BoxDecoration(
          color: Z.bgSidebar,
          border: Border(bottom: BorderSide(color: Z.line)),
        ),
        child: Row(
          children: [
            const BotCharacter(color: '#059669', shape: 'orb', size: 34),
            const SizedBox(width: 10),
            Text('ZevBot', style: Z.t(17, weight: FontWeight.w800)),
            const SizedBox(width: 24),
            Expanded(
              child: SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: Row(
                  children: [
                    for (final (i, label) in [for (var i = 0; i < workspaceTabs.length; i++) (i, workspaceLabels[i]), (9, 'More')])
                      GestureDetector(
                        behavior: HitTestBehavior.opaque,
                        onTap: () {
                          Haptic.tap();
                          onTab(i);
                        },
                        child: Container(
                          margin: const EdgeInsets.only(right: 6),
                          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
                          decoration: BoxDecoration(
                            color: i == tab ? Z.accentSoft : Colors.transparent,
                            borderRadius: BorderRadius.circular(999),
                          ),
                          alignment: Alignment.center,
                          child: Text(
                            label,
                            style: Z.t(
                              13.5,
                              color: i == tab ? Z.blue : Z.textDim,
                              weight: i == tab ? FontWeight.w700 : FontWeight.w500,
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ),
            ThemeButton(onTap: onToggleTheme),
          ],
        ),
      );
    }

    // Phones: the prototype's floating glass tab bar. Ads, Routines and Articles open
    // from More, so More stays lit while they show.
    final bottom = MediaQuery.of(context).padding.bottom;
    final lit = moreTabs.contains(tab) ? 9 : tab;
    Widget item(int idx, String label, String icon, {bool dot = false}) {
      final on = lit == idx;
      return Expanded(
        child: Semantics(
          button: true,
          selected: on,
          label: label,
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: () {
              Haptic.tap();
              onTab(idx);
            },
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 4),
              child: Column(
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  Stack(
                    clipBehavior: Clip.none,
                    children: [
                      ZIcon(icon, size: 23, color: on ? Z.blue : Z.text, stroke: 1.8),
                      if (dot) Positioned(right: -3, top: -2, child: Container(width: 8, height: 8, decoration: BoxDecoration(color: Z.accentFill, shape: BoxShape.circle, border: Border.all(color: Z.surface, width: 1.2)))),
                    ],
                  ),
                  const SizedBox(height: 2),
                  Text(label, maxLines: 1, style: Z.t(10.5, color: on ? Z.blue : Z.text, weight: FontWeight.w600)),
                ],
              ),
            ),
          ),
        ),
      );
    }

    return Padding(
      padding: EdgeInsets.fromLTRB(16, 0, 16, bottom + 10),
      child: Glass(
        height: 64,
        padding: const EdgeInsets.symmetric(horizontal: 4),
        child: _SlidingHighlight(
          at: const [0, 1, 2, 4, 9].indexOf(lit),
          count: 5,
          child: Row(
            children: [
              item(0, 'Chats', '<path d="M7.9 20A9 9 0 1 0 4 16.1L2 22z"/>', dot: unread),
              item(1, 'Content', workspaceIcons[1]),
              item(2, 'Planner', workspaceIcons[2]),
              item(4, 'Websites', workspaceIcons[4]),
              item(9, 'More', '<rect x="4" y="4" width="6.5" height="6.5" rx="1.6"/><rect x="13.5" y="4" width="6.5" height="6.5" rx="1.6"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="1.6"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1.6"/>'),
            ],
          ),
        ),
      ),
    );
  }
}

/// The tab bar's highlight: one pill that glides to the chosen tab and stretches a little on
/// the way. It keeps moving when the phone shortens other animations, as the owner wants.
class _SlidingHighlight extends StatefulWidget {
  const _SlidingHighlight({required this.at, required this.count, required this.child});
  final int at, count;
  final Widget child;
  @override
  State<_SlidingHighlight> createState() => _SlidingHighlightState();
}

class _SlidingHighlightState extends State<_SlidingHighlight> with SingleTickerProviderStateMixin {
  late final _c = AnimationController(vsync: this, duration: const Duration(milliseconds: 280), animationBehavior: AnimationBehavior.preserve, value: 1);
  late double _from = widget.at.toDouble();

  double get _now => _from + (widget.at - _from) * Curves.easeOutCubic.transform(_c.value);

  @override
  void didUpdateWidget(_SlidingHighlight old) {
    super.didUpdateWidget(old);
    if (old.at == widget.at) return;
    _from = _from + (old.at - _from) * Curves.easeOutCubic.transform(_c.value);
    _c.forward(from: 0);
  }

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final color = Z.isDark ? const Color(0x24FFFFFF) : const Color(0x14000000);
    return CustomPaint(painter: _HighlightPainter(_c, () => (_now, widget.at - _from), widget.count, color), child: widget.child);
  }
}

class _HighlightPainter extends CustomPainter {
  _HighlightPainter(this.t, this.place, this.count, this.color) : super(repaint: t);
  final Animation<double> t;
  final (double, double) Function() place;
  final int count;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final (at, way) = place();
    final w = size.width / count;
    // Longest halfway, round again when it lands.
    final stretch = 4 * t.value * (1 - t.value) * way.abs().clamp(0, 2) * w * .12;
    final r = RRect.fromLTRBR(at * w + 1 - stretch, 4, (at + 1) * w - 1 + stretch, size.height - 4, const Radius.circular(999));
    canvas.drawRRect(r, Paint()..color = color);
  }

  @override
  bool shouldRepaint(_HighlightPainter old) => old.color != color || old.count != count;
}

/// Lets a page show a back button (Websites and Routines, opened from More).
class PageBack extends InheritedWidget {
  const PageBack({super.key, required this.onBack, required super.child});
  final VoidCallback onBack;
  static VoidCallback? of(BuildContext context) => context.dependOnInheritedWidgetOfExactType<PageBack>()?.onBack;
  @override
  bool updateShouldNotify(PageBack old) => old.onBack != onBack;
}

// ======================================================================
// Shared pieces
// ======================================================================

final Map<Type, Json> _keptPages = {};

/// Signing out leaves nothing of the pages behind.
void forgetPages() => _keptPages.clear();

/// Loads a page's data, and again on every `workspace` event and pull-to-refresh.
mixin _Loads<T extends StatefulWidget> on State<T> {
  Store get store;
  Json? data;
  String error = '';
  Timer? _debounce;
  Timer? _periodic;
  Future<Json> fetch();

  // What each page showed last, so opening it again paints at once and refreshes behind.
  bool _asOpened = true; // no filter was changed yet, so this data fits a fresh page

  @override
  void initState() {
    super.initState();
    data = _keptPages[runtimeType];
    store.workspaceTick.addListener(_tick);
    _periodic = Timer.periodic(const Duration(minutes: 5), (_) {
      if (mounted && store.foreground) _read();
    });
    _read();
  }

  @override
  void dispose() {
    store.workspaceTick.removeListener(_tick);
    _debounce?.cancel();
    _periodic?.cancel();
    super.dispose();
  }

  void _tick() {
    _debounce?.cancel();
    _debounce = Timer(const Duration(milliseconds: 300), _read);
  }

  Future<void> reload() {
    _asOpened = false;
    return _read();
  }

  Future<void> _read() async {
    try {
      final asOpened = _asOpened;
      final d = await fetch();
      if (asOpened) _keptPages[runtimeType] = d;
      if (!mounted) return;
      setState(() {
        data = d;
        error = '';
      });
    } catch (e) {
      if (mounted) setState(() => error = '$e');
    }
  }

  /// Runs a change, shows what failed, then reloads.
  Future<bool> act(Future<void> Function() run, {String? done}) async {
    try {
      await run();
      if (done != null && mounted) _toast(context, done);
      await _read();
      return true;
    } catch (e) {
      if (mounted) _toast(context, '$e');
      return false;
    }
  }
}

void _toast(BuildContext context, String text) {
  final messenger = ScaffoldMessenger.maybeOf(context);
  if (messenger == null) return;
  messenger.hideCurrentSnackBar();
  messenger.showSnackBar(
    SnackBar(
      content: Text(text, style: Z.t(14.5)),
      behavior: SnackBarBehavior.floating,
      backgroundColor: _C.raised,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10), side: BorderSide(color: _C.border2)),
    ),
  );
}

/// The page frame: a title with its buttons, then the content in a refreshable list.
class _Page extends StatefulWidget {
  const _Page({required this.title, this.actions = const [], this.filters = const [], required this.children, required this.onRefresh, this.error = '', this.loading = false});
  final String title;
  final List<Widget> actions, filters;
  final List<Widget> children;
  final Future<void> Function() onRefresh;
  final String error;
  final bool loading;

  @override
  State<_Page> createState() => _PageState();
}

/// Marks a filter widget that stays on the page (month arrows, project cards) instead of moving
/// into the header's filter menu.
class _OnPage extends StatelessWidget {
  const _OnPage(this.child);
  final Widget child;
  @override
  Widget build(BuildContext context) => child;
}

class _PageState extends State<_Page> {
  final _link = LayerLink();
  final _menu = OverlayPortalController();
  String _which = ''; // 'actions' or 'filters'

  void _toggle(String which) => setState(() {
        if (_menu.isShowing && _which == which) {
          _menu.hide();
        } else {
          _which = which;
          _menu.show();
        }
      });

  void _close() => setState(_menu.hide);

  Widget _panel(BuildContext context, List<Widget> menuFilters, List<Widget> menuActions) {
    final w = MediaQuery.sizeOf(context).width;
    final body = _which == 'actions'
        ? Wrap(spacing: 8, runSpacing: 8, crossAxisAlignment: WrapCrossAlignment.center, children: menuActions)
        : Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.start, children: menuFilters);
    return Stack(children: [
      Positioned.fill(child: GestureDetector(behavior: HitTestBehavior.translucent, onTap: _close)),
      CompositedTransformFollower(
        link: _link,
        targetAnchor: Alignment.bottomRight,
        followerAnchor: Alignment.topRight,
        offset: const Offset(0, 8),
        child: Align(
          alignment: Alignment.topRight,
          child: Material(
            type: MaterialType.transparency,
            child: Container(
              width: (w - 32).clamp(0, 380).toDouble(),
              constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * .6),
              padding: const EdgeInsets.all(14),
              decoration: BoxDecoration(
                color: Z.surface,
                borderRadius: BorderRadius.circular(20),
                border: Border.all(color: _C.border),
                boxShadow: [BoxShadow(color: Colors.black.withValues(alpha: Z.isDark ? .5 : .14), blurRadius: 30, offset: const Offset(0, 10))],
              ),
              child: SingleChildScrollView(child: body),
            ),
          ),
        ),
      ),
    ]);
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final title = widget.title;
    final actions = widget.actions;
    final error = widget.error;
    final loading = widget.loading;
    final children = widget.children;
    final onRefresh = widget.onRefresh;
    final top = MediaQuery.of(context).padding.top;
    final wide = MediaQuery.of(context).size.width >= 900;
    final back = PageBack.of(context);
    final headTop = wide ? 14.0 : top;
    final onPage = widget.filters.whereType<_OnPage>().toList();
    final menuFilters = widget.filters.where((f) => f is! _OnPage).toList();
    final hasFilters = menuFilters.any((f) => f is! SizedBox);
    // A computer shows up to three buttons in the row; the rest go in the + menu.
    final buttons = actions.where((a) => a is! SizedBox).toList();
    final inline = wide ? buttons.take(buttons.length > 3 ? 2 : 3).toList() : const <Widget>[];
    final menuActions = buttons.skip(inline.length).toList();
    return ColoredBox(
      color: Z.bgMain,
      child: OverlayPortal(
        controller: _menu,
        overlayChildBuilder: (context) => _panel(context, menuFilters, menuActions),
        child: Stack(
          children: [
        RefreshIndicator(
          edgeOffset: headTop + 44,
          onRefresh: () {
            Haptic.light();
            return onRefresh();
          },
          color: Z.text,
          backgroundColor: _C.raised,
          child: Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 1180),
              child: ListView(
                physics: const AlwaysScrollableScrollPhysics(),
                padding: EdgeInsets.fromLTRB(wide ? 28 : 16, headTop + 44 + 16, wide ? 28 : 16, 32 + MediaQuery.of(context).padding.bottom),
                children: [
                  ...onPage,
                  if (error.isNotEmpty) _Banner(tone: _C.bad, text: error),
                  if (loading && error.isEmpty)
                    Padding(
                      padding: EdgeInsets.only(top: 60),
                      child: Center(child: SizedBox(width: 24, height: 24, child: CircularProgressIndicator(strokeWidth: 2.2, color: Z.textDim))),
                    ),
                  ...children,
                ],
              ),
            ),
          ),
        ),
            // The header stays put and the page scrolls under it, clear as on iOS.
            Positioned(left: 0, right: 0, top: 0, child: ClearEdge(height: headTop + 44 + 16, hold: .8)),
            Positioned(
              left: 0,
              right: 0,
              top: headTop,
              child: Center(
                child: ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 1180),
                  child: Padding(
                    padding: EdgeInsets.symmetric(horizontal: wide ? 28 : 16),
                    // One app header row with no background: (back) page name on the left, buttons on
                    // the right. Filters and extra actions open as a menu from that same row.
                    child: CompositedTransformTarget(
                    link: _link,
                    child: AppHeader(
                      title: title,
                      onBack: back,
                      trailing: [
                        ...inline.expand((a) => [const SizedBox(width: 8), a]),
                        if (hasFilters) ...[
                          const SizedBox(width: 8),
                          GlassIconButton(
                            icon: _menu.isShowing && _which == 'filters' ? ZIcons.close : ZIcons.filters,
                            label: 'Filters',
                            size: 40,
                            iconSize: 20,
                            onTap: () => _toggle('filters'),
                          ),
                        ],
                        if (menuActions.isNotEmpty) ...[
                          const SizedBox(width: 8),
                          GlassIconButton(
                            icon: _menu.isShowing && _which == 'actions' ? ZIcons.close : (wide ? ZIcons.more : ZIcons.plus),
                            label: 'Actions',
                            size: 40,
                            iconSize: 20,
                            onTap: () => _toggle('actions'),
                          ),
                        ],
                      ],
                    ),
                  ),
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _Btn extends StatelessWidget {
  const _Btn(this.label, {required this.onTap, this.primary = false, this.danger = false, this.icon, this.compact = false});
  final String label;
  final VoidCallback? onTap;
  final bool primary, danger, compact;
  final String? icon;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final fg = primary ? Z.ink : (danger ? _C.bad : Z.text);
    return Opacity(
      opacity: onTap == null ? .5 : 1,
      child: GestureDetector(
        onTap: onTap,
        child: Container(
          height: compact ? 38 : 44,
          padding: EdgeInsets.symmetric(horizontal: compact ? 10 : 14),
          decoration: BoxDecoration(
            color: primary ? _C.accent : _C.raised,
            borderRadius: BorderRadius.circular(99),
            border: Border.all(color: primary ? _C.accent : (danger ? _C.bad.withValues(alpha: .5) : _C.border2)),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (icon != null) ...[ZIcon(icon!, size: 16, color: fg), const SizedBox(width: 6)],
              Text(label, style: Z.t(compact ? 13 : 14, color: fg, weight: FontWeight.w500)),
            ],
          ),
        ),
      ),
    );
  }
}

class _Card extends StatelessWidget {
  const _Card({required this.child, this.padding = const EdgeInsets.all(16), this.border, this.onTap, this.margin = const EdgeInsets.only(bottom: 12)});
  final Widget child;
  final EdgeInsets padding, margin;
  final Color? border;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) => Padding(
    padding: margin,
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: onTap,
      child: Container(
        padding: padding,
        decoration: BoxDecoration(color: _C.panel, borderRadius: BorderRadius.circular(17), border: Border.all(color: border ?? _C.border)),
        child: child,
      ),
    ),
  );
}

class _Heading extends StatelessWidget {
  const _Heading(this.text, {this.side, this.action});
  final String text;
  final String? side;
  final Widget? action;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 10),
    child: Row(
      children: [
        Expanded(child: Text(text, style: Z.t(15, weight: FontWeight.w600))),
        if (side != null) Text(side!, style: Z.t(12.5, color: Z.textFaint)),
        ?action,
      ],
    ),
  );
}

class _Banner extends StatelessWidget {
  const _Banner({required this.tone, required this.text, this.action, this.onAction});
  final Color tone;
  final String text;
  final String? action;
  final VoidCallback? onAction;

  @override
  Widget build(BuildContext context) => Container(
    margin: const EdgeInsets.only(bottom: 12),
    padding: const EdgeInsets.fromLTRB(14, 10, 10, 10),
    decoration: BoxDecoration(
      color: tone.withValues(alpha: .10),
      borderRadius: BorderRadius.circular(10),
      border: Border.all(color: tone.withValues(alpha: .45)),
    ),
    child: Row(
      children: [
        Expanded(child: Text(text, style: Z.t(14, color: Z.mix(tone, Z.text, .55), height: 1.4))),
        if (action != null) ...[const SizedBox(width: 10), _Btn(action!, onTap: onAction, compact: true)],
      ],
    ),
  );
}

class _Pill extends StatelessWidget {
  const _Pill(this.text, this.color);
  final String text;
  final Color color;
  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
    decoration: BoxDecoration(color: color.withValues(alpha: .16), borderRadius: BorderRadius.circular(6)),
    child: Text(text, style: Z.t(12, color: Z.mix(color, Z.text, .8), weight: FontWeight.w600)),
  );
}

class _Platform extends StatelessWidget {
  const _Platform(this.platform, {this.size = 20});
  final String platform;
  final double size;
  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final p = _platform[platform];
    return Container(
      width: size,
      height: size,
      alignment: Alignment.center,
      decoration: BoxDecoration(color: p?.$3 ?? _C.raised, borderRadius: BorderRadius.circular(5), border: platform == 'x' ? Border.all(color: _C.border2) : null),
      child: Text(p?.$1 ?? '?', style: Z.t(size * .5, color: p == null ? Z.textDim : const Color(0xE6FFFFFF), weight: FontWeight.w700, spacing: 0)),
    );
  }
}

/// A row of choices that scrolls sideways when it does not fit.
class _Chips extends StatelessWidget {
  const _Chips({required this.items, required this.selected, required this.onPick});
  final List<(String?, String, Color?)> items; // (value, label, dot)
  final String? selected;
  final ValueChanged<String?> onPick;
  @override
  Widget build(BuildContext context) => SizedBox(
    height: 34,
    child: ListView(
      scrollDirection: Axis.horizontal,
      children: [
        for (final (value, label, dot) in items)
          Padding(
            padding: const EdgeInsets.only(right: 6),
            child: GestureDetector(
              onTap: () => onPick(value),
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 12),
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  color: value == selected ? _C.raised : Colors.transparent,
                  borderRadius: BorderRadius.circular(17),
                  border: Border.all(color: value == selected ? _C.border2 : _C.border),
                ),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    if (dot != null) ...[Container(width: 8, height: 8, decoration: BoxDecoration(color: dot, shape: BoxShape.circle)), const SizedBox(width: 7)],
                    Text(label, style: Z.t(13.5, color: value == selected ? Z.text : Z.textDim, weight: FontWeight.w500)),
                  ],
                ),
              ),
            ),
          ),
      ],
    ),
  );
}

class _Seg extends StatelessWidget {
  const _Seg({required this.items, required this.selected, required this.onPick, this.roomy = false});

  /// Finger-sized, for a page's main tabs.
  final bool roomy;
  final List<(String, String)> items;
  final String selected;
  final ValueChanged<String> onPick;
  @override
  Widget build(BuildContext context) => Align(
    alignment: Alignment.centerLeft,
    widthFactor: 1,
    child: Container(
    padding: const EdgeInsets.all(3),
    decoration: BoxDecoration(color: _C.panel, borderRadius: BorderRadius.circular(roomy ? 14 : 8), border: Border.all(color: _C.border)),
    child: Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        for (final (value, label) in items)
          GestureDetector(
            onTap: () => onPick(value),
            child: Container(
              padding: roomy ? const EdgeInsets.symmetric(horizontal: 15, vertical: 10) : const EdgeInsets.symmetric(horizontal: 11, vertical: 5),
              decoration: BoxDecoration(color: value == selected ? _C.raised : Colors.transparent, borderRadius: BorderRadius.circular(roomy ? 11 : 6)),
              child: Text(label, style: Z.t(roomy ? 14 : 13, color: value == selected ? Z.text : Z.textDim, weight: FontWeight.w500)),
            ),
          ),
      ],
    ),
    ),
  );
}

class _Kpi extends StatelessWidget {
  const _Kpi(this.label, this.value, this.note, {this.noteColor});
  final String label, value, note;
  final Color? noteColor;
  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.all(14),
    decoration: BoxDecoration(color: _C.panel, borderRadius: BorderRadius.circular(Z.rLg), border: Border.all(color: _C.border), boxShadow: Z.shadowCard),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label, style: Z.t(13, color: Z.textDim)),
        const SizedBox(height: 6),
        FittedBox(fit: BoxFit.scaleDown, alignment: Alignment.centerLeft, child: Text(value, style: Z.t(22, weight: FontWeight.w600))),
        const SizedBox(height: 4),
        Text(note, style: Z.t(12.5, color: noteColor ?? Z.textFaint), maxLines: 1, overflow: TextOverflow.ellipsis),
      ],
    ),
  );
}

/// Two KPIs to a row on phones, four on wide screens.
Widget _kpis(BuildContext context, List<Widget> items) {
  final perRow = MediaQuery.of(context).size.width >= 900 ? 4 : 2;
  final rows = <Widget>[];
  for (var i = 0; i < items.length; i += perRow) {
    rows.add(
      Padding(
        padding: const EdgeInsets.only(bottom: 10),
        child: Row(
          children: [
            for (var j = 0; j < perRow; j++) ...[
              if (j > 0) const SizedBox(width: 10),
              Expanded(child: i + j < items.length ? items[i + j] : const SizedBox.shrink()),
            ],
          ],
        ),
      ),
    );
  }
  return Column(children: rows);
}

String _delta(num? now, num? before) {
  if (now == null || before == null || before == 0) return '';
  final p = (now / before - 1) * 100;
  return '${p >= 0 ? '+' : ''}${p.toStringAsFixed(0)}% vs before';
}

Color _deltaColor(num? now, num? before) => now == null || before == null || before == 0 || now == before ? Z.textFaint : (now > before ? _C.ok : _C.bad);

/// Bars for a series of numbers, newest on the right (a [_TouchChart] in bar form).
class _Bars extends StatelessWidget {
  const _Bars(this.values, {this.left = '', this.labels, this.name = '', this.format, this.extra = const {}, this.line = false});
  final List<double> values;
  final String left;
  final List<String>? labels;
  final String name;
  final String Function(double)? format;
  final Map<String, List<String>> extra;
  final bool line;
  @override
  Widget build(BuildContext context) => _TouchChart(
    values: values,
    labels: labels ?? [for (var i = 0; i < values.length; i++) i == values.length - 1 ? 'Today' : (i == 0 && left.isNotEmpty ? left : '')],
    name: name,
    format: format,
    extra: extra,
    bars: !line,
    foot: (left, 'Today'),
  );
}

/// A day label for charts: "Mon, 14 Dec" from "2026-12-14" (or the text as it came).
String _chartDay(Object? day) {
  final d = DateTime.tryParse('${day ?? ''}');
  return d == null ? '${day ?? ''}' : DateFormat('EEE, d MMM').format(d);
}

/// A chart you can read with a finger: press (or drag) across it and a line follows the
/// finger, the point under it lights up and a label shows that day's real numbers.
/// Draws itself in from the left the first time it shows.
class _TouchChart extends StatefulWidget {
  const _TouchChart({
    required this.values,
    required this.labels,
    this.name = '',
    this.format,
    this.extra = const {},
    this.bars = false,
    this.height = 150,
    this.foot,
  });
  final List<double> values;
  /// One per value: what the tooltip names that point by (usually its day).
  final List<String> labels;
  final String name;
  final String Function(double)? format;
  /// More numbers for the same points, shown in the tooltip only (impressions, CTR...).
  final Map<String, List<String>> extra;
  final bool bars;
  final double height;
  /// Text under the chart's two ends; defaults to the first and last labels.
  final (String, String)? foot;
  @override
  State<_TouchChart> createState() => _TouchChartState();
}

class _TouchChartState extends State<_TouchChart> with SingleTickerProviderStateMixin {
  late final AnimationController _in = AnimationController(vsync: this, duration: const Duration(milliseconds: 700))..forward();
  int? _at;

  @override
  void dispose() {
    _in.dispose();
    super.dispose();
  }

  String _fmt(double v) => widget.format?.call(v) ?? _plainNum(v % 1 == 0 ? v.toInt() : double.parse(v.toStringAsFixed(2)));

  void _pick(Offset p, double width) {
    final n = widget.values.length;
    if (n == 0) return;
    final i = widget.bars ? (p.dx / width * n).floor().clamp(0, n - 1) : (n == 1 ? 0 : (p.dx / width * (n - 1)).round().clamp(0, n - 1));
    if (i != _at) {
      Haptic.tap();
      setState(() => _at = i);
    }
  }

  void _clear([Object? _]) {
    if (_at != null) setState(() => _at = null);
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final values = widget.values;
    final n = values.length;
    final top = n == 0 ? 1.0 : max(values.reduce(max), 1e-9);
    final foot = widget.foot ?? (n == 0 ? '' : widget.labels.first, n == 0 ? '' : widget.labels.last);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SizedBox(
          height: widget.height,
          child: LayoutBuilder(
            builder: (context, c) {
              final w = c.maxWidth;
              final at = _at;
              double xOf(int i) => widget.bars ? (i + .5) * w / max(n, 1) : (n < 2 ? w / 2 : w * i / (n - 1));
              return GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTapDown: (d) => _pick(d.localPosition, w),
                onTapUp: (_) => Future.delayed(const Duration(milliseconds: 1600), () {
                  if (mounted) _clear();
                }),
                onHorizontalDragStart: (d) => _pick(d.localPosition, w),
                onHorizontalDragUpdate: (d) => _pick(d.localPosition, w),
                onHorizontalDragEnd: _clear,
                onLongPressStart: (d) => _pick(d.localPosition, w),
                onLongPressMoveUpdate: (d) => _pick(d.localPosition, w),
                onLongPressEnd: _clear,
                child: Stack(
                  clipBehavior: Clip.none,
                  children: [
                    Positioned.fill(
                      child: AnimatedBuilder(
                        animation: _in,
                        builder: (_, _) => CustomPaint(
                          painter: _TouchChartPainter(
                            values: values,
                            top: top,
                            bars: widget.bars,
                            at: at,
                            progress: Curves.easeOutCubic.transform(_in.value),
                            accent: _C.accent,
                            line: Z.line,
                            surface: Z.surface,
                            faint: Z.textFaint,
                          ),
                        ),
                      ),
                    ),
                    Positioned(left: 0, top: 0, child: IgnorePointer(child: Text(_fmt(top), style: Z.t(10.5, color: Z.textFaint)))),
                    if (at != null && at < n)
                      Positioned(
                        top: 0,
                        // Beside the finger, never on the point it reads.
                        left: (xOf(at) > w / 2 ? xOf(at) - 14 - 160 : xOf(at) + 14).clamp(0.0, max(0.0, w - 160)),
                        width: 160,
                        child: IgnorePointer(
                          child: Align(
                            alignment: xOf(at) > w / 2 ? Alignment.topRight : Alignment.topLeft,
                            child: Container(
                              padding: const EdgeInsets.fromLTRB(10, 7, 10, 7),
                              decoration: BoxDecoration(
                                color: Z.isDark ? const Color(0xFF262626) : Colors.white,
                                borderRadius: BorderRadius.circular(10),
                                border: Border.all(color: Z.line),
                                boxShadow: [BoxShadow(color: Colors.black.withValues(alpha: Z.isDark ? .4 : .1), blurRadius: 14, offset: const Offset(0, 4))],
                              ),
                              child: Column(
                                mainAxisSize: MainAxisSize.min,
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  if (at < widget.labels.length && widget.labels[at].isNotEmpty) Text(widget.labels[at], style: Z.t(11, color: Z.textFaint)),
                                  Text.rich(
                                    TextSpan(children: [
                                      TextSpan(text: _fmt(values[at]), style: Z.t(14, weight: FontWeight.w600)),
                                      if (widget.name.isNotEmpty) TextSpan(text: '  ${widget.name}', style: Z.t(11.5, color: Z.textDim)),
                                    ]),
                                  ),
                                  for (final e in widget.extra.entries)
                                    if (at < e.value.length) Text('${e.key}: ${e.value[at]}', style: Z.t(11.5, color: Z.textDim)),
                                ],
                              ),
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
              );
            },
          ),
        ),
        const SizedBox(height: 6),
        Row(children: [Text(foot.$1, style: Z.t(11.5, color: Z.textFaint)), const Spacer(), Text(foot.$2, style: Z.t(11.5, color: Z.textFaint))]),
      ],
    );
  }
}

class _TouchChartPainter extends CustomPainter {
  _TouchChartPainter({
    required this.values,
    required this.top,
    required this.bars,
    required this.at,
    required this.progress,
    required this.accent,
    required this.line,
    required this.surface,
    required this.faint,
  });
  final List<double> values;
  final double top, progress;
  final bool bars;
  final int? at;
  final Color accent, line, surface, faint;

  @override
  void paint(Canvas canvas, Size size) {
    final grid = Paint()
      ..color = line
      ..strokeWidth = 1;
    // Room at the top for the max label and the tooltip's point.
    const pad = 18.0;
    final h = size.height - pad - 1;
    for (final f in [0.0, .5, 1.0]) {
      final y = pad + h * f;
      canvas.drawLine(Offset(0, y), Offset(size.width, y), grid);
    }
    final n = values.length;
    if (n == 0) return;
    double yOf(double v) => pad + h - h * (v / top).clamp(0.0, 1.0) * progress;
    if (bars) {
      final slot = size.width / n;
      final barW = (slot * .62).clamp(1.5, 26.0);
      for (var i = 0; i < n; i++) {
        final x = i * slot + (slot - barW) / 2;
        final y = yOf(values[i]);
        final on = at == null ? i == n - 1 : i == at;
        canvas.drawRRect(
          RRect.fromRectAndCorners(Rect.fromLTRB(x, min(y, pad + h - 2), x + barW, pad + h), topLeft: const Radius.circular(4), topRight: const Radius.circular(4)),
          Paint()..color = on ? accent : accent.withValues(alpha: at == null ? .45 : .28),
        );
      }
      return;
    }
    final pts = [for (var i = 0; i < n; i++) Offset(n < 2 ? size.width / 2 : size.width * i / (n - 1), yOf(values[i]))];
    final path = Path()..moveTo(pts.first.dx, pts.first.dy);
    // Smooth curve through the points that never swings past its neighbours.
    for (var i = 1; i < n; i++) {
      final a = pts[i - 1], b = pts[i];
      final mx = (a.dx + b.dx) / 2;
      path.cubicTo(mx, a.dy, mx, b.dy, b.dx, b.dy);
    }
    canvas.save();
    canvas.clipRect(Rect.fromLTWH(0, 0, size.width * progress + 2, size.height));
    final fill = Path.from(path)
      ..lineTo(pts.last.dx, pad + h)
      ..lineTo(pts.first.dx, pad + h)
      ..close();
    canvas.drawPath(
      fill,
      Paint()
        ..shader = LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [accent.withValues(alpha: .26), accent.withValues(alpha: 0)],
        ).createShader(Rect.fromLTWH(0, pad, size.width, h)),
    );
    canvas.drawPath(
      path,
      Paint()
        ..color = accent
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.2
        ..strokeCap = StrokeCap.round
        ..strokeJoin = StrokeJoin.round,
    );
    canvas.restore();
    final i = at;
    if (i != null && i < n) {
      final p = pts[i];
      final dash = Paint()
        ..color = faint.withValues(alpha: .7)
        ..strokeWidth = 1;
      for (var y = pad; y < pad + h; y += 6) {
        canvas.drawLine(Offset(p.dx, y), Offset(p.dx, min(y + 3, pad + h)), dash);
      }
      canvas.drawCircle(p, 7, Paint()..color = accent.withValues(alpha: .18));
      canvas.drawCircle(p, 4.5, Paint()..color = surface);
      canvas.drawCircle(p, 3.2, Paint()..color = accent);
    }
  }

  @override
  bool shouldRepaint(_TouchChartPainter old) =>
      old.values != values || old.at != at || old.progress != progress || old.accent != accent || old.line != line || old.bars != bars;
}

/// A small trend line.
class _Spark extends StatelessWidget {
  const _Spark(this.values);
  final List<double> values;
  @override
  Widget build(BuildContext context) => SizedBox(width: 72, height: 24, child: CustomPaint(painter: _SparkPainter(values)));
}

class _SparkPainter extends CustomPainter {
  _SparkPainter(this.values);
  final List<double> values;
  @override
  void paint(Canvas canvas, Size size) {
    if (values.length < 2) return;
    final lo = values.reduce(min), hi = values.reduce(max);
    final span = hi - lo == 0 ? 1 : hi - lo;
    final path = Path();
    for (var i = 0; i < values.length; i++) {
      final x = size.width * i / (values.length - 1);
      final y = size.height - (values[i] - lo) / span * size.height;
      i == 0 ? path.moveTo(x, y) : path.lineTo(x, y);
    }
    canvas.drawPath(path, Paint()
      ..color = _C.accent
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.6
      ..strokeJoin = StrokeJoin.round);
  }

  @override
  bool shouldRepaint(_SparkPainter old) => old.values != values;
}

/// A bottom sheet with a title, a scrolling body and buttons at the foot.
Future<T?> _sheet<T>(BuildContext context, {required String title, required Widget Function(BuildContext, StateSetter) body, List<Widget> Function(BuildContext, StateSetter)? actions}) {
  return showModalBottomSheet<T>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    backgroundColor: _C.panel,
    shape: const RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(16))),
    builder: (context) => StatefulBuilder(
      builder: (context, setState) {
        final mq = MediaQuery.of(context);
        final foot = actions?.call(context, setState) ?? const <Widget>[];
        return Padding(
          padding: EdgeInsets.only(bottom: mq.viewInsets.bottom),
          child: ConstrainedBox(
            constraints: BoxConstraints(maxHeight: mq.size.height * .9),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(18, 16, 8, 8),
                  child: Row(
                    children: [
                      Expanded(child: Text(title, style: Z.t(18, weight: FontWeight.w600))),
                      IconButton(onPressed: () => Navigator.of(context).pop(), icon: ZIcon(ZIcons.close, size: 20, color: Z.textDim), tooltip: 'Close'),
                    ],
                  ),
                ),
                Flexible(
                  child: SingleChildScrollView(
                    padding: const EdgeInsets.fromLTRB(18, 0, 18, 12),
                    child: body(context, setState),
                  ),
                ),
                if (foot.isNotEmpty)
                  Container(
                    padding: EdgeInsets.fromLTRB(18, 10, 18, 10 + mq.padding.bottom),
                    decoration: BoxDecoration(border: Border(top: BorderSide(color: _C.border))),
                    child: Wrap(alignment: WrapAlignment.end, spacing: 8, runSpacing: 8, children: foot),
                  ),
              ],
            ),
          ),
        );
      },
    ),
  );
}

/// Runs a sheet's save: closes the sheet when it worked, and keeps it open with the reason when
/// it did not, so nothing typed is lost.
Future<void> _saveSheet(BuildContext context, Future<void> Function() work, VoidCallback done) async {
  try {
    await work();
  } catch (e) {
    if (context.mounted) _toast(context, '$e');
    return;
  }
  if (context.mounted) Navigator.pop(context);
  done();
}

Future<bool> _confirm(BuildContext context, String text, {String yes = 'Delete'}) async {
  final ok = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      backgroundColor: _C.panel,
      content: Text(text, style: Z.t(15, height: 1.45)),
      actions: [
        TextButton(onPressed: () => Navigator.of(context).pop(false), child: Text('Cancel', style: Z.t(14, color: Z.textDim))),
        TextButton(onPressed: () => Navigator.of(context).pop(true), child: Text(yes, style: Z.t(14, color: yes == 'Delete' ? _C.bad : _C.accent, weight: FontWeight.w600))),
      ],
    ),
  );
  return ok == true;
}

class _Field extends StatelessWidget {
  const _Field(this.label, this.controller, {this.hint, this.lines = 1});
  final String label;
  final TextEditingController controller;
  final String? hint;
  final int lines;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 14),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(label, style: Z.t(13, color: Z.textDim, weight: FontWeight.w500)),
        const SizedBox(height: 6),
        TextField(
          controller: controller,
          minLines: lines,
          maxLines: lines == 1 ? 1 : lines + 4,
          style: Z.t(15),
          cursorColor: Z.text,
          decoration: _input(hint),
        ),
      ],
    ),
  );
}

InputDecoration _input(String? hint) => InputDecoration(
  isDense: true,
  hintText: hint,
  hintStyle: Z.t(15, color: Z.textFaint),
  filled: true,
  fillColor: Z.cardHi,
  contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 11),
  enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(8), borderSide: BorderSide(color: _C.border2)),
  focusedBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(8), borderSide: BorderSide(color: _C.accent)),
);

class _Select<T> extends StatelessWidget {
  const _Select(this.label, {required this.value, required this.items, required this.onChanged});
  final String label;
  final T value;
  final List<(T, String)> items;
  final ValueChanged<T> onChanged;

  String get _currentLabel {
    for (final (v, l) in items) {
      if (v == value) return l;
    }
    return items.isNotEmpty ? items.first.$2 : '';
  }

  Future<void> _openPicker(BuildContext context) async {
    await showModalBottomSheet<void>(
      context: context,
      backgroundColor: Z.surface,
      shape: RoundedRectangleBorder(
        borderRadius: const BorderRadius.vertical(top: Radius.circular(16)),
        side: BorderSide(color: Z.line),
      ),
      builder: (ctx) => SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 14, 16, 16),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(label, style: Z.t(15, weight: FontWeight.w600)),
              const SizedBox(height: 10),
              Flexible(
                child: ListView(
                  shrinkWrap: true,
                  children: [
                    for (final (v, l) in items)
                      GestureDetector(
                        onTap: () {
                          Navigator.pop(ctx);
                          onChanged(v);
                        },
                        child: Container(
                          margin: const EdgeInsets.only(bottom: 4),
                          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 11),
                          decoration: BoxDecoration(
                            color: v == value ? Z.accentSoft : Colors.transparent,
                            borderRadius: BorderRadius.circular(10),
                          ),
                          child: Row(
                            children: [
                              Expanded(
                                child: Text(
                                  l,
                                  style: Z.t(14, color: v == value ? Z.accent : Z.text, weight: v == value ? FontWeight.w600 : FontWeight.w500),
                                ),
                              ),
                              if (v == value) Icon(Icons.check_rounded, size: 18, color: Z.accent),
                            ],
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 14),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(label, style: Z.t(13, color: Z.textDim, weight: FontWeight.w500)),
        const SizedBox(height: 6),
        GestureDetector(
          onTap: () => _openPicker(context),
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 11),
            decoration: BoxDecoration(
              color: Z.surface,
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: Z.line),
            ),
            child: Row(
              children: [
                Expanded(child: Text(_currentLabel, style: Z.t(14), overflow: TextOverflow.ellipsis)),
                Icon(Icons.keyboard_arrow_down_rounded, size: 18, color: Z.textDim),
              ],
            ),
          ),
        ),
      ],
    ),
  );
}

Widget _empty(String title, String text, {String? action, VoidCallback? onAction}) => _Card(
  padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 28),
  child: Column(
    children: [
      Text(title, style: Z.t(16, weight: FontWeight.w600), textAlign: TextAlign.center),
      const SizedBox(height: 6),
      Text(text, style: Z.t(14, color: Z.textDim, height: 1.45), textAlign: TextAlign.center),
      if (action != null) ...[const SizedBox(height: 14), _Btn(action, onTap: onAction, primary: true)],
    ],
  ),
);

// ======================================================================
// Planner
// ======================================================================

class PlannerPage extends StatefulWidget {
  const PlannerPage({super.key, required this.store});
  final Store store;
  @override
  State<PlannerPage> createState() => _PlannerPageState();
}

class _PlannerPageState extends State<PlannerPage> with _Loads<PlannerPage> {
  @override
  Store get store => widget.store;
  String? brand;
  String mode = 'list';
  DateTime month = DateTime(DateTime.now().year, DateTime.now().month);
  DateTime? day;

  @override
  Future<Json> fetch() async {
    final b = brand == null ? '' : '&brand=${Uri.encodeComponent(brand!)}';
    final now = DateTime.now();
    final today = DateTime(now.year, now.month, now.day);
    // The same windows as the web: the month grid's six weeks, or a week back and six ahead.
    final (from, to) = mode == 'month'
        ? (DateTime(month.year, month.month, 1).subtract(const Duration(days: 7)), DateTime(month.year, month.month + 1, 1).add(const Duration(days: 14)))
        : (today.subtract(const Duration(days: 7)), today.add(const Duration(days: 42)));
    return asJson(await store.call('GET', '/api/planner?from=${from.millisecondsSinceEpoch}&to=${to.millisecondsSinceEpoch}$b'));
  }

  List<Json> get brands => asList(data?['brands']);
  List<Json> get posts => asList(data?['posts']);
  Json? brandOf(String? id) => brands.where((b) => b['id'] == id).firstOrNull;

  void _set(VoidCallback change) {
    setState(change);
    reload();
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final d = data;
    final waiting = posts.where((p) => p['status'] == 'approval').toList();
    final failed = posts.where((p) => p['status'] == 'failed').toList();
    return _Page(
      title: 'Planner',
      onRefresh: reload,
      error: error,
      loading: d == null,
      actions: [
        _Btn('Articles', onTap: () => _openSub(context, 'Article Planner', () => ArticlesPage(store: store)), compact: true),
        _Btn('Brands', onTap: d == null ? null : () => _brandsSheet(), icon: ZIcons.gear, compact: true),
        _Btn('New', onTap: brands.isEmpty ? null : () => _postSheet(null), icon: ZIcons.plus, primary: true, compact: true),
      ],
      filters: d != null ? [
              _Chips(
                items: [(null, 'All brands', null), for (final b in brands) ('${b['id']}', '${b['name']}', _hex(b['color']))],
                selected: brand,
                onPick: (v) => _set(() => brand = v),
              ),
              const SizedBox(height: 10),
              _Seg(items: const [('list', 'List'), ('month', 'Month')], selected: mode, onPick: (v) => _set(() => mode = v)),
              if (mode == 'month')
                _OnPage(Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  children: [
                    IconButton(tooltip: 'Previous month', onPressed: () => _set(() => month = DateTime(month.year, month.month - 1)), icon: ZIcon(ZIcons.back, size: 18, color: Z.textDim)),
                    Flexible(child: Text(DateFormat('MMMM y').format(month), style: Z.t(14, weight: FontWeight.w600))),
                    IconButton(tooltip: 'Next month', onPressed: () => _set(() => month = DateTime(month.year, month.month + 1)), icon: ZIcon(ZIcons.chevron, size: 18, color: Z.textDim)),
                  ],
                )),
      ] : const [],
      children: d == null
          ? const []
          : [
              if (waiting.isNotEmpty)
                _Banner(
                  tone: _C.warn,
                  text: '${waiting.length} ${waiting.length == 1 ? 'post needs' : 'posts need'} your approval. A bot wrote ${waiting.length == 1 ? 'it' : 'them'}; nothing goes out until you approve.',
                  action: 'Review',
                  onAction: () => _postSheet(waiting.first),
                ),
              if (failed.isNotEmpty)
                _Banner(tone: _C.bad, text: '${failed.length} ${failed.length == 1 ? 'post' : 'posts'} failed to publish. Open it to see why and retry.', action: 'Open', onAction: () => _postSheet(failed.first)),
              const SizedBox(height: 12),
              if (brands.isEmpty)
                _empty('Add your first brand', 'Brands hold the profiles posts go to.', action: 'Brands and profiles', onAction: _brandsSheet)
              else if (mode == 'month')
                ..._month()
              else
                ..._list(),
            ],
    );
  }

  List<Widget> _list() {
    if (posts.isEmpty) return [_empty('Nothing planned yet', 'Plan a post, or ask ZevBot or Social to plan the week.', action: 'New post', onAction: () => _postSheet(null))];
    final out = <Widget>[];
    String? last;
    final sorted = [...posts]..sort((a, b) => (a['at'] as num).compareTo(b['at'] as num));
    for (final p in sorted) {
      final day = _at(p['at']);
      final label = _dayLabel(day);
      if (label != last) {
        out.add(Padding(padding: EdgeInsets.fromLTRB(2, 8, 2, 8), child: Text(label.toUpperCase(), style: Z.t(12, color: Z.textFaint, weight: FontWeight.w600, spacing: .4))));
        last = label;
      }
      out.add(_postRow(p));
    }
    return out;
  }

  Widget _postRow(Json p) {
    final b = brandOf(p['brandId'] as String?);
    final s = _postStatus['${p['status']}'] ?? ('${p['status']}', Z.textDim);
    final by = p['createdBy'] == 'owner' ? '' : ' · by ${store.bot(p['createdBy'] as String?)?['name'] ?? 'a bot'}';
    return _Card(
      onTap: () => _postSheet(p),
      margin: const EdgeInsets.only(bottom: 8),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(width: 70, child: Text(_time(p['at']), style: Z.t(14, weight: FontWeight.w600))),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text('${p['title']}', style: Z.t(15, weight: FontWeight.w500), maxLines: 2, overflow: TextOverflow.ellipsis),
                const SizedBox(height: 6),
                Wrap(
                  spacing: 5,
                  runSpacing: 4,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    Container(width: 7, height: 7, decoration: BoxDecoration(color: _hex(b?['color']), shape: BoxShape.circle)),
                    Text('${b?['name'] ?? ''}$by', style: Z.t(13, color: Z.textDim)),
                    for (final t in asList(p['targets'])) _Platform('${t['platform']}', size: 18),
                    if (p['publishedVia'] != null)
                      _Pill(p['publishedVia'] == 'api' ? 'API' : (p['publishedVia'] == 'pc' ? 'PC' : 'Browser'), Z.textDim),
                    if (p['proofUrl'] != null) _Pill('Proof ✓', _C.ok),
                    if (p['stats'] is Map && p['stats']['views'] != null)
                      Text('${_num(p['stats']['views'])} views', style: Z.t(12, color: Z.textDim)),
                    const SizedBox(width: 2),
                    _Pill(s.$1, s.$2),
                  ],
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  List<Widget> _month() {
    final first = DateTime(month.year, month.month, 1);
    final start = first.subtract(Duration(days: first.weekday - 1));
    final byDay = <String, List<Json>>{};
    for (final p in posts) {
      final k = DateFormat('yyyy-MM-dd').format(_at(p['at']));
      (byDay[k] ??= []).add(p);
    }
    final now = DateTime.now();
    final picked = day ?? (now.month == month.month && now.year == month.year ? DateTime(now.year, now.month, now.day) : first);
    final pickedKey = DateFormat('yyyy-MM-dd').format(picked);
    final cells = <Widget>[];
    for (var i = 0; i < 42; i++) {
      final d = start.add(Duration(days: i));
      final k = DateFormat('yyyy-MM-dd').format(d);
      final list = byDay[k] ?? const [];
      final isToday = d.year == now.year && d.month == now.month && d.day == now.day;
      cells.add(
        GestureDetector(
          onTap: () => setState(() => day = d),
          child: Container(
            decoration: BoxDecoration(
              color: k == pickedKey ? _C.raised : Colors.transparent,
              border: Border.all(color: _C.border, width: .5),
            ),
            padding: const EdgeInsets.all(4),
            child: Column(
              children: [
                Container(
                  width: 24,
                  height: 24,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(color: isToday ? _C.accent : Colors.transparent, shape: BoxShape.circle),
                  child: Text('${d.day}', style: Z.t(12.5, color: d.month == month.month ? Z.text : Z.textFaint, weight: FontWeight.w600)),
                ),
                const SizedBox(height: 4),
                Wrap(
                  spacing: 3,
                  runSpacing: 3,
                  alignment: WrapAlignment.center,
                  children: [
                    for (final p in list.take(4))
                      Container(width: 6, height: 6, decoration: BoxDecoration(color: p['status'] == 'failed' ? _C.bad : _hex(brandOf(p['brandId'] as String?)?['color']), shape: BoxShape.circle)),
                  ],
                ),
              ],
            ),
          ),
        ),
      );
    }
    final dayPosts = (byDay[pickedKey] ?? const <Json>[]).toList()..sort((a, b) => (a['at'] as num).compareTo(b['at'] as num));
    return [
      Container(
        decoration: BoxDecoration(color: _C.panel, borderRadius: BorderRadius.circular(Z.rLg), border: Border.all(color: _C.border), boxShadow: Z.shadowCard),
        clipBehavior: Clip.antiAlias,
        child: Column(
          children: [
            Row(
              children: [
                for (final w in const ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'])
                  Expanded(child: Padding(padding: EdgeInsets.symmetric(vertical: 8), child: Text(w, textAlign: TextAlign.center, style: Z.t(11.5, color: Z.textFaint, weight: FontWeight.w600)))),
              ],
            ),
            GridView.count(
              crossAxisCount: 7,
              shrinkWrap: true,
              physics: const NeverScrollableScrollPhysics(),
              childAspectRatio: 1,
              children: cells,
            ),
          ],
        ),
      ),
      const SizedBox(height: 14),
      Row(
        children: [
          Expanded(child: Text(_dayLabel(picked).toUpperCase(), style: Z.t(12, color: Z.textFaint, weight: FontWeight.w600, spacing: .4))),
          _Btn('Add', onTap: () => _postSheet(null, at: DateTime(picked.year, picked.month, picked.day, 18)), icon: ZIcons.plus, compact: true),
        ],
      ),
      const SizedBox(height: 8),
      if (dayPosts.isEmpty) Text('Nothing on this day.', style: Z.t(14, color: Z.textDim)) else ...dayPosts.map(_postRow),
    ];
  }

  Future<void> _postSheet(Json? post, {DateTime? at}) async {
    var brandId = '${post?['brandId'] ?? brand ?? brands.first['id']}';
    final title = TextEditingController(text: '${post?['title'] ?? ''}');
    final caption = TextEditingController(text: '${post?['caption'] ?? ''}');
    final media = TextEditingController(text: (post?['media'] as List?)?.join('\n') ?? '');
    var when = post == null ? (at ?? DateTime.now().add(const Duration(hours: 2))) : _at(post['at']);
    if (post == null && at == null) when = DateTime(when.year, when.month, when.day, when.hour);
    final chosen = <String>{for (final t in asList(post?['targets'])) '${t['profileId']}'};
    final status = '${post?['status'] ?? 'new'}';
    final locked = status == 'published' || status == 'publishing';
    var busy = false;
    var showAdvanced = asJson(post?['platformSettings']).isNotEmpty;
    final rawPs = asJson(post?['platformSettings']);
    final ytInit = asJson(rawPs['youtube']);
    final igInit = asJson(rawPs['instagram']);
    final fbInit = asJson(rawPs['facebook']);
    final ttInit = asJson(rawPs['tiktok']);
    final liInit = asJson(rawPs['linkedin']);
    final xInit = asJson(rawPs['x']);

    // YouTube state
    var ytPrivacy = '${ytInit['privacyStatus'] ?? 'public'}';
    var ytAi = ytInit['containsSyntheticMedia'] == true ? 'true' : ytInit['containsSyntheticMedia'] == false ? 'false' : '';
    var ytLang = '${ytInit['defaultLanguage'] ?? ''}';
    var ytAudioLang = '${ytInit['defaultAudioLanguage'] ?? ''}';
    var ytCategory = '${ytInit['categoryId'] ?? '22'}';
    var ytLicense = '${ytInit['license'] ?? 'youtube'}';
    var ytKids = ytInit['selfDeclaredMadeForKids'] == true;
    var ytEmbed = ytInit['embeddable'] != false;
    var ytStatsVis = ytInit['publicStatsViewable'] != false;
    var ytNotify = ytInit['notifySubscribers'] != false;
    final ytTags = TextEditingController(text: ytInit['tags'] is List ? (ytInit['tags'] as List).join(', ') : '${ytInit['tags'] ?? ''}');
    final ytThumb = TextEditingController(text: '${ytInit['thumbnail'] ?? ''}');
    final ytPlaylist = TextEditingController(text: '${ytInit['playlistId'] ?? ''}');
    final ytPublishAt = TextEditingController(text: '${ytInit['publishAt'] ?? ''}');

    // Instagram state
    var igType = '${igInit['mediaType'] ?? ''}';
    var igShareFeed = igInit['shareToFeed'] != false;
    final igCover = TextEditingController(text: '${igInit['coverUrl'] ?? ''}');
    final igThumbOff = TextEditingController(text: '${igInit['thumbOffset'] ?? ''}');
    final igAudio = TextEditingController(text: '${igInit['audioName'] ?? ''}');
    final igLoc = TextEditingController(text: '${igInit['locationId'] ?? ''}');
    final igCollabs = TextEditingController(text: igInit['collaborators'] is List ? (igInit['collaborators'] as List).join(', ') : '${igInit['collaborators'] ?? ''}');
    final igAlt = TextEditingController(text: '${igInit['altText'] ?? ''}');
    final igComment = TextEditingController(text: '${igInit['firstComment'] ?? ''}');

    // Facebook state
    var fbPublished = fbInit['published'] != false;
    final fbTitle = TextEditingController(text: '${fbInit['title'] ?? ''}');
    final fbThumb = TextEditingController(text: '${fbInit['thumbnail'] ?? ''}');
    final fbSched = TextEditingController(text: '${fbInit['scheduledPublishTime'] ?? ''}');
    final fbComment = TextEditingController(text: '${fbInit['firstComment'] ?? ''}');

    // TikTok state
    var ttPrivacy = '${ttInit['privacyLevel'] ?? 'PUBLIC_TO_EVERYONE'}';
    var ttAi = ttInit['isAigc'] == true ? 'true' : ttInit['isAigc'] == false ? 'false' : '';
    var ttNoComment = ttInit['disableComment'] == true;
    var ttNoDuet = ttInit['disableDuet'] == true;
    var ttNoStitch = ttInit['disableStitch'] == true;
    var ttBrandOrg = ttInit['brandOrganicToggle'] == true;
    var ttBrandPaid = ttInit['brandContentToggle'] == true;
    var ttAutoMusic = ttInit['autoAddMusic'] == true;
    final ttCoverMs = TextEditingController(text: '${ttInit['videoCoverTimestampMs'] ?? ''}');

    // LinkedIn state
    var liVis = '${liInit['visibility'] ?? 'PUBLIC'}';
    var liDist = '${liInit['feedDistribution'] ?? 'MAIN_FEED'}';
    var liNoReshare = liInit['disableReshare'] == true;
    final liTitle = TextEditingController(text: '${liInit['title'] ?? ''}');
    final liAlt = TextEditingController(text: '${liInit['altText'] ?? ''}');
    final liComment = TextEditingController(text: '${liInit['firstComment'] ?? ''}');

    // X state
    var xReply = '${xInit['replySettings'] ?? 'everyone'}';
    final xAlt = TextEditingController(text: '${xInit['altText'] ?? ''}');
    final xReplyTo = TextEditingController(text: '${xInit['replyToTweetId'] ?? ''}');

    Map<String, dynamic> buildPs(Set<String> activePlatforms) {
      final out = <String, dynamic>{};
      if (activePlatforms.contains('youtube')) {
        final yt = <String, dynamic>{
          'privacyStatus': ytPrivacy,
          'categoryId': ytCategory,
          'license': ytLicense,
          'selfDeclaredMadeForKids': ytKids,
          'embeddable': ytEmbed,
          'publicStatsViewable': ytStatsVis,
          'notifySubscribers': ytNotify,
        };
        if (ytAi == 'true') yt['containsSyntheticMedia'] = true;
        if (ytAi == 'false') yt['containsSyntheticMedia'] = false;
        if (ytLang.isNotEmpty) yt['defaultLanguage'] = ytLang;
        if (ytAudioLang.isNotEmpty) yt['defaultAudioLanguage'] = ytAudioLang;
        final tags = ytTags.text.split(',').map((s) => s.trim()).where((s) => s.isNotEmpty).toList();
        if (tags.isNotEmpty) yt['tags'] = tags;
        if (ytThumb.text.trim().isNotEmpty) yt['thumbnail'] = ytThumb.text.trim();
        if (ytPlaylist.text.trim().isNotEmpty) yt['playlistId'] = ytPlaylist.text.trim();
        if (ytPublishAt.text.trim().isNotEmpty) yt['publishAt'] = ytPublishAt.text.trim();
        out['youtube'] = yt;
      }
      if (activePlatforms.contains('instagram')) {
        final ig = <String, dynamic>{'shareToFeed': igShareFeed};
        if (igType.isNotEmpty) ig['mediaType'] = igType;
        if (igCover.text.trim().isNotEmpty) ig['coverUrl'] = igCover.text.trim();
        final off = int.tryParse(igThumbOff.text.trim());
        if (off != null) ig['thumbOffset'] = off;
        if (igAudio.text.trim().isNotEmpty) ig['audioName'] = igAudio.text.trim();
        if (igLoc.text.trim().isNotEmpty) ig['locationId'] = igLoc.text.trim();
        final col = igCollabs.text.split(',').map((s) => s.trim()).where((s) => s.isNotEmpty).toList();
        if (col.isNotEmpty) ig['collaborators'] = col;
        if (igAlt.text.trim().isNotEmpty) ig['altText'] = igAlt.text.trim();
        if (igComment.text.trim().isNotEmpty) ig['firstComment'] = igComment.text.trim();
        out['instagram'] = ig;
      }
      if (activePlatforms.contains('facebook')) {
        final fb = <String, dynamic>{'published': fbPublished};
        if (fbTitle.text.trim().isNotEmpty) fb['title'] = fbTitle.text.trim();
        if (fbThumb.text.trim().isNotEmpty) fb['thumbnail'] = fbThumb.text.trim();
        if (fbSched.text.trim().isNotEmpty) fb['scheduledPublishTime'] = fbSched.text.trim();
        if (fbComment.text.trim().isNotEmpty) fb['firstComment'] = fbComment.text.trim();
        out['facebook'] = fb;
      }
      if (activePlatforms.contains('tiktok')) {
        final tt = <String, dynamic>{
          'privacyLevel': ttPrivacy,
          'disableComment': ttNoComment,
          'disableDuet': ttNoDuet,
          'disableStitch': ttNoStitch,
          'brandOrganicToggle': ttBrandOrg,
          'brandContentToggle': ttBrandPaid,
          'autoAddMusic': ttAutoMusic,
        };
        if (ttAi == 'true') tt['isAigc'] = true;
        if (ttAi == 'false') tt['isAigc'] = false;
        final ms = int.tryParse(ttCoverMs.text.trim());
        if (ms != null) tt['videoCoverTimestampMs'] = ms;
        out['tiktok'] = tt;
      }
      if (activePlatforms.contains('linkedin')) {
        final li = <String, dynamic>{
          'visibility': liVis,
          'feedDistribution': liDist,
          'disableReshare': liNoReshare,
        };
        if (liTitle.text.trim().isNotEmpty) li['title'] = liTitle.text.trim();
        if (liAlt.text.trim().isNotEmpty) li['altText'] = liAlt.text.trim();
        if (liComment.text.trim().isNotEmpty) li['firstComment'] = liComment.text.trim();
        out['linkedin'] = li;
      }
      if (activePlatforms.contains('x')) {
        final xp = <String, dynamic>{'replySettings': xReply};
        if (xAlt.text.trim().isNotEmpty) xp['altText'] = xAlt.text.trim();
        if (xReplyTo.text.trim().isNotEmpty) xp['replyToTweetId'] = xReplyTo.text.trim();
        out['x'] = xp;
      }
      return out;
    }

    Future<void> pickThumb(BuildContext ctx, StateSetter ss, TextEditingController targetCtrl) async {
      final api = store.api;
      if (api is! ZevApi) return;
      try {
        final picked = await ImagePicker().pickImage(source: ImageSource.gallery);
        if (picked == null) return;
        ss(() => busy = true);
        final bytes = await picked.readAsBytes();
        final res = asJson(await api.postBytes(
          '/api/planner/media?name=${Uri.encodeQueryComponent(picked.name)}',
          bytes,
          'application/octet-stream',
        ));
        final p = '${res['path'] ?? ''}'.trim();
        if (p.isNotEmpty) targetCtrl.text = p;
      } catch (e) {
        if (ctx.mounted) _toast(ctx, '$e');
      } finally {
        if (ctx.mounted) ss(() => busy = false);
      }
    }

    Future<void> save(BuildContext context, StateSetter setState, String to) async {
      if (title.text.trim().isEmpty) return _toast(context, 'Give the post a short title.');
      if (chosen.isEmpty) return _toast(context, 'Pick at least one profile.');
      setState(() => busy = true);
      final targets = [
        for (final id in chosen)
          () {
            final old = asList(post?['targets']).where((t) => t['profileId'] == id).firstOrNull;
            return old?['caption'] != null && '${old!['caption']}'.isNotEmpty ? {'profileId': id, 'caption': old['caption']} : id;
          }(),
      ];
      final activePlats = <String>{
        for (final p in asList(brandOf(brandId)?['profiles']))
          if (chosen.contains('${p['id']}')) '${p['platform']}',
      };
      final body = {
        'title': title.text.trim(),
        'caption': caption.text,
        'targets': targets,
        'at': when.millisecondsSinceEpoch,
        'media': media.text.split('\n').map((m) => m.trim()).where((m) => m.isNotEmpty).toList(),
        'platformSettings': buildPs(activePlats),
        'status': to,
      };
      final nav = Navigator.of(context);
      final ok = await act(
        () => post == null ? store.call('POST', '/api/planner/posts', {...body, 'brandId': brandId}) : store.call('PATCH', '/api/planner/posts/${Uri.encodeComponent('${post['id']}')}', body),
        done: to == 'scheduled' ? 'Scheduled for ${DateFormat('d MMM, h:mm a').format(when)}.' : 'Saved as a draft.',
      );
      if (ok) {
        nav.pop();
      } else if (context.mounted) {
        setState(() => busy = false);
      }
    }

    await _sheet<void>(
      context,
      title: post == null ? 'New post' : 'Post',
      body: (context, setState) {
        final b = brandOf(brandId);
        final profiles = asList(b?['profiles']);
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (post != null)
              Padding(
                padding: const EdgeInsets.only(bottom: 14),
                child: Row(
                  children: [
                    _Pill((_postStatus[status] ?? (status, Z.textDim)).$1, (_postStatus[status] ?? (status, Z.textDim)).$2),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        '${post['createdBy'] == 'owner' ? 'Added by you' : 'Written by ${store.bot(post['createdBy'] as String?)?['name'] ?? 'a bot'}'} · ${_ago(post['updatedAt'])}',
                        style: Z.t(13, color: Z.textDim),
                      ),
                    ),
                  ],
                ),
              ),
            if (post?['error'] != null && '${post!['error']}'.isNotEmpty) _Banner(tone: _C.bad, text: '${post['error']}'),
            if (post == null)
              _Select<String>(
                'Brand',
                value: brandId,
                items: [for (final b in brands) ('${b['id']}', '${b['name']}')],
                onChanged: (v) => setState(() {
                  brandId = v;
                  chosen.clear();
                }),
              ),
            _Field('Title', title, hint: 'For you, not shown on the post'),
            _Field('Caption', caption, hint: 'What the post says', lines: 4),
            Text('Post to', style: Z.t(13, color: Z.textDim, weight: FontWeight.w500)),
            const SizedBox(height: 6),
            if (profiles.isEmpty) Padding(padding: EdgeInsets.only(bottom: 14), child: Text('This brand has no profiles yet. Add them under Brands.', style: Z.t(14, color: Z.textDim))),
            for (final p in profiles)
              Padding(
                padding: const EdgeInsets.only(bottom: 6),
                child: GestureDetector(
                  onTap: locked ? null : () => setState(() => chosen.contains('${p['id']}') ? chosen.remove('${p['id']}') : chosen.add('${p['id']}')),
                  child: Container(
                    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
                    decoration: BoxDecoration(
                      color: chosen.contains('${p['id']}') ? _C.accent.withValues(alpha: .12) : Colors.transparent,
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(color: chosen.contains('${p['id']}') ? _C.accent.withValues(alpha: .6) : _C.border2),
                    ),
                    child: Row(
                      children: [
                        ZIcon(chosen.contains('${p['id']}') ? ZIcons.check : '', size: 18, color: _C.accent, stroke: 2.4),
                        const SizedBox(width: 8),
                        _Platform('${p['platform']}'),
                        const SizedBox(width: 10),
                        Expanded(child: Text('${p['handle']}', style: Z.t(15))),
                      ],
                    ),
                  ),
                ),
              ),
            const SizedBox(height: 8),
            Text('Date and time', style: Z.t(13, color: Z.textDim, weight: FontWeight.w500)),
            const SizedBox(height: 6),
            Row(
              children: [
                Expanded(
                  child: _Btn(DateFormat('EEE, d MMM y').format(when), onTap: locked
                      ? null
                      : () async {
                          final d = await showDatePicker(context: context, initialDate: when, firstDate: DateTime.now().subtract(const Duration(days: 365)), lastDate: DateTime.now().add(const Duration(days: 730)));
                          if (d != null) setState(() => when = DateTime(d.year, d.month, d.day, when.hour, when.minute));
                        }),
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: _Btn(DateFormat.jm().format(when), onTap: locked
                      ? null
                      : () async {
                          final t = await showTimePicker(context: context, initialTime: TimeOfDay.fromDateTime(when));
                          if (t != null) setState(() => when = DateTime(when.year, when.month, when.day, t.hour, t.minute));
                        }),
                ),
              ],
            ),
            const SizedBox(height: 14),
            _Field('Media', media, hint: 'Paths or links to the photo or video, one per line', lines: 2),
            if (!locked)
              Padding(
                padding: const EdgeInsets.only(bottom: 10),
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: _Btn(
                    busy ? 'Uploading…' : 'Upload photo or video',
                    compact: true,
                    onTap: busy
                        ? null
                        : () async {
                            final api = store.api;
                            if (api is! ZevApi) return;
                            try {
                              final picked = await ImagePicker().pickMultipleMedia();
                              if (picked.isEmpty) return;
                              setState(() => busy = true);
                              final added = <String>[];
                              for (final f in picked) {
                                final bytes = await f.readAsBytes();
                                final res = asJson(await api.postBytes(
                                  '/api/planner/media?name=${Uri.encodeQueryComponent(f.name)}',
                                  bytes,
                                  'application/octet-stream',
                                ));
                                final p = '${res['path'] ?? ''}'.trim();
                                if (p.isNotEmpty) added.add(p);
                              }
                              if (added.isNotEmpty) {
                                final existing = media.text.trim();
                                media.text = existing.isEmpty ? added.join('\n') : '$existing\n${added.join('\n')}';
                              }
                            } catch (e) {
                              if (context.mounted) _toast(context, '$e');
                            } finally {
                              if (context.mounted) setState(() => busy = false);
                            }
                          },
                  ),
                ),
              ),
            Builder(builder: (context) {
              final activePlats = <String>{
                for (final p in profiles)
                  if (chosen.contains('${p['id']}')) '${p['platform']}',
              };
              const langItems = [('', 'Default'), ('en', 'English (en)'), ('ur', 'Urdu (ur)'), ('hi', 'Hindi (hi)'), ('ar', 'Arabic (ar)'), ('es', 'Spanish (es)')];
              const catItems = [('22', 'People & Blogs'), ('28', 'Science & Tech'), ('27', 'Education'), ('24', 'Entertainment'), ('26', 'Howto & Style'), ('10', 'Music'), ('20', 'Gaming'), ('1', 'Film & Animation')];
              Widget sw(String label, bool val, ValueChanged<bool> onChanged) => Row(
                    children: [
                      Expanded(child: Text(label, style: Z.t(13.5))),
                      Switch(value: val, activeTrackColor: _C.accent, onChanged: locked ? null : onChanged),
                    ],
                  );
              return Container(
                margin: const EdgeInsets.only(bottom: 12),
                decoration: BoxDecoration(
                  borderRadius: BorderRadius.circular(10),
                  border: Border.all(color: _C.border2),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    InkWell(
                      onTap: () => setState(() => showAdvanced = !showAdvanced),
                      borderRadius: BorderRadius.circular(10),
                      child: Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 11),
                        child: Row(
                          children: [
                            Expanded(child: Text('Advanced Platform Settings', style: Z.t(14, weight: FontWeight.w600))),
                            Text(showAdvanced ? '▲' : '▼', style: Z.t(12, color: Z.textDim)),
                          ],
                        ),
                      ),
                    ),
                    if (showAdvanced)
                      Padding(
                        padding: const EdgeInsets.fromLTRB(12, 2, 12, 12),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            if (activePlats.isEmpty)
                              Text('Select a target profile above to configure platform settings.', style: Z.t(13, color: Z.textDim)),
                            if (activePlats.contains('youtube')) ...[
                              Padding(padding: const EdgeInsets.only(top: 6, bottom: 6), child: Text('YOUTUBE', style: Z.t(11.5, color: _C.accent, weight: FontWeight.w700, spacing: .6))),
                              _Select<String>('Privacy Status', value: ytPrivacy, items: const [('public', 'Public'), ('unlisted', 'Unlisted'), ('private', 'Private')], onChanged: (v) { if (!locked) setState(() => ytPrivacy = v); }),
                              _Select<String>('AI / Synthetic Content', value: ytAi, items: const [('', 'Unset'), ('false', 'No (Not AI/altered)'), ('true', 'Yes (AI/altered)')], onChanged: (v) { if (!locked) setState(() => ytAi = v); }),
                              _Select<String>('Video Language', value: ytLang, items: langItems, onChanged: (v) { if (!locked) setState(() => ytLang = v); }),
                              _Select<String>('Audio Language', value: ytAudioLang, items: langItems, onChanged: (v) { if (!locked) setState(() => ytAudioLang = v); }),
                              _Select<String>('Category', value: ytCategory, items: catItems, onChanged: (v) { if (!locked) setState(() => ytCategory = v); }),
                              _Select<String>('License', value: ytLicense, items: const [('youtube', 'Standard YouTube'), ('creativeCommon', 'Creative Commons')], onChanged: (v) { if (!locked) setState(() => ytLicense = v); }),
                              _Field('Tags (comma-separated)', ytTags, hint: 'tutorial, tech, shorts'),
                              _Field('Custom Thumbnail', ytThumb, hint: 'Path or URL'),
                              if (!locked) Padding(padding: const EdgeInsets.only(bottom: 10), child: Align(alignment: Alignment.centerLeft, child: _Btn('Upload Thumbnail', compact: true, onTap: busy ? null : () => pickThumb(context, setState, ytThumb)))),
                              _Field('Playlist ID (optional)', ytPlaylist, hint: 'PL...'),
                              _Field('Scheduled publishAt (ISO)', ytPublishAt, hint: '2026-12-30T15:00:00Z'),
                              sw('Made for kids', ytKids, (v) => setState(() => ytKids = v)),
                              sw('Embeddable', ytEmbed, (v) => setState(() => ytEmbed = v)),
                              sw('Public stats viewable', ytStatsVis, (v) => setState(() => ytStatsVis = v)),
                              sw('Notify subscribers', ytNotify, (v) => setState(() => ytNotify = v)),
                            ],
                            if (activePlats.contains('instagram')) ...[
                              Padding(padding: const EdgeInsets.only(top: 10, bottom: 6), child: Text('INSTAGRAM', style: Z.t(11.5, color: _C.accent, weight: FontWeight.w700, spacing: .6))),
                              _Select<String>('Format', value: igType, items: const [('', 'Auto'), ('REELS', 'Reel'), ('FEED', 'Feed'), ('STORIES', 'Story')], onChanged: (v) { if (!locked) setState(() => igType = v); }),
                              sw('Share Reel to feed', igShareFeed, (v) => setState(() => igShareFeed = v)),
                              _Field('Cover Image', igCover, hint: 'URL or path'),
                              if (!locked) Padding(padding: const EdgeInsets.only(bottom: 10), child: Align(alignment: Alignment.centerLeft, child: _Btn('Upload Cover', compact: true, onTap: busy ? null : () => pickThumb(context, setState, igCover)))),
                              _Field('Thumb Offset (ms)', igThumbOff, hint: '0'),
                              _Field('Audio Name', igAudio, hint: 'Original audio'),
                              _Field('Location ID', igLoc, hint: 'Meta location ID'),
                              _Field('Collaborators (up to 3)', igCollabs, hint: '@user1, @user2'),
                              _Field('Alt Text', igAlt, hint: 'Image alt text'),
                              _Field('First Comment', igComment, hint: 'Auto-posted after publish'),
                            ],
                            if (activePlats.contains('facebook')) ...[
                              Padding(padding: const EdgeInsets.only(top: 10, bottom: 6), child: Text('FACEBOOK', style: Z.t(11.5, color: _C.accent, weight: FontWeight.w700, spacing: .6))),
                              _Field('Video Title', fbTitle, hint: 'Optional video/reel title'),
                              _Field('Custom Thumbnail', fbThumb, hint: 'Path or URL'),
                              if (!locked) Padding(padding: const EdgeInsets.only(bottom: 10), child: Align(alignment: Alignment.centerLeft, child: _Btn('Upload Thumbnail', compact: true, onTap: busy ? null : () => pickThumb(context, setState, fbThumb)))),
                              sw('Publish live immediately', fbPublished, (v) => setState(() => fbPublished = v)),
                              _Field('Scheduled Publish Time', fbSched, hint: 'ISO or Unix timestamp'),
                              _Field('First Comment', fbComment, hint: 'Auto-posted after publish'),
                            ],
                            if (activePlats.contains('tiktok')) ...[
                              Padding(padding: const EdgeInsets.only(top: 10, bottom: 6), child: Text('TIKTOK', style: Z.t(11.5, color: _C.accent, weight: FontWeight.w700, spacing: .6))),
                              _Select<String>('Privacy Level', value: ttPrivacy, items: const [('PUBLIC_TO_EVERYONE', 'Public'), ('MUTUAL_FOLLOW_FRIENDS', 'Friends'), ('FOLLOWER_OF_CREATOR', 'Followers'), ('SELF_ONLY', 'Private (Self Only)')], onChanged: (v) { if (!locked) setState(() => ttPrivacy = v); }),
                              _Select<String>('AI-Generated (is_aigc)', value: ttAi, items: const [('', 'Unset'), ('false', 'No'), ('true', 'Yes (AI-generated)')], onChanged: (v) { if (!locked) setState(() => ttAi = v); }),
                              _Field('Cover Timestamp (ms)', ttCoverMs, hint: '1000'),
                              sw('Disable comments', ttNoComment, (v) => setState(() => ttNoComment = v)),
                              sw('Disable duet', ttNoDuet, (v) => setState(() => ttNoDuet = v)),
                              sw('Disable stitch', ttNoStitch, (v) => setState(() => ttNoStitch = v)),
                              sw('Own brand promo', ttBrandOrg, (v) => setState(() => ttBrandOrg = v)),
                              sw('Paid partnership', ttBrandPaid, (v) => setState(() => ttBrandPaid = v)),
                              sw('Auto add music (photos)', ttAutoMusic, (v) => setState(() => ttAutoMusic = v)),
                            ],
                            if (activePlats.contains('linkedin')) ...[
                              Padding(padding: const EdgeInsets.only(top: 10, bottom: 6), child: Text('LINKEDIN', style: Z.t(11.5, color: _C.accent, weight: FontWeight.w700, spacing: .6))),
                              _Select<String>('Visibility', value: liVis, items: const [('PUBLIC', 'Public'), ('CONNECTIONS', 'Connections only')], onChanged: (v) { if (!locked) setState(() => liVis = v); }),
                              _Select<String>('Feed Distribution', value: liDist, items: const [('MAIN_FEED', 'Main Feed'), ('NONE', 'None')], onChanged: (v) { if (!locked) setState(() => liDist = v); }),
                              _Field('Media / Link Title', liTitle, hint: 'Optional title'),
                              _Field('Alt Text', liAlt, hint: 'Image alt text'),
                              _Field('First Comment', liComment, hint: 'Auto-posted after publish'),
                              sw('Disable reshare', liNoReshare, (v) => setState(() => liNoReshare = v)),
                            ],
                            if (activePlats.contains('x')) ...[
                              Padding(padding: const EdgeInsets.only(top: 10, bottom: 6), child: Text('X', style: Z.t(11.5, color: _C.accent, weight: FontWeight.w700, spacing: .6))),
                              _Select<String>('Who can reply', value: xReply, items: const [('everyone', 'Everyone'), ('following', 'Following'), ('mentionedUsers', 'Mentioned only'), ('subscribers', 'Subscribers')], onChanged: (v) { if (!locked) setState(() => xReply = v); }),
                              _Field('Alt Text', xAlt, hint: 'Image alt text'),
                              _Field('Reply to Tweet ID', xReplyTo, hint: 'Optional tweet ID'),
                            ],
                          ],
                        ),
                      ),
                  ],
                ),
              );
            }),
            for (final t in asList(post?['targets']).where((t) => t['url'] != null))
              Padding(padding: EdgeInsets.only(bottom: 4), child: SelectableText('${_platform['${t['platform']}']?.$2 ?? t['platform']}: ${t['url']}', style: Z.t(13, color: Z.textDim))),
          ],
        );
      },
      actions: (context, setState) {
        if (locked) {
          final canLiveEdit = status == 'published' && asList(post?['targets']).any((t) => t['platform'] == 'youtube' || t['platform'] == 'facebook');
          return [
            if (canLiveEdit)
              _Btn('Edit Live Settings', primary: true, onTap: busy ? null : () { Navigator.of(context).pop(); _liveUpdateSheet(post!); }),
            if (status == 'published')
              _Btn('Delete', danger: true, onTap: busy ? null : () => _deletePost(context, post!)),
          ];
        }
        final del = post == null ? null : _Btn('Delete', danger: true, onTap: busy ? null : () => _deletePost(context, post));
        final draftLabel = switch (status) { 'approval' => 'Back to draft', 'failed' => 'Move to draft', 'scheduled' => 'Unschedule', _ => 'Save draft' };
        final goLabel = switch (status) { 'approval' => 'Approve & schedule', 'failed' => 'Retry', 'scheduled' => 'Save', _ => 'Schedule' };
        return [
          ?del,
          _Btn(draftLabel, onTap: busy ? null : () => save(context, setState, 'draft')),
          _Btn(goLabel, primary: true, onTap: busy ? null : () => save(context, setState, 'scheduled')),
        ];
      },
    );
  }

  Future<void> _liveUpdateSheet(Json post) async {
    final title = TextEditingController(text: '${post['title'] ?? ''}');
    final caption = TextEditingController(text: '${post['caption'] ?? ''}');
    final rawPs = asJson(post['platformSettings']);
    final ytInit = asJson(rawPs['youtube']);
    final fbInit = asJson(rawPs['facebook']);
    final hasYt = asList(post['targets']).any((t) => t['platform'] == 'youtube');
    final hasFb = asList(post['targets']).any((t) => t['platform'] == 'facebook');
    var ytPrivacy = '${ytInit['privacyStatus'] ?? 'public'}';
    var ytAi = ytInit['containsSyntheticMedia'] == true ? 'true' : ytInit['containsSyntheticMedia'] == false ? 'false' : '';
    var ytLang = '${ytInit['defaultLanguage'] ?? ''}';
    var ytAudioLang = '${ytInit['defaultAudioLanguage'] ?? ''}';
    var ytCategory = '${ytInit['categoryId'] ?? '22'}';
    var ytKids = ytInit['selfDeclaredMadeForKids'] == true;
    final ytTags = TextEditingController(text: ytInit['tags'] is List ? (ytInit['tags'] as List).join(', ') : '${ytInit['tags'] ?? ''}');
    final ytThumb = TextEditingController(text: '${ytInit['thumbnail'] ?? ''}');
    var fbPublished = fbInit['published'] != false;
    var busy = false;

    await _sheet<void>(
      context,
      title: 'Edit Live Settings / Status',
      body: (context, setState) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _Field('Title', title, hint: 'Video / post title'),
          _Field('Caption / Description', caption, hint: 'Description', lines: 4),
          if (hasYt) ...[
            Padding(padding: const EdgeInsets.only(top: 6, bottom: 6), child: Text('YOUTUBE LIVE SETTINGS', style: Z.t(11.5, color: _C.accent, weight: FontWeight.w700, spacing: .6))),
            _Select<String>('Privacy Status', value: ytPrivacy, items: const [('public', 'Public'), ('unlisted', 'Unlisted'), ('private', 'Private')], onChanged: (v) => setState(() => ytPrivacy = v)),
            _Select<String>('AI / Synthetic Content', value: ytAi, items: const [('', 'Unset'), ('false', 'No (Not AI/altered)'), ('true', 'Yes (AI/altered)')], onChanged: (v) => setState(() => ytAi = v)),
            _Select<String>('Video Language', value: ytLang, items: const [('', 'Default'), ('en', 'English (en)'), ('ur', 'Urdu (ur)'), ('hi', 'Hindi (hi)'), ('ar', 'Arabic (ar)'), ('es', 'Spanish (es)')], onChanged: (v) => setState(() => ytLang = v)),
            _Select<String>('Audio Language', value: ytAudioLang, items: const [('', 'Default'), ('en', 'English (en)'), ('ur', 'Urdu (ur)'), ('hi', 'Hindi (hi)'), ('ar', 'Arabic (ar)'), ('es', 'Spanish (es)')], onChanged: (v) => setState(() => ytAudioLang = v)),
            _Select<String>('Category', value: ytCategory, items: const [('22', 'People & Blogs'), ('28', 'Science & Tech'), ('27', 'Education'), ('24', 'Entertainment'), ('26', 'Howto & Style'), ('10', 'Music'), ('20', 'Gaming'), ('1', 'Film & Animation')], onChanged: (v) => setState(() => ytCategory = v)),
            _Field('Tags (comma-separated)', ytTags, hint: 'tutorial, tech, shorts'),
            _Field('Custom Thumbnail', ytThumb, hint: 'Path or URL'),
            Padding(
              padding: const EdgeInsets.only(bottom: 10),
              child: Align(
                alignment: Alignment.centerLeft,
                child: _Btn(
                  'Upload Thumbnail',
                  compact: true,
                  onTap: busy
                      ? null
                      : () async {
                          final api = store.api;
                          if (api is! ZevApi) return;
                          try {
                            final picked = await ImagePicker().pickImage(source: ImageSource.gallery);
                            if (picked == null) return;
                            setState(() => busy = true);
                            final bytes = await picked.readAsBytes();
                            final res = asJson(await api.postBytes('/api/planner/media?name=${Uri.encodeQueryComponent(picked.name)}', bytes, 'application/octet-stream'));
                            final p = '${res['path'] ?? ''}'.trim();
                            if (p.isNotEmpty) ytThumb.text = p;
                          } catch (e) {
                            if (context.mounted) _toast(context, '$e');
                          } finally {
                            if (context.mounted) setState(() => busy = false);
                          }
                        },
                ),
              ),
            ),
            Row(
              children: [
                Expanded(child: Text('Made for kids', style: Z.t(13.5))),
                Switch(value: ytKids, activeTrackColor: _C.accent, onChanged: (v) => setState(() => ytKids = v)),
              ],
            ),
          ],
          if (hasFb) ...[
            Padding(padding: const EdgeInsets.only(top: 10, bottom: 6), child: Text('FACEBOOK LIVE SETTINGS', style: Z.t(11.5, color: _C.accent, weight: FontWeight.w700, spacing: .6))),
            Row(
              children: [
                Expanded(child: Text('Published (live)', style: Z.t(13.5))),
                Switch(value: fbPublished, activeTrackColor: _C.accent, onChanged: (v) => setState(() => fbPublished = v)),
              ],
            ),
          ],
        ],
      ),
      actions: (context, setState) => [
        _Btn(
          busy ? 'Updating…' : 'Push Live Update',
          primary: true,
          onTap: busy
              ? null
              : () async {
                  setState(() => busy = true);
                  final ps = <String, dynamic>{};
                  if (hasYt) {
                    final yt = <String, dynamic>{
                      'privacyStatus': ytPrivacy,
                      'categoryId': ytCategory,
                      'selfDeclaredMadeForKids': ytKids,
                    };
                    if (ytAi == 'true') yt['containsSyntheticMedia'] = true;
                    if (ytAi == 'false') yt['containsSyntheticMedia'] = false;
                    if (ytLang.isNotEmpty) yt['defaultLanguage'] = ytLang;
                    if (ytAudioLang.isNotEmpty) yt['defaultAudioLanguage'] = ytAudioLang;
                    final tags = ytTags.text.split(',').map((s) => s.trim()).where((s) => s.isNotEmpty).toList();
                    if (tags.isNotEmpty) yt['tags'] = tags;
                    if (ytThumb.text.trim().isNotEmpty) yt['thumbnail'] = ytThumb.text.trim();
                    ps['youtube'] = yt;
                  }
                  if (hasFb) {
                    ps['facebook'] = {'published': fbPublished};
                  }
                  final nav = Navigator.of(context);
                  final ok = await act(
                    () => store.call('POST', '/api/planner/posts/${Uri.encodeComponent('${post['id']}')}/update-remote', {
                      'title': title.text.trim(),
                      'caption': caption.text,
                      'platformSettings': ps,
                    }),
                    done: 'Live settings updated.',
                  );
                  if (ok) {
                    nav.pop();
                  } else if (context.mounted) {
                    setState(() => busy = false);
                  }
                },
        ),
      ],
    );
  }

  Future<void> _deletePost(BuildContext context, Json post) async {
    final nav = Navigator.of(context);
    if (!await _confirm(context, 'Delete this post?')) return;
    if (await act(() => store.call('DELETE', '/api/planner/posts/${Uri.encodeComponent('${post['id']}')}'), done: 'Deleted.')) nav.pop();
  }

  Future<void> _brandsSheet() async {
    final settings = asJson(data?['settings']);
    var botId = '${settings['bot'] ?? data?['bot']?['id'] ?? ''}';
    var daily = settings['statsDaily'] == true;
    final newBrand = TextEditingController();
    final handles = <String, TextEditingController>{};
    final platforms = <String, String>{};
    await _sheet<void>(
      context,
      title: 'Brands and profiles',
      body: (context, setState) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _Select<String>(
            'Bot that posts and reads stats',
            value: store.bots.any((b) => b['id'] == botId) ? botId : '',
            items: [('', 'Choose a bot'), for (final b in store.bots) ('${b['id']}', '${b['name']}')],
            onChanged: (v) async {
              setState(() => botId = v);
              if (v.isNotEmpty) await act(() => store.call('PATCH', '/api/planner/settings', {'bot': v}));
            },
          ),
          Row(
            children: [
              Expanded(child: Text('Read stats every morning at 6:00', style: Z.t(14.5))),
              Switch(
                value: daily,
                activeTrackColor: _C.accent,
                onChanged: (v) async {
                  setState(() => daily = v);
                  await act(() => store.call('PATCH', '/api/planner/settings', {'statsDaily': v}));
                },
              ),
            ],
          ),
          const SizedBox(height: 14),
          for (final b in brands) ...[
            _Card(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    children: [
                      Container(width: 9, height: 9, decoration: BoxDecoration(color: _hex(b['color']), shape: BoxShape.circle)),
                      const SizedBox(width: 8),
                      Expanded(child: Text('${b['name']}', style: Z.t(15, weight: FontWeight.w600))),
                      _Btn('Remove', compact: true, danger: true, onTap: () async {
                        if (!await _confirm(context, 'Remove ${b['name']} and its posts?')) return;
                        await act(() => store.call('DELETE', '/api/planner/brands/${Uri.encodeComponent('${b['id']}')}'));
                        setState(() {});
                      }),
                    ],
                  ),
                  const SizedBox(height: 8),
                  for (final p in asList(b['profiles']))
                    Padding(
                      padding: const EdgeInsets.symmetric(vertical: 3),
                      child: Row(
                        children: [
                          _Platform('${p['platform']}'),
                          const SizedBox(width: 10),
                          Expanded(child: Text('${p['handle']}', style: Z.t(14.5))),
                          if (p['api'] == true) Padding(padding: const EdgeInsets.only(right: 6), child: _Pill('API', _C.ok)),
                          IconButton(
                            onPressed: () async {
                              await act(() => store.call('DELETE', '/api/planner/profiles/${Uri.encodeComponent('${p['id']}')}'));
                              setState(() {});
                            },
                            icon: ZIcon(ZIcons.close, size: 16, color: Z.textDim),
                            tooltip: 'Remove ${p['handle']}',
                          ),
                        ],
                      ),
                    ),
                  Row(
                    children: [
                      DropdownButton<String>(
                        value: platforms['${b['id']}'] ?? 'instagram',
                        dropdownColor: _C.raised,
                        underline: const SizedBox.shrink(),
                        style: Z.t(14),
                        items: [for (final e in _platform.entries) DropdownMenuItem(value: e.key, child: Text(e.value.$2))],
                        onChanged: (v) => setState(() => platforms['${b['id']}'] = v ?? 'instagram'),
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: TextField(
                          controller: handles.putIfAbsent('${b['id']}', TextEditingController.new),
                          style: Z.t(14.5),
                          decoration: _input('@handle or page name'),
                        ),
                      ),
                      const SizedBox(width: 8),
                      _Btn('Add', compact: true, onTap: () async {
                        final h = handles['${b['id']}']!.text.trim();
                        if (h.isEmpty) return;
                        if (await act(() => store.call('POST', '/api/planner/profiles', {'brandId': b['id'], 'platform': platforms['${b['id']}'] ?? 'instagram', 'handle': h}))) {
                          handles['${b['id']}']!.clear();
                          setState(() {});
                        }
                      }),
                    ],
                  ),
                ],
              ),
            ),
          ],
          Row(
            children: [
              Expanded(child: TextField(controller: newBrand, style: Z.t(15), decoration: _input('New brand name'))),
              const SizedBox(width: 8),
              _Btn('Add brand', onTap: () async {
                final n = newBrand.text.trim();
                if (n.isEmpty) return;
                const colors = ['#5b8cff', '#2bb5a0', '#e5733a', '#b67cff', '#e05d8c', '#d6a72b'];
                if (await act(() => store.call('POST', '/api/planner/brands', {'name': n, 'color': colors[brands.length % colors.length]}))) {
                  newBrand.clear();
                  setState(() {});
                }
              }),
            ],
          ),
        ],
      ),
    );
  }
}

// ======================================================================
// Stats
// ======================================================================

class StatsPage extends StatefulWidget {
  const StatsPage({super.key, required this.store});
  final Store store;
  @override
  State<StatsPage> createState() => _StatsPageState();
}

class _StatsPageState extends State<StatsPage> with _Loads<StatsPage> {
  @override
  Store get store => widget.store;
  String? brand;
  int days = 28;

  @override
  Future<Json> fetch() async {
    final bq = brand == null ? '' : '&brand=${Uri.encodeComponent(brand!)}';
    final res = await Future.wait([
      store.call('GET', '/api/stats?days=$days$bq'),
      store.call('GET', '/api/stats/posts?days=$days$bq').catchError((_) => {'posts': []}),
    ]);
    final out = Map<String, dynamic>.from(asJson(res[0]));
    out['postStats'] = asList(asJson(res[1])['posts']);
    return out;
  }

  void _set(VoidCallback change) {
    setState(change);
    reload();
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final d = data;
    final profiles = asList(d?['profiles']);
    num sum(String k) => profiles.fold<num>(0, (a, p) => a + ((p[k] as num?) ?? 0));
    final followers = sum('followers'), change = sum('followersChange'), views = sum('views'), viewsBefore = sum('viewsBefore');
    final eng = sum('engagement'), engBefore = sum('engagementBefore'), posts = sum('posts');
    final perDay = <String, double>{};
    for (final p in profiles) {
      for (final s in asList(p['series'])) {
        perDay['${s['day']}'] = (perDay['${s['day']}'] ?? 0) + ((s['views'] as num?) ?? 0).toDouble();
      }
    }
    final today = DateTime.now();
    final dayKeys = [for (var i = days - 1; i >= 0; i--) DateFormat('yyyy-MM-dd').format(today.subtract(Duration(days: i)))];
    final top = [
      for (final p in profiles)
        for (final t in asList(p['top'])) {...t, 'platform': p['platform']},
    ]..sort((a, b) => ((b['views'] as num?) ?? 0).compareTo((a['views'] as num?) ?? 0));
    final updated = profiles.map((p) => (p['updatedAt'] as num?) ?? 0).fold<num>(0, max);
    return _Page(
      title: 'Stats',
      onRefresh: reload,
      error: error,
      loading: d == null,
      actions: [
        _Btn('Update now', icon: '<path d="M20 11a8 8 0 1 0-2.3 5.7M20 4v7h-7"/>', primary: true, compact: true, onTap: d == null ? null : () => act(() => store.call('POST', '/api/stats/refresh'), done: 'Asked Social to read every profile now.')),
      ],
      filters: d != null ? [
              _Chips(
                items: [(null, 'All brands', null), for (final b in asList(d['brands'])) ('${b['id']}', '${b['name']}', _hex(b['color']))],
                selected: brand,
                onPick: (v) => _set(() => brand = v),
              ),
              const SizedBox(height: 10),
              _Seg(items: const [('7', '7 days'), ('28', '28 days'), ('90', '90 days')], selected: '$days', onPick: (v) => _set(() => days = int.parse(v))),
              const SizedBox(height: 12),
      ] : const [],
      children: d == null
          ? const []
          : [
              Text(updated > 0 ? 'Last figures ${_ago(updated)}.' : 'No figures yet.', style: Z.t(13.5, color: Z.textDim)),
              const SizedBox(height: 12),
              _kpis(context, [
                _Kpi('Followers', _num(followers), change == 0 ? 'no change' : '${change > 0 ? '+' : ''}${_num(change)} in $days days', noteColor: change > 0 ? _C.ok : (change < 0 ? _C.bad : Z.textFaint)),
                _Kpi('Views', _num(views), _delta(views, viewsBefore), noteColor: _deltaColor(views, viewsBefore)),
                _Kpi('Engagement', _num(eng), _delta(eng, engBefore), noteColor: _deltaColor(eng, engBefore)),
                _Kpi('Posts', _num(posts), 'in the last $days days'),
              ]),
              if (profiles.isEmpty)
                _empty('No profiles yet', 'Add each brand\'s profiles in the Planner, under Brands.')
              else
                _Card(
                  padding: const EdgeInsets.fromLTRB(14, 14, 14, 4),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      _Heading('Profiles', side: '$days-day totals'),
                      for (final p in profiles)
                        Container(
                          padding: const EdgeInsets.symmetric(vertical: 10),
                          decoration: BoxDecoration(border: Border(top: BorderSide(color: _C.border))),
                          child: Row(
                            children: [
                              _Platform('${p['platform']}', size: 24),
                              const SizedBox(width: 10),
                              Expanded(
                                child: Column(
                                  crossAxisAlignment: CrossAxisAlignment.start,
                                  children: [
                                    Text('${p['handle']}', style: Z.t(14.5, weight: FontWeight.w500), overflow: TextOverflow.ellipsis),
                                    Text('${p['brand'] ?? ''}', style: Z.t(12.5, color: Z.textFaint)),
                                  ],
                                ),
                              ),
                              Column(
                                crossAxisAlignment: CrossAxisAlignment.end,
                                children: [
                                  Text(_num(p['followers']), style: Z.t(14.5, weight: FontWeight.w500)),
                                  Text.rich(
                                    TextSpan(children: [
                                      if (p['followersChange'] != null)
                                        TextSpan(
                                          text: '${(p['followersChange'] as num) >= 0 ? '+' : ''}${_num(p['followersChange'])} · ',
                                          style: Z.t(12.5, color: (p['followersChange'] as num) > 0 ? _C.ok : ((p['followersChange'] as num) < 0 ? _C.bad : Z.textFaint)),
                                        ),
                                      TextSpan(text: '${_num(p['views'])} views'),
                                    ]),
                                    style: Z.t(12.5, color: Z.textFaint),
                                  ),
                                ],
                              ),
                              const SizedBox(width: 12),
                              _Spark([for (final s in asList(p['series'])) ((s['views'] as num?) ?? 0).toDouble()]),
                            ],
                          ),
                        ),
                    ],
                  ),
                ),
              if (profiles.isNotEmpty)
                _Card(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      const _Heading('Views by day', side: 'all chosen profiles'),
                      _Bars([for (final k in dayKeys) perDay[k] ?? 0], left: DateFormat('d MMM').format(DateTime.parse(dayKeys.first)), labels: [for (final k in dayKeys) _chartDay(k)], name: 'views', line: true),
                    ],
                  ),
                ),
              if (asList(d['postStats']).isNotEmpty)
                _Card(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      const _Heading('Post performance & proof', side: 'per-post metrics'),
                      for (final ps in asList(d['postStats']).take(10))
                        Padding(
                          padding: const EdgeInsets.symmetric(vertical: 7),
                          child: Row(
                            children: [
                              Expanded(
                                child: Column(
                                  crossAxisAlignment: CrossAxisAlignment.start,
                                  children: [
                                    Text('${ps['title'] ?? ''}', style: Z.t(14, weight: FontWeight.w500), maxLines: 1, overflow: TextOverflow.ellipsis),
                                    const SizedBox(height: 3),
                                    Wrap(
                                      spacing: 6,
                                      runSpacing: 4,
                                      crossAxisAlignment: WrapCrossAlignment.center,
                                      children: [
                                        if (ps['publishedVia'] != null)
                                          _Pill(ps['publishedVia'] == 'api' ? 'API' : (ps['publishedVia'] == 'pc' ? 'PC' : 'Browser'), Z.textDim),
                                        if (ps['proofUrl'] != null) _Pill('Proof ✓', _C.ok),
                                        if (ps['holdRate3s'] != null)
                                          Text('${(ps['holdRate3s'] as num).toStringAsFixed(0)}% 3s hold', style: Z.t(12, color: Z.textDim)),
                                        if (ps['avgWatchSec'] != null)
                                          Text('${(ps['avgWatchSec'] as num).toStringAsFixed(1)}s avg', style: Z.t(12, color: Z.textDim)),
                                      ],
                                    ),
                                  ],
                                ),
                              ),
                              const SizedBox(width: 8),
                              Column(
                                crossAxisAlignment: CrossAxisAlignment.end,
                                children: [
                                  Text('${_num(ps['views'])} views', style: Z.t(13.5, weight: FontWeight.w500)),
                                  if (ps['likes'] != null) Text('${_num(ps['likes'])} likes', style: Z.t(12, color: Z.textFaint)),
                                ],
                              ),
                            ],
                          ),
                        ),
                    ],
                  ),
                ),
              if (top.isNotEmpty)
                _Card(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      const _Heading('Top posts', side: 'by views'),
                      for (final t in top.take(8))
                        Padding(
                          padding: const EdgeInsets.symmetric(vertical: 6),
                          child: Row(
                            children: [
                              _Platform('${t['platform']}', size: 18),
                              const SizedBox(width: 10),
                              Expanded(child: Text('${t['title'] ?? t['url'] ?? ''}', style: Z.t(14), maxLines: 1, overflow: TextOverflow.ellipsis)),
                              const SizedBox(width: 8),
                              Text('${_num(t['views'])} views', style: Z.t(13, color: Z.textDim)),
                            ],
                          ),
                        ),
                    ],
                  ),
                ),
            ],
    );
  }
}

// ======================================================================
// Projects
// ======================================================================

class ProjectsPage extends StatefulWidget {
  const ProjectsPage({super.key, required this.store});
  final Store store;
  @override
  State<ProjectsPage> createState() => _ProjectsPageState();
}

class _ProjectsPageState extends State<ProjectsPage> with _Loads<ProjectsPage> {
  @override
  Store get store => widget.store;
  String? project;

  @override
  Future<Json> fetch() async => asJson(await store.call('GET', '/api/projects'));

  List<Json> get projects => asList(data?['projects']);
  Json? get current => projects.where((p) => p['id'] == project).firstOrNull ?? projects.firstOrNull;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final d = data;
    final p = current;
    final items = asList(d?['items']).where((i) => i['projectId'] == p?['id']).toList();
    final errors = items.where((i) => i['kind'] == 'error' && i['stage'] != 'resolved' && i['stage'] != 'live' && i['stage'] == 'inbox').toList();
    final waiting = items.where((i) => i['stage'] == 'approval').toList();
    final board = items.where((i) => !errors.contains(i) && i['stage'] != 'resolved').toList();
    final wide = MediaQuery.of(context).size.width >= 900;
    return _Page(
      title: 'Projects',
      onRefresh: reload,
      error: error,
      loading: d == null,
      actions: [
        _Btn('Project', icon: ZIcons.plus, compact: true, onTap: d == null ? null : () => _projectSheet(null)),
        _Btn('New item', icon: ZIcons.plus, primary: true, compact: true, onTap: p == null ? null : () => _itemSheet(null)),
      ],
      filters: p != null ? [
              _OnPage(SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    for (final x in projects)
                      GestureDetector(
                        onTap: () => setState(() => project = '${x['id']}'),
                        onLongPress: () => _projectSheet(x),
                        child: Container(
                          width: 220,
                          margin: const EdgeInsets.only(right: 10),
                          padding: const EdgeInsets.all(12),
                          decoration: BoxDecoration(color: _C.panel, borderRadius: BorderRadius.circular(17), border: Border.all(color: x['id'] == p['id'] ? _C.accent : _C.border, width: x['id'] == p['id'] ? 1.5 : 1)),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Row(
                                children: [
                                  Expanded(child: Text('${x['name']}', style: Z.t(15, weight: FontWeight.w600), overflow: TextOverflow.ellipsis)),
                                  if (((x['errors'] as num?) ?? 0) > 0) _Pill('${x['errors']} error${x['errors'] == 1 ? '' : 's'}', _C.bad),
                                ],
                              ),
                              const SizedBox(height: 6),
                              Text('${x['open'] ?? 0} open · ${x['worker']?['name'] ?? 'no bot yet'}', style: Z.t(13, color: Z.textDim)),
                            ],
                          ),
                        ),
                      ),
                  ],
                ),
              )),
              const _OnPage(SizedBox(height: 12)),
              _OnPage(Row(
                children: [
                  const Spacer(),
                  _Btn('Edit ${p['name']}', compact: true, onTap: () => _projectSheet(p)),
                ],
              )),
              const _OnPage(SizedBox(height: 12)),
      ] : const [],
      children: d == null
          ? const []
          : p == null
          ? [_empty('No projects yet', 'Connect a repository to start.', action: 'Add project', onAction: () => _projectSheet(null))]
          : [
              if (waiting.isNotEmpty)
                _Banner(
                  tone: _C.warn,
                  text: '${waiting.length} ${waiting.length == 1 ? 'item waits' : 'items wait'} for your approval. Look at the research or prototype, then approve the build.',
                  action: 'Review',
                  onAction: () => _itemSheet(waiting.first),
                ),
              if (errors.isNotEmpty)
                _Card(
                  border: _C.bad.withValues(alpha: .4),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      _Heading('Errors', side: '${errors.length} new'),
                      for (final e in errors)
                        Padding(
                          padding: const EdgeInsets.only(top: 6),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text('${e['title']}', style: Z.t(14.5, weight: FontWeight.w500)),
                              const SizedBox(height: 3),
                              Text('${((e['count'] as num?) ?? 1) > 1 ? '${e['count']} times · ' : ''}last ${_ago(e['lastSeen'] ?? e['updatedAt'])}', style: Z.t(12.5, color: Z.textFaint)),
                              const SizedBox(height: 8),
                              Row(
                                children: [
                                  _Btn('Hand to ${p['worker']?['name'] ?? 'bot'}', compact: true, onTap: () => _start(e)),
                                  const SizedBox(width: 8),
                                  _Btn('Open', compact: true, onTap: () => _itemSheet(e)),
                                ],
                              ),
                            ],
                          ),
                        ),
                    ],
                  ),
                ),
              if (board.isEmpty)
                _empty('Nothing on the board', 'Add an idea, a bug or a task. ${p['worker']?['name'] ?? 'The bot'} researches it and makes a prototype first.')
              else if (wide)
                SizedBox(
                  height: 420,
                  child: ListView(
                    scrollDirection: Axis.horizontal,
                    children: [
                      for (final s in _stages.keys.where((s) => s != 'resolved'))
                        Container(
                          width: 230,
                          margin: const EdgeInsets.only(right: 10),
                          padding: const EdgeInsets.all(10),
                          decoration: BoxDecoration(color: _C.panel, borderRadius: BorderRadius.circular(Z.rLg), border: Border.all(color: _C.border), boxShadow: Z.shadowCard),
                          child: ListView(
                            children: [
                              _Heading(_stages[s]!, side: '${board.where((i) => i['stage'] == s).length}'),
                              ...board.where((i) => i['stage'] == s).map(_itemCard),
                            ],
                          ),
                        ),
                    ],
                  ),
                )
              else
                for (final s in _stages.keys.where((s) => s != 'resolved' && board.any((i) => i['stage'] == s))) ...[
                  Padding(padding: EdgeInsets.fromLTRB(2, 6, 2, 8), child: Text('${_stages[s]!.toUpperCase()} · ${board.where((i) => i['stage'] == s).length}', style: Z.t(12, color: Z.textFaint, weight: FontWeight.w600, spacing: .4))),
                  ...board.where((i) => i['stage'] == s).map(_itemCard),
                ],
            ],
    );
  }

  String _by(Json i) => i['createdBy'] == 'owner' ? 'You' : (i['createdBy'] == 'monitor' ? 'Site check' : '${store.bot(i['createdBy'] as String?)?['name'] ?? 'a bot'}');

  Widget _itemCard(Json i) {
    final kind = '${i['kind']}';
    final tone = switch (kind) { 'bug' || 'error' => _C.bad, 'improvement' => _C.ok, _ => Z.textDim };
    return _Card(
      margin: const EdgeInsets.only(bottom: 8),
      padding: const EdgeInsets.all(12),
      onTap: () => _itemSheet(i),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Wrap(spacing: 6, children: [_Pill(kind[0].toUpperCase() + kind.substring(1), tone), if (i['approved'] == true) _Pill('Approved', _C.ok)]),
          const SizedBox(height: 6),
          Text('${i['title']}', style: Z.t(14.5, weight: FontWeight.w500)),
          const SizedBox(height: 4),
          Text('${_by(i)} · ${_ago(i['updatedAt'])}', style: Z.t(12.5, color: Z.textFaint)),
        ],
      ),
    );
  }

  Future<void> _start(Json i) async {
    try {
      final r = asJson(await store.call('POST', '/api/work/${Uri.encodeComponent('${i['id']}')}/start'));
      if (mounted) _toast(context, 'Handed to ${r['bot'] ?? 'the bot'}.');
      await reload();
    } catch (e) {
      if (mounted) _toast(context, '$e');
    }
  }

  Future<void> _itemSheet(Json? i) async {
    final p = current;
    if (p == null) return;
    final title = TextEditingController(text: '${i?['title'] ?? ''}');
    final detail = TextEditingController(text: '${i?['detail'] ?? ''}');
    final link = TextEditingController(text: '${i?['link'] ?? ''}');
    var kind = '${i?['kind'] ?? 'task'}';
    var stage = '${i?['stage'] ?? 'inbox'}';
    final path = i == null ? '' : '/api/work/${Uri.encodeComponent('${i['id']}')}';
    Map<String, dynamic> fields() => {'title': title.text.trim(), 'kind': kind, 'detail': detail.text, 'link': link.text.trim().isEmpty ? null : link.text.trim()};

    Future<void> run(BuildContext context, Future<void> Function() change, String? done) async {
      if (title.text.trim().isEmpty) return _toast(context, 'Give it a title.');
      final nav = Navigator.of(context);
      if (await act(change, done: done)) nav.pop();
    }

    await _sheet<void>(
      context,
      title: i == null ? 'New item in ${p['name']}' : 'Item',
      body: (context, setState) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _Field('Title', title, hint: 'What should change'),
          _Select<String>('Kind', value: kind, items: const [('task', 'Task'), ('improvement', 'Improvement'), ('bug', 'Bug'), ('error', 'Error')], onChanged: (v) => setState(() => kind = v)),
          _Field('Details', detail, hint: 'What you want, why, and anything the bot should know', lines: 3),
          if (i != null) ...[
            Text('Stage', style: Z.t(13, color: Z.textDim, weight: FontWeight.w500)),
            const SizedBox(height: 6),
            Wrap(
              spacing: 6,
              runSpacing: 6,
              children: [
                for (final e in _stages.entries)
                  GestureDetector(
                    onTap: () => setState(() => stage = e.key),
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
                      decoration: BoxDecoration(
                        color: stage == e.key ? _C.accent.withValues(alpha: .15) : Colors.transparent,
                        borderRadius: BorderRadius.circular(7),
                        border: Border.all(color: stage == e.key ? _C.accent : _C.border2),
                      ),
                      child: Text(e.value, style: Z.t(13, color: stage == e.key ? Z.text : Z.textDim)),
                    ),
                  ),
              ],
            ),
            const SizedBox(height: 6),
            Text('Moving it to Building approves the build.', style: Z.t(12.5, color: Z.textFaint)),
            const SizedBox(height: 14),
          ],
          _Field('Link', link, hint: 'Prototype, pull request or report'),
          Container(
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(color: _C.raised, borderRadius: BorderRadius.circular(8)),
            child: Text(
              i == null
                  ? 'It starts in the Inbox. Hand it to ${p['worker']?['name'] ?? 'a bot'} and it does the research and a prototype first, then waits for your approval.'
                  : 'Worked on by ${p['worker']?['name'] ?? 'no bot yet'}. ${i['approved'] == true ? 'You approved the build.' : 'Not approved to build yet.'}',
              style: Z.t(13.5, color: Z.textDim, height: 1.45),
            ),
          ),
        ],
      ),
      actions: (context, setState) => [
        if (i != null)
          _Btn('Delete', danger: true, onTap: () async {
            final nav = Navigator.of(context);
            if (!await _confirm(context, 'Delete this item?')) return;
            if (await act(() => store.call('DELETE', path))) nav.pop();
          }),
        if (i != null && const ['inbox', 'research', 'prototype', 'building'].contains(i['stage']))
          _Btn('Hand to ${p['worker']?['name'] ?? 'bot'}', onTap: () => run(context, () async {
            await store.call('PATCH', path, fields());
            await store.call('POST', '$path/start');
          }, 'Handed over.')),
        if (i?['stage'] == 'approval')
          _Btn('Approve & build', primary: true, onTap: () => run(context, () async {
            await store.call('PATCH', path, {...fields(), 'stage': 'building'});
            await store.call('POST', '$path/start');
          }, 'Approved. The build starts.'))
        else if (i?['stage'] == 'review')
          _Btn('Mark live', primary: true, onTap: () => run(context, () => store.call('PATCH', path, {...fields(), 'stage': 'live'}), 'Marked live.'))
        else
          _Btn(i == null ? 'Add item' : 'Save', primary: true, onTap: () => run(context, () => i == null ? store.call('POST', '/api/projects/${Uri.encodeComponent('${p['id']}')}/items', fields()) : store.call('PATCH', path, {...fields(), 'stage': stage}), null)),
      ],
    );
  }

  Future<void> _projectSheet(Json? x) async {
    final name = TextEditingController(text: '${x?['name'] ?? ''}');
    final repo = TextEditingController(text: '${x?['repo'] ?? ''}');
    final site = TextEditingController(text: '${x?['site'] ?? ''}');
    final notes = TextEditingController(text: '${x?['notes'] ?? ''}');
    var bot = '${x?['botId'] ?? ''}';
    var monitor = x?['monitor'] == true;
    await _sheet<void>(
      context,
      title: x == null ? 'New project' : '${x['name']}',
      body: (context, setState) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _Field('Name', name),
          _Field('Repository', repo, hint: 'owner/name'),
          _Field('Site', site, hint: 'https://…'),
          _Select<String>('Worked on by', value: store.bots.any((b) => b['id'] == bot) ? bot : '', items: [('', 'No bot yet'), for (final b in store.bots) ('${b['id']}', '${b['name']}')], onChanged: (v) => setState(() => bot = v)),
          Row(
            children: [
              Expanded(child: Text('Check the site every 5 minutes and file an error when it is down', style: Z.t(14, height: 1.4))),
              Switch(value: monitor, activeTrackColor: _C.accent, onChanged: (v) => setState(() => monitor = v)),
            ],
          ),
          const SizedBox(height: 10),
          _Field('Notes for the bot', notes, lines: 3),
        ],
      ),
      actions: (context, setState) => [
        if (x != null)
          _Btn('Delete', danger: true, onTap: () async {
            final nav = Navigator.of(context);
            if (!await _confirm(context, 'Delete ${x['name']} and all its items?')) return;
            if (await act(() => store.call('DELETE', '/api/projects/${Uri.encodeComponent('${x['id']}')}'))) {
              project = null;
              nav.pop();
            }
          }),
        _Btn(x == null ? 'Add project' : 'Save', primary: true, onTap: () async {
          if (name.text.trim().isEmpty) return _toast(context, 'Give the project a name.');
          final nav = Navigator.of(context);
          final v = {'name': name.text.trim(), 'repo': repo.text.trim().isEmpty ? null : repo.text.trim(), 'site': site.text.trim().isEmpty ? null : site.text.trim(), 'notes': notes.text, 'botId': bot.isEmpty ? null : bot, 'monitor': monitor};
          if (await act(() => x == null ? store.call('POST', '/api/projects', v) : store.call('PATCH', '/api/projects/${Uri.encodeComponent('${x['id']}')}', v))) nav.pop();
        }),
      ],
    );
  }
}

// ======================================================================
// Ads
// ======================================================================

class AdsPage extends StatefulWidget {
  const AdsPage({super.key, required this.store, required this.onOpenBot});
  final Store store;
  final void Function(String botId) onOpenBot;
  @override
  State<AdsPage> createState() => _AdsPageState();
}

class _AdsPageState extends State<AdsPage> with _Loads<AdsPage> {
  @override
  Store get store => widget.store;
  int days = 30;

  @override
  Future<Json> fetch() async {
    final res = await Future.wait([
      store.call('GET', '/api/ads?days=$days'),
      store.call('GET', '/api/ads/plans').catchError((_) => <String, dynamic>{'plans': []}),
    ]);
    return {...asJson(res[0]), 'plans': asList(asJson(res[1])['plans'])};
  }

  Future<void> _decidePlan(String id, String decision) => act(
    () => store.call('POST', '/api/ads/plans/${Uri.encodeComponent(id)}/decide', {'decision': decision}),
    done: decision == 'approve' ? 'Approved. The campaign is created paused.' : 'Declined.',
  );

  Widget _pill(String text, {Color? color}) => Container(
    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
    decoration: BoxDecoration(
      borderRadius: BorderRadius.circular(999),
      border: Border.all(color: color ?? Z.line),
    ),
    child: Text(text, style: Z.t(11, color: color ?? Z.textDim, weight: FontWeight.w500)),
  );

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final d = data;
    final accounts = asList(d?['accounts']);
    final cur = '${accounts.firstOrNull?['currency'] ?? 'USD'}';
    final t = asJson(d?['totals']), b = asJson(d?['before']);
    final hasAdsBot = store.bots.any((x) => RegExp(r'\bads?\b', caseSensitive: false).hasMatch('${x['name']}'));
    final requests = asList(d?['requests']).where((r) => r['status'] == 'pending').toList();
    final daily = asList(d?['daily']);
    final plans = asList(d?['plans']);
    return _Page(
      title: 'Ads',
      onRefresh: reload,
      error: error,
      loading: d == null,
      actions: [
        _Btn('Account', icon: ZIcons.plus, compact: true, onTap: d == null ? null : () => _accountSheet(null)),
        _Btn('Update', icon: '<path d="M20 11a8 8 0 1 0-2.3 5.7M20 4v7h-7"/>', primary: true, compact: true, onTap: accounts.isEmpty ? null : () => act(() => store.call('POST', '/api/ads/refresh'), done: 'Asked for fresh figures.')),
      ],
      filters: accounts.isNotEmpty ? [
                _Seg(items: const [('7', '7 days'), ('30', '30 days'), ('90', '90 days')], selected: '$days', onPick: (v) {
                  setState(() => days = int.parse(v));
                  reload();
                }),
                const SizedBox(height: 12),
      ] : const [],
      children: d == null
          ? const []
          : [
              Text('Campaign changes require approval.', style: Z.t(13.5, color: Z.textDim, height: 1.4)),
              const SizedBox(height: 12),
              if (!hasAdsBot && accounts.isNotEmpty)
                _Banner(
                  tone: _C.accent,
                  text: 'Social currently reads ad results.',
                  action: 'Create Ads bot',
                  onAction: () => act(() async {
                    final made = asJson(await store.call('POST', '/api/bots', {'name': 'Ads', 'color': '#f0883e', 'shape': 'orb'}));
                    store.upsertBot(made);
                    await store.call('PATCH', '/api/ads/settings', {'bot': made['id']});
                  }, done: 'Ads bot made. It reads the ad figures from now on.'),
                ),
              for (final a in asList(d['alerts']).where((a) => requests.isEmpty || !'${a['text']}'.contains('change request')))
                _Banner(tone: switch ('${a['tone']}') { 'danger' => _C.bad, 'accent' => _C.accent, _ => _C.warn }, text: '${a['text']}'),
              if (accounts.isEmpty)
                _empty('No ad accounts yet', 'Connect an account to view results.', action: 'Add ad account', onAction: () => _accountSheet(null))
              else ...[
                _kpis(context, [
                  _Kpi('Spend', _money(t['spend'], cur), _delta(t['spend'] as num?, b['spend'] as num?), noteColor: Z.textFaint),
                  _Kpi('Results', _num(t['results']), t['costPerResult'] == null ? '' : '${_money(t['costPerResult'], cur)} each'),
                  _Kpi('Clicks', _num(t['clicks']), t['ctr'] == null ? '' : 'CTR ${t['ctr']}%'),
                  if (t['roas'] != null)
                    _Kpi('Return on spend', '${(t['roas'] as num).toStringAsFixed(2)}×', '${_money(t['revenue'], cur)} revenue')
                  else
                    _Kpi('Cost per click', _money(t['cpc'], cur), '${_num(t['impressions'])} impressions'),
                ]),
                if (requests.isNotEmpty)
                  _Card(
                    border: _C.warn.withValues(alpha: .45),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        _Heading('Change requests', side: '${requests.length} waiting'),
                        for (final r in requests)
                          Padding(
                            padding: const EdgeInsets.only(top: 4, bottom: 8),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text('${r['action']}${r['campaign'] != null ? ' · ${r['campaign']}' : ''}', style: Z.t(14.5, weight: FontWeight.w600)),
                                if ('${r['detail'] ?? ''}'.isNotEmpty) Padding(padding: EdgeInsets.only(top: 4), child: Text('${r['detail']}', style: Z.t(13.5, color: Z.textDim, height: 1.4))),
                                const SizedBox(height: 4),
                                Text('${store.bot(r['createdBy'] as String?)?['name'] ?? 'a bot'} · ${_ago(r['createdAt'])}', style: Z.t(12.5, color: Z.textFaint)),
                                const SizedBox(height: 8),
                                Row(
                                  children: [
                                    _Btn('Decline', compact: true, onTap: () => _decide(r, 'decline')),
                                    const SizedBox(width: 8),
                                    _Btn('Approve', compact: true, primary: true, onTap: () => _decide(r, 'approve')),
                                  ],
                                ),
                              ],
                            ),
                          ),
                      ],
                    ),
                  ),
                if (daily.isNotEmpty)
                  _Card(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        const _Heading('Daily spend'),
                        _Bars(
                          [for (final x in daily) ((x['spend'] as num?) ?? 0).toDouble()],
                          left: daily.first['day'] == null ? '' : DateFormat('d MMM').format(DateTime.parse('${daily.first['day']}')),
                          labels: [for (final x in daily) _chartDay(x['day'])],
                          name: 'spent',
                          format: (v) => _money(v, cur),
                          extra: {
                            if (daily.any((x) => x['clicks'] != null)) 'Clicks': [for (final x in daily) _plainNum(x['clicks'] ?? 0)],
                            if (daily.any((x) => x['impressions'] != null)) 'Impressions': [for (final x in daily) _plainNum(x['impressions'] ?? 0)],
                          },
                        ),
                      ],
                    ),
                  ),
                for (final a in accounts) _accountCard(a),
              ],
              _section('Ad plans', 'Approval required', [
                if (plans.isEmpty)
                  _note('Approved campaigns start paused.')
                else
                  for (final p in plans.take(8))
                    Padding(
                      padding: const EdgeInsets.only(bottom: 12),
                      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                        Row(children: [
                          Expanded(
                            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                              Text('${p['name']}', style: Z.t(14.5, weight: FontWeight.w500)),
                              Text('${'${p['platform'] ?? 'meta'}'.toUpperCase()} · Daily limit ${_money(p['dailyBudgetProposed'] ?? 0, '${p['currency'] ?? 'USD'}')}', style: Z.t(12.5, color: Z.textDim)),
                            ]),
                          ),
                          _pill('${p['status']}', color: p['status'] == 'pending_approval' ? _C.warn : _C.ok),
                        ]),
                        if (p['status'] == 'pending_approval')
                          Padding(
                            padding: const EdgeInsets.only(top: 8),
                            child: Row(children: [
                              _Btn('Approve (paused)', primary: true, compact: true, onTap: () => _decidePlan('${p['id']}', 'approve')),
                              const SizedBox(width: 8),
                              _Btn('Decline', compact: true, onTap: () => _decidePlan('${p['id']}', 'decline')),
                            ]),
                          ),
                      ]),
                    ),
              ]),
            ],
    );
  }

  Future<void> _decide(Json r, String decision) async {
    final yes = decision == 'approve';
    if (!await _confirm(context, yes ? 'Approve "${r['action']}"? The bot then makes exactly this change.' : 'Decline "${r['action']}"?', yes: yes ? 'Approve' : 'Decline')) return;
    await act(() => store.call('POST', '/api/ads/requests/${Uri.encodeComponent('${r['id']}')}', {'decision': decision}), done: yes ? 'Approved. The bot makes the change.' : 'Declined.');
  }

  Widget _accountCard(Json a) {
    final cur = '${a['currency'] ?? 'USD'}';
    final budget = a['budget'] as num?;
    final month = (a['monthSpend'] as num?) ?? 0;
    final camps = asList(a['campaigns']);
    return _Card(
      onTap: () => _accountSheet(a),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Container(
                width: 22,
                height: 22,
                alignment: Alignment.center,
                decoration: BoxDecoration(color: a['platform'] == 'google' ? const Color(0xFF34A853) : const Color(0xFF1877F2), borderRadius: BorderRadius.circular(5)),
                child: Text(a['platform'] == 'google' ? 'G' : 'M', style: Z.t(12, color: Colors.white, weight: FontWeight.w700)),
              ),
              const SizedBox(width: 10),
              Expanded(child: Text('${a['name']}', style: Z.t(15, weight: FontWeight.w600))),
              Text('${_money(month, cur)} this month', style: Z.t(13.5, color: Z.textDim)),
            ],
          ),
          if (budget != null && budget > 0) ...[
            const SizedBox(height: 10),
            Text('${_money(month, cur)} of ${_money(budget, cur)} budget', style: Z.t(13, color: Z.textDim)),
            const SizedBox(height: 6),
            ClipRRect(
              borderRadius: BorderRadius.circular(3),
              child: LinearProgressIndicator(
                value: (month / budget).clamp(0, 1).toDouble(),
                minHeight: 6,
                backgroundColor: _C.raised,
                color: month >= budget ? _C.bad : (month >= budget * .9 ? _C.warn : _C.accent),
              ),
            ),
          ],
          if (camps.isNotEmpty) const SizedBox(height: 10),
          for (final c in camps)
            Container(
              padding: const EdgeInsets.symmetric(vertical: 8),
              decoration: BoxDecoration(border: Border(top: BorderSide(color: _C.border))),
              child: Row(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text('${c['name']}', style: Z.t(14), overflow: TextOverflow.ellipsis),
                        Text('${_num(c['results'])} results · ${c['costPerResult'] == null ? '–' : _money(c['costPerResult'], cur)} each', style: Z.t(12.5, color: Z.textFaint)),
                      ],
                    ),
                  ),
                  if (c['status'] != null) ...[_Pill('${c['status']}', RegExp('active', caseSensitive: false).hasMatch('${c['status']}') ? _C.ok : Z.textDim), SizedBox(width: 8)],
                  Text(_money(c['spend'], cur), style: Z.t(14, weight: FontWeight.w500)),
                ],
              ),
            ),
        ],
      ),
    );
  }

  Future<void> _accountSheet(Json? x) async {
    final name = TextEditingController(text: '${x?['name'] ?? ''}');
    final ref = TextEditingController(text: '${x?['ref'] ?? ''}');
    final budget = TextEditingController(text: x?['budget'] == null ? '' : '${x!['budget']}');
    var platform = '${x?['platform'] ?? 'meta'}';
    var currency = '${x?['currency'] ?? 'USD'}';
    await _sheet<void>(
      context,
      title: x == null ? 'New ad account' : '${x['name']}',
      body: (context, setState) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (x == null) ...[
            _Select<String>('Platform', value: platform, items: const [('meta', 'Meta (Facebook and Instagram)'), ('google', 'Google Ads')], onChanged: (v) => setState(() => platform = v)),
            _Select<String>('Currency', value: currency, items: const [('USD', 'USD'), ('PKR', 'PKR'), ('EUR', 'EUR'), ('GBP', 'GBP'), ('AED', 'AED')], onChanged: (v) => setState(() => currency = v)),
          ],
          _Field('Name', name, hint: 'Main Meta account'),
          _Field('Account id', ref, hint: 'As the ads platform shows it (optional)'),
          _Field('Monthly budget', budget, hint: 'Leave empty for none'),
        ],
      ),
      actions: (context, setState) => [
        if (x != null)
          _Btn('Remove', danger: true, onTap: () async {
            final nav = Navigator.of(context);
            if (!await _confirm(context, 'Remove ${x['name']} and its figures?')) return;
            if (await act(() => store.call('DELETE', '/api/ads/accounts/${Uri.encodeComponent('${x['id']}')}'))) nav.pop();
          }),
        _Btn(x == null ? 'Add account' : 'Save', primary: true, onTap: () async {
          if (name.text.trim().isEmpty) return _toast(context, 'Give the account a name.');
          final nav = Navigator.of(context);
          final v = {'name': name.text.trim(), 'ref': ref.text.trim().isEmpty ? null : ref.text.trim(), 'budget': num.tryParse(budget.text.trim())};
          if (await act(() => x == null ? store.call('POST', '/api/ads/accounts', {...v, 'platform': platform, 'currency': currency}) : store.call('PATCH', '/api/ads/accounts/${Uri.encodeComponent('${x['id']}')}', v))) nav.pop();
        }),
      ],
    );
  }
}


// ======================================================================
// Phase 0 views (ADR 0031): Content, Ads, Websites, Routines.
// Read-and-approve pages; anything else is one sentence to ZevBot in chat.
// ======================================================================

/// A page one level down (Stats, Projects, Ad accounts), with a back bar.
void _openSub(BuildContext context, String title, Widget Function() page) {
  Navigator.of(context).push(
    MaterialPageRoute<void>(
      builder: (ctx) => Scaffold(
        backgroundColor: Z.bgMain,
        appBar: AppBar(
          backgroundColor: Z.bgMain,
          surfaceTintColor: Colors.transparent,
          elevation: 0,
          leading: IconButton(onPressed: () => Navigator.of(ctx).pop(), icon: ZIcon(ZIcons.back, size: 20, color: Z.text), tooltip: 'Back'),
          title: Text(title, style: Z.t(16, weight: FontWeight.w600)),
        ),
        body: page(),
      ),
    ),
  );
}

Widget _note(String text) => Padding(
  padding: const EdgeInsets.only(bottom: 14),
  child: Text(text, style: Z.t(13.5, color: Z.textDim, height: 1.5)),
);

Widget _dot(Color c) => Container(width: 7, height: 7, decoration: BoxDecoration(color: c, shape: BoxShape.circle));

Widget _section(String title, String? side, List<Widget> children, {Widget? action}) => _Card(
  padding: const EdgeInsets.fromLTRB(18, 16, 18, 4),
  child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [_Heading(title, side: side, action: action), ...children]),
);

Map<String, (String, Color)> get _reelStatus => {
  'planned': ('Planned', Z.textDim),
  'rendering': ('Rendering', _C.warn),
  'ready': ('Ready', _C.ok),
  'approved': ('Approved', _C.idle),
  'scheduled': ('Scheduled', _C.idle),
  'published': ('Published', _C.ok),
  'failed': ('Failed', _C.bad),
};

/// A length as a player shows it: 0:08, 12:30, 1:02:05.
String _clock(dynamic s) {
  final n = (s as num).round(), h = n ~/ 3600, m = n ~/ 60 % 60;
  final sec = (n % 60).toString().padLeft(2, '0');
  return h > 0 ? '$h:${m.toString().padLeft(2, '0')}:$sec' : '$m:$sec';
}

class ContentPage extends StatefulWidget {
  const ContentPage({super.key, required this.store, required this.onAsk});
  final Store store;
  final ValueChanged<String> onAsk;
  @override
  State<ContentPage> createState() => _ContentPageState();
}

class _ContentPageState extends State<ContentPage> with _Loads<ContentPage> {
  @override
  Store get store => widget.store;
  String? brand;
  String part = 'videos';

  @override
  Future<Json> fetch() async {
    final now = DateTime.now();
    final today = DateTime(now.year, now.month, now.day);
    final from = today.subtract(const Duration(days: 30)).millisecondsSinceEpoch;
    final to = today.add(const Duration(days: 60)).millisecondsSinceEpoch;
    final res = await Future.wait([
      store.call('GET', '/api/content/overview'),
      store.call('GET', '/api/planner?from=$from&to=$to'),
    ]);
    final out = Map<String, dynamic>.from(asJson(res[0]));
    final pl = asJson(res[1]);
    out['brands'] = asList(pl['brands']);
    out['posts'] = asList(pl['posts']);
    return out;
  }

  void _snack(String text) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text), behavior: SnackBarBehavior.floating));
  }

  Future<void> _videoSheet(Json? v, String brandId, List<Json> styles) async {
    final title = TextEditingController(text: '${v?['title'] ?? ''}');
    var src = '${v?['sourceUrlOrPath'] ?? ''}';
    var fileName = src.split('/').last;
    final youtube = TextEditingController(text: '${v?['youtubeUrl'] ?? ''}');
    final dur = TextEditingController(text: v?['durationSec'] != null ? '${v!['durationSec']}' : '');
    final notes = TextEditingController(text: '${v?['notes'] ?? ''}');
    var kind = '${v?['kind'] ?? 'long_form'}';
    var styleId = v?['styleId'] as String? ?? '';
    var err = '';
    var busy = false;
    await _sheet(
      context,
      title: v == null ? 'Add video' : 'Edit video',
      body: (ctx, set) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (err.isNotEmpty) Padding(padding: EdgeInsets.only(bottom: 10), child: Text(err, style: Z.t(13, color: _C.bad))),
          _Field('Title', title, hint: 'Store Launch Walkthrough'),
          _Select<String>('Kind', value: kind, items: const [('long_form', 'Long video'), ('reel', 'Short'), ('ad', 'Ad')], onChanged: (x) => set(() => kind = x)),
          Padding(
            padding: const EdgeInsets.only(bottom: 14),
            child: Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text('Video file', style: Z.t(13, color: Z.textDim)),
                      const SizedBox(height: 3),
                      Text(fileName.isEmpty ? 'No file yet' : fileName, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(14.5)),
                    ],
                  ),
                ),
                const SizedBox(width: 10),
                _Btn(src.isEmpty ? 'Upload' : 'Replace', compact: true, onTap: busy
                    ? null
                    : () async {
                        final before = fileName;
                        try {
                          final picked = await ImagePicker().pickVideo(source: ImageSource.gallery);
                          final api = store.api;
                          if (picked == null || api is! ZevApi) return;
                          set(() {
                            busy = true;
                            err = '';
                            fileName = 'Uploading ${picked.name}…';
                          });
                          final up = asJson(await api.postBytes('/api/planner/media?name=${Uri.encodeQueryComponent(picked.name)}', await picked.readAsBytes(), 'application/octet-stream'));
                          src = '${up['path'] ?? ''}';
                          fileName = picked.name;
                          if (title.text.isEmpty) title.text = picked.name.replaceAll(RegExp(r'\.[^.]+$'), '').replaceAll(RegExp('[-_]+'), ' ');
                        } catch (e) {
                          fileName = before;
                          err = '$e';
                        }
                        if (ctx.mounted) set(() => busy = false);
                      }),
              ],
            ),
          ),
          _Field('YouTube link', youtube, hint: 'Optional'),
          _Field('Duration (sec)', dur, hint: 'Optional'),
          if (styles.isNotEmpty)
            _Select<String>(
              'Default style',
              value: styleId,
              items: [('', 'None'), ...styles.map((s) => ('${s['id']}', '${s['name']}'))],
              onChanged: (x) => set(() => styleId = x),
            ),
          _Field('Notes', notes, lines: 3),
        ],
      ),
      actions: (ctx, set) => [
        if (v != null)
          _Btn(
            'Delete',
            danger: true,
            onTap: busy
                ? null
                : () async {
                    set(() => busy = true);
                    try {
                      await store.call('DELETE', '/api/content/videos/${v['id']}');
                      if (ctx.mounted) Navigator.pop(ctx);
                      reload();
                    } catch (e) {
                      set(() {
                        busy = false;
                        err = '$e';
                      });
                    }
                  },
          ),
        _Btn(
          v == null ? 'Add video' : 'Save',
          primary: true,
          onTap: busy
              ? null
              : () async {
                  set(() {
                    busy = true;
                    err = '';
                  });
                  try {
                    final payload = {
                      'brandId': brandId,
                      'title': title.text.trim(),
                      'kind': kind,
                      'sourceUrlOrPath': src,
                      'youtubeUrl': youtube.text.trim(),
                      'durationSec': double.tryParse(dur.text.trim()),
                      'styleId': styleId.isEmpty ? null : styleId,
                      'notes': notes.text.trim(),
                    };
                    if (v == null) {
                      await store.call('POST', '/api/content/videos', payload);
                    } else {
                      await store.call('PATCH', '/api/content/videos/${v['id']}', payload);
                    }
                    if (ctx.mounted) Navigator.pop(ctx);
                    reload();
                  } catch (e) {
                    set(() {
                      busy = false;
                      err = '$e';
                    });
                  }
                },
        ),
      ],
    );
  }

  Future<void> _ideaSheet(Json? i, String brandId) async {
    final title = TextEditingController(text: '${i?['title'] ?? ''}');
    final hookType = TextEditingController(text: '${i?['hookType'] ?? ''}');
    final hookText = TextEditingController(text: '${i?['hookText'] ?? ''}');
    final angle = TextEditingController(text: '${i?['angle'] ?? ''}');
    final notes = TextEditingController(text: '${i?['notes'] ?? ''}');
    var status = '${i?['status'] ?? 'idea'}';
    var err = '';
    var busy = false;
    await _sheet(
      context,
      title: i == null ? 'New idea & hook' : 'Edit idea',
      body: (ctx, set) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (err.isNotEmpty) Padding(padding: EdgeInsets.only(bottom: 10), child: Text(err, style: Z.t(13, color: _C.bad))),
          _Field('Title', title, hint: '5-minute store setup'),
          _Field('Hook type', hookType, hint: 'POV, Contrarian, Demo'),
          _Field('Hook line', hookText, hint: 'Opening 3-second hook'),
          _Field('Idea angle', angle, hint: 'Why this angle works'),
          _Select<String>('Status', value: status, items: const [('idea', 'Idea'), ('approved', 'Approved'), ('used', 'Used'), ('archived', 'Archived')], onChanged: (x) => set(() => status = x)),
          _Field('Notes', notes, lines: 2),
        ],
      ),
      actions: (ctx, set) => [
        if (i != null)
          _Btn(
            'Delete',
            danger: true,
            onTap: busy
                ? null
                : () async {
                    set(() => busy = true);
                    try {
                      await store.call('DELETE', '/api/content/ideas/${i['id']}');
                      if (ctx.mounted) Navigator.pop(ctx);
                      reload();
                    } catch (e) {
                      set(() {
                        busy = false;
                        err = '$e';
                      });
                    }
                  },
          ),
        _Btn(
          i == null ? 'Save idea' : 'Save',
          primary: true,
          onTap: busy
              ? null
              : () async {
                  set(() {
                    busy = true;
                    err = '';
                  });
                  try {
                    final payload = {
                      'brandId': brandId,
                      'title': title.text.trim(),
                      'hookType': hookType.text.trim(),
                      'hookText': hookText.text.trim(),
                      'angle': angle.text.trim(),
                      'status': status,
                      'notes': notes.text.trim(),
                    };
                    if (i == null) {
                      await store.call('POST', '/api/content/ideas', payload);
                    } else {
                      await store.call('PATCH', '/api/content/ideas/${i['id']}', payload);
                    }
                    if (ctx.mounted) Navigator.pop(ctx);
                    reload();
                  } catch (e) {
                    set(() {
                      busy = false;
                      err = '$e';
                    });
                  }
                },
        ),
      ],
    );
  }

  Future<void> _styleSheet(Json? s, String brandId) async {
    final r = asJson(s?['rules']);
    final name = TextEditingController(text: '${s?['name'] ?? ''}');
    final desc = TextEditingController(text: '${s?['description'] ?? ''}');
    final pacing = TextEditingController(text: '${r['pacing'] ?? ''}');
    final music = TextEditingController(text: '${r['musicMood'] ?? ''}');
    final captions = TextEditingController(text: '${r['captionsStyle'] ?? ''}');
    final voice = TextEditingController(text: '${r['voice'] ?? ''}');
    final endCard = TextEditingController(text: '${r['endCard'] ?? ''}');
    final custom = TextEditingController(text: (r['customRules'] is List) ? (r['customRules'] as List).join('\n') : '');
    var isDefault = s?['isDefault'] == true;
    var err = '';
    var busy = false;
    await _sheet(
      context,
      title: s == null ? 'New brand style' : '${s['name']}',
      body: (ctx, set) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (err.isNotEmpty) Padding(padding: EdgeInsets.only(bottom: 10), child: Text(err, style: Z.t(13, color: _C.bad))),
          _Field('Style name', name, hint: 'Energetic Promo'),
          _Field('Description', desc, hint: 'Short summary'),
          _Field('Pacing', pacing, hint: 'Fast cuts every 2-3s'),
          _Field('Music mood', music, hint: 'Tension / energetic beat'),
          _Field('Captions style', captions, hint: 'Bold centered dialogue captions'),
          _Field('Voice (ElevenLabs)', voice, hint: 'Voice name or id'),
          _Field('End card', endCard, hint: 'Clear offer CTA'),
          _Field('Custom rules (one per line)', custom, lines: 3),
          SwitchListTile.adaptive(
            contentPadding: EdgeInsets.zero,
            title: Text('Default style for this brand', style: Z.t(14)),
            value: isDefault,
            onChanged: (x) => set(() => isDefault = x),
          ),
        ],
      ),
      actions: (ctx, set) => [
        if (s != null)
          _Btn(
            'Delete',
            danger: true,
            onTap: busy
                ? null
                : () async {
                    set(() => busy = true);
                    try {
                      await store.call('DELETE', '/api/content/styles/${s['id']}');
                      if (ctx.mounted) Navigator.pop(ctx);
                      reload();
                    } catch (e) {
                      set(() {
                        busy = false;
                        err = '$e';
                      });
                    }
                  },
          ),
        _Btn(
          s == null ? 'Save style' : 'Save',
          primary: true,
          onTap: busy
              ? null
              : () async {
                  set(() {
                    busy = true;
                    err = '';
                  });
                  try {
                    final payload = {
                      'brandId': brandId,
                      'name': name.text.trim(),
                      'description': desc.text.trim(),
                      'isDefault': isDefault,
                      'rules': {
                        'pacing': pacing.text.trim(),
                        'musicMood': music.text.trim(),
                        'captionsStyle': captions.text.trim(),
                        'voice': voice.text.trim(),
                        'endCard': endCard.text.trim(),
                        'customRules': custom.text.split('\n').map((e) => e.trim()).where((e) => e.isNotEmpty).toList(),
                      },
                    };
                    if (s == null) {
                      await store.call('POST', '/api/content/styles', payload);
                    } else {
                      await store.call('PATCH', '/api/content/styles/${s['id']}', payload);
                    }
                    if (ctx.mounted) Navigator.pop(ctx);
                    reload();
                  } catch (e) {
                    set(() {
                      busy = false;
                      err = '$e';
                    });
                  }
                },
        ),
      ],
    );
  }

  /// A new short goes to the video editor bot at once: it writes the script and makes it.
  Future<void> _shortSheet(String brandId, String? videoId, List<Json> styles) async {
    final videos = asList(data?['videos']).where((v) => v['brandId'] == brandId && v['kind'] != 'reel').toList();
    final editor = '${asJson(data?['editor'])['name'] ?? 'ZevBot'}';
    final title = TextEditingController(), hook = TextEditingController(), notes = TextEditingController();
    var source = videoId ?? '', styleId = '', err = '', busy = false;
    await _sheet(
      context,
      title: 'Add short',
      body: (ctx, set) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (err.isNotEmpty) Padding(padding: const EdgeInsets.only(bottom: 10), child: Text(err, style: Z.t(13, color: _C.bad))),
          _Select<String>(
            'Promotes',
            value: source,
            items: [('', 'No video, a short of its own'), for (final v in videos) ('${v['id']}', '${v['title']}')],
            onChanged: (x) => set(() => source = x),
          ),
          _Field('What should it say?', notes, lines: 3, hint: 'Optional. $editor writes the script.'),
          _Field('Hook line', hook, hint: 'Optional'),
          _Field('Title', title, hint: 'Optional'),
          if (styles.isNotEmpty)
            _Select<String>('Style', value: styleId, items: [('', 'Brand default'), ...styles.map((s) => ('${s['id']}', '${s['name']}'))], onChanged: (x) => set(() => styleId = x)),
        ],
      ),
      actions: (ctx, set) {
        Future<void> save(bool make) async {
          if (source.isEmpty && notes.text.trim().isEmpty && title.text.trim().isEmpty) return set(() => err = 'Say what the short is about.');
          set(() {
            busy = true;
            err = '';
          });
          final video = videos.where((v) => v['id'] == source).firstOrNull;
          final words = title.text.trim().isNotEmpty ? title.text.trim() : (video != null ? 'Short: ${video['title']}' : notes.text.trim().split('\n').first);
          try {
            await store.call('POST', '/api/content/reels', {
              'brandId': brandId,
              'sourceVideoId': source.isEmpty ? null : source,
              'title': words.length > 120 ? words.substring(0, 120) : words,
              'hookText': hook.text.trim(),
              'notes': notes.text.trim(),
              'styleId': styleId.isEmpty ? null : styleId,
              'make': make,
            });
            if (ctx.mounted) Navigator.pop(ctx);
            _snack(make ? 'Sent to $editor.' : 'Short saved.');
            reload();
          } catch (e) {
            set(() {
              busy = false;
              err = '$e';
            });
          }
        }

        return [
          _Btn('Only save', onTap: busy ? null : () => save(false)),
          _Btn('Send to $editor', primary: true, onTap: busy ? null : () => save(true)),
        ];
      },
    );
  }

  Widget _said(String label, dynamic text) => '${text ?? ''}'.trim().isEmpty
      ? const SizedBox.shrink()
      : Padding(
          padding: const EdgeInsets.only(top: 14),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(label, style: Z.t(12.5, color: Z.textFaint)),
              const SizedBox(height: 3),
              SelectableText('$text', style: Z.t(14.5, height: 1.5)),
            ],
          ),
        );

  ImageProvider? _poster(Json x) => x['posterUrl'] == null ? null : NetworkImage(store.api.resolve('${x['posterUrl']}').toString(), headers: store.api.authHeaders);

  /// The video itself, or its still when only that exists.
  Widget _player(Json x) {
    final url = x['playUrl'] ?? x['outputUrl'], poster = _poster(x);
    if (url == null) return poster == null ? const SizedBox.shrink() : ClipRRect(borderRadius: BorderRadius.circular(14), child: Image(image: poster, fit: BoxFit.contain));
    return Center(
      child: ChatVideo(
        url: store.api.resolve('$url'),
        headers: store.api.authHeaders,
        name: '${x['title']}',
        poster: poster,
        bare: true,
        onDownload: () => saveToPhone(context, store.api, '$url', '${x['title']}.mp4'),
      ),
    );
  }

  Widget _youtube(Json x) => _Btn('Open on YouTube', onTap: () => launchUrl(Uri.parse('${x['openUrl']}'), mode: LaunchMode.externalApplication));

  Future<void> _openVideo(Json v, String brandId, List<Json> styles) => _sheet(
    context,
    title: '${v['title']}',
    body: (ctx, set) => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (v['playUrl'] == null && v['posterUrl'] == null) Text('No video file yet. Add it with Edit.', style: Z.t(14, color: Z.textDim)) else _player(v),
        _said('Notes', v['notes']),
        _said('Script', v['script']),
      ],
    ),
    actions: (ctx, set) => [
      if (v['openUrl'] != null) _youtube(v),
      _Btn('Edit', onTap: () {
        Navigator.pop(ctx);
        _videoSheet(v, brandId, styles);
      }),
      _Btn('Add short', icon: ZIcons.plus, primary: true, onTap: () {
        Navigator.pop(ctx);
        _shortSheet(brandId, v['kind'] == 'reel' ? null : '${v['id']}', styles);
      }),
    ],
  );

  Future<void> _openShort(Json r, Json? currentBrand, String brandId, List<Json> styles) {
    if (r['kind'] != null) return _openVideo(r, brandId, styles); // a video saved as a short
    final video = asList(data?['videos']).where((v) => v['id'] == r['sourceVideoId']).firstOrNull;
    final editor = '${asJson(data?['editor'])['name'] ?? 'ZevBot'}';
    final made = r['playUrl'] != null || r['outputUrl'] != null;
    final stats = r['stats'] is Map ? asJson(r['stats']) : const {};
    final facts = [
      _reelStatus['${r['status']}']?.$1 ?? '${r['status']}',
      if (video != null) 'From ${video['title']}',
      if (r['scheduledAt'] != null) 'Scheduled ${DateFormat('d MMM · h:mm a').format(_at(r['scheduledAt']))}',
      if (stats['views'] != null) '${_num(stats['views'])} views',
      if (stats['holdRate3s'] is num) '${(stats['holdRate3s'] as num).toStringAsFixed(0)}% 3s hold',
    ].join(' · ');
    var err = '', busy = false;
    return _sheet(
      context,
      title: '${r['title']}',
      body: (ctx, set) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (err.isNotEmpty) Padding(padding: const EdgeInsets.only(bottom: 10), child: Text(err, style: Z.t(13, color: _C.bad))),
          _player(r),
          Padding(padding: const EdgeInsets.only(top: 10), child: Text(facts, style: Z.t(13, color: Z.textDim))),
          if (!made && r['botId'] != null && r['status'] == 'planned')
            Padding(padding: const EdgeInsets.only(top: 6), child: Text('$editor is working on this short.', style: Z.t(13, color: Z.textDim))),
          _said('Hook', r['hookText']),
          _said('Script', r['script']),
          _said('Angle', r['ideaAngle']),
          _said('Instructions', r['notes']),
        ],
      ),
      actions: (ctx, set) {
        Future<void> work(Future<String> Function() run) async {
          set(() => busy = true);
          try {
            final done = await run();
            if (ctx.mounted) Navigator.pop(ctx);
            _snack(done);
            reload();
          } catch (e) {
            set(() {
              busy = false;
              err = '$e';
            });
          }
        }

        return [
          _Btn('Delete', danger: true, onTap: busy
              ? null
              : () async {
                  if (!await _confirm(ctx, 'Delete this short?')) return;
                  await work(() async {
                    await store.call('DELETE', '/api/content/reels/${r['id']}');
                    return 'Short deleted.';
                  });
                }),
          if (r['proofUrl'] != null) _Btn('See the post', onTap: () => launchUrl(Uri.parse('${r['proofUrl']}'), mode: LaunchMode.externalApplication)),
          if (r['openUrl'] != null) _youtube(r),
          if (made)
            _Btn(r['plannerPostId'] != null ? 'Reschedule' : 'Schedule', primary: true, onTap: busy
                ? null
                : () {
                    Navigator.pop(ctx);
                    _scheduleReelSheet(r, currentBrand);
                  })
          else
            _Btn(r['botId'] != null ? 'Ask again' : 'Send to $editor', primary: true, onTap: busy
                ? null
                : () => work(() async {
                    final out = asJson(await store.call('POST', '/api/content/reels/${r['id']}/make'));
                    return 'Sent to ${asJson(out['editor'])['name'] ?? editor}.';
                  })),
        ];
      },
    );
  }

  Widget _time(dynamic sec) => Positioned(
    right: 7,
    bottom: 7,
    child: Container(
      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
      decoration: BoxDecoration(color: const Color(0xCC000000), borderRadius: BorderRadius.circular(6)),
      child: Text(_clock(sec), style: Z.t(12, weight: FontWeight.w600, color: Colors.white)),
    ),
  );

  Widget _still(Json x, BoxFit fit) => x['posterUrl'] == null
      ? Center(child: ZIcon(ZIcons.play, size: 30, color: Z.textFaint, fill: true))
      : Image(image: _poster(x)!, fit: fit, gaplessPlayback: true, errorBuilder: (_, _, _) => Center(child: ZIcon(ZIcons.play, size: 30, color: Z.textFaint, fill: true)));

  /// A long video as on YouTube's home page, with its shorts underneath.
  Widget _videoCard(Json v, List<Json> linked, Json? currentBrand, String brandId, List<Json> styles) {
    final tall = ((v['height'] as num?) ?? 0) > ((v['width'] as num?) ?? 0);
    final style = styles.where((s) => s['id'] == v['styleId']).map((s) => '${s['name']}').firstOrNull;
    final meta = [
      if (v['kind'] == 'ad') 'Ad',
      ?style,
      if (v['createdAt'] != null) DateFormat('d MMM').format(_at(v['createdAt'])),
      if (linked.isNotEmpty) '${linked.length} ${linked.length == 1 ? 'short' : 'shorts'}',
    ].join(' · ');
    return Padding(
      padding: const EdgeInsets.only(bottom: 26),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Pressable(
            scale: .985,
            onTap: () => _openVideo(v, brandId, styles),
            semantics: 'Play ${v['title']}',
            child: AspectRatio(
              aspectRatio: 16 / 9,
              child: Container(
                clipBehavior: Clip.antiAlias,
                decoration: BoxDecoration(color: tall && !Z.isDark ? Colors.black : _C.raised, borderRadius: BorderRadius.circular(16)),
                child: Stack(
                  fit: StackFit.expand,
                  children: [
                    _still(v, tall ? BoxFit.contain : BoxFit.cover),
                    if (v['posterUrl'] != null) const Center(child: PlayBadge(size: 52)),
                    if (v['durationSec'] is num) _time(v['durationSec']),
                  ],
                ),
              ),
            ),
          ),
          const SizedBox(height: 10),
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('${v['title']}', maxLines: 2, overflow: TextOverflow.ellipsis, style: Z.t(16, weight: FontWeight.w600, height: 1.3)),
                    if (meta.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 2), child: Text(meta, style: Z.t(13, color: Z.textDim))),
                  ],
                ),
              ),
              Pressable(
                onTap: () => _videoSheet(v, brandId, styles),
                semantics: 'Edit ${v['title']}',
                child: SizedBox(width: 40, height: 40, child: Center(child: ZIcon(ZIcons.more, size: 20, color: Z.textDim))),
              ),
            ],
          ),
          const SizedBox(height: 10),
          if (linked.isEmpty)
            Align(alignment: Alignment.centerLeft, child: _Btn('Add short', icon: ZIcons.plus, compact: true, onTap: () => _shortSheet(brandId, '${v['id']}', styles)))
          else
            SizedBox(
              height: 224,
              child: ListView(
                scrollDirection: Axis.horizontal,
                clipBehavior: Clip.none,
                children: [
                  for (final r in linked) Padding(padding: const EdgeInsets.only(right: 10), child: SizedBox(width: 104, child: _shortTile(r, currentBrand, brandId, styles))),
                  SizedBox(width: 104, child: _addTile('${v['id']}', brandId, styles)),
                ],
              ),
            ),
        ],
      ),
    );
  }

  Widget _tile({required String label, required String title, required VoidCallback onTap, required List<Widget> face}) => Pressable(
    scale: .97,
    onTap: onTap,
    semantics: label,
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        AspectRatio(
          aspectRatio: 9 / 16,
          child: Container(
            clipBehavior: Clip.antiAlias,
            decoration: BoxDecoration(color: _C.raised, borderRadius: BorderRadius.circular(14)),
            child: Stack(fit: StackFit.expand, children: face),
          ),
        ),
        const SizedBox(height: 6),
        Text(title, maxLines: 2, overflow: TextOverflow.ellipsis, style: Z.t(12.5, weight: FontWeight.w500, height: 1.25)),
      ],
    ),
  );

  Widget _addTile(String? videoId, String brandId, List<Json> styles) => _tile(
    label: 'Add short',
    title: 'Add short',
    onTap: () => _shortSheet(brandId, videoId, styles),
    face: [Center(child: ZIcon(ZIcons.plus, size: 24, color: Z.textDim))],
  );

  Widget _shortTile(Json r, Json? currentBrand, String brandId, List<Json> styles) {
    final making = r['status'] == 'planned' && r['botId'] != null;
    final state = making ? 'Being made' : _reelStatus['${r['status']}']?.$1 ?? '${r['status']}';
    final open = r['kind'] == null && r['status'] != 'ready' && r['status'] != 'published';
    return _tile(
      label: 'Open short ${r['title']}',
      title: '${r['title']}',
      onTap: () => _openShort(r, currentBrand, brandId, styles),
      face: [
        if (r['posterUrl'] == null && '${r['hookText'] ?? ''}'.isNotEmpty)
          Padding(
            padding: const EdgeInsets.fromLTRB(10, 34, 10, 10),
            child: Text('${r['hookText']}', maxLines: 6, overflow: TextOverflow.ellipsis, style: Z.t(13, weight: FontWeight.w600, height: 1.3)),
          )
        else
          _still(r, BoxFit.cover),
        if (open)
          Positioned(
            left: 7,
            top: 7,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3),
              decoration: BoxDecoration(color: r['status'] == 'failed' ? _C.bad : const Color(0xB8000000), borderRadius: BorderRadius.circular(99)),
              child: Text(state, style: Z.t(11, weight: FontWeight.w600, color: Colors.white)),
            ),
          ),
        if (r['durationSec'] is num) _time(r['durationSec']),
      ],
    );
  }

  Widget _shortsGrid(List<Json> alone, Json? currentBrand, String brandId, List<Json> styles) => LayoutBuilder(
    builder: (context, box) {
      final across = max(2, (box.maxWidth / 170).floor()), wide = (box.maxWidth - 12 * (across - 1)) / across;
      return Wrap(
        spacing: 12,
        runSpacing: 18,
        children: [
          SizedBox(width: wide, child: _addTile(null, brandId, styles)),
          for (final r in alone) SizedBox(width: wide, child: _shortTile(r, currentBrand, brandId, styles)),
        ],
      );
    },
  );

  Future<void> _scheduleReelSheet(Json r, Json? currentBrand) async {
    final profiles = asList(currentBrand?['profiles']);
    final title = TextEditingController(text: '${r['title'] ?? ''}');
    final caption = TextEditingController(text: '${r['hookText'] ?? r['title'] ?? ''}');
    final selected = <String>{for (final p in profiles) '${p['id']}'};
    var when = DateTime.now().add(const Duration(hours: 2));
    var err = '';
    var busy = false;
    await _sheet(
      context,
      title: 'Schedule short',
      body: (ctx, set) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (err.isNotEmpty) Padding(padding: EdgeInsets.only(bottom: 10), child: Text(err, style: Z.t(13, color: _C.bad))),
          _Field('Post title', title),
          _Field('Caption', caption, lines: 3),
          ListTile(
            contentPadding: EdgeInsets.zero,
            title: Text('Publish at', style: Z.t(13, color: Z.textDim)),
            subtitle: Text(DateFormat('EEE, d MMM · h:mm a').format(when), style: Z.t(14.5)),
            trailing: _Btn(
              'Change',
              compact: true,
              onTap: () async {
                final d = await showDatePicker(context: ctx, initialDate: when, firstDate: DateTime.now(), lastDate: DateTime.now().add(const Duration(days: 365)));
                if (d == null || !ctx.mounted) return;
                final t = await showTimePicker(context: ctx, initialTime: TimeOfDay.fromDateTime(when));
                if (t == null) return;
                set(() => when = DateTime(d.year, d.month, d.day, t.hour, t.minute));
              },
            ),
          ),
          const SizedBox(height: 6),
          if (profiles.isEmpty)
            _note('Add social profiles for this brand in Planner first.')
          else
            for (final p in profiles)
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                dense: true,
                value: selected.contains('${p['id']}'),
                onChanged: (v) => set(() {
                  if (v == true) {
                    selected.add('${p['id']}');
                  } else {
                    selected.remove('${p['id']}');
                  }
                }),
                title: Row(
                  children: [
                    _Platform('${p['platform']}', size: 18),
                    const SizedBox(width: 8),
                    Expanded(child: Text('${p['handle']}', style: Z.t(14))),
                    if (p['api'] == true) _Pill('API', _C.ok),
                  ],
                ),
              ),
        ],
      ),
      actions: (ctx, set) => [
        _Btn(
          'Schedule',
          primary: true,
          onTap: (busy || profiles.isEmpty)
              ? null
              : () async {
                  set(() {
                    busy = true;
                    err = '';
                  });
                  try {
                    await store.call('POST', '/api/content/reels/${r['id']}/schedule', {
                      'title': title.text.trim(),
                      'caption': caption.text.trim(),
                      'at': when.millisecondsSinceEpoch,
                      'targets': [for (final id in selected) {'profileId': id, 'caption': ''}],
                    });
                    if (ctx.mounted) Navigator.pop(ctx);
                    _snack('Scheduled in the Planner.');
                    reload();
                  } catch (e) {
                    set(() {
                      busy = false;
                      err = '$e';
                    });
                  }
                },
        ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final d = data;
    final brands = asList(d?['brands']);
    final current = brands.where((b) => b['id'] == brand).firstOrNull ?? brands.firstOrNull;
    final bid = current?['id'] as String?;
    final name = current == null ? 'your brand' : '${current['name']}';
    final styles = asList(d?['styles']).where((s) => bid == null || s['brandId'] == bid).toList();
    final videos = asList(d?['videos']).where((v) => bid == null || v['brandId'] == bid).toList();
    final ideas = asList(d?['ideas']).where((i) => bid == null || i['brandId'] == bid).toList();
    final reels = asList(d?['reels']).where((r) => bid == null || r['brandId'] == bid).toList();
    final long = videos.where((v) => v['kind'] != 'reel').toList();
    final alone = [...reels.where((r) => !videos.any((v) => v['id'] == r['sourceVideoId'])), ...videos.where((v) => v['kind'] == 'reel')]
      ..sort((a, b) => ((b['createdAt'] as num?) ?? 0).compareTo((a['createdAt'] as num?) ?? 0));
    final disk = d?['disk'] is Map ? asJson(d!['disk']) : null;

    return _Page(
      title: 'Content',
      onRefresh: reload,
      error: error,
      loading: d == null,
      actions: [
        if (bid != null)
          _Btn(
            switch (part) { 'videos' => '+ Video', 'shorts' => '+ Short', 'ideas' => '+ Idea', _ => '+ Style' },
            compact: true,
            onTap: () {
              if (part == 'videos') {
                _videoSheet(null, bid, styles);
              } else if (part == 'shorts') {
                _shortSheet(bid, null, styles);
              } else if (part == 'ideas') {
                _ideaSheet(null, bid);
              } else {
                _styleSheet(null, bid);
              }
            },
          ),
        _Btn('Stats', compact: true, onTap: () => _openSub(context, 'Stats', () => StatsPage(store: store))),
        _Btn('Ask ZevBot', primary: true, compact: true, onTap: () => widget.onAsk('')),
      ],
      filters: d != null ? [
              if (brands.length > 1)
                _Chips(
                  items: [for (final b in brands) ('${b['id']}', '${b['name']}', null)],
                  selected: bid,
                  onPick: (v) => setState(() => brand = v),
                ),
              _OnPage(
                SingleChildScrollView(
                  scrollDirection: Axis.horizontal, // with very large text
                  padding: const EdgeInsets.only(bottom: 18),
                  child: _Seg(
                    items: const [('videos', 'Videos'), ('shorts', 'Shorts'), ('ideas', 'Ideas'), ('styles', 'Styles')],
                    selected: part,
                    roomy: true,
                    onPick: (v) => setState(() => part = v),
                  ),
                ),
              ),
      ] : const [],
      children: d == null
          ? const []
          : [
              if (part == 'videos') ...[
                if (disk != null && disk['ok'] == false)
                  _Card(
                    child: Text('Render queue paused: ${disk['freeGb'] == null ? 'free disk space is low' : 'only ${disk['freeGb']} GB of disk space is free'} (it needs at least 8 GB).', style: Z.t(13.5, color: _C.warn)),
                  ),
                if (long.isEmpty || bid == null)
                  _empty('No videos yet', 'Upload a video or send it in chat.', action: 'Send a video to ZevBot', onAction: () => widget.onAsk('Make shorts from this video: '))
                else
                  LayoutBuilder(
                    builder: (context, box) {
                      final across = box.maxWidth >= 760 ? 2 : 1, wide = (box.maxWidth - 20 * (across - 1)) / across;
                      return Wrap(
                        spacing: 20,
                        children: [
                          for (final v in long)
                            SizedBox(
                              width: wide,
                              child: _videoCard(v, reels.where((r) => r['sourceVideoId'] == v['id']).toList(), current, bid, styles),
                            ),
                        ],
                      );
                    },
                  ),
              ] else if (part == 'shorts') ...[
                if (bid != null) _shortsGrid(alone, current, bid, styles),
              ] else if (part == 'ideas') ...[
                if (ideas.isEmpty)
                  _empty(
                    'No saved ideas yet',
                    'Ask ZevBot for content ideas and hooks for $name, or add one yourself.',
                    action: 'Ask ZevBot for ideas',
                    onAction: () => widget.onAsk('Give me 5 content ideas with hooks for this week for $name'),
                  )
                else
                  _section('Ideas', '${ideas.length} saved', [
                    for (final i in ideas)
                      InkWell(
                        onTap: bid != null ? () => _ideaSheet(i, bid) : null,
                        child: Padding(
                          padding: const EdgeInsets.symmetric(vertical: 8),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Row(
                                children: [
                                  Expanded(child: Text('${i['title']}', style: Z.t(14.5, weight: FontWeight.w500))),
                                  if ('${i['hookType'] ?? ''}'.isNotEmpty) ...[
                                    _Pill('${i['hookType']}', Z.textDim),
                                    const SizedBox(width: 6),
                                  ],
                                  _Pill('${i['status'] ?? 'idea'}', _C.idle),
                                ],
                              ),
                              if ('${i['hookText'] ?? ''}'.isNotEmpty)
                                Padding(padding: EdgeInsets.only(top: 4), child: Text('“${i['hookText']}”', style: Z.t(13.5, color: Z.text))),
                              if ('${i['angle'] ?? ''}'.isNotEmpty)
                                Padding(padding: EdgeInsets.only(top: 2), child: Text('${i['angle']}', style: Z.t(12.5, color: Z.textDim))),
                            ],
                          ),
                        ),
                      ),
                  ]),
              ] else ...[
                _section('Brand styles', name, [
                  const SizedBox.shrink(),
                  for (final s in styles)
                    InkWell(
                      onTap: bid != null ? () => _styleSheet(s, bid) : null,
                      child: Container(
                        margin: const EdgeInsets.only(bottom: 10),
                        padding: const EdgeInsets.all(12),
                        decoration: BoxDecoration(color: _C.raised, borderRadius: BorderRadius.circular(Z.rLg), border: Border.all(color: _C.border), boxShadow: Z.shadowCard),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Row(
                              children: [
                                Expanded(child: Text('${s['name']}', style: Z.t(14.5, weight: FontWeight.w500))),
                                if (s['isDefault'] == true) _Pill('Default', _C.ok),
                              ],
                            ),
                            if ('${s['description'] ?? ''}'.isNotEmpty)
                              Padding(padding: EdgeInsets.only(top: 4), child: Text('${s['description']}', style: Z.t(13, color: Z.textDim))),
                            Builder(builder: (context) {
                              final r = asJson(s['rules']);
                              final bits = [r['pacing'], r['musicMood'], r['voice']].where((x) => x != null && '$x'.isNotEmpty).map((x) => '$x').toList();
                              if (bits.isEmpty) return const SizedBox.shrink();
                              return Padding(
                                padding: const EdgeInsets.only(top: 6),
                                child: Text(bits.join(' · '), style: Z.t(12, color: Z.textFaint)),
                              );
                            }),
                          ],
                        ),
                      ),
                    ),
                  if (bid != null)
                    Align(alignment: Alignment.centerLeft, child: _Btn('New style', icon: ZIcons.plus, compact: true, onTap: () => _styleSheet(null, bid))),
                ]),
              ],
            ],
    );
  }
}

String _plainNum(dynamic v) {
  if (v == null) return '–';
  final n = (v is num) ? v.toDouble() : double.tryParse('$v');
  if (n == null) return '–';
  if (n.abs() < .005) return '0';
  if (n == n.roundToDouble()) return n.round().toString();
  return n.toStringAsFixed(2);
}

class WebsitesPage extends StatefulWidget {
  const WebsitesPage({super.key, required this.store, required this.onAsk});
  final Store store;
  final ValueChanged<String> onAsk;
  @override
  State<WebsitesPage> createState() => _WebsitesPageState();
}

class _WebsitesPageState extends State<WebsitesPage> with _Loads<WebsitesPage> {
  String? _siteId;
  bool _busy = false;
  Timer? _refreshPoll;

  @override
  Store get store => widget.store;

  @override
  void dispose() {
    _refreshPoll?.cancel();
    super.dispose();
  }

  @override
  Future<Json> fetch() async {
    final sq = _siteId != null ? '?site=$_siteId' : '';
    final d = asJson(await store.call('GET', '/api/websites/overview$sq'));
    _refreshPoll?.cancel();
    if (d['refreshing'] == true) {
      _refreshPoll = Timer(const Duration(seconds: 6), () {
        if (mounted) reload();
      });
    }
    return d;
  }

  Future<void> _pullRefresh() async {
    if (data?['googleConnected'] == true) {
      try {
        await store.call('POST', '/api/websites/sync', {});
      } catch (_) {}
    }
    await reload();
  }

  String _freshnessText(dynamic raw) {
    if (raw == null) return 'Waiting for first sync';
    final dt = raw is num
        ? DateTime.fromMillisecondsSinceEpoch(raw.toInt())
        : DateTime.tryParse('$raw')?.toLocal();
    if (dt == null) return 'Waiting for first sync';
    final diff = DateTime.now().difference(dt);
    final ago = diff.inMinutes < 1
        ? 'just now'
        : diff.inMinutes < 60
            ? '${diff.inMinutes}m ago'
            : diff.inHours < 24
                ? '${diff.inHours}h ago'
                : DateFormat.MMMd().format(dt);
    return 'Updated $ago · Recent search figures may change';
  }

  Future<void> _action(Future<void> Function() fn) async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      await fn();
      await reload();
    } catch (_) {}
    if (mounted) setState(() => _busy = false);
  }

  void _openAddSiteSheet() {
    final dom = TextEditingController();
    final gsc = TextEditingController();
    final ga4 = TextEditingController();
    _sheet<void>(
      context,
      title: 'Add website',
      body: (ctx, _) => Column(
        children: [
          _Field('Domain', dom, hint: 'example.com'),
          _Field('Search Console property (optional)', gsc),
          _Field('GA4 property ID (optional)', ga4),
        ],
      ),
      actions: (ctx, _) => [
        _Btn('Save site', primary: true, onTap: () => _saveSheet(
          ctx,
          () => store.call('POST', '/api/websites/sites', {
            'domain': dom.text.trim(),
            'gscSiteUrl': gsc.text.trim(),
            'ga4PropertyId': ga4.text.trim(),
          }),
          reload,
        )),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final d = data;
    final sites = asList(d?['sites']);
    final active = d?['activeSite'] != null ? asJson(d?['activeSite']) : (sites.isNotEmpty ? sites.first : null);
    final stats = asJson(d?['totals']);
    final daily = asList(d?['daily']).where((p) => p['clicks'] is num && p['date'] != null).toList();
    final hc = asJson(d?['healthCheck']);
    final health = asList(hc['issues']);
    final ideas = asList(d?['blogIdeas']);
    final connected = d?['googleConnected'] == true;
    final refreshing = d?['refreshing'] == true;
    final freshness = _freshnessText(active?['lastSyncAt'] ?? d?['lastSyncAt']);
    final issues = (hc['issuesCount'] as num?)?.toInt() ?? health.where((h) => h['severity'] == 'error' || h['severity'] == 'warn').length;

    return _Page(
      title: 'Websites',
      onRefresh: _pullRefresh,
      error: error,
      loading: d == null,
      actions: [
        _Btn('Add site', compact: true, onTap: _openAddSiteSheet),
        const SizedBox(width: 6),
        if (connected) ...[
          _Btn(_busy ? 'Syncing…' : 'Sync', compact: true, onTap: _busy ? null : () => _action(() => store.call('POST', '/api/websites/sync', {}))),
          const SizedBox(width: 6),
        ],
        _Btn('Routines', primary: true, compact: true, onTap: _busy ? null : () => _action(() => store.call('POST', '/api/websites/routines/setup', {}))),
      ],
      filters: sites.isNotEmpty ? [
                Padding(
                  padding: const EdgeInsets.only(bottom: 12),
                  child: Wrap(spacing: 6, runSpacing: 6, children: [
                    for (final s in sites)
                      _Btn(
                        '${s['domain']}',
                        primary: active != null && s['id'] == active['id'],
                        compact: true,
                        onTap: () {
                          setState(() => _siteId = '${s['id']}');
                          reload();
                        },
                      ),
                  ]),
                ),
      ] : const [],
      children: d == null
          ? const []
          : [
              Padding(
                padding: const EdgeInsets.only(bottom: 10),
                child: Row(
                  children: [
                    if (refreshing) ...[
                      SizedBox(
                        width: 12,
                        height: 12,
                        child: CircularProgressIndicator(strokeWidth: 1.8, color: Z.blue),
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Text('Syncing latest Search Console data…', style: Z.t(12.5, color: Z.blue)),
                      ),
                    ] else
                      Expanded(
                        child: Text(freshness, style: Z.t(12.5, color: Z.textDim)),
                      ),
                  ],
                ),
              ),
              if (daily.isNotEmpty)
                _MiniBarChart(
                  title: 'Search clicks',
                  values: [for (final point in daily) (point['clicks'] as num).toDouble()],
                  labels: [for (final point in daily) _chartDay(point['date'])],
                  name: 'clicks',
                  extra: {
                    'Impressions': [for (final point in daily) _plainNum(point['impressions'] ?? 0)],
                    'Avg. position': [for (final point in daily) point['position'] is num ? (point['position'] as num).toStringAsFixed(1) : '–'],
                  },
                ),
              _kpis(context, [
                _Kpi('Clicks', stats['clicks'] != null ? _plainNum(stats['clicks']) : '–', 'Last 28 days'),
                _Kpi('Impressions', stats['impressions'] != null ? _plainNum(stats['impressions']) : '–', 'Search Console'),
                _Kpi('Avg. position', stats['avgPosition'] != null ? (stats['avgPosition'] as num).toStringAsFixed(1) : '–', 'Lower is higher'),
                _Kpi('Visitors', stats['visitors'] != null ? _plainNum(stats['visitors']) : '–', 'GA4'),
              ]),
              const SizedBox(height: 12),
              _section('Morning health check', health.isEmpty ? 'Every day at 7:00 AM' : (issues > 0 ? '$issues issue${issues == 1 ? '' : 's'}' : 'All clear'), [
                if (active != null)
                  Align(
                    alignment: Alignment.centerRight,
                    child: Padding(
                      padding: const EdgeInsets.only(bottom: 10),
                      child: _Btn('Run health check', compact: true, onTap: _busy ? null : () => _action(() => store.call('POST', '/api/websites/health-check', {'domain': active['domain']}))),
                    ),
                  ),
                if (health.isEmpty)
                  _note('No issues reported.')
                else
                  for (final h in health.take(8))
                    Padding(
                      padding: const EdgeInsets.only(bottom: 10),
                      child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
                        Padding(
                          padding: const EdgeInsets.only(top: 5),
                          child: _dot(h['severity'] == 'error' ? _C.bad : h['severity'] == 'warn' ? _C.warn : _C.ok),
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                            Text('${h['title']}', style: Z.t(14, weight: FontWeight.w500)),
                            if ('${h['detail'] ?? ''}'.isNotEmpty) Text('${h['detail']}', style: Z.t(12, color: Z.textDim)),
                          ]),
                        ),
                      ]),
                    ),
              ]),
              _section('Blog ideas from Search', 'From Search Console queries', [
                if (ideas.isEmpty)
                  _note('No search suggestions yet.')
                else
                  for (final b in ideas.take(6))
                    Padding(
                      padding: const EdgeInsets.only(bottom: 12),
                      child: Row(children: [
                        Expanded(
                          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                            Text('${b['title']}', style: Z.t(14, weight: FontWeight.w500)),
                            Text(
                              '${b['query'] ?? ''}${b['impressions'] != null ? ' · ${b['impressions']} imp' : ''}',
                              style: Z.t(12, color: Z.textDim),
                            ),
                          ]),
                        ),
                        const SizedBox(width: 8),
                        _Btn('Draft', compact: true, onTap: () => widget.onAsk('Write a full SEO draft for this blog idea: ${b['title']}')),
                      ]),
                    ),
                Padding(
                  padding: const EdgeInsets.only(bottom: 14),
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: _Btn('Ask ZevBot for more ideas', compact: true, onTap: () => widget.onAsk('Suggest 3 new SEO ideas for ${active?['domain'] ?? 'my website'}\'s blog')),
                  ),
                ),
              ]),
            ],
    );
  }
}

class RoutinesPage extends StatefulWidget {
  const RoutinesPage({super.key, required this.store, required this.onAsk});
  final Store store;
  final ValueChanged<String> onAsk;
  @override
  State<RoutinesPage> createState() => _RoutinesPageState();
}

class _RoutinesPageState extends State<RoutinesPage> with _Loads<RoutinesPage> {
  @override
  Store get store => widget.store;

  @override
  Future<Json> fetch() async => {'routines': await store.call('GET', '/api/routines')};

  String _botName(dynamic id) => '${store.bots.where((b) => b['id'] == id).firstOrNull?['name'] ?? 'a bot'}';

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final d = data;
    final list = asList(d?['routines']);
    return _Page(
      title: 'Routines',
      onRefresh: reload,
      error: error,
      loading: d == null,
      actions: [
        _Btn('Projects', compact: true, onTap: () => _openSub(context, 'Projects', () => ProjectsPage(store: store))),
        _Btn('New', icon: ZIcons.plus, primary: true, compact: true, onTap: () => widget.onAsk('Create a new routine: ')),
      ],
      children: d == null
          ? const []
          : [
              const SizedBox.shrink(),
              if (list.isEmpty)
                _empty('No routines yet', 'Choose a task and a schedule.', action: 'New routine', onAction: () => widget.onAsk('Every morning at 7, '))
              else
                for (final r in list)
                  _Card(
                    padding: const EdgeInsets.all(16),
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text('${r['name']}', style: Z.t(15, weight: FontWeight.w500)),
                              const SizedBox(height: 3),
                              Text('${r['cron']} · ${_botName(r['bot_id'])} · last run ${r['last_run_at'] == null ? 'never' : _ago(r['last_run_at'])}', style: Z.t(12.5, color: Z.textDim)),
                              const SizedBox(height: 6),
                              Text('${r['instruction']}', style: Z.t(13, color: Z.textFaint, height: 1.45)),
                            ],
                          ),
                        ),
                        const SizedBox(width: 12),
                        ZSwitch(
                          value: r['enabled'] == true,
                          onChanged: (v) => act(() => store.call('PATCH', '/api/routines/${r['id']}', {'enabled': v}), done: v ? 'Routine is on.' : 'Routine is paused.'),
                        ),
                      ],
                    ),
                  ),
            ],
    );
  }
}


class ArticlesPage extends StatefulWidget {
  const ArticlesPage({super.key, required this.store});
  final Store store;
  @override
  State<ArticlesPage> createState() => _ArticlesPageState();
}

class _ArticlesPageState extends State<ArticlesPage> with _Loads<ArticlesPage> {
  @override
  Store get store => widget.store;
  String? _site;
  String? _status;
  String _mode = 'list';
  DateTime _month = DateTime(DateTime.now().year, DateTime.now().month);

  @override
  Future<Json> fetch() async {
    final params = <String>[];
    if (_site != null) params.add('site=${Uri.encodeComponent(_site!)}');
    if (_status != null) params.add('status=${Uri.encodeComponent(_status!)}');
    final qs = params.isEmpty ? '' : '?${params.join('&')}';
    return asJson(await store.call('GET', '/api/article-planner/posts$qs'));
  }

  List<Json> get _posts => asList(data?['posts']);
  Json get _counts => asJson(data?['counts']);

  /// The websites connected in Settings, as the server lists them.
  List<Json> get _sites => asList(data?['sites']);
  Json _siteOf(String id) => _sites.firstWhere((s) => s['id'] == id, orElse: () => {'id': id, 'name': id});
  String _siteLabel(String id) => '${_siteOf(id)['name']}';
  Color _siteColor(String id) => Z.parse('${_siteOf(id)['color']}') ?? const Color(0xFF4F7CFF);

  void _set(VoidCallback fn) {
    setState(fn);
    reload();
  }

  String _fmtTime(dynamic raw) {
    if (raw is! num) return 'Unscheduled draft';
    final dt = DateTime.fromMillisecondsSinceEpoch(raw.toInt());
    return DateFormat('d MMM, h:mm a').format(dt);
  }

  Future<void> _openEditor(Json? summary) async {
    Json p = summary ?? const {};
    if (summary != null && summary['id'] != null) {
      try {
        p = asJson(await store.call('GET', '/api/article-planner/posts/${summary['id']}'));
      } catch (_) {}
    }
    if (!mounted) return;
    final isNew = p['id'] == null;
    if (isNew && _sites.isEmpty) return _toast(context, 'Connect a website first, in Settings, Websites.');
    var site = '${p['site'] ?? _site ?? _sites.first['id']}';
    var status = '${p['status'] ?? 'draft'}';
    DateTime? sched = p['scheduledAt'] is num ? DateTime.fromMillisecondsSinceEpoch((p['scheduledAt'] as num).toInt()) : null;
    final titleC = TextEditingController(text: '${p['title'] ?? ''}');
    final slugC = TextEditingController(text: '${p['slug'] ?? ''}');
    final kwC = TextEditingController(text: '${p['primaryKeyword'] ?? ''}');
    final excerptC = TextEditingController(text: '${p['excerpt'] ?? ''}');
    final metaTitleC = TextEditingController(text: '${p['metaTitle'] ?? ''}');
    final metaDescC = TextEditingController(text: '${p['metaDescription'] ?? ''}');
    final imgC = TextEditingController(text: '${p['featuredImageUrl'] ?? ''}');
    final altC = TextEditingController(text: '${p['featuredAlt'] ?? ''}');
    final catC = TextEditingController(text: '${p['category'] ?? ''}');
    final tagsC = TextEditingController(text: asList(p['tags']).join(', '));
    final authorC = TextEditingController(text: '${p['author'] ?? ''}');
    final htmlC = TextEditingController(text: '${p['contentHtml'] ?? ''}');
    String err = '';
    String lintNote = '';
    var busy = false;

    await _sheet<void>(
      context,
      title: isNew ? 'New article' : 'Edit article',
      body: (ctx, set) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (err.isNotEmpty) ...[_Banner(tone: _C.bad, text: err), const SizedBox(height: 10)],
          if ('${p['lastError'] ?? ''}'.isNotEmpty) ...[_Banner(tone: _C.bad, text: '${p['lastError']}'), const SizedBox(height: 10)],
          _Select<String>(
            'Site',
            value: site,
            items: [
              if (!_sites.any((s) => s['id'] == site)) (site, site),
              for (final s in _sites) ('${s['id']}', '${s['name']} (${s['domain']})'),
            ],
            onChanged: (v) => set(() => site = v),
          ),
          _Select<String>(
            'Status',
            value: status,
            items: const [('draft', 'Draft'), ('scheduled', 'Scheduled'), ('published', 'Published'), ('failed', 'Failed')],
            onChanged: (v) => set(() => status = v),
          ),
          _Field('Title', titleC, hint: 'SEO article title'),
          _Field('Primary keyword', kwC, hint: 'e.g. send large files free'),
          _Field('Slug', slugC, hint: 'auto-from-title'),
          Padding(
            padding: const EdgeInsets.only(bottom: 14),
            child: Row(
              children: [
                Expanded(
                  child: Text(
                    sched == null ? 'Schedule: not set' : 'Scheduled: ${DateFormat('d MMM y, h:mm a').format(sched!)}',
                    style: Z.t(13.5, color: Z.textDim),
                  ),
                ),
                _Btn(
                  sched == null ? 'Pick date' : 'Change',
                  compact: true,
                  onTap: () async {
                    final nowDt = DateTime.now();
                    final dPick = await showDatePicker(
                      context: ctx,
                      initialDate: sched ?? nowDt.add(const Duration(days: 1)),
                      firstDate: nowDt.subtract(const Duration(days: 1)),
                      lastDate: nowDt.add(const Duration(days: 365)),
                    );
                    if (dPick == null || !ctx.mounted) return;
                    final tPick = await showTimePicker(
                      context: ctx,
                      initialTime: sched != null ? TimeOfDay.fromDateTime(sched!) : const TimeOfDay(hour: 10, minute: 0),
                    );
                    if (tPick == null) return;
                    set(() {
                      sched = DateTime(dPick.year, dPick.month, dPick.day, tPick.hour, tPick.minute);
                      if (status == 'draft') status = 'scheduled';
                    });
                  },
                ),
              ],
            ),
          ),
          _Field('Meta title', metaTitleC),
          _Field('Meta description', metaDescC, lines: 2),
          _Field('Excerpt', excerptC, lines: 2),
          _Field('Featured image URL', imgC, hint: 'https://.../image.webp'),
          _Field('Featured image alt', altC),
          _Field('Category', catC),
          _Field('Tags (comma separated)', tagsC),
          _Field('Author', authorC),
          _Field('Article HTML', htmlC, lines: 6, hint: '<p>Intro paragraph first...</p>'),
          if (lintNote.isNotEmpty) ...[_Banner(tone: lintNote.startsWith('PASS') ? _C.ok : _C.bad, text: lintNote), const SizedBox(height: 10)],
          if ('${p['remoteUrl'] ?? ''}'.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(bottom: 10),
              child: Text('Live URL: ${p['remoteUrl']}', style: Z.t(12.5, color: Z.blue)),
            ),
        ],
      ),
      actions: (ctx, set) {
        Json buildPayload() => {
          'site': site,
          'status': status,
          'title': titleC.text.trim(),
          'slug': slugC.text.trim(),
          'primaryKeyword': kwC.text.trim(),
          'excerpt': excerptC.text.trim(),
          'metaTitle': metaTitleC.text.trim(),
          'metaDescription': metaDescC.text.trim(),
          'featuredImageUrl': imgC.text.trim(),
          'featuredAlt': altC.text.trim(),
          'category': catC.text.trim(),
          'tags': tagsC.text.trim(),
          'author': authorC.text.trim(),
          'contentHtml': htmlC.text,
          'scheduledAt': sched?.millisecondsSinceEpoch,
        };
        return [
          if (!isNew && p['onSite'] != true)
            _Btn(
              'Delete',
              compact: true,
              onTap: busy
                  ? null
                  : () async {
                      if (!await _confirm(ctx, 'Delete this article from the planner?')) return;
                      set(() => busy = true);
                      try {
                        await store.call('DELETE', '/api/article-planner/posts/${p['id']}');
                        if (ctx.mounted) Navigator.of(ctx).pop();
                        reload();
                      } catch (e) {
                        set(() { busy = false; err = '$e'; });
                      }
                    },
            ),
          _Btn(
            'Lint',
            compact: true,
            onTap: busy
                ? null
                : () async {
                    set(() { busy = true; err = ''; });
                    try {
                      final res = asJson(await store.call('POST', '/api/article-planner/lint', {
                        'site': site,
                        'primaryKeyword': kwC.text.trim(),
                        'contentHtml': htmlC.text,
                      }));
                      final l = asJson(res['lint']);
                      final hard = asList(l['hard']).join(' · ');
                      final soft = asList(l['soft']).join(' · ');
                      set(() {
                        busy = false;
                        lintNote = l['pass'] == true
                            ? 'PASS (${l['words'] ?? 0} words)${soft.isNotEmpty ? ' · Advice: $soft' : ''}'
                            : 'FAIL: $hard';
                      });
                    } catch (e) {
                      set(() { busy = false; err = '$e'; });
                    }
                  },
          ),
          if (!isNew && status != 'published')
            _Btn(
              'Publish',
              compact: true,
              onTap: busy
                  ? null
                  : () async {
                      set(() { busy = true; err = ''; });
                      try {
                        await store.call('PATCH', '/api/article-planner/posts/${p['id']}', buildPayload());
                        await store.call('POST', '/api/article-planner/posts/${p['id']}/publish-now', {});
                        if (ctx.mounted) Navigator.of(ctx).pop();
                        reload();
                      } catch (e) {
                        set(() { busy = false; err = '$e'; });
                      }
                    },
            ),
          _Btn(
            isNew ? 'Create' : 'Save',
            primary: true,
            compact: true,
            onTap: busy
                ? null
                : () async {
                    set(() { busy = true; err = ''; });
                    try {
                      if (isNew) {
                        await store.call('POST', '/api/article-planner/posts', buildPayload());
                      } else {
                        await store.call('PATCH', '/api/article-planner/posts/${p['id']}', buildPayload());
                      }
                      if (ctx.mounted) Navigator.of(ctx).pop();
                      reload();
                    } catch (e) {
                      set(() { busy = false; err = '$e'; });
                    }
                  },
          ),
        ];
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final d = data;
    final posts = _posts;
    final counts = _counts;
    return _Page(
      title: 'Articles',
      onRefresh: reload,
      error: error,
      loading: d == null,
      actions: [
        _Btn('New', onTap: () => _openEditor(null), icon: ZIcons.plus, primary: true, compact: true),
      ],
      filters: d != null
          ? [
              _Chips(
                items: [
                  (null, 'All sites', null),
                  for (final s in _sites) ('${s['id']}', '${s['name']}', _siteColor('${s['id']}')),
                ],
                selected: _site,
                onPick: (v) => _set(() => _site = v),
              ),
              const SizedBox(height: 8),
              _Chips(
                items: [
                  (null, 'All (${counts['total'] ?? posts.length})', null),
                  ('scheduled', 'Scheduled (${counts['scheduled'] ?? 0})', _C.idle),
                  ('draft', 'Draft (${counts['draft'] ?? 0})', Z.textDim),
                  ('published', 'Published (${counts['published'] ?? 0})', _C.ok),
                  ('failed', 'Failed (${counts['failed'] ?? 0})', _C.bad),
                ],
                selected: _status,
                onPick: (v) => _set(() => _status = v),
              ),
              const SizedBox(height: 8),
              _Seg(items: const [('list', 'List'), ('month', 'Calendar')], selected: _mode, onPick: (v) => setState(() => _mode = v)),
              if (_mode == 'month')
                _OnPage(Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  children: [
                    IconButton(onPressed: () => setState(() => _month = DateTime(_month.year, _month.month - 1)), icon: ZIcon(ZIcons.back, size: 18, color: Z.textDim)),
                    Text(DateFormat('MMMM y').format(_month), style: Z.t(14, weight: FontWeight.w600)),
                    IconButton(onPressed: () => setState(() => _month = DateTime(_month.year, _month.month + 1)), icon: ZIcon(ZIcons.chevron, size: 18, color: Z.textDim)),
                  ],
                )),
            ]
          : const [],
      children: d == null
          ? const []
          : [
              _kpis(context, [
                _Kpi('Scheduled', '${counts['scheduled'] ?? 0}', 'Publishes on time'),
                _Kpi('Published', '${counts['published'] ?? 0}', 'Safe Content API'),
                _Kpi('Drafts', '${counts['draft'] ?? 0}', 'Ready'),
                _Kpi('Failed', '${counts['failed'] ?? 0}', 'Check error'),
              ]),
              if ('${asJson(d['sync'])['error'] ?? ''}'.isNotEmpty) ...[
                const SizedBox(height: 10),
                Text('A website could not be read, so its list may be old: ${asJson(d['sync'])['error']}', style: Z.t(12.5, color: _C.bad)),
              ],
              const SizedBox(height: 12),
              if (_sites.isEmpty)
                _empty('Connect a website first', 'Add it in Settings, Websites. Articles are then written, scheduled and published there.')
              else if (posts.isEmpty)
                _empty('No articles planned yet', 'Create an article or ask ZevBot/Writer to build a 30-day SEO calendar.', action: 'New article', onAction: () => _openEditor(null))
              else if (_mode == 'month')
                ..._monthList(posts)
              else
                for (final p in posts) _articleCard(p),
            ],
    );
  }

  List<Widget> _monthList(List<Json> posts) {
    final inMonth = posts.where((p) {
      final raw = p['scheduledAt'] ?? p['publishedAt'] ?? p['createdAt'];
      if (raw is! num) return false;
      final dt = DateTime.fromMillisecondsSinceEpoch(raw.toInt());
      return dt.year == _month.year && dt.month == _month.month;
    }).toList();
    if (inMonth.isEmpty) {
      return [_empty('No articles in ${DateFormat('MMMM y').format(_month)}', 'Switch months or add a scheduled article.')];
    }
    return [for (final p in inMonth) _articleCard(p)];
  }

  Widget _articleCard(Json p) {
    final site = '${p['site'] ?? ''}';
    final status = '${p['status'] ?? 'draft'}';
    final st = _postStatus[status] ?? (status, Z.textDim);
    final when = p['publishedAt'] is num
        ? 'Published ${_fmtTime(p['publishedAt'])}'
        : p['scheduledAt'] is num
            ? 'Scheduled ${_fmtTime(p['scheduledAt'])}'
            : 'Unscheduled draft';
    final kw = '${p['primaryKeyword'] ?? ''}'.trim();
    final err = '${p['lastError'] ?? ''}'.trim();
    return Padding(
      padding: const EdgeInsets.only(bottom: 10),
      child: GestureDetector(
        onTap: () => _openEditor(p),
        child: _Card(
          padding: const EdgeInsets.all(14),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  _dot(_siteColor(site)),
                  const SizedBox(width: 8),
                  Expanded(child: Text('${p['title'] ?? ''}', style: Z.t(15, weight: FontWeight.w600))),
                  const SizedBox(width: 8),
                  _Pill(st.$1, st.$2),
                ],
              ),
              const SizedBox(height: 6),
              Text(
                '${_siteLabel(site)}${p['onSite'] == true ? '' : ' · planned here'} · $when${kw.isNotEmpty ? ' · KW: "$kw"' : ''}${(p['wordCount'] ?? 0) > 0 ? ' · ${p['wordCount']} words' : ''}',
                style: Z.t(12.5, color: Z.textDim),
              ),
              if (err.isNotEmpty) ...[
                const SizedBox(height: 6),
                Text(err, style: Z.t(12, color: _C.bad)),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class _MiniBarChart extends StatelessWidget {
  const _MiniBarChart({required this.title, required this.values, required this.labels, this.name = '', this.extra = const {}});
  final String title;
  final List<double> values;
  /// One label per value (the tooltip's day).
  final List<String> labels;
  final String name;
  final Map<String, List<String>> extra;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return _Card(
      padding: const EdgeInsets.all(14),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(children: [
            Text(title, style: Z.t(13, weight: FontWeight.w600)),
            const Spacer(),
            Text('Press and drag to see each day', style: Z.t(11, color: Z.textFaint)),
          ]),
          const SizedBox(height: 10),
          _TouchChart(values: values, labels: labels, name: name, extra: extra, height: 140),
        ],
      ),
    );
  }
}

