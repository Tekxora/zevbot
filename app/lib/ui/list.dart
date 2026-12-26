import 'dart:math';

import 'package:intl/intl.dart';
import 'package:material_ui/material_ui.dart';

import '../avatar.dart';
import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'common.dart';
import 'workspace.dart' show workspaceIcons;

/// The chat list's time: a clock time today, then Yesterday, a weekday this week, then a date.
String listTime(num at) {
  final then = DateTime.fromMillisecondsSinceEpoch(at.toInt());
  final now = DateTime.now();
  final days = DateTime(now.year, now.month, now.day).difference(DateTime(then.year, then.month, then.day)).inHours ~/ 24;
  if (days <= 0) return DateFormat.jm().format(then);
  if (days == 1) return 'Yesterday';
  if (days < 7) return DateFormat.EEEE().format(then);
  return then.year == now.year ? DateFormat('d MMM').format(then) : DateFormat('d MMM y').format(then);
}

/// The phone's chat list (web `.sidebar` at ≤620px): profile and + on top, pinned Bots in a
/// grid, sections and every Bot listed straight under them (Apps lives in the profile menu).
class ChatList extends StatefulWidget {
  const ChatList({
    super.key,
    required this.store,
    required this.onOpen,
    required this.onNewBot,
    required this.onNewSection,
    required this.onSettings,
    required this.onApps,
    required this.onNotifications,
    required this.onLogout,
    required this.usageLabel,
    this.onNewChat,
    this.onTab,
  });
  final Store store;
  final ValueChanged<String> onOpen;
  final VoidCallback onNewBot, onApps, onNotifications, onLogout;
  final void Function([String? botId]) onNewSection;
  final void Function(String tab) onSettings;
  final Future<String> Function() usageLabel;

  /// The drawer's "New chat" (ZevBot's chat, composer focused) and workspace links (ADR 0031).
  final VoidCallback? onNewChat;
  final ValueChanged<int>? onTab;

  @override
  State<ChatList> createState() => _ChatListState();
}

class _ChatListState extends State<ChatList> {
  Store get s => widget.store;

  void _botActions(BuildContext anchor, Json b) {
    final id = b['id'] as String;
    showMenuAt(anchor, rectOf(anchor), [
      MenuItem(b['pinned'] == true ? 'Unpin' : 'Pin', () => _patch(id, {'pinned': b['pinned'] != true})),
      MenuItem(b['unread'] == true ? 'Mark as read' : 'Mark as unread', () => _patch(id, {'unread': b['unread'] != true})),
      for (final section in s.sections.where((x) => x['id'] != b['sectionId'])) MenuItem('Move to ${section['name']}', () => _patch(id, {'sectionId': section['id']})),
      if (b['sectionId'] != null) MenuItem('Remove from section', () => _patch(id, {'sectionId': null})),
      MenuItem('Move to new section…', () => widget.onNewSection(id)),
    ], alignRight: true);
  }

  Future<void> _patch(String id, Json patch) async {
    try {
      await s.patchBot(id, patch);
    } catch (e) {
      if (mounted) toast(context, e.toString());
    }
  }

  String _filter = 'all';
  String _query = '';
  final _search = TextEditingController();

  @override
  void dispose() {
    _search.dispose();
    super.dispose();
  }

  bool _matches(Json b) {
    if (_filter == 'unread' && b['unread'] != true) return false;
    if (_filter == 'pinned' && b['pinned'] != true) return false;
    final q = _query.trim().toLowerCase();
    if (q.isEmpty) return true;
    return '${b['name']}'.toLowerCase().contains(q) || '${b['preview'] ?? ''}'.toLowerCase().contains(q);
  }

  // The Chats screen: one header row (Chats + new button), search, All / Unread / Pinned, then every bot in
  // one inset list (ZevBot first, then pinned bots, then each section under its own label).
  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final mq = MediaQuery.of(context);
    final lead = s.primary;
    final team = s.bots.where((b) => b['id'] != lead?['id']).toList();
    final pinned = team.where((b) => b['pinned'] == true).toList();
    final unpinned = team.where((b) => b['pinned'] != true).toList();
    bool loose(Json b) => b['sectionId'] == null || !s.sections.any((x) => x['id'] == b['sectionId']);

