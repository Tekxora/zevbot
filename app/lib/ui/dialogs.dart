import 'dart:convert';
import 'dart:async';
import 'dart:math';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/services.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../avatar.dart';
import '../glass.dart';
import '../notify.dart';
import '../api.dart';
import '../store.dart';
import '../theme.dart';
import 'common.dart';
import 'settings.dart' show errorText;

Color get _errorColor => Z.bad;

/// "Create New Bot": a big live preview, a name, 12 shapes and 11 colors.
class NewBotDialog extends StatefulWidget {
  const NewBotDialog({super.key, required this.store, required this.onCreated});
  final Store store;
  final void Function(String id) onCreated;

  @override
  State<NewBotDialog> createState() => _NewBotDialogState();
}

class _NewBotDialogState extends State<NewBotDialog> {
  final _name = TextEditingController();
  final _rand = Random();
  late String _color = botColors[_rand.nextInt(botColors.length)];
  late String _shape = shapeNames[_rand.nextInt(shapeNames.length)];
  String _error = '';
  bool _busy = false;
  List<Map<String, dynamic>> _ready = const [];
  Map<String, dynamic>? _template;

  @override
  void initState() {
    super.initState();
    widget.store.call('GET', '/api/bot-templates').then((r) {
      if (mounted) setState(() => _ready = asList(asJson(r)['templates']));
    }).catchError((_) {});
  }

  void _choose(Map<String, dynamic>? t) => setState(() {
    if (_name.text.trim().isEmpty || _name.text == _template?['name']) _name.text = '${t?['name'] ?? ''}';
    _template = t;
    if (t != null) {
      _color = '${t['color']}';
      _shape = '${t['shape']}';
    }
  });

  /// Makes a bot from an exported file: its role, skills and routines.
  Future<void> _import() async {
    if (_busy) return;
    try {
      final picked = await FilePicker.pickFiles(type: FileType.any);
      if (picked.isEmpty || !mounted) return;
      final dynamic data;
      try {
        data = jsonDecode(utf8.decode(await picked.first.xFile.readAsBytes()));
      } catch (_) {
        throw 'This is not a ZevBot bot file';
      }
      if (!mounted) return;
      final file = asJson(data);
      String names(String key) => asList(file[key]).map((x) => '${x['name']}').join(', ');
      final yes = await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          backgroundColor: Z.surface,
          title: Text('Import "${file['name'] ?? 'bot'}"?', style: Z.t(18, weight: FontWeight.w600)),
          content: Text(
            'Skills: ${names('skills').isEmpty ? 'none' : names('skills')}\nRoutines (added switched off): ${names('routines').isEmpty ? 'none' : names('routines')}\n\nA bot file tells the bot how to act. Import only files from people you trust.',
            style: Z.t(14, color: Z.textDim, height: 1.4),
          ),
          actions: [ZButton('Cancel', onTap: () => Navigator.of(ctx).pop(false)), ZButton('Import', primary: true, onTap: () => Navigator.of(ctx).pop(true))],
        ),
      );
      if (yes != true || !mounted) return;
      setState(() => _busy = true);
      final bot = asJson(await widget.store.call('POST', '/api/bots/import', file));
      widget.store.upsertBot(bot);
      if (!mounted) return;
      Navigator.of(context).pop();
      widget.onCreated('${bot['id']}');
    } catch (e) {
      if (mounted) setState(() { _busy = false; _error = errorText(e); });
    }
  }

  Widget _readyCard(String name, String about, String color, String shape, bool on, VoidCallback onTap) => Pressable(
    semantics: name,
    onTap: onTap,
    child: Container(
      width: 168,
      margin: const EdgeInsets.only(right: 10),
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(color: Z.card, borderRadius: BorderRadius.circular(14), border: Border.all(color: on ? Z.accent : Z.line, width: on ? 2 : 1)),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Row(children: [
          ZAvatar(color: color, shape: shape, size: 30),
          const SizedBox(width: 8),
          Expanded(child: Text(name, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(14, weight: FontWeight.w600))),
        ]),
        const SizedBox(height: 6),
        Expanded(child: Text(about, maxLines: 4, overflow: TextOverflow.ellipsis, style: Z.t(12, color: Z.textDim, height: 1.35))),
      ]),
    ),
  );

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  Future<void> _create() async {
    final name = _name.text.trim();
    if (name.isEmpty || _busy) return;
    setState(() {
      _busy = true;
      _error = '';
    });
    try {
      final bot = asJson(await widget.store.call('POST', '/api/bots', {'name': name, 'color': _color, 'shape': _shape, 'template': ?_template?['id']}));
      widget.store.upsertBot(bot);
      if (!mounted) return;
      Navigator.of(context).pop();
      widget.onCreated('${bot['id']}');
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = errorText(e);
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final mq = MediaQuery.of(context);
    final line = BorderSide(color: Z.line);
    return Center(
      child: Padding(
        padding: EdgeInsets.fromLTRB(16, mq.padding.top + 16, 16, mq.viewInsets.bottom + mq.padding.bottom + 16),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 620),
          child: Material(
            type: MaterialType.transparency,
            child: Container(
              decoration: BoxDecoration(
                color: Z.surface,
                borderRadius: BorderRadius.circular(Z.rXl),
                border: Border.all(color: Z.lineStrong),
                boxShadow: Z.shadowPop,
              ),
              clipBehavior: Clip.antiAlias,
              child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                Container(
                  padding: const EdgeInsets.fromLTRB(32, 26, 26, 24),
                  decoration: BoxDecoration(border: Border(bottom: line)),
                  child: Row(children: [
                    Expanded(child: Text('Create New Bot', style: Z.t(20, weight: FontWeight.w600))),
                    CardIconButton(icon: ZIcons.close, onTap: () => Navigator.of(context).pop(), label: 'Close'),
                  ]),
                ),
                Flexible(
                  child: SingleChildScrollView(
                    padding: const EdgeInsets.fromLTRB(32, 22, 32, 34),
                    child: Column(children: [
                      if (_ready.isNotEmpty)
                        SizedBox(
                          height: 128,
                          child: ListView(scrollDirection: Axis.horizontal, children: [
                            _readyCard('Blank bot', 'Starts empty. You teach it in chat.', _color, _shape, _template == null, () => _choose(null)),
                            for (final t in _ready) _readyCard('${t['name']}', '${t['about']}', '${t['color']}', '${t['shape']}', _template?['id'] == t['id'], () => _choose(t)),
                          ]),
                        ),
                      if ((_template?['needs'] as List?)?.isNotEmpty == true)
                        Padding(
                          padding: const EdgeInsets.only(top: 8),
                          child: Text('Works best with: ${(_template!['needs'] as List).join('; ')}.', style: Z.t(12.5, color: Z.textDim, height: 1.4)),
                        ),
                      Padding(
                        padding: const EdgeInsets.only(top: 18, bottom: 26),
                        child: AnimatedSwitcher(
                          duration: const Duration(milliseconds: 150),
                          switchInCurve: Z.spring,
                          transitionBuilder: (child, a) => ScaleTransition(scale: Tween(begin: .85, end: 1.0).animate(a), child: FadeTransition(opacity: a, child: child)),
                          child: ZAvatar(key: ValueKey('$_color$_shape'), color: _color, shape: _shape, size: 150),
                        ),
                      ),
                      _NameInput(controller: _name, onSubmitted: (_) => _create()),
                      const SizedBox(height: 34),
                      ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 460),
                        child: Wrap(
                          spacing: 32,
                          runSpacing: 24,
                          alignment: WrapAlignment.center,
                          children: [
                            for (final s in shapeNames)
                              Pressable(
                                semantics: s,
                                onTap: () => setState(() => _shape = s),
                                child: SizedBox.square(dimension: 64, child: Center(child: ZAvatar(color: _color, shape: s, size: 60, ring: s == _shape))),
                              ),
                          ],
                        ),
                      ),
                      const SizedBox(height: 44),
                      ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 340),
                        child: Wrap(
                          spacing: 22,
                          runSpacing: 22,
                          alignment: WrapAlignment.center,
                          children: [
                            for (final c in botColors)
                              Pressable(
                                semantics: c,
                                onTap: () => setState(() => _color = c),
                                child: AnimatedScale(
                                  scale: c == _color ? 1.1 : 1,
                                  duration: const Duration(milliseconds: 150),
                                  curve: Z.spring,
                                  child: SizedBox.square(
                                    dimension: 34,
                                    child: Stack(clipBehavior: Clip.none, children: [
                                      Positioned(
                                        left: -7,
                                        top: -7,
                                        right: -7,
                                        bottom: -7,
                                        child: AnimatedContainer(
                                          duration: const Duration(milliseconds: 150),
                                          decoration: BoxDecoration(
                                            shape: BoxShape.circle,
                                            border: Border.all(color: c == _color ? const Color(0xFF8A8A8F) : Colors.transparent, width: 2),
                                          ),
                                        ),
                                      ),
                                      Container(decoration: BoxDecoration(color: Z.parse(c), shape: BoxShape.circle)),
                                    ]),
                                  ),
                                ),
                              ),
                          ],
                        ),
                      ),
                      if (_error.isNotEmpty) Padding(padding: EdgeInsets.only(top: 22), child: Text(_error, style: Z.t(14.5, color: _errorColor))),
                    ]),
                  ),
                ),
                Container(
                  padding: const EdgeInsets.fromLTRB(18, 16, 18, 16),
                  decoration: BoxDecoration(border: Border(top: line)),
                  child: Row(children: [
                    ZButton('Import', onTap: _busy ? null : _import),
                    const Spacer(),
                    ZButton('Cancel', onTap: () => Navigator.of(context).pop()),
                    const SizedBox(width: 12),
                    ListenableBuilder(
                      listenable: _name,
                      builder: (context, _) => ZButton('Create', primary: true, busy: _busy, onTap: _name.text.trim().isEmpty ? null : _create),
                    ),
                  ]),
                ),
              ]),
            ),
          ),
        ),
      ),
    );
  }
}

/// The centered "Name your Bot" input.
class _NameInput extends StatefulWidget {
  const _NameInput({required this.controller, required this.onSubmitted});
  final TextEditingController controller;
  final ValueChanged<String> onSubmitted;
  @override
  State<_NameInput> createState() => _NameInputState();
}

class _NameInputState extends State<_NameInput> {
  final _focus = FocusNode();
  @override
  void initState() {
    super.initState();
    _focus.addListener(() => setState(() {}));
  }

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedContainer(
        duration: const Duration(milliseconds: 150),
        height: 50,
        decoration: BoxDecoration(
          color: Z.card,
          borderRadius: BorderRadius.circular(Z.rMd),
          border: Border.all(color: _focus.hasFocus ? Color(0x2EFFFFFF) : Z.lineStrong),
          boxShadow: null,
        ),
        alignment: Alignment.center,
        child: TextField(
          controller: widget.controller,
          focusNode: _focus,
          autofocus: true,
          maxLength: 60,
          textAlign: TextAlign.center,
          textInputAction: TextInputAction.done,
          onSubmitted: widget.onSubmitted,
          cursorColor: Z.text,
          style: Z.t(17),
          decoration: InputDecoration(
            isCollapsed: true,
            counterText: '',
            border: InputBorder.none,
            hintText: 'Name your Bot',
            hintStyle: Z.t(17, color: Z.textFaint),
          ),
        ),
      );
}

/// "New section", optionally moving a bot into it.
class SectionDialog extends StatefulWidget {
  const SectionDialog({super.key, required this.store, this.botId});
  final Store store;
  final String? botId;
  @override
  State<SectionDialog> createState() => _SectionDialogState();
}

class _SectionDialogState extends State<SectionDialog> {
  final _name = TextEditingController();
  String _error = '';
  bool _busy = false;

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  Future<void> _create() async {
    final name = _name.text.trim();
    if (name.isEmpty || _busy) return;
    setState(() {
      _busy = true;
      _error = '';
    });
    try {
      final section = asJson(await widget.store.call('POST', '/api/sections', {'name': name}));
      widget.store.addSection(section);
      if (widget.botId != null) await widget.store.patchBot(widget.botId!, {'sectionId': section['id']});
      if (mounted) Navigator.of(context).pop();
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = errorText(e);
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) => ZDialog(
        title: 'New section',
        maxWidth: 440,
        closable: false,
        children: [
          const SizedBox(height: 16),
          ZField(controller: _name, label: 'Section name', autofocus: true, maxLength: 60, onSubmitted: (_) => _create()),
          if (_error.isNotEmpty) Note(_error, color: _errorColor),
          const SizedBox(height: 20),
          Row(mainAxisAlignment: MainAxisAlignment.end, children: [
            ZButton('Cancel', onTap: () => Navigator.of(context).pop()),
            const SizedBox(width: 10),
            ZButton('Create section', primary: true, busy: _busy, onTap: _create),
          ]),
        ],
      );
}

/// "Notifications": replies and permission requests on this phone.
class NotificationsDialog extends StatefulWidget {
  const NotificationsDialog({super.key, required this.store});
  final Store store;
  @override
  State<NotificationsDialog> createState() => _NotificationsDialogState();
}

class _NotificationsDialogState extends State<NotificationsDialog> {
  String _status = '';
  bool _busy = false;
  bool? _battery;
  bool _autostart = false;
  Notifier get n => Notifier.instance;

  Future<void> _checkBattery() async {
    final free = await n.batteryFree();
    final autostart = await n.hasAutostart();
    if (mounted) {
      setState(() {
        _battery = free;
        _autostart = autostart;
      });
    }
  }

  @override
  void initState() {
    super.initState();
    _checkBattery();
    _status = n.enabled ? 'Notifications are on for this device.' : 'Notifications are off for this device.';
  }

  Future<void> _run(Future<String> Function() task) async {
    setState(() => _busy = true);
    final text = await task();
    if (mounted) {
      setState(() {
        _busy = false;
        _status = text;
      });
    }
  }

  @override
  Widget build(BuildContext context) => ZDialog(
        title: 'Notifications',
        maxWidth: 400,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 18),
            child: Text('Read whole messages and photos, and reply from the notification, even when ZevBot is closed. They come straight from your own server.',
                style: Z.t(16, color: Z.textDim, height: 1.5)),
          ),
          Padding(padding: EdgeInsets.only(top: 14), child: Text(_status, style: Z.t(16, color: Z.textDim, height: 1.5))),
          const SizedBox(height: 16),
          Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            ZButton('Enable on this device', primary: true, onTap: _busy ? null : () => _run(() async {
              final msg = await n.enable(widget.store.prefs);
              final api = widget.store.api;
              if (api is ZevApi) {
                await n.syncConfig(
                  baseUrl: api.server,
                  sessionCookie: api.session,
                  prefs: widget.store.prefs,
                  botNames: {for (final b in widget.store.bots) '${b['id']}': '${b['name'] ?? 'ZevBot'}'},
                );
              }
              await n.askBatteryOnce(widget.store.prefs);
              return msg;
            })),
            if (_battery == false) ...[
              const SizedBox(height: 8),
              ZButton('Allow in the background', onTap: _busy ? null : () => _run(() async {
                await n.askBatteryFree();
                return 'Choose Allow, so messages also come while the phone sleeps.';
              })),
            ],
            if (_autostart) ...[
              const SizedBox(height: 8),
              ZButton('Allow autostart', onTap: _busy ? null : () => _run(() async {
                await n.openAutostart();
                return 'Turn ZevBot on in this list, so your phone never stops its messages.';
              })),
            ],
            const SizedBox(height: 8),
            ZButton('Send test', onTap: _busy || !n.enabled ? null : () => _run(n.test)),
            const SizedBox(height: 8),
            ZButton('Disable on this device', onTap: _busy || !n.enabled ? null : () => _run(() => n.disable(widget.store.prefs))),
          ]),
        ],
      );
}

/// "Connect apps": the app catalog, a Connected filter, and each app's detail.
class AppsDialog extends StatefulWidget {
  const AppsDialog({super.key, required this.store});
  final Store store;
  @override
  State<AppsDialog> createState() => _AppsDialogState();
}