    final groups = <(String?, List<Json>)>[
      (null, [?lead, ...pinned, ...unpinned.where(loose)].where(_matches).toList()),
      for (final section in s.sections) ('${section['name']}', unpinned.where((b) => b['sectionId'] == section['id']).where(_matches).toList()),
    ].where((g) => g.$2.isNotEmpty).toList();

    final list = <Widget>[
      // Search: filters the list as you type.
      Container(
        height: 38,
        padding: const EdgeInsets.symmetric(horizontal: 10),
        decoration: BoxDecoration(color: Z.isDark ? const Color(0xFF1C1C1E) : const Color(0x1F767680), borderRadius: BorderRadius.circular(11)),
        child: Row(
          children: [
            ZIcon(ZIcons.search, size: 17, color: Z.textFaint),
            const SizedBox(width: 7),
            Expanded(
              child: TextField(
                controller: _search,
                onChanged: (v) => setState(() => _query = v),
                style: Z.t(16),
                cursorColor: Z.accentFill,
                decoration: InputDecoration(isDense: true, border: InputBorder.none, hintText: 'Search chats', hintStyle: Z.t(16, color: Z.textFaint), contentPadding: const EdgeInsets.symmetric(vertical: 8)),
              ),
            ),
            if (_query.isNotEmpty)
              Pressable(
                onTap: () => setState(() {
                  _search.clear();
                  _query = '';
                }),
                semantics: 'Clear search',
                child: ZIcon(ZIcons.close, size: 15, color: Z.textFaint),
              ),
          ],
        ),
      ),
      const SizedBox(height: 16),
      if (groups.isEmpty)
        Padding(
          padding: const EdgeInsets.only(top: 40),
          child: Center(child: Text(_filter == 'all' && _query.isEmpty ? 'No bots yet' : 'Nothing here', style: Z.t(15, color: Z.textFaint))),
        ),
      for (final g in groups) ...[
        if (g.$1 != null)
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 14, 16, 6),
            child: Text(g.$1!.toUpperCase(), style: Z.t(12.5, color: Z.textFaint, spacing: 12.5 * .06)),
          ),
        _card([
          for (final b in g.$2)
            _row(b, note: b['id'] == lead?['id'] ? s.openWork(lead?['id'] as String?).length : 0),
        ]),
        const SizedBox(height: 8),
      ],
    ];

    final double top = mq.padding.top;
    // The bottom navigation floats over the list; its height arrives as bottom padding.
    final double bottom = max(mq.padding.bottom, mq.viewInsets.bottom);
    return BackdropGroup(
      child: ColoredBox(
        color: Z.bgSidebar,
        child: Stack(
          children: [
            Positioned.fill(
              child: ListView(
                keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
                padding: EdgeInsets.fromLTRB(16, top + 44 + 8, 16, bottom + 16),
                children: list,
              ),
            ),
            Positioned(
              left: 0,
              right: 0,
              top: 0,
              child: ClearEdge(height: top + 44 + 12, color: Z.bgSidebar),
            ),
            // One header row: "Chats" on the left, the new bot / section button on the right.
            Positioned(
              left: 16,
              right: 16,
              top: top,
              child: AppHeader(
                title: 'Chats',
                trailing: [
                  // All / Unread / Pinned live in a filter menu, so the header stays one row.
                  Builder(
                    builder: (ctx) => GlassIconButton(
                      icon: ZIcons.filters,
                      iconSize: 20,
                      size: 40,
                      label: 'Show: ${_filter == 'all' ? 'All' : _filter == 'unread' ? 'Unread' : 'Pinned'}',
                      onTap: () => showMenuAt(ctx, rectOf(ctx), [
                        for (final o in const [('all', 'All'), ('unread', 'Unread'), ('pinned', 'Pinned')])
                          MenuItem(o.$2, () => setState(() => _filter = o.$1), selected: _filter == o.$1),
                      ], alignRight: true, minWidth: 180),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Builder(
                    builder: (ctx) => GlassIconButton(
                      size: 40,
                      icon: '<path d="M4 20h4L19 9a2.8 2.8 0 0 0-4-4L4 16z"/><path d="M13.5 6.5l4 4"/>',
                      iconSize: 20,
                      label: 'New bot or section',
                      onTap: () => showMenuAt(ctx, rectOf(ctx), [MenuItem('New bot', widget.onNewBot), MenuItem('New section', () => widget.onNewSection())], alignRight: true),
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  /// An inset white card holding rows with hairline separators.
  Widget _card(List<Widget> rows) => Container(
    clipBehavior: Clip.antiAlias,
    decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(Z.rLg)),
    child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        for (var i = 0; i < rows.length; i++) ...[
          if (i > 0) Padding(padding: const EdgeInsets.only(left: 76), child: Container(height: .5, color: Z.line)),
          rows[i],
        ],
      ],
    ),
  );

  Widget _row(Json b, {int note = 0}) => _BotRow(
    key: ValueKey('row-${b['id']}'),
    bot: b,
    openWork: note,
    active: s.autoOpen && b['id'] == s.activeId,
    onTap: () => widget.onOpen(b['id'] as String),
    onMenu: (ctx) => _botActions(ctx, b),
  );
}

/// The profile picture (`me.photo`), or the first letter of the name on a soft disc.
class MeAvatar extends StatelessWidget {
  const MeAvatar({super.key, required this.store, this.size = 44});
  final Store store;
  final double size;
  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final name = '${store.me['name'] ?? ''}';
    final photo = store.me['photo'] as String?;
    final letter = Text(
      name.isEmpty ? '?' : name[0].toUpperCase(),
      style: Z.t(size * .39, weight: FontWeight.w600, color: Color(0xFFDDDDDD)),
    );
    return Container(
      width: size,
      height: size,
      alignment: Alignment.center,
      clipBehavior: Clip.antiAlias,
      decoration: const BoxDecoration(
        shape: BoxShape.circle,
        gradient: RadialGradient(center: Alignment(-.4, -.5), radius: .7, colors: [Color(0xFF4A4A52), Color(0xFF1D1D21)]),
      ),
      foregroundDecoration: BoxDecoration(
        shape: BoxShape.circle,
        border: Border.all(color: const Color(0x1AFFFFFF)),
      ),
      child: photo == null || photo.isEmpty
          ? letter
          : Image.network(
              store.api.resolve(photo).toString(),
              key: ValueKey(photo),
              headers: store.api.authHeaders,
              width: size,
              height: size,
              fit: BoxFit.cover,
              gaplessPlayback: true,
              cacheWidth: (size * MediaQuery.devicePixelRatioOf(context)).round(),
              errorBuilder: (_, _, _) => letter,
            ),
    );
  }
}

class _BotRow extends StatelessWidget {
  const _BotRow({super.key, required this.bot, required this.active, required this.onTap, required this.onMenu, this.openWork = 0});
  final Json bot;
  final bool active;
  final int openWork;
  final VoidCallback onTap;
  final void Function(BuildContext) onMenu;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final b = bot;
    final working = b['working'] == true;
    final preview = working ? workLabel(b) : '${b['preview'] ?? ''}';
    return Builder(
      builder: (ctx) => Pressable(
        scale: .985,
        onTap: onTap,
        onLongPress: () => onMenu(ctx),
        semantics: '${b['name']}',
        child: Container(
          constraints: const BoxConstraints(minHeight: 68),
          padding: const EdgeInsets.fromLTRB(16, 10, 14, 10),
          color: active ? Z.bgActive : Colors.transparent,
          child: Row(
            children: [
              BotAvatar(id: '${b['id']}', color: '${b['color']}', shape: b['shape'] as String?, working: working, size: 46),
              const SizedBox(width: 14),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Row(
                      crossAxisAlignment: CrossAxisAlignment.baseline,
                      textBaseline: TextBaseline.alphabetic,
                      children: [
                        Expanded(child: Text('${b['name']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(16.5, weight: FontWeight.w500))),
                        if (b['pinned'] == true) Padding(padding: const EdgeInsets.only(right: 5), child: Transform.translate(offset: const Offset(0, 2.5), child: ZIcon(ZIcons.pin, size: 13, color: Z.textFaint))),
                        if (working)
                          Text('Working', style: Z.t(13, color: Z.blue))
                        else if (b['lastAt'] is num)
                          Text(listTime(b['lastAt'] as num), style: Z.t(13, color: Z.textFaint)),
                      ],
                    ),
                    const SizedBox(height: 2),
                    Row(
                      children: [
                        Expanded(child: Text(preview.replaceAll('\n', ' '), maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(14.5, color: Z.textDim))),
                        if (b['unread'] == true) ...[
                          const SizedBox(width: 8),
                          Container(width: 10, height: 10, decoration: BoxDecoration(color: Z.accentFill, shape: BoxShape.circle)),
                        ],
                      ],
                    ),
                    if (openWork > 0) ...[
                      const SizedBox(height: 3),
                      Text(openWork == 1 ? '1 task with the team' : '$openWork tasks with the team', style: Z.t(12.5, color: Z.blue)),
                    ],
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}


/// The prototype's More tab: who you are, the other pages, connected apps, settings and the
/// look (light, dark or the phone's setting). Everything the old profile menu held is here.
class MorePage extends StatefulWidget {
  const MorePage({
    super.key,
    required this.store,
    required this.onTab,
    required this.onSettings,
    required this.onApps,
    required this.onNotifications,
    required this.onLogout,
    required this.usageLabel,
  });
  final Store store;
  final ValueChanged<int> onTab;
  final void Function(String tab) onSettings;
  final VoidCallback onApps, onNotifications, onLogout;
  final Future<String> Function() usageLabel;

  @override
  State<MorePage> createState() => _MorePageState();
}

class _MorePageState extends State<MorePage> {
  String? _usage;

  @override
  void initState() {
    super.initState();
    if (widget.store.showsUsage) {
      widget.usageLabel().then((v) {
        if (mounted) setState(() => _usage = v);
      }).catchError((_) {});
    }
  }

  Widget _tile(String icon, Color color) => Container(
    width: 30,
    height: 30,
    alignment: Alignment.center,
    decoration: BoxDecoration(color: color, borderRadius: BorderRadius.circular(8)),
    child: ZIcon(icon, size: 17, color: Colors.white, stroke: 2),
  );

  Widget _row(String label, String icon, Color color, VoidCallback onTap, {String? trail, bool danger = false}) => Pressable(
    scale: .99,
    onTap: onTap,
    semantics: label,
    child: Container(
      height: 52,
      padding: const EdgeInsets.symmetric(horizontal: 14),
      color: Colors.transparent,
      child: Row(
        children: [
          _tile(icon, color),
          const SizedBox(width: 14),
          Expanded(child: Text(label, style: Z.t(16.5, weight: FontWeight.w500, color: danger ? Z.bad : Z.text))),
          if (trail != null) Padding(padding: const EdgeInsets.only(right: 6), child: Text(trail, style: Z.t(15, color: Z.textFaint))),
          ZIcon(ZIcons.chevron, size: 16, color: Z.textFaint),
        ],
      ),
    ),
  );

  Widget _group(List<Widget> rows) => Container(
    clipBehavior: Clip.antiAlias,
    decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(Z.rLg)),
    child: Column(
      children: [
        for (var i = 0; i < rows.length; i++) ...[
          if (i > 0) Padding(padding: const EdgeInsets.only(left: 58), child: Container(height: .5, color: Z.line)),
          rows[i],
        ],
      ],
    ),
  );

  Widget _look(String mode, String label) {
    final on = Z.mode.value == mode;
    final dark = mode == 'dark';
    Widget face(bool d) => Container(
      color: d ? Colors.black : const Color(0xFFF2F2F7),
      padding: const EdgeInsets.all(9),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Container(height: 8, decoration: BoxDecoration(color: d ? const Color(0xFF3A3A3C) : const Color(0xFFD1D1D6), borderRadius: BorderRadius.circular(4))),
          const SizedBox(height: 6),
          Container(width: 30, height: 14, decoration: BoxDecoration(color: d ? const Color(0xFF2C2C2E) : const Color(0xFFE5E5EA), borderRadius: BorderRadius.circular(4))),
        ],
      ),
    );
    return Expanded(
      child: Pressable(
        onTap: () {
          Z.setMode(mode);
          setState(() {});
        },
        semantics: '$label look',
        child: Column(
          children: [
            Container(
              height: 96,
              width: 70,
              clipBehavior: Clip.antiAlias,
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(14),
                border: Border.all(color: on ? Z.accentFill : Z.line, width: on ? 2.5 : 1),
              ),
              child: mode == 'device' ? Row(children: [Expanded(child: face(false)), Expanded(child: face(true))]) : face(dark),
            ),
            const SizedBox(height: 8),
            Text(label, style: Z.t(14)),
            const SizedBox(height: 6),
            Container(
              width: 20,
              height: 20,
              decoration: BoxDecoration(shape: BoxShape.circle, color: on ? Z.accentFill : Colors.transparent, border: Border.all(color: on ? Z.accentFill : Z.lineStrong, width: 1.5)),
              child: on ? const Center(child: ZIcon(ZIcons.check, size: 12, color: Colors.white, stroke: 2.6)) : null,
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final s = widget.store;
    final mq = MediaQuery.of(context);
    final name = '${s.me['name'] ?? ''}';
    final bots = s.bots.length;
    return ColoredBox(
      color: Z.bgMain,
      child: ListView(
        padding: EdgeInsets.fromLTRB(16, mq.padding.top, 16, mq.padding.bottom + 16),
        children: [
          const AppHeader(title: 'More'),
          const SizedBox(height: 10),
          Pressable(
            scale: .99,
            onTap: () => widget.onSettings('general'),
            semantics: 'Profile',
            child: Container(
              padding: const EdgeInsets.all(14),
              decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(Z.rLg)),
              child: Row(
                children: [
                  MeAvatar(store: s, size: 58),
                  const SizedBox(width: 14),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(name.isEmpty ? 'You' : name, style: Z.t(20, weight: FontWeight.w600)),
                        const SizedBox(height: 2),
                        Text(bots == 1 ? 'Personal · 1 bot' : 'Personal · $bots bots', style: Z.t(14.5, color: Z.textDim)),
                      ],
                    ),
                  ),
                  ZIcon(ZIcons.chevron, size: 16, color: Z.textFaint),
                ],
              ),
            ),
          ),
          const SizedBox(height: 22),
          _group([
            _row('Articles', workspaceIcons[6], const Color(0xFF34C759), () => widget.onTab(6)),
            _row('Ads', workspaceIcons[3], const Color(0xFF007AFF), () => widget.onTab(3)),
            _row('Routines', '<path d="M17 3l3 3-3 3"/><path d="M4 11V9a3 3 0 0 1 3-3h13M7 21l-3-3 3-3"/><path d="M20 13v2a3 3 0 0 1-3 3H4"/>', const Color(0xFF5856D6), () => widget.onTab(5)),
            _row('Apps', ZIcons.apps, const Color(0xFF30B0C7), widget.onApps),
            _row('Notifications', '<path d="M6 16V11a6 6 0 0 1 12 0v5l2 2H4z"/><path d="M10 20a2 2 0 0 0 4 0"/>', const Color(0xFFFF3B30), widget.onNotifications),
          ]),
          const SizedBox(height: 22),
          _group([
            if (_usage != null) _row('Usage', ZIcons.usage, const Color(0xFFFF9500), () => widget.onSettings('usage'), trail: _usage),
            _row('Settings', ZIcons.gear, const Color(0xFF8E8E93), () => widget.onSettings('general')),
            _row('About ZevBot', '<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8h.01"/>', const Color(0xFF34C759), () => widget.onSettings('about')),
          ]),
          Padding(padding: const EdgeInsets.fromLTRB(4, 26, 4, 10), child: Text('Appearance', style: Z.t(21, weight: FontWeight.w700, spacing: -.4))),
          Container(
            padding: const EdgeInsets.fromLTRB(12, 16, 12, 14),
            decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(Z.rLg)),
            child: Row(children: [_look('light', 'Light'), _look('dark', 'Dark'), _look('device', 'Automatic')]),
          ),
          const SizedBox(height: 22),
          _group([_row('Log out', '<path d="M15 4h3a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-3M10 17l-5-5 5-5M5 12h11"/>', const Color(0xFFFF3B30), widget.onLogout, danger: true)]),
        ],
      ),
    );
  }
}