const _nativeApps = [
  {'id': 'gmail', 'name': 'Gmail', 'description': 'Search, read and optionally send email through your own Google connection.', 'setup': 'direct'},
  {'id': 'meta', 'name': 'Facebook & Instagram', 'description': 'Publish planner posts to your Pages and Instagram accounts and read stats through Meta API.', 'setup': 'direct'},
  {'id': 'youtube', 'name': 'YouTube', 'description': 'Upload videos & Shorts and read channel and per-video stats through YouTube Data API v3.', 'setup': 'direct'},
  {'id': 'linkedin', 'name': 'LinkedIn', 'description': 'Publish text, link and media posts and read profile stats through the LinkedIn API.', 'setup': 'direct'},
  {'id': 'tiktok', 'name': 'TikTok', 'description': 'Publish videos and photos and read creator stats through TikTok Content Posting API v2.', 'setup': 'direct'},
  {'id': 'google_colab', 'logo': 'google', 'name': 'Google Colab GPU', 'description': 'Render videos and run other heavy work on a cloud GPU instead of your server.', 'setup': 'direct'},
  {'id': 'google_sites', 'name': 'Google Search Console & Analytics', 'description': 'Read-only Search Console queries, GA4 visitors and site picker for Websites.', 'setup': 'direct'},
  {'id': 'github', 'name': 'GitHub', 'description': 'Use repositories, issues, and pull requests through the GitHub CLI.', 'setup': 'gh auth login -h github.com'},
];
const _featured = ['gmail', 'meta', 'google_colab', 'youtube', 'linkedin', 'tiktok', 'github', 'googlecalendar', 'slack', 'notion', 'googledrive', 'linear', 'figma'];

class _AppsDialogState extends State<AppsDialog> with WidgetsBindingObserver {
  final _search = TextEditingController();
  List<Json> _catalog = [];
  List<Json> _found = [];
  Json _conn = {};
  String _catalogError = '';
  bool _loading = false, _connectedOnly = false;
  int _limit = 32, _query = 0;
  Timer? _searchTimer;
  Json? _detail;

  Store get s => widget.store;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _refresh();
    _load();
    _search.addListener(_onSearch);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _searchTimer?.cancel();
    _search.dispose();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) _refresh();
  }

  Future<void> _refresh() async {
    try {
      _conn = asJson(await s.call('GET', '/api/connections'));
    } catch (_) {
      _conn = {};
    }
    if (mounted) setState(() {});
  }

  Future<void> _load() async {
    setState(() {
      _loading = true;
      _catalogError = '';
    });
    try {
      _catalog = asList(await s.call('GET', '/api/connections/catalog'));
    } catch (e) {
      _catalogError = errorText(e);
    }
    if (mounted) setState(() => _loading = false);
  }

  void _onSearch() {
    final q = _search.text.trim();
    final gen = ++_query;
    _searchTimer?.cancel();
    setState(() {
      _found = [];
      _limit = 32;
    });
    if (q.length < 2 || _catalog.length < 990) return;
    _searchTimer = Timer(const Duration(milliseconds: 240), () async {
      try {
        final found = asList(await s.call('GET', '/api/connections/catalog?q=${Uri.encodeQueryComponent(q)}'));
        if (gen == _query && mounted) setState(() => _found = found);
      } catch (_) {}
    });
  }

  bool _connected(Json app) {
    if (app['setup'] != null) return _conn[app['id']] == true;
    return asList(_conn['composio']).any((c) => c['toolkit'] == app['id']);
  }

  List<Json> get _items {
    final items = <String, Json>{};
    for (final a in [..._nativeApps.map(asJson), ..._catalog, ..._found]) {
      items['${a['id']}'] = a;
    }
    for (final c in asList(_conn['composio'])) {
      final t = '${c['toolkit']}';
      if (!['gmail', 'github', 'meta', 'youtube', 'linkedin', 'tiktok', 'google_sites', 'google_colab'].contains(t) && !items.containsKey(t)) items[t] = {'id': t, 'name': t, 'description': ''};
    }
    return items.values.toList();
  }

  int _rank(Json a) {
    final i = _featured.indexOf('${a['id']}');
    return i == -1 ? _featured.length : i;
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final detail = _detail;
    return ZDialog(
      title: 'Connect apps',
      maxWidth: 940,
      padding: const EdgeInsets.fromLTRB(16, 16, 16, 20),
      children: [
        const SizedBox(height: 14),
        AnimatedSwitcher(
          duration: const Duration(milliseconds: 150),
          switchInCurve: Z.ease,
          transitionBuilder: (child, a) => FadeTransition(
            opacity: a,
            child: SlideTransition(position: Tween(begin: const Offset(.04, 0), end: Offset.zero).animate(a), child: child),
          ),
          child: detail == null
              ? KeyedSubtree(key: const ValueKey('catalog'), child: _catalogView())
              : KeyedSubtree(
                  key: ValueKey('detail-${detail['id']}'),
                  child: detail['id'] == 'gmail'
                      ? _GmailDetail(store: s, onBack: _back, onChanged: _refresh)
                      : detail['id'] == 'youtube'
                          ? _YouTubeDetail(store: s, onBack: _back, onChanged: _refresh)
                          : detail['id'] == 'linkedin'
                              ? _LinkedInDetail(store: s, onBack: _back, onChanged: _refresh)
                          : detail['id'] == 'tiktok'
                              ? _TikTokDetail(store: s, onBack: _back, onChanged: _refresh)
                          : detail['id'] == 'google_colab'
                              ? ColabDetail(store: s, onBack: _back, onChanged: _refresh)
                          : detail['id'] == 'google_sites'
                              ? _GoogleSitesDetail(store: s, onBack: _back, onChanged: _refresh)
                          : detail['id'] == 'meta'
                              ? _MetaDetail(store: s, onBack: _back, onChanged: _refresh)
                              : _AppDetail(store: s, app: detail, connected: _connected(detail), onBack: _back),
                ),
        ),
      ],
    );
  }

  void _back() => setState(() => _detail = null);

  Widget _catalogView() {
    final q = _search.text.trim().toLowerCase();
    final all = _items;
    final matches = all
        .where((a) => (!_connectedOnly || _connected(a)) && (q.isEmpty || '${a['name']} ${a['id']} ${a['description']}'.toLowerCase().contains(q)))
        .toList()
      ..sort((a, b) {
        final r = _rank(a) - _rank(b);
        return r != 0 ? r : '${a['name']}'.compareTo('${b['name']}');
      });
    final count = all.where(_connected).length;
    final status = _loading ? 'Loading apps…' : (_catalogError.isNotEmpty ? _catalogError : (matches.isEmpty ? 'No apps found.' : ''));
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      Row(children: [
        Expanded(child: ZField(controller: _search, hint: 'Search apps', maxLength: 120)),
        const SizedBox(width: 12),
        _FilterButton(
          label: count > 0 ? 'Connected · $count' : 'Connected',
          pressed: _connectedOnly,
          onTap: () => setState(() {
            _connectedOnly = !_connectedOnly;
            _limit = 32;
          }),
        ),
      ]),
      if (status.isNotEmpty) Note(status),
      const SizedBox(height: 10),
      for (final (i, app) in matches.take(_limit).indexed)
        Padding(
          padding: const EdgeInsets.only(bottom: 10),
          child: SpringIn(
            key: ValueKey('app-${app['id']}'),
            delay: min(i, 10) * 25,
            child: _AppEntry(app: app, connected: _connected(app), onTap: () => setState(() => _detail = app)),
          ),
        ),
      if (matches.length > _limit)
        Align(child: _FilterButton(label: 'Show more', onTap: () => setState(() => _limit += 32))),
    ]);
  }
}

class _FilterButton extends StatelessWidget {
  const _FilterButton({required this.label, required this.onTap, this.pressed = false});
  final String label;
  final VoidCallback onTap;
  final bool pressed;
  @override
  Widget build(BuildContext context) => Pressable(
        onTap: onTap,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 150),
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
          decoration: BoxDecoration(
            color: pressed ? Z.bgHover : Colors.transparent,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: Z.line),
          ),
          child: Text(label, style: Z.t(15)),
        ),
      );
}

/// `.app-icon`: the first letter, covered by the app's logo once it loads.
/// An app's logo, fetched through ZevBot (`/api/connections/logo/{app}`), which keeps a copy.
/// Logos come as SVG or as pictures; the first letter shows until one arrives, or if none does.
class AppIcon extends StatelessWidget {
  const AppIcon({super.key, required this.app});
  final Json app;

  /// Set once when ZevBot opens.
  static Backend? backend;
  static final Map<String, Future<(Uint8List, bool)?>> _cache = {};

  static Future<(Uint8List, bool)?> _logo(String id) => _cache[id] ??= () async {
        final api = backend;
        if (api == null) return null;
        try {
          final bytes = await api.download('/api/connections/logo/$id');
          if (bytes.isEmpty) return null;
          final head = utf8.decode(bytes.sublist(0, bytes.length < 256 ? bytes.length : 256), allowMalformed: true).trimLeft();
          return (bytes, head.startsWith('<'));
        } catch (_) {
          _cache.remove(id);
          return null;
        }
      }();

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final id = '${app['id']}';
    final name = '${app['name'] ?? id}';
    final ok = RegExp(r'^[a-z0-9_]{1,64}$').hasMatch(id);
    final letter = Center(child: Text(name.isEmpty ? '' : name[0].toUpperCase(), style: Z.t(16, weight: FontWeight.w600)));
    return Container(
      width: 39,
      height: 39,
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(9)),
      child: !ok
          ? letter
          : FutureBuilder<(Uint8List, bool)?>(
              future: _logo(id),
              builder: (context, snap) {
                final logo = snap.data;
                return AnimatedSwitcher(
                  duration: const Duration(milliseconds: 150),
                  child: logo == null
                      ? KeyedSubtree(key: const ValueKey('letter'), child: letter)
                      : Container(
                          key: const ValueKey('logo'),
                          color: const Color(0xFFF2F2F2),
                          padding: const EdgeInsets.all(6),
                          child: logo.$2
                              ? SvgPicture.memory(logo.$1, fit: BoxFit.contain, errorBuilder: (_, _, _) => letter)
                              : Image.memory(logo.$1, fit: BoxFit.contain, errorBuilder: (_, _, _) => letter),
                        ),
                );
              },
            ),
    );
  }
}

class _AppEntry extends StatelessWidget {
  const _AppEntry({required this.app, required this.connected, required this.onTap});
  final Json app;
  final bool connected;
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) => Pressable(
        scale: .98,
        onTap: onTap,
        child: Container(
          constraints: const BoxConstraints(minHeight: 66),
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
          decoration: BoxDecoration(color: Z.card, borderRadius: BorderRadius.circular(Z.rMd), border: Border.all(color: Z.line)),
          child: Row(children: [
            AppIcon(app: app),
            const SizedBox(width: 12),
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
                Text('${app['name']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(16, weight: FontWeight.w500)),
                const SizedBox(height: 2),
                Text(app['setup'] != null ? 'Direct connection' : 'Composio', style: Z.t(14, color: Z.textDim)),
              ]),
            ),
            Text(
              connected ? 'Connected' : (app['noAuth'] == true ? 'Available' : 'Connect'),
              style: Z.t(13, color: connected ? Z.ok : Z.textDim),
            ),
          ]),
        ),
      );
}

Widget _backButton(VoidCallback onBack) => Align(alignment: Alignment.centerLeft, child: _FilterButton(label: '← All apps', onTap: onBack));

Widget _heading(Json app, String sub) => Padding(
      padding: const EdgeInsets.only(top: 20, bottom: 6),
      child: Row(children: [
        AppIcon(app: app),
        const SizedBox(width: 13),
        Expanded(
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Text('${app['name']}', style: Z.t(23, weight: FontWeight.w600)),
            const SizedBox(height: 3),
            Text(sub, style: Z.t(15, color: Z.textDim)),
          ]),
        ),
      ]),
    );

class _AppDetail extends StatefulWidget {
  const _AppDetail({required this.store, required this.app, required this.connected, required this.onBack});
  final Store store;
  final Json app;
  final bool connected;
  final VoidCallback onBack;
  @override
  State<_AppDetail> createState() => _AppDetailState();
}

class _AppDetailState extends State<_AppDetail> {
  String _result = '';
  String? _url;
  bool _busy = false;

  Future<void> _connect() async {
    setState(() {
      _busy = true;
      _result = 'Requesting authorization…';
    });
    try {
      final r = asJson(await widget.store.call('POST', '/api/connections', {'toolkit': widget.app['id']}));
      _url = '${r['url']}';
      _result = '';
      await launchUrl(Uri.parse(_url!), mode: LaunchMode.externalApplication);
    } catch (e) {
      _result = errorText(e);
      _busy = false;
    }
    if (mounted) setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final app = widget.app;
    final setup = app['setup'] as String?;
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      _backButton(widget.onBack),
      _heading(app, setup != null ? 'Direct connection' : 'Composio'),
      if ('${app['description'] ?? ''}'.isNotEmpty) Note('${app['description']}', color: Z.text, margin: EdgeInsets.symmetric(vertical: 10)),
      if (setup != null && !widget.connected) ...[
        Note('Run this command on the ZevBot server to authorize access:', color: Z.text, margin: EdgeInsets.only(top: 6, bottom: 8)),
        Container(
          padding: const EdgeInsets.all(12),
          decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(12)),
          child: SelectableText(setup, style: TextStyle(fontFamily: 'monospace', fontSize: 13, color: Z.text)),
        ),
        const SizedBox(height: 10),
        Align(
          alignment: Alignment.centerLeft,
          child: _FilterButton(
            label: 'Copy setup command',
            onTap: () async {
              await Clipboard.setData(ClipboardData(text: setup));
              if (mounted) setState(() => _result = 'Setup command copied.');
            },
          ),
        ),
      ],
      const SizedBox(height: 8),
      if (widget.connected)
        Text('Connected', style: Z.t(15, color: Z.ok))
      else if (app['noAuth'] == true)
        Note('This app is available without an account connection.', color: Z.text, margin: EdgeInsets.zero)
      else if (setup == null)
        Align(alignment: Alignment.centerLeft, child: ZButton('Connect', primary: true, busy: _busy && _url == null, onTap: _busy ? null : _connect)),
      if (_url != null)
        Padding(
          padding: const EdgeInsets.only(top: 12),
          child: Pressable(
            onTap: () => launchUrl(Uri.parse(_url!), mode: LaunchMode.externalApplication),
            child: Text('Continue authorization', style: Z.t(15, color: Z.accent).copyWith(decoration: TextDecoration.underline)),
          ),
        ),
      if (_result.isNotEmpty) Note(_result),
    ]);
  }
}

/// Gmail's own direct Google connection.
class _GmailDetail extends StatefulWidget {
  const _GmailDetail({required this.store, required this.onBack, required this.onChanged});
  final Store store;
  final VoidCallback onBack;
  final Future<void> Function() onChanged;
  @override
  State<_GmailDetail> createState() => _GmailDetailState();
}

class _GmailDetailState extends State<_GmailDetail> with WidgetsBindingObserver {
  Json? _g;
  String _result = 'Loading connection…';
  final _clientId = TextEditingController();
  final _secret = TextEditingController();
  bool _send = false, _busy = false, _clientOpen = false;
  String? _url;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _load();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _clientId.dispose();
    _secret.dispose();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) _load();
  }

  Future<void> _load() async {
    try {
      final g = asJson(await widget.store.call('GET', '/api/connections/gmail'));
      if (!mounted) return;
      setState(() {
        _g = g;
        _result = '';
        _clientId.text = '${g['clientId'] ?? ''}';
        _send = g['allowSending'] == true;
        _clientOpen = g['configured'] != true;
      });
    } catch (e) {
      if (mounted) setState(() => _result = errorText(e));
    }
  }

  Future<void> _do(Future<void> Function() task) async {
    setState(() {
      _busy = true;
      _result = '';
    });
    try {
      await task();
    } catch (e) {
      _result = errorText(e);
    }
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final g = _g;
    const gmail = {'id': 'gmail', 'name': 'Gmail'};
    if (g == null) {
      return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        _backButton(widget.onBack),
        Padding(padding: EdgeInsets.only(top: 16), child: Text('Gmail', style: Z.t(23, weight: FontWeight.w600))),
        Note(_result),
      ]);
    }
    final connected = g['connected'] == true;
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      _backButton(widget.onBack),
      _heading(gmail, 'Direct Google connection'),
      Note(
        connected
            ? 'Connected as ${g['email']}. Reading${g['allowSending'] == true ? ' and sending' : ''} is authorized.'
            : 'Connect your Google account to search and read Gmail. Sending is optional; app permissions still apply to every action.',
        color: Z.text,
      ),
      Pressable(
        scale: .98,
        onTap: () => setState(() => _clientOpen = !_clientOpen),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 8),
          child: Row(children: [
            AnimatedRotation(turns: _clientOpen ? .25 : 0, duration: Duration(milliseconds: 150), child: ZIcon(ZIcons.chevron, size: 16, color: Z.textDim)),
            const SizedBox(width: 6),
            Text('Google OAuth client', style: Z.t(15, weight: FontWeight.w500)),
          ]),
        ),
      ),
      AnimatedSize(
        duration: const Duration(milliseconds: 150),
        curve: Z.ease,
        alignment: Alignment.topCenter,
        child: !_clientOpen
            ? const SizedBox(width: double.infinity)
            : Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                Note('Use a Web application client in your Google Cloud project. Enable the Gmail API and add this exact Authorized redirect URI:', color: Z.text),
                Container(
                  padding: const EdgeInsets.all(12),
                  decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(12)),
                  child: SelectableText('${g['redirectUri'] ?? ''}', style: TextStyle(fontFamily: 'monospace', fontSize: 13, color: Z.text)),
                ),
                const SizedBox(height: 12),
                ZField(controller: _clientId, label: 'Client ID', maxLength: 256),
                const SizedBox(height: 10),
                ZField(controller: _secret, label: 'Client secret', obscure: true, maxLength: 512),
                const SizedBox(height: 12),
                Row(children: [
                  ZSwitch(value: _send, onChanged: (v) => setState(() => _send = v)),
                  const SizedBox(width: 10),
                  Text('Allow sending email', style: Z.t(15)),
                ]),
                const SizedBox(height: 14),
                Align(
                  alignment: Alignment.centerLeft,
                  child: ZButton(
                    connected ? 'Save client and disconnect' : 'Save client',
                    busy: _busy,
                    onTap: () => _do(() async {
                      await widget.store.call('PUT', '/api/connections/gmail', {'clientId': _clientId.text, 'clientSecret': _secret.text, 'allowSending': _send});
                      _secret.clear();
                      await _load();
                      await widget.onChanged();
                    }),
                  ),
                ),
                const SizedBox(height: 6),
              ]),
      ),
      const SizedBox(height: 10),
      Wrap(spacing: 10, runSpacing: 10, children: [
        if (g['configured'] == true)
          ZButton(
            connected ? 'Reconnect Google' : 'Connect Google',
            primary: true,
            onTap: _busy
                ? null
                : () => _do(() async {
                      final r = asJson(await widget.store.call('POST', '/api/connections/gmail/connect', {}));
                      _url = '${r['url']}';
                      await launchUrl(Uri.parse(_url!), mode: LaunchMode.externalApplication);
                    }),
          ),
        if (connected)
          ZButton(
            'Disconnect',
            onTap: _busy
                ? null
                : () => _do(() async {
                      final r = asJson(await widget.store.call('DELETE', '/api/connections/gmail'));
                      await _load();
                      await widget.onChanged();
                      if (r['revoked'] != true) {
                        _result = 'Disconnected in ZevBot. Google could not confirm revocation; remove access in your Google Account permissions too.';
                      }
                    }),
          ),
      ]),
      if (_url != null)
        Padding(
          padding: const EdgeInsets.only(top: 12),
          child: Pressable(
            onTap: () => launchUrl(Uri.parse(_url!), mode: LaunchMode.externalApplication),
            child: Text('Continue with Google', style: Z.t(15, color: Z.accent).copyWith(decoration: TextDecoration.underline)),
          ),
        ),
      if (_result.isNotEmpty) Note(_result),
    ]);
  }
}

/// Google Colab: the cloud GPU for heavy renders.
class ColabDetail extends StatefulWidget {
  const ColabDetail({super.key, required this.store, this.onBack, this.onChanged});
  final Store store;

  /// Null in Settings, where there is no list to go back to.
  final VoidCallback? onBack;
  final VoidCallback? onChanged;
  @override
  State<ColabDetail> createState() => _ColabDetailState();
}

class _ColabDetailState extends State<ColabDetail> with WidgetsBindingObserver {
  Json? _status;
  String _result = '';
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _load();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  /// Back from Google's page: the new state shows by itself.
  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) _load();
  }

  Future<void> _load() async {
    try {
      final st = asJson(await widget.store.call('GET', '/api/connections/colab'));
      if (!mounted) return;
      final changed = _status != null && _status!['connected'] != st['connected'];
      setState(() => _status = st);
      if (changed) widget.onChanged?.call();
    } catch (e) {
      if (mounted) setState(() => _result = errorText(e));
    }
  }

  Future<void> _run(Future<void> Function() fn) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _result = '';
    });
    try {
      await fn();
    } catch (e) {
      _result = errorText(e);
    }
    if (mounted) setState(() => _busy = false);
  }

  Future<void> _save(Json body) => _run(() async {
        await widget.store.call('PUT', '/api/connections/colab', body);
        await _load();
      });

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final st = _status;
    final connected = st?['connected'] == true;
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      if (widget.onBack != null) _backButton(widget.onBack!),
      _heading(const {'id': 'google_colab', 'logo': 'google', 'name': 'Google Colab GPU'}, connected ? 'Connected${st?['plan'] == null ? '' : ' · Colab ${st!['plan']}'}' : 'Direct Google connection'),
      Note(
        connected
            ? 'Bots send heavy renders to the GPU by themselves and bring the files back. The machine turns off a few minutes after the last job.'
            : 'Connect your Google account that has Colab Pro. Bots then render videos on its GPU, many times faster than on your server. Without a free GPU they use the server as before.',
        color: Z.text,
        margin: const EdgeInsets.symmetric(vertical: 10),
      ),
      if (st?['error'] != null) Note('${st!['error']}', color: Z.textDim, margin: const EdgeInsets.only(bottom: 10)),
      if (connected) ...[
        Row(children: [
          Expanded(child: Text('Use the GPU for heavy work', style: Z.t(15))),
          ZSwitch(value: st!['enabled'] == true, onChanged: (v) => _save({'enabled': v})),
        ]),
        const SizedBox(height: 8),
        Wrap(spacing: 8, runSpacing: 8, children: [
          for (final g in asList(st['gpus']))
            _FilterButton(label: '${g['id']} · ${g['unitsPerHour']} units/h', pressed: g['id'] == st['gpu'], onTap: () => _save({'gpu': g['id']})),
        ]),
        Note('Used this month: about ${st['usedUnits']} units. ZevBot stops at ${st['monthlyUnits']}.${st['machineOn'] == true ? ' A GPU machine is on now.' : ''}', color: Z.textDim, margin: const EdgeInsets.symmetric(vertical: 12)),
      ],
      if (st != null)
        Wrap(spacing: 8, runSpacing: 8, children: [
          if (st['configured'] == true)
            _FilterButton(
              label: connected ? 'Reconnect' : 'Connect Google Colab',
              onTap: () => _run(() async {
                final r = asJson(await widget.store.call('POST', '/api/connections/colab/connect', {}));
                await launchUrl(Uri.parse('${r['url']}'), mode: LaunchMode.externalApplication);
              }),
            )
          else
            Note('Get a Colab plan at colab.research.google.com, save your own Google OAuth client in Settings → APIs & Integrations, then connect here.', color: Z.textDim),
          if (connected)
            _FilterButton(
              label: 'Disconnect',
              onTap: () => _run(() async {
                await widget.store.call('DELETE', '/api/connections/colab');
                await _load();
              }),
            ),
        ]),
      if (_result.isNotEmpty) Note(_result, color: Z.textDim, margin: const EdgeInsets.only(top: 10)),
    ]);
  }
}

class _YouTubeDetail extends StatefulWidget {
  const _YouTubeDetail({required this.store, required this.onBack, required this.onChanged});
  final Store store;
  final VoidCallback onBack;
  final VoidCallback onChanged;
  @override
  State<_YouTubeDetail> createState() => _YouTubeDetailState();
}

class _YouTubeDetailState extends State<_YouTubeDetail> {
  final _clientId = TextEditingController();
  final _clientSecret = TextEditingController();
  Json? _status;
  List<Json> _brands = const [];
  String _result = '';
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _clientId.dispose();
    _clientSecret.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final res = await Future.wait([
        widget.store.call('GET', '/api/connections/youtube'),
        widget.store.call('GET', '/api/planner').catchError((_) => {'brands': []}),
      ]);
      final st = asJson(res[0]);
      if (!mounted) return;
      setState(() {
        _status = st;
        _brands = asList(asJson(res[1])['brands']);
        if (_clientId.text.isEmpty) _clientId.text = '${st['clientId'] ?? ''}';
      });
    } catch (e) {
      if (mounted) setState(() => _result = errorText(e));
    }
  }

  Future<void> _run(Future<void> Function() fn) async {
    setState(() {
      _busy = true;
      _result = '';
    });
    try {
      await fn();
    } catch (e) {
      _result = errorText(e);
    }
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final st = _status;
    final connected = st?['connected'] == true;
    final configured = st?['configured'] == true;
    final channels = asList(st?['channels']);
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      _backButton(widget.onBack),
      _heading(const {'id': 'youtube', 'name': 'YouTube'}, 'Direct YouTube Data API v3 connection'),
      Note(
        connected
            ? 'Connected. Linked YouTube channels upload videos & Shorts directly via API and sync channel + per-video stats.'
            : 'Configure a Google OAuth client with YouTube Data API v3 enabled to publish Shorts/videos and sync stats.',
        color: Z.text,
        margin: const EdgeInsets.symmetric(vertical: 10),
      ),
      if (st?['redirectUri'] != null)
        Container(
          margin: const EdgeInsets.only(bottom: 10),
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(10)),
          child: SelectableText('Redirect URI: ${st!['redirectUri']}', style: TextStyle(fontFamily: 'monospace', fontSize: 12, color: Z.textDim)),
        ),
      TextField(controller: _clientId, decoration: const InputDecoration(labelText: 'Google OAuth Client ID')),
      const SizedBox(height: 8),
      TextField(controller: _clientSecret, obscureText: true, decoration: InputDecoration(labelText: 'Client Secret', hintText: configured ? 'Saved; leave empty to keep' : null)),
      const SizedBox(height: 12),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          _FilterButton(
            label: 'Save client',
            onTap: () { if (_busy) return; _run(() async {
                      await widget.store.call('PUT', '/api/connections/youtube', {'clientId': _clientId.text.trim(), 'clientSecret': _clientSecret.text.trim()});
                      _clientSecret.clear();
                      await _load();
                      widget.onChanged();
                      _result = 'Client saved.';
                    }); },
          ),
          if (configured)
            _FilterButton(
              label: connected ? 'Reconnect Google' : 'Connect YouTube',
              onTap: () { if (_busy) return; _run(() async {
                        final r = asJson(await widget.store.call('POST', '/api/connections/youtube/connect', {}));
                        await launchUrl(Uri.parse('${r['url']}'), mode: LaunchMode.externalApplication);
                      }); },
            ),
          if (connected)
            _FilterButton(
              label: 'Refresh channels',
              onTap: () { if (_busy) return; _run(() async {
                        await widget.store.call('POST', '/api/connections/youtube/refresh', {});
                        await _load();
                      }); },
            ),
          if (connected)
            _FilterButton(
              label: 'Disconnect',
              onTap: () { if (_busy) return; _run(() async {
                        await widget.store.call('DELETE', '/api/connections/youtube');
                        await _load();
                        widget.onChanged();
                      }); },
            ),
        ],
      ),
      if (connected && channels.isNotEmpty) ...[
        const SizedBox(height: 14),
        Text('YouTube channels', style: Z.t(15, weight: FontWeight.w600)),
        const SizedBox(height: 6),
        for (final ch in channels)
          Container(
            margin: const EdgeInsets.only(bottom: 8),
            padding: const EdgeInsets.all(10),
            decoration: BoxDecoration(color: Z.card, borderRadius: BorderRadius.circular(10), border: Border.all(color: Z.line)),
            child: Row(
              children: [
                Expanded(
                  child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                    Text('${ch['title']}', style: Z.t(14, weight: FontWeight.w500)),
                    Text('${ch['handle']}', style: Z.t(12.5, color: Z.textDim)),
                  ]),
                ),
                if (_brands.isNotEmpty)
                  _FilterButton(
                    label: 'Link to ${_brands.first['name']}',
                    onTap: () { if (_busy) return; _run(() async {
                              await widget.store.call('POST', '/api/connections/youtube/link', {'key': ch['key'], 'brandId': _brands.first['id']});
                              await _load();
                              _result = 'Linked to ${_brands.first['name']}.';
                            }); },
                  ),
              ],
            ),
          ),
      ],
      if (_result.isNotEmpty) Note(_result, color: Z.textDim, margin: EdgeInsets.only(top: 10)),
    ]);
  }
}

class _MetaDetail extends StatefulWidget {
  const _MetaDetail({required this.store, required this.onBack, required this.onChanged});
  final Store store;
  final VoidCallback onBack;
  final VoidCallback onChanged;
  @override
  State<_MetaDetail> createState() => _MetaDetailState();
}

class _MetaDetailState extends State<_MetaDetail> {
  List<Json> _brands = [];
  Json? _status;
  String _result = '';
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    try {
      final st = asJson(await widget.store.call('GET', '/api/connections/meta'));
      var brands = <Json>[];
      if (st['connected'] == true) {
        try {
          brands = asList(asJson(await widget.store.call('GET', '/api/planner'))['brands']);
        } catch (_) {}
      }
      if (mounted) {
        setState(() {
          _status = st;
          _brands = brands;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _result = errorText(e));
    }
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final st = _status;
    final connected = st?['connected'] == true;
    final configured = st?['configured'] == true;
    final accounts = asList(st?['accounts']);
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      _backButton(widget.onBack),
      _heading(const {'id': 'meta', 'name': 'Facebook & Instagram'}, 'Direct Meta Graph API connection'),
      Note(
        connected
            ? 'Connected as ${st?['name'] ?? 'your account'} (${accounts.length} pages/accounts).'
            : 'Configure your Meta App ID & secret in Web Apps settings, then connect Facebook Pages and Instagram accounts.',
        color: Z.text,
        margin: const EdgeInsets.symmetric(vertical: 10),
      ),
      if (configured)
        Align(
          alignment: Alignment.centerLeft,
          child: _FilterButton(
            label: connected ? 'Reconnect Facebook' : 'Connect Facebook',
            onTap: () async {
              if (_busy) return;
                    setState(() => _busy = true);
                    try {
                      final r = asJson(await widget.store.call('POST', '/api/connections/meta/connect', {}));
                      await launchUrl(Uri.parse('${r['url']}'), mode: LaunchMode.externalApplication);
                    } catch (e) {
                      _result = errorText(e);
                    }
                    if (mounted) setState(() => _busy = false);
                  },
          ),
        ),
      if (connected) ...[
        const GroupLabel('Pages and Instagram accounts'),
        if (accounts.isEmpty) const Note('No Pages came back. Check that you chose your Pages and Instagram accounts while connecting, then reconnect.'),
        if (accounts.isNotEmpty) ZCard(children: [for (final a in accounts) _account(a)]),
        const SizedBox(height: 10),
        Align(alignment: Alignment.centerLeft, child: _FilterButton(label: 'Refresh list', onTap: () => _do('refresh', {}, 'The list is up to date.'))),
      ],
      if (_result.isNotEmpty) Note(_result, color: Z.textDim, margin: EdgeInsets.only(top: 10)),
    ]);
  }

  Widget _account(Json a) {
    final instagram = a['kind'] == 'instagram';
    final linked = asList(a['linked']).map((l) => '${l['brand']}').join(', ');
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 10, 10, 10),
      child: Row(children: [
        Expanded(
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Text(instagram ? '@${a['name']}' : '${a['name']}', style: Z.t(16, weight: FontWeight.w500)),
            Text('${instagram ? 'Instagram' : 'Facebook Page'}${linked.isEmpty ? '' : ' · $linked'}', style: Z.t(14, color: Z.textDim)),
          ]),
        ),
        if (_brands.isNotEmpty)
          Builder(
            builder: (at) => _FilterButton(
              label: 'Add to brand',
              onTap: () => showMenuAt(at, rectOf(at), [
                for (final b in _brands) MenuItem('${b['name']}', () => _do('link', {'account': a['key'], 'brandId': b['id']}, 'Added to the brand. Its posts now go out through the API.')),
              ], alignRight: true),
            ),
          ),
      ]),
    );
  }

  Future<void> _do(String what, Json body, String done) async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      await widget.store.call('POST', '/api/connections/meta/$what', body);
      _result = done;
      await _load();
    } catch (e) {
      _result = errorText(e);
    }
    if (mounted) setState(() => _busy = false);
  }
}


class _GoogleSitesDetail extends StatefulWidget {
  const _GoogleSitesDetail({required this.store, required this.onBack, required this.onChanged});
  final Store store;
  final VoidCallback onBack;
  final VoidCallback onChanged;
  @override
  State<_GoogleSitesDetail> createState() => _GoogleSitesDetailState();
}

class _GoogleSitesDetailState extends State<_GoogleSitesDetail> {
  final _clientId = TextEditingController();
  final _clientSecret = TextEditingController();
  Json? _status;
  String _result = '';
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _clientId.dispose();
    _clientSecret.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final st = asJson(await widget.store.call('GET', '/api/connections/google-sites'));
      if (!mounted) return;
      setState(() {
        _status = st;
        if (_clientId.text.isEmpty) _clientId.text = '${st['clientId'] ?? ''}';
      });
    } catch (e) {
      if (mounted) setState(() => _result = errorText(e));
    }
  }

  Future<void> _run(Future<void> Function() fn) async {
    setState(() { _busy = true; _result = ''; });
    try { await fn(); } catch (e) { _result = errorText(e); }
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final st = _status;
    final connected = st?['connected'] == true;
    final configured = st?['configured'] == true;
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      _backButton(widget.onBack),
      _heading(const {'id': 'google_sites', 'name': 'Google Search Console & Analytics'}, 'Direct Google OAuth (read-only GSC + GA4)'),
      Note(
        connected
            ? 'Connected as ${st?['email'] ?? 'Google account'}. Websites can sync Search Console queries and GA4 visitors.'
            : 'Configure a Google OAuth client with Search Console and Analytics Data API enabled.',
        color: Z.text,
        margin: const EdgeInsets.symmetric(vertical: 10),
      ),
      if (st?['redirectUri'] != null)
        Note('Redirect URI: ${st!['redirectUri']}', color: Z.textDim, margin: EdgeInsets.only(bottom: 10)),
      TextField(controller: _clientId, decoration: const InputDecoration(labelText: 'Client ID')),
      const SizedBox(height: 8),
      TextField(controller: _clientSecret, obscureText: true, decoration: const InputDecoration(labelText: 'Client secret')),
      const SizedBox(height: 12),
      Wrap(spacing: 8, runSpacing: 8, children: [
        _FilterButton(
          label: 'Save credentials',
          onTap: () {
            if (_busy) return;
            _run(() async {
              await widget.store.call('PUT', '/api/connections/google-sites', {'clientId': _clientId.text.trim(), 'clientSecret': _clientSecret.text.trim()});
              _clientSecret.clear();
              await _load();
              widget.onChanged();
              _result = 'Credentials saved.';
            });
          },
        ),
        if (configured)
          _FilterButton(
            label: connected ? 'Reconnect Google' : 'Connect Google',
            onTap: () {
              if (_busy) return;
              _run(() async {
                final r = asJson(await widget.store.call('POST', '/api/connections/google-sites/connect', {}));
                final url = Uri.tryParse('${r['url'] ?? ''}');
                if (url != null) await launchUrl(url, mode: LaunchMode.externalApplication);
              });
            },
          ),
        if (connected)
          _FilterButton(
            label: 'Discover sites',
            onTap: () {
              if (_busy) return;
              _run(() async {
                final r = asJson(await widget.store.call('POST', '/api/connections/google-sites/refresh', {}));
                _result = 'Found ${asList(r['gsc']).length} GSC site(s) and ${asList(r['ga4']).length} GA4 propert(ies).';
              });
            },
          ),
        if (connected)
          _FilterButton(
            label: 'Disconnect',
            onTap: () {
              if (_busy) return;
              _run(() async {
                await widget.store.call('DELETE', '/api/connections/google-sites');
                await _load();
                widget.onChanged();
                _result = 'Disconnected.';
              });
            },
          ),
      ]),
      if (_result.isNotEmpty) Note(_result, color: Z.textDim, margin: EdgeInsets.only(top: 10)),
    ]);
  }
}

class _LinkedInDetail extends StatefulWidget {
  const _LinkedInDetail({required this.store, required this.onBack, required this.onChanged});
  final Store store;
  final VoidCallback onBack;
  final VoidCallback onChanged;
  @override
  State<_LinkedInDetail> createState() => _LinkedInDetailState();
}

class _LinkedInDetailState extends State<_LinkedInDetail> {
  final _clientId = TextEditingController();
  final _clientSecret = TextEditingController();
  final _orgId = TextEditingController();
  Json? _status;
  List<Json> _brands = const [];
  String _result = '';
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _clientId.dispose();
    _clientSecret.dispose();
    _orgId.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final res = await Future.wait([
        widget.store.call('GET', '/api/connections/linkedin'),
        widget.store.call('GET', '/api/planner').catchError((_) => {'brands': []}),
      ]);
      final st = asJson(res[0]);
      if (!mounted) return;
      setState(() {
        _status = st;
        _brands = asList(asJson(res[1])['brands']);
        if (_clientId.text.isEmpty) _clientId.text = '${st['clientId'] ?? ''}';
        if (_orgId.text.isEmpty) _orgId.text = '${st['orgId'] ?? ''}';
      });
    } catch (e) {
      if (mounted) setState(() => _result = errorText(e));
    }
  }

  Future<void> _run(Future<void> Function() fn) async {
    setState(() { _busy = true; _result = ''; });
    try { await fn(); } catch (e) { _result = errorText(e); }
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final st = _status;
    final connected = st?['connected'] == true;
    final configured = st?['configured'] == true;
    final accounts = asList(st?['accounts']);
    final who = st?['profile']?['name'] ?? 'your LinkedIn account';
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      _backButton(widget.onBack),
      _heading(const {'id': 'linkedin', 'name': 'LinkedIn'}, 'Direct LinkedIn API connection'),
      Note(
        connected
            ? 'Connected as $who. Linked profiles publish text, link and media posts through the API.'
            : 'Configure a LinkedIn app with OpenID Connect and Share on LinkedIn to publish posts and sync stats.',
        color: Z.text,
        margin: const EdgeInsets.symmetric(vertical: 10),
      ),
      if (st?['redirectUri'] != null)
        Container(
          margin: const EdgeInsets.only(bottom: 10),
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(10)),
          child: SelectableText('Redirect URI: ${st!['redirectUri']}', style: TextStyle(fontFamily: 'monospace', fontSize: 12, color: Z.textDim)),
        ),
      TextField(controller: _clientId, decoration: const InputDecoration(labelText: 'LinkedIn Client ID')),
      const SizedBox(height: 8),
      TextField(controller: _clientSecret, obscureText: true, decoration: InputDecoration(labelText: 'Client Secret', hintText: configured ? 'Saved; leave empty to keep' : null)),
      const SizedBox(height: 8),
      TextField(controller: _orgId, decoration: const InputDecoration(labelText: 'Organization ID (optional)')),
      const SizedBox(height: 12),
      Wrap(spacing: 8, runSpacing: 8, children: [
        _FilterButton(
          label: 'Save app',
          onTap: () { if (_busy) return; _run(() async {
            await widget.store.call('PUT', '/api/connections/linkedin', {'clientId': _clientId.text.trim(), 'clientSecret': _clientSecret.text.trim(), 'orgId': _orgId.text.trim()});
            _clientSecret.clear();
            await _load();
            widget.onChanged();
            _result = 'App saved.';
          }); },
        ),
        if (configured)
          _FilterButton(
            label: connected ? 'Reconnect LinkedIn' : 'Connect LinkedIn',
            onTap: () { if (_busy) return; _run(() async {
              final r = asJson(await widget.store.call('POST', '/api/connections/linkedin/connect', {}));
              await launchUrl(Uri.parse('${r['url']}'), mode: LaunchMode.externalApplication);
            }); },
          ),
        if (connected)
          _FilterButton(
            label: 'Refresh profile',
            onTap: () { if (_busy) return; _run(() async {
              await widget.store.call('POST', '/api/connections/linkedin/refresh', {});
              await _load();
            }); },
          ),
        if (connected)
          _FilterButton(
            label: 'Disconnect',
            onTap: () { if (_busy) return; _run(() async {
              await widget.store.call('DELETE', '/api/connections/linkedin');
              await _load();
              widget.onChanged();
            }); },
          ),
      ]),
      if (connected && accounts.isNotEmpty) ...[
        const SizedBox(height: 14),
        Text('LinkedIn accounts', style: Z.t(15, weight: FontWeight.w600)),
        const SizedBox(height: 6),
        for (final a in accounts)
          Container(
            margin: const EdgeInsets.only(bottom: 8),
            padding: const EdgeInsets.all(10),
            decoration: BoxDecoration(color: Z.card, borderRadius: BorderRadius.circular(10), border: Border.all(color: Z.line)),
            child: Row(children: [
              Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text('${a['name']}', style: Z.t(14, weight: FontWeight.w500)),
                Text('${a['handle'] ?? a['kind']}', style: Z.t(12.5, color: Z.textDim)),
              ])),
              if (_brands.isNotEmpty)
                _FilterButton(
                  label: 'Link to ${_brands.first['name']}',
                  onTap: () { if (_busy) return; _run(() async {
                    await widget.store.call('POST', '/api/connections/linkedin/link', {'key': a['key'], 'brandId': _brands.first['id']});
                    await _load();
                    _result = 'Linked to ${_brands.first['name']}.';
                  }); },
                ),
            ]),
          ),
      ],
      if (_result.isNotEmpty) Note(_result, color: Z.textDim, margin: EdgeInsets.only(top: 10)),
    ]);
  }
}

class _TikTokDetail extends StatefulWidget {
  const _TikTokDetail({required this.store, required this.onBack, required this.onChanged});
  final Store store;
  final VoidCallback onBack;
  final VoidCallback onChanged;
  @override
  State<_TikTokDetail> createState() => _TikTokDetailState();
}

class _TikTokDetailState extends State<_TikTokDetail> {
  final _clientKey = TextEditingController();
  final _clientSecret = TextEditingController();
  Json? _status;
  List<Json> _brands = const [];
  String _result = '';
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _clientKey.dispose();
    _clientSecret.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final res = await Future.wait([
        widget.store.call('GET', '/api/connections/tiktok'),
        widget.store.call('GET', '/api/planner').catchError((_) => {'brands': []}),
      ]);
      final st = asJson(res[0]);
      if (!mounted) return;
      setState(() {
        _status = st;
        _brands = asList(asJson(res[1])['brands']);
        if (_clientKey.text.isEmpty) _clientKey.text = '${st['clientKey'] ?? ''}';
      });
    } catch (e) {
      if (mounted) setState(() => _result = errorText(e));
    }
  }

  Future<void> _run(Future<void> Function() fn) async {
    setState(() { _busy = true; _result = ''; });
    try { await fn(); } catch (e) { _result = errorText(e); }
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final st = _status;
    final connected = st?['connected'] == true;
    final configured = st?['configured'] == true;
    final accounts = asList(st?['accounts']);
    final who = st?['profile']?['displayName'] ?? st?['profile']?['username'] ?? 'your TikTok account';
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      _backButton(widget.onBack),
      _heading(const {'id': 'tiktok', 'name': 'TikTok'}, 'Direct TikTok Content Posting API v2 connection'),
      Note(
        connected
            ? 'Connected as $who. Linked accounts publish videos and photos through the API.'
            : 'Configure a TikTok app with Login Kit and Content Posting API to publish videos and photos.',
        color: Z.text,
        margin: const EdgeInsets.symmetric(vertical: 10),
      ),
      if (st?['redirectUri'] != null)
        Container(
          margin: const EdgeInsets.only(bottom: 10),
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(10)),
          child: SelectableText('Redirect URI: ${st!['redirectUri']}', style: TextStyle(fontFamily: 'monospace', fontSize: 12, color: Z.textDim)),
        ),
      TextField(controller: _clientKey, decoration: const InputDecoration(labelText: 'TikTok Client Key')),
      const SizedBox(height: 8),
      TextField(controller: _clientSecret, obscureText: true, decoration: InputDecoration(labelText: 'Client Secret', hintText: configured ? 'Saved; leave empty to keep' : null)),
      const SizedBox(height: 12),
      Wrap(spacing: 8, runSpacing: 8, children: [
        _FilterButton(
          label: 'Save app',
          onTap: () { if (_busy) return; _run(() async {
            await widget.store.call('PUT', '/api/connections/tiktok', {'clientKey': _clientKey.text.trim(), 'clientSecret': _clientSecret.text.trim()});
            _clientSecret.clear();
            await _load();
            widget.onChanged();
            _result = 'App saved.';
          }); },
        ),
        if (configured)
          _FilterButton(
            label: connected ? 'Reconnect TikTok' : 'Connect TikTok',
            onTap: () { if (_busy) return; _run(() async {
              final r = asJson(await widget.store.call('POST', '/api/connections/tiktok/connect', {}));
              await launchUrl(Uri.parse('${r['url']}'), mode: LaunchMode.externalApplication);
            }); },
          ),
        if (connected)
          _FilterButton(
            label: 'Refresh profile',
            onTap: () { if (_busy) return; _run(() async {
              await widget.store.call('POST', '/api/connections/tiktok/refresh', {});
              await _load();
            }); },
          ),
        if (connected)
          _FilterButton(
            label: 'Disconnect',
            onTap: () { if (_busy) return; _run(() async {
              await widget.store.call('DELETE', '/api/connections/tiktok');
              await _load();
              widget.onChanged();
            }); },
          ),
      ]),
      if (connected && accounts.isNotEmpty) ...[
        const SizedBox(height: 14),
        Text('TikTok account', style: Z.t(15, weight: FontWeight.w600)),
        const SizedBox(height: 6),
        for (final a in accounts)
          Container(
            margin: const EdgeInsets.only(bottom: 8),
            padding: const EdgeInsets.all(10),
            decoration: BoxDecoration(color: Z.card, borderRadius: BorderRadius.circular(10), border: Border.all(color: Z.line)),
            child: Row(children: [
              Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text('${a['name']}', style: Z.t(14, weight: FontWeight.w500)),
                Text('${a['handle'] ?? ''}', style: Z.t(12.5, color: Z.textDim)),
              ])),
              if (_brands.isNotEmpty)
                _FilterButton(
                  label: 'Link to ${_brands.first['name']}',
                  onTap: () { if (_busy) return; _run(() async {
                    await widget.store.call('POST', '/api/connections/tiktok/link', {'key': a['key'], 'brandId': _brands.first['id']});
                    await _load();
                    _result = 'Linked to ${_brands.first['name']}.';
                  }); },
                ),
            ]),
          ),
      ],
      if (_result.isNotEmpty) Note(_result, color: Z.textDim, margin: EdgeInsets.only(top: 10)),
    ]);
  }
}
