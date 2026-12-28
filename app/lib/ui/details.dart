import 'dart:math';
import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:webview_flutter/webview_flutter.dart';
import 'package:webview_flutter_android/webview_flutter_android.dart';

import '../api.dart';
import '../avatar.dart';
import 'bot_character.dart';
import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'chat.dart';
import 'common.dart';
import 'voice_settings.dart';
import 'save.dart';
import 'screen_touch.dart';

const harnessNames = {'claude': 'Claude Code', 'codex': 'Codex', 'pi': 'Pi'};

List<(String, String)> harnessOptions(Store s) =>
    (s.harnesses.isEmpty ? harnessNames.keys.toList() : s.harnesses).map((h) => (h, s.enforcedActions && h == 'pi' ? 'Connected AI' : (harnessNames[h] ?? h))).toList();

/// A card of rows with hairlines between them (web `.d-card`).
class DCard extends StatelessWidget {
  const DCard({super.key, required this.children});
  final List<Widget> children;
  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.symmetric(vertical: 4),
    decoration: BoxDecoration(
      color: Z.card,
      borderRadius: BorderRadius.circular(Z.rLg),
      border: Border.all(color: Z.line),
    ),
    clipBehavior: Clip.antiAlias,
    child: Column(
      children: [
        for (var i = 0; i < children.length; i++) ...[if (i > 0) Divider(height: 1, thickness: 1, color: Z.line), children[i]],
      ],
    ),
  );
}

class DSection extends StatelessWidget {
  const DSection(this.text, {super.key});
  final String text;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(8, 24, 8, 8),
    child: Text(
      text.toUpperCase(),
      style: Z.t(13, color: Z.textFaint, spacing: 13 * .06),
    ),
  );
}

class DItem extends StatelessWidget {
  const DItem({super.key, required this.children, this.onTap, this.padding = const EdgeInsets.symmetric(horizontal: 16, vertical: 12)});
  final List<Widget> children;
  final VoidCallback? onTap;
  final EdgeInsets padding;
  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final row = Padding(
      padding: padding,
      child: Row(children: children),
    );
    return onTap == null ? row : Pressable(scale: .98, onTap: onTap, child: row);
  }
}

/// The two- or three-way segmented pill (web `.d-tabs`).
class Segments extends StatelessWidget {
  const Segments({super.key, required this.options, required this.value, required this.onChanged});
  final List<(String, String)> options;
  final String value;
  final ValueChanged<String> onChanged;
  @override
  Widget build(BuildContext context) => SlidingPills(options: options, value: value, onChanged: onChanged);
}

/// Bot details (web `.details`), full screen on a phone, sliding in from the right.
class DetailsPanel extends StatefulWidget {
  const DetailsPanel({super.key, required this.store, required this.onClose, required this.onOpenScreen});
  final Store store;
  final VoidCallback onClose, onOpenScreen;
  @override
  State<DetailsPanel> createState() => _DetailsPanelState();
}

class _DetailsPanelState extends State<DetailsPanel> {
  String tab = 'activity';
  String direction = 'sent';
  List<Json> routines = [];
  List<Json> files = [];
  String fileError = '';
  bool loadingFiles = false;
  final _name = TextEditingController();
  final _nameFocus = FocusNode();
  String? _for;
  String? _selectedEngine;

  Store get s => widget.store;
  Json? get b => s.active;
  String get _path => '/api/bots/${Uri.encodeComponent(s.activeId ?? '')}';

  @override
  void initState() {
    super.initState();
    _nameFocus.addListener(() {
      if (!_nameFocus.hasFocus) _rename();
      setState(() {});
    });
    s.onLibrary = (id) {
      if (id == s.activeId && tab == 'library') _loadLibrary();
    };
    _load();
  }

  @override
  void dispose() {
    s.onLibrary = null;
    _name.dispose();
    _nameFocus.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final id = s.activeId;
    _for = id;
    _name.text = '${b?['name'] ?? ''}';
    routines = [];
    files = [];
    if (tab == 'library') _loadLibrary();
    try {
      final list = asList(await s.call('GET', '$_path/routines'));
      if (id == s.activeId && mounted) setState(() => routines = list);
    } catch (_) {}
  }

  Future<void> _loadLibrary() async {
    final id = s.activeId;
    setState(() {
      loadingFiles = true;
      fileError = '';
    });
    try {
      final list = asList(await s.call('GET', '$_path/files'));
      if (id == s.activeId) files = list;
    } catch (e) {
      if (id == s.activeId) fileError = e is ApiException ? e.message : '$e';
    } finally {
      if (id == s.activeId && mounted) setState(() => loadingFiles = false);
    }
  }

  Future<void> _patch(Json body) async {
    try {
      await s.patchBot(s.activeId!, body);
    } catch (e) {
      if (mounted && e is! LoginRequired) toast(context, '$e');
    }
    if (mounted) setState(() {});
  }

  void _rename() {
    final name = _name.text.trim();
    if (name.isNotEmpty && name != b?['name']) {
      _patch({'name': name});
    } else {
      _name.text = '${b?['name'] ?? ''}';
    }
  }

  Future<bool> _confirm(String text, String action) async {
    final ok = await showZDialog<bool>(
      context,
      (context) => ZDialog(
        maxWidth: 420,
        closable: false,
        children: [
          Text(text, style: Z.t(16, height: 1.5)),
          const SizedBox(height: 20),
          Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: [
              ZButton('Cancel', onTap: () => Navigator.pop(context, false)),
              const SizedBox(width: 8),
              ZButton(action, danger: true, onTap: () => Navigator.pop(context, true)),
            ],
          ),
        ],
      ),
    );
    return ok == true;
  }

  Future<void> _deleteFile(Json f) async {
    if (!await _confirm('Delete ${f['name']} from the Library? This frees its disk space and cannot be undone.', 'Delete')) return;
    try {
      await s.call('DELETE', '$_path/files/${Uri.encodeComponent('${f['direction']}')}/${Uri.encodeComponent('${f['id']}')}');
    } catch (e) {
      if (mounted && e is! LoginRequired) toast(context, '$e');
      return;
    }
    _loadLibrary();
  }

  SentFile _sent(Json f) => SentFile(fileUrl(s.activeId!, '${f['direction']}', '${f['id']}'), '${f['name']}');

  Future<void> _download(Json f) {
    final file = _sent(f);
    return saveToPhone(context, s.api, file.url, file.name);
  }

  Future<void> _exportBot() {
    final slug = '${b!['name']}'.toLowerCase().replaceAll(RegExp('[^a-z0-9]+'), '-').replaceAll(RegExp(r'^-|-$'), '');
    return saveToPhone(context, s.api, '/api/bots/${Uri.encodeComponent('${b!['id']}')}/export', '${slug.isEmpty ? 'bot' : slug}.zevbot.json');
  }

  Future<void> _deleteBot() async {
    final bot = b!;
    if (!await _confirm('Delete ${bot['name']}? This erases its chat, memory, and routines. Files on the computer stay.', 'Delete')) return;
    try {
      await s.call('DELETE', '/api/bots/${Uri.encodeComponent(bot['id'] as String)}');
      widget.onClose();
    } catch (e) {
      if (mounted && e is! LoginRequired) toast(context, '$e');
    }
  }

  Widget _chevronLink(String icon, String label, VoidCallback onTap, {bool danger = false}) => DItem(
    onTap: onTap,
    children: [
      ZIcon(icon, size: 20, color: danger ? Z.danger : Z.textDim),
      const SizedBox(width: 12),
      Expanded(
        child: Text(label, style: Z.t(16, color: danger ? Z.danger : Z.text)),
      ),
      if (!danger) ZIcon(ZIcons.chevron, size: 16, color: Z.textFaint),
    ],
  );

  Widget _activity(Json bot) {
    final working = bot['working'] == true;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const DSection('Suggested'),
        DCard(children: [_chevronLink(ZIcons.clock, 'Create a routine', () => _prefill('Set up a routine to ')), _chevronLink(ZIcons.job, 'Give it a job', () => _prefill('Your job: '))]),
        const DSection('Routines'),
        DCard(
          children: [
            if (routines.isEmpty)
              DItem(
                children: [Text('No routines yet.', style: Z.t(16, color: Z.textDim))],
              ),
            for (final r in routines)
              DItem(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text('${r['name']}', style: Z.t(16)),
                        Text(
                          '${r['cron'] ?? ''}',
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: Z.t(14.5, color: Z.textDim),
                        ),
                      ],
                    ),
                  ),
                  ZSwitch(
                    value: r['enabled'] == true,
                    onChanged: (v) async {
                      try {
                        r.addAll(asJson(await s.call('PATCH', '/api/routines/${Uri.encodeComponent('${r['id']}')}', {'enabled': v})));
                      } catch (e) {
                        if (mounted && e is! LoginRequired) toast(context, '$e');
                      }
                      if (mounted) setState(() {});
                    },
                  ),
                ],
              ),
          ],
        ),
        const DSection('Computer'),
        DCard(
          children: [
            DItem(
              onTap: s.screensAvailable ? widget.onOpenScreen : null,
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text("Bot's computer", style: Z.t(16, color: s.screensAvailable ? Z.text : Z.textDim)),
                      Text(
                        s.screensAvailable ? (working ? workLabel(bot) : 'Open screen') : 'Screen unavailable on this server',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: Z.t(14.5, color: Z.textDim),
                      ),
                    ],
                  ),
                ),
                Container(
                  width: 104,
                  height: 64,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    borderRadius: BorderRadius.circular(Z.rSm),
                    gradient: LinearGradient(
                      begin: Alignment.topLeft,
                      end: Alignment.bottomRight,
                      colors: working ? [Z.accentSoft, Z.card] : [Z.cardHi, Z.card],
                    ),
                  ),
                  child: Stack(
                    alignment: Alignment.center,
                    children: [
                      Opacity(
                        opacity: working ? 1 : .45,
                        child: ColorFiltered(
                          colorFilter: working
                              ? const ColorFilter.mode(Colors.transparent, BlendMode.dst)
                              : const ColorFilter.matrix(<double>[.2126, .7152, .0722, 0, 0, .2126, .7152, .0722, 0, 0, .2126, .7152, .0722, 0, 0, 0, 0, 0, 1, 0]),
                          child: BotAvatar(id: '${bot['id']}', color: '${bot['color']}', shape: bot['shape'] as String?, working: working, size: 40),
                        ),
                      ),
                      if (!working)
                        Positioned(
                          top: 4,
                          right: 10,
                          child: Text('z', style: Z.t(11, color: Z.textFaint)),
                        ),
                    ],
                  ),
                ),
              ],
            ),
          ],
        ),
      ],
    );
  }

  void _prefill(String text) {
    s.prefill.value = text;
    widget.onClose();
  }

  Widget _library(Json bot) {
    final groups = <String, List<Json>>{};
    for (final f in files.where((f) => f['direction'] == direction)) {
      final name = '${f['name']}';
      final ext = name.contains('.') ? name.split('.').last.toLowerCase() : '';
      final category = RegExp(r'^(png|jpe?g|gif|webp|svg|avif)$').hasMatch(ext)
          ? 'Images'
          : RegExp(r'^(mp4|webm|mov|mkv)$').hasMatch(ext)
          ? 'Videos'
          : RegExp(r'^(mp3|wav|ogg|flac|m4a)$').hasMatch(ext)
          ? 'Audio'
          : RegExp(r'^(pdf|docx?|md|txt|xlsx?|csv|pptx?)$').hasMatch(ext)
          ? 'Documents'
          : 'Other files';
      groups.putIfAbsent(category, () => []).add(f);
    }
    final rows = <Widget>[];
    for (final MapEntry(key: category, value: list) in groups.entries) {
      rows.add(
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 14, 16, 4),
          child: Text(
            category.toUpperCase(),
            style: Z.t(12, color: Z.textFaint, spacing: 12 * .06),
          ),
        ),
      );
      for (final f in list) {
        final name = '${f['name']}';
        final url = fileUrl('${bot['id']}', '${f['direction']}', '${f['id']}');
        final image = RegExp(r'\.(png|jpe?g|gif|webp)$', caseSensitive: false).hasMatch(name);
        final ext = name.contains('.') ? name.split('.').last : '';
        rows.add(
          DItem(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
            onTap: () => openFile(context, s, _sent(f)),
            children: [
              ClipRRect(
                borderRadius: BorderRadius.circular(10),
                child: Container(
                  width: 44,
                  height: 44,
                  color: Z.cardHi,
                  alignment: Alignment.center,
                  child: image
                      ? Image.network(s.api.resolve('$url?inline=true').toString(), headers: s.api.authHeaders, fit: BoxFit.cover, width: 44, height: 44, errorBuilder: (_, _, _) => const SizedBox())
                      : Text(
                          ext.length > 4 ? ext.substring(0, 4).toUpperCase() : ext.toUpperCase(),
                          style: Z.t(11, color: Z.textDim, weight: FontWeight.w600),
                        ),
                ),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(name, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(16)),
                    Text(sizeText((f['bytes'] as num?) ?? 0), style: Z.t(14.5, color: Z.textDim)),
                  ],
                ),
              ),
              Pressable(
                onTap: () => _download(f),
                semantics: 'Download $name',
                child: SizedBox(
                  width: 34,
                  height: 34,
                  child: Center(child: ZIcon(ZIcons.download, size: 20, color: Z.textDim, stroke: 2)),
                ),
              ),
              Pressable(
                onTap: () => _deleteFile(f),
                semantics: 'Delete $name',
                child: SizedBox(
                  width: 34,
                  height: 34,
                  child: Center(child: ZIcon(ZIcons.delete, size: 18, color: Z.textDim, stroke: 2)),
                ),
              ),
            ],
          ),
        );
      }
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const SizedBox(height: 10),
        Center(
          child: Segments(options: const [('sent', 'Sent'), ('received', 'Received')], value: direction, onChanged: (v) => setState(() => direction = v)),
        ),
        const SizedBox(height: 12),
        rows.isEmpty
            ? DCard(
                children: [
                  DItem(
                    children: [
                      Expanded(
                        child: Text(
                          fileError.isNotEmpty
                              ? fileError
                              : loadingFiles
                              ? 'Loading files…'
                              : 'No $direction files yet.',
                          style: Z.t(16, color: Z.textDim),
                        ),
                      ),
                    ],
                  ),
                ],
              )
            : Container(
                padding: const EdgeInsets.symmetric(vertical: 4),
                decoration: BoxDecoration(
                  color: Z.card,
                  borderRadius: BorderRadius.circular(Z.rLg),
                  border: Border.all(color: Z.line),
                ),
                child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: rows),
              ),
      ],
    );
  }

  String _engineOf(String? modelId) {
    if (modelId == null || modelId.isEmpty) return '';
    final idx = modelId.indexOf('/');
    return idx > 0 ? modelId.substring(0, idx) : '';
  }

  List<(String, String)> _engineOptions(List<Json> models) {
    final seen = <String>{};
    final out = <(String, String)>[];
    void add(String id, String label) {
      if (id.isEmpty || !seen.add(id)) return;
      out.add((id, label));
    }
    final claudeCount = models.where((m) => '${m['id'] ?? ''}'.startsWith('claude/')).length;
    add('claude', claudeCount > 0 ? 'Claude Code ($claudeCount)' : 'Claude Code');
    final codexCount = models.where((m) => '${m['id'] ?? ''}'.startsWith('codex/')).length;
    if (codexCount > 0) add('codex', 'Codex ($codexCount)');
    for (final m in models) {
      final p = _engineOf(m['id'] as String?);
      if (p.isNotEmpty && !seen.contains(p)) {
        final label = p == 'zev-custom'
            ? 'Custom API'
            : p == 'antigravity'
            ? 'Google Antigravity'
            : p;
        add(p, label);
      }
    }
    add('all', 'All connected');
    return out;
  }

  Widget _settings(Json bot) {
    final shapeKey = resolveBotShape(bot['shape'] as String?);
    final botColor = '${bot['color'] ?? '#059669'}';
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const DSection('Bot Engine & Model'),
        FutureBuilder<List<Json>>(
          future: s.modelsFor('${bot['harness'] ?? ''}'),
          builder: (context, snap) {
            final raw = snap.data ?? const [];
            final engines = s.enforcedActions ? _engineOptions(raw) : harnessOptions(s);
            final inferred = _engineOf(bot['model'] as String?);
            final activeEngine = s.enforcedActions
                ? (_selectedEngine ?? (inferred.isNotEmpty ? inferred : (raw.any((m) => '${m['id']}'.startsWith('claude/')) ? 'claude' : 'all')))
                : '${bot['harness'] ?? ''}';
            final filtered = (s.enforcedActions && activeEngine != 'all')
                ? raw.where((m) => '${m['id'] ?? ''}'.startsWith('$activeEngine/')).toList()
                : raw;
            final modelList = filtered.isNotEmpty ? filtered : raw;
            final options = s.enforcedActions && filtered.isNotEmpty
                ? filtered
                : Store.modelOptions(modelList, bot['model'] as String?);
            final current = options.firstWhere(
              (m) => '${m['id']}' == (bot['model'] ?? ''),
              orElse: () => options.isNotEmpty ? options.first : <String, dynamic>{'id': '', 'label': 'Provider default'},
            );
            return DCard(
              children: [
                DItem(
                  children: [
                    Expanded(child: Text('Engine', style: Z.t(15.5, weight: FontWeight.w600))),
                    Picker(
                      label: 'Engine',
                      options: engines,
                      value: engines.any((e) => e.$1 == activeEngine) ? activeEngine : (engines.isNotEmpty ? engines.first.$1 : ''),
                      onChanged: (v) {
                        if (!s.enforcedActions) {
                          _patch({'harness': v, 'model': null, 'effort': null});
                        } else {
                          setState(() => _selectedEngine = v);
                          if (v != 'all') {
                            final first = raw.where((m) => '${m['id'] ?? ''}'.startsWith('$v/')).toList();
                            if (first.isNotEmpty) {
                              _patch({'model': first.first['id'], 'effort': null});
                            }
                          }
                        }
                      },
                    ),
                  ],
                ),
                DItem(
                  children: [
                    Expanded(child: Text('Model', style: Z.t(15.5, weight: FontWeight.w600))),
                    Picker(
                      label: 'Model',
                      options: [for (final m in options) ('${m['id']}', '${m['label'] ?? m['id']}')],
                      value: '${current['id']}',
                      onChanged: (v) => _patch({'model': v.isEmpty ? null : v, 'effort': null}),
                    ),
                  ],
                ),
              ],
            );
          },
        ),
        if (bot['working'] == true && bot['activeModel'] != null) Note('Currently using ${bot['activeModel']}'),
        BotVoiceSettingsSection(store: s, botId: '${bot['id']}'),
        const DSection('Character Style'),
        DCard(
          children: [
            Padding(
              padding: const EdgeInsets.all(14),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text('Shape', style: Z.t(12.5, color: Z.textDim, weight: FontWeight.w600)),
                  const SizedBox(height: 10),
                  Wrap(
                    spacing: 10,
                    runSpacing: 10,
                    children: [
                      for (final sh in botCharacterShapes)
                        GestureDetector(
                          onTap: () => _patch({'shape': sh}),
                          child: Container(
                            width: 58,
                            height: 58,
                            alignment: Alignment.center,
                            decoration: BoxDecoration(
                              color: sh == shapeKey ? Z.accentSoft : Z.cardHi,
                              borderRadius: BorderRadius.circular(16),
                              border: Border.all(
                                color: sh == shapeKey ? Z.blue : Z.line,
                                width: sh == shapeKey ? 1.8 : 1,
                              ),
                            ),
                            child: BotCharacter(color: botColor, shape: sh, size: 40, ring: sh == shapeKey),
                          ),
                        ),
                    ],
                  ),
                  const SizedBox(height: 16),
                  Text('Primary Color', style: Z.t(12.5, color: Z.textDim, weight: FontWeight.w600)),
                  const SizedBox(height: 10),
                  Wrap(
                    spacing: 10,
                    runSpacing: 10,
                    children: [
                      for (final c in botCharacterColors)
                        GestureDetector(
                          onTap: () => _patch({'color': c}),
                          child: Container(
                            width: 30,
                            height: 30,
                            decoration: BoxDecoration(
                              color: parseBotHex(c),
                              shape: BoxShape.circle,
                              border: Border.all(
                                color: c.toLowerCase() == botColor.toLowerCase() ? Z.text : Colors.transparent,
                                width: 2.5,
                              ),
                            ),
                          ),
                        ),
                    ],
                  ),
                ],
              ),
            ),
          ],
        ),
        const SizedBox(height: 12),
        DCard(children: [_chevronLink(ZIcons.file, 'Export as a file', _exportBot)]),
        const Note('The file holds the role, skills and routines. Memory, chats, files and logins stay here.'),
        if (bot['primary'] != true) ...[
          const SizedBox(height: 12),
          DCard(children: [_chevronLink(ZIcons.trash, 'Delete Bot', _deleteBot, danger: true)]),
        ],
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final bot = b;
    if (bot == null) return ColoredBox(color: Z.surface);
    if (_for != s.activeId) _load();
    if (!_nameFocus.hasFocus && _name.text != bot['name']) _name.text = '${bot['name']}';
    final mq = MediaQuery.of(context);
    return ColoredBox(
      color: Z.surface,
      child: Stack(
        children: [
          ListView(
            padding: EdgeInsets.fromLTRB(22, 18 + mq.padding.top, 22, 30 + max(mq.padding.bottom, mq.viewInsets.bottom)),
            children: [
              const SizedBox(height: 34),
              Center(
                child: BotAvatar(id: '${bot['id']}', color: '${bot['color']}', shape: bot['shape'] as String?, working: bot['working'] == true, size: 120),
              ),
              const SizedBox(height: 14),
              AnimatedContainer(
                duration: const Duration(milliseconds: 150),
                decoration: BoxDecoration(
                  color: _nameFocus.hasFocus ? Z.card : Colors.transparent,
                  borderRadius: BorderRadius.circular(10),
                  border: Border.all(color: _nameFocus.hasFocus ? Z.accent : Colors.transparent),
                ),
                child: TextField(
                  controller: _name,
                  focusNode: _nameFocus,
                  textAlign: TextAlign.center,
                  maxLength: 60,
                  cursorColor: Z.text,
                  style: Z.t(23, weight: FontWeight.w500),
                  onSubmitted: (_) => _nameFocus.unfocus(),
                  decoration: const InputDecoration(isDense: true, counterText: '', border: InputBorder.none, contentPadding: EdgeInsets.symmetric(horizontal: 8, vertical: 4)),
                ),
              ),
              const SizedBox(height: 16),
              Center(
                child: Segments(
                  options: const [('activity', 'Activity'), ('library', 'Library'), ('settings', 'Settings')],
                  value: tab,
                  onChanged: (v) {
                    setState(() => tab = v);
                    if (v == 'library') _loadLibrary();
                  },
                ),
              ),
              AnimatedSwitcher(
                duration: const Duration(milliseconds: 150),
                switchInCurve: Z.ease,
                transitionBuilder: (child, a) => FadeTransition(
                  opacity: a,
                  child: SlideTransition(
                    position: Tween(begin: const Offset(0, .03), end: Offset.zero).animate(a),
                    child: child,
                  ),
                ),
                child: KeyedSubtree(key: ValueKey(tab), child: {'activity': _activity, 'library': _library, 'settings': _settings}[tab]!(bot)),
              ),
            ],
          ),
          Positioned(
            top: 16 + mq.padding.top,
            right: 16,
            child: CardIconButton(icon: ZIcons.close, label: 'Close', onTap: widget.onClose),
          ),
        ],
      ),
    );
  }
}

/// The Bot's computer screen (web '.screen'): the server's voxl viewer in an Android WebView,
/// behind a shield until "Take over", with native session cookie sync, mobile keyboard + special
/// keys dock, and multi-profile Chrome switcher.
class ScreenPanel extends StatefulWidget {
  const ScreenPanel({super.key, required this.store, required this.onClose});
  final Store store;
  final VoidCallback onClose;

  /// The viewer draws on a canvas: Android's WebView won't play a live video stream it
  /// wasn't tapped into, which left the screen black.
  static Uri viewerUri(Uri uri) => uri.replace(queryParameters: {...uri.queryParameters, 'present': 'canvas'});

  /// Extracts a non-empty Cookie header value for the native Android WebView CookieManager.
  static String? extractCookieHeader(Map<String, String> headers) {
    final raw = headers['Cookie'] ?? headers['cookie'];
    final trimmed = raw?.trim();
    return (trimmed == null || trimmed.isEmpty) ? null : trimmed;
  }

  /// What to do in the page so that it reads [after] where it read [before]: how many characters
  /// to take back, then what to type. Every change of the phone's keyboard goes through this at
  /// once, so a word appears letter by letter and a corrected word replaces the first try.
  static (int back, String text) typed(String before, String after) {
    final a = before.runes.toList(), b = after.runes.toList();
    var same = 0;
    while (same < a.length && same < b.length && a[same] == b[same]) {
      same++;
    }
    return (a.length - same, String.fromCharCodes(b.skip(same)));
  }

  /// How far to lift the picture so that the spot the owner tapped stays above the keyboard.
  /// The picture itself keeps its size and zoom.
  static double lift({required double tapped, required double rest, required double room}) {
    if (room >= rest || tapped <= room - 56) return 0;
    return (tapped - room / 2).clamp(0, rest - room).toDouble();
  }

  @override
  State<ScreenPanel> createState() => _ScreenPanelState();
}

/// The Bot's computer, live. Two fingers zoom it like a photo at any time; after Take over (or a
/// tap) a tap is a click and a long press a right click, and the native Keyboard dock sends Gboard/IME
/// text, Backspace, Enter, Paste, and shortcut keys directly into voxl.
class _ScreenPanelState extends State<ScreenPanel> {
  static const _webViewChannel = MethodChannel('com.zevbot.app/webview');
  static const _kbSentinel = '\u200B';

  WebViewController? _web;
  String? _url;
  String? _error;
  String? _toast;
  bool _takeover = false, _full = false, _loading = true, _keyboardOpen = false;
  bool _switchingProfile = false;
  List<Json> _profiles = const [];
  String _activeProfileId = '';
  Timer? _timer;
  Timer? _toastTimer;
  Size? _viewSize;

  /// The browser's open tabs, as the server lists them; they work while the bot rests, too.
  List<Json> _tabs = const [];
  bool _navigating = false;
  Timer? _tabsTimer;
  final _urlController = TextEditingController();
  final _urlFocus = FocusNode();

  /// What the browser's own address bar reads while the owner types in ours; null before the
  /// first letter.
  String? _urlTyped;

  final _kbController = TextEditingController(text: _kbSentinel);
  final _kbFocus = FocusNode();
  bool _kbResetting = false;
  String _kbSent = _kbSentinel;

  /// The keyboard opened by itself after a tap in a field, so it also closes by itself.
  bool _kbAuto = false;
  int _tapCount = 0;
  double _tappedY = 0;

  /// The picture's size without the keyboard: it keeps it, so the zoom never jumps.
  Size? _restSize;

  List<Json> _bookmarks = const [];

  @override
  void initState() {
    super.initState();
    _kbController.selection = const TextSelection.collapsed(offset: _kbSentinel.length);
    _kbController.addListener(_onKbChanged);
    final preview = widget.store.pendingPreview;
    widget.store.pendingPreview = null;
    _load().then((_) async {
      if (!mounted || _error != null) return;
      if (preview != null && !_full) _toggleFull();
      await _browser(preview == null ? 'start' : 'go', url: preview);
    });
    _loadProfiles();
    _loadBookmarks();
    _urlController.addListener(_onUrlTyped);
    _kbFocus.addListener(() {
      if (!_kbFocus.hasFocus && _keyboardOpen && mounted) setState(() => _keyboardOpen = false);
    });
    _urlFocus.addListener(() {
      if (!_urlFocus.hasFocus) {
        // Left without Go: the browser's bar shows its page's address again.
        if (_urlTyped != null) {
          _sendKey('Escape', 'Escape');
          _sendKey('Escape', 'Escape');
          _urlTyped = null;
        }
        return _showUrl();
      }
      _urlTyped = null;
      _urlController.text = '${_activeTab?['url'] ?? ''}';
      _urlController.selection = TextSelection(baseOffset: 0, extentOffset: _urlController.text.length);
    });
    _timer = Timer.periodic(const Duration(seconds: 60), (_) => _load());
    _tabsTimer = Timer.periodic(const Duration(seconds: 5), (_) {
      if (_error == null && !_navigating) _browser('list');
    });
  }

  /// The address bar is live: each letter also goes into the browser's own bar, which answers with
  /// its suggestions. Anything but adding at the end types the whole text again, because the
  /// browser may have completed the address itself.
  void _onUrlTyped() {
    if (!_urlFocus.hasFocus || _web == null || _loading || _error != null) return;
    final now = _urlController.text, before = _urlTyped;
    if (now == before || (before == null && now == '${_activeTab?['url'] ?? ''}')) return;
    if (!_takeover) setState(() => _takeover = true);
    if (before != null && now.startsWith(before)) {
      _sendEdit(0, now.substring(before.length));
    } else {
      _sendKey('l', 'KeyL', ctrl: true);
      now.isEmpty ? _sendKey('Backspace', 'Backspace') : _sendEdit(0, now);
    }
    _urlTyped = now;
  }

  Future<void> _goToUrl(String text) async {
    if (text.trim().isEmpty) return;
    if (_urlTyped != text) return _browser('go', url: text.trim());
    // It is already typed in the browser: only Enter is left.
    _urlTyped = null;
    Haptic.tap();
    await _sendKey('Enter', 'Enter');
    setState(() => _navigating = true);
    await Future<void>.delayed(const Duration(milliseconds: 1200));
    await _browser('list');
    if (mounted) setState(() => _navigating = false);
  }

  Json? get _activeTab {
    for (final t in _tabs) {
      if (t['active'] == true) return t;
    }
    return null;
  }

  void _showUrl() {
    if (_urlFocus.hasFocus) return;
    final url = '${_activeTab?['url'] ?? ''}';
    _urlController.text = url.startsWith('http') ? url.replaceFirst(RegExp(r'^https?://(www\.)?'), '').replaceFirst(RegExp(r'/$'), '') : '';
  }

  /// One browser action for the owner: open an address, switch or close a tab, go back.
  Future<void> _browser(String action, {String? url, Object? index}) async {
    final quiet = action == 'list' || action == 'start';
    if (!quiet) {
      Haptic.tap();
      setState(() {
        _navigating = true;
        _takeover = true; // using its tabs is using the computer
      });
    }
    final id = widget.store.activeId;
    try {
      final r = asJson(await widget.store.call('POST', '/api/bots/${Uri.encodeComponent(id ?? '')}/browser', {'action': action, 'url': ?url, 'index': ?index}));
      if (!mounted || id != widget.store.activeId) return;
      setState(() => _tabs = [for (final t in (r['tabs'] as List? ?? const [])) asJson(t)]);
      _showUrl();
    } catch (e) {
      if (!quiet) _showToast(e is ApiException ? e.message : 'The browser did not answer');
    } finally {
      if (mounted && !quiet) setState(() => _navigating = false);
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    _toastTimer?.cancel();
    _tabsTimer?.cancel();
    _urlController.removeListener(_onUrlTyped);
    _urlController.dispose();
    _urlFocus.dispose();
    _kbController.removeListener(_onKbChanged);
    _kbController.dispose();
    _kbFocus.dispose();
    if (_full) _setFull(false);
    super.dispose();
  }

  void _showToast(String msg) {
    _toastTimer?.cancel();
    if (!mounted) return;
    setState(() => _toast = msg);
    _toastTimer = Timer(const Duration(seconds: 3), () {
      if (mounted) setState(() => _toast = null);
    });
  }

  Future<void> _syncWebViewCookie(Uri uri, Backend api) async {
    if (uri.origin != api.origin) return;
    final cookie = ScreenPanel.extractCookieHeader(api.authHeaders);
    if (cookie == null) return;
    try {
      await _webViewChannel.invokeMethod('setSessionCookie', {
        'url': '${uri.origin}/',
        'cookie': cookie,
      });
    } on MissingPluginException {
      // Widget test or non-Android environment.
    } catch (_) {}
  }

  WebViewController _controller() {
    final web = WebViewController()
      ..setJavaScriptMode(JavaScriptMode.unrestricted)
      ..setBackgroundColor(Colors.black)
      ..addJavaScriptChannel('ZevTouch', onMessageReceived: _onTouch)
      ..setNavigationDelegate(
        NavigationDelegate(
          onPageFinished: (_) {
            if (mounted) setState(() => _loading = false);
            _injectMobileBridge();
            _nudge();
          },
          onHttpError: (HttpResponseError err) {
            final code = err.response?.statusCode ?? 0;
            // Only the viewer itself counts; a missing icon must not cover a working screen.
            final asked = err.request?.uri.path;
            if (asked != null && _url != null && asked != widget.store.api.resolve(_url!).path) return;
            if (code >= 400 && mounted) {
              setState(() {
                _loading = false;
                _error = code == 401 || code == 403
                    ? 'Screen session needs refresh (HTTP $code). Tap Retry.'
                    : 'Screen stream returned HTTP $code. Tap Retry.';
              });
            }
          },
          onWebResourceError: (WebResourceError err) {
            if (err.isForMainFrame == true && mounted) {
              setState(() {
                _loading = false;
                _error = 'Could not load screen (${err.description}). Tap Retry.';
              });
            }
          },
        ),
      );
    final platform = web.platform;
    if (platform is AndroidWebViewController) {
      platform.setMediaPlaybackRequiresUserGesture(false);
      platform.setTextZoom(100);
    }
    return web;
  }

  /// Injects a lightweight JS bridge into voxl's viewer so Flutter's native keyboard dock
  /// (Gboard/IME text, Backspace, Enter, Paste, Ctrl+A/C/V, arrows, reset zoom) works reliably
  /// on Android without fighting a hidden 1x1 textarea.
  void _injectMobileBridge() {
    const js = r'''
(function(){
  if (window.__zevBridgeReady) return;
  window.__zevBridgeReady = true;
  var style = document.createElement('style');
  style.textContent = '#kb-btn{display:none!important;} #tools{display:none!important;}';
  (document.head || document.documentElement).appendChild(style);

  window.__zevTypeText = function(text) {
    var kbd = document.getElementById('kbd');
    if (!kbd || !text) return false;
    try {
      kbd.dispatchEvent(new CompositionEvent('compositionend', { data: String(text) }));
      return true;
    } catch (e) {
      try {
        kbd.dispatchEvent(new InputEvent('input', { inputType: 'insertText', data: String(text), isComposing: false }));
        return true;
      } catch (_) { return false; }
    }
  };

  // Takes characters back, then types: one call, so nothing comes in between.
  window.__zevEdit = function(back, text) {
    var kbd = document.getElementById('kbd');
    if (!kbd) return false;
    for (var i = 0; i < back; i++) kbd.dispatchEvent(new InputEvent('input', { inputType: 'deleteContentBackward', isComposing: false }));
    return !text || window.__zevTypeText(text);
  };

  window.__zevKey = function(key, code, ctrl, shift, alt) {
    var kbd = document.getElementById('kbd') || document.getElementById('surface');
    if (!kbd) return false;
    var mods = [];
    if (ctrl) mods.push({ key: 'Control', code: 'ControlLeft' });
    if (shift) mods.push({ key: 'Shift', code: 'ShiftLeft' });
    if (alt) mods.push({ key: 'Alt', code: 'AltLeft' });
    for (var i = 0; i < mods.length; i++) {
      kbd.dispatchEvent(new KeyboardEvent('keydown', { key: mods[i].key, code: mods[i].code, ctrlKey: !!ctrl, shiftKey: !!shift, altKey: !!alt, bubbles: true, cancelable: true }));
    }
    kbd.dispatchEvent(new KeyboardEvent('keydown', { key: key, code: code, ctrlKey: !!ctrl, shiftKey: !!shift, altKey: !!alt, bubbles: true, cancelable: true }));
    kbd.dispatchEvent(new KeyboardEvent('keyup', { key: key, code: code, ctrlKey: !!ctrl, shiftKey: !!shift, altKey: !!alt, bubbles: true, cancelable: true }));
    for (var j = mods.length - 1; j >= 0; j--) {
      kbd.dispatchEvent(new KeyboardEvent('keyup', { key: mods[j].key, code: mods[j].code, bubbles: true, cancelable: true }));
    }
    return true;
  };

  if (window.visualViewport) {
    window.visualViewport.addEventListener('resize', function() {
      window.dispatchEvent(new Event('resize'));
    });
  }
})();
''';
    _web?.runJavaScript(js).catchError((_) {});
    _web?.runJavaScript(screenTouchJs).catchError((_) {});
    _tellControl();
  }

  /// Touches click the computer only while the owner is in control; zoom works always.
  void _tellControl() => _web?.runJavaScript('window.__zevControl = $_takeover;').catchError((_) {});

  void _onTouch(JavaScriptMessage m) {
    if (!mounted) return;
    final parts = m.message.split(':');
    switch (parts.first) {
      case 'tap':
        Haptic.tap();
        if (parts.length > 2) {
          _tappedY = double.tryParse(parts[1]) ?? 0;
          _afterTap(double.tryParse(parts[2]) ?? 0);
        }
      case 'hold':
        Haptic.medium();
      case 'take':
        Haptic.tap();
        setState(() => _takeover = true);
        _showToast('You are in control. Tap to click.');
    }
  }

  /// As on a phone's own browser: a tap in a field opens the keyboard, a tap elsewhere closes it.
  /// [down] is how far down the desktop the tap was, from 0 to 1.
  Future<void> _afterTap(double down) async {
    final tap = ++_tapCount, id = widget.store.activeId;
    await Future<void>.delayed(const Duration(milliseconds: 220));
    if (!mounted || tap != _tapCount) return;
    try {
      final r = asJson(await widget.store.call('POST', '/api/bots/${Uri.encodeComponent(id ?? '')}/browser', {'action': 'field'}));
      if (!mounted || tap != _tapCount || id != widget.store.activeId || !_takeover) return;
      final top = (r['top'] as num?)?.toDouble() ?? 0, height = (r['height'] as num?)?.toDouble() ?? 0;
      final y = down * height, inBar = top > 0 && y > top * .45 && y < top;
      if (r['typing'] == true || inBar) {
        if (_keyboardOpen) {
          setState(() {});
        } else {
          _openKeyboard(auto: true);
        }
      } else if (_keyboardOpen && _kbAuto) {
        _closeKeyboard();
      }
    } catch (_) {
      // The keyboard button on the picture still opens it.
    }
  }

  /// Tells voxl to refit the desktop whenever Flutter places or resizes the WebView
  /// (including orientation changes and soft keyboard open/close).
  void _nudge() {
    _web?.runJavaScript(
      "(function(){var f=function(){window.dispatchEvent(new Event('resize'));};f();setTimeout(f,200);setTimeout(f,700);setTimeout(f,1800);})();",
    ).catchError((_) {});
  }

  Future<void> _sendText(String text) async {
    if (text.isEmpty || _web == null) return;
    await _web!.runJavaScript('window.__zevTypeText && window.__zevTypeText(${jsonEncode(text)});').catchError((_) {});
  }

  Future<void> _sendEdit(int back, String text) async {
    if ((back == 0 && text.isEmpty) || _web == null) return;
    await _web!.runJavaScript('window.__zevEdit && window.__zevEdit($back, ${jsonEncode(text)});').catchError((_) {});
  }

  Future<void> _sendKey(String key, String code, {bool ctrl = false, bool shift = false, bool alt = false}) async {
    if (_web == null) return;
    await _web!
        .runJavaScript('window.__zevKey && window.__zevKey(${jsonEncode(key)}, ${jsonEncode(code)}, $ctrl, $shift, $alt);')
        .catchError((_) {});
  }

  Future<void> _pasteClipboard() async {
    Haptic.tap();
    final data = await Clipboard.getData(Clipboard.kTextPlain);
    final text = data?.text ?? '';
    if (text.isEmpty) {
      _showToast('Clipboard is empty');
      return;
    }
    await _sendText(text);
    _showToast('Pasted ${text.length} chars');
  }

  Future<void> _resetZoom() async {
    Haptic.tap();
    await _web?.runJavaScript('window.__zevResetZoom && window.__zevResetZoom();').catchError((_) {});
  }

  /// The keyboard's hidden field starts with one invisible character, so Backspace has something
  /// to delete even when nothing was typed yet.
  void _resetKbToSentinel() {
    _kbResetting = true;
    _kbSent = _kbSentinel;
    _kbController.value = const TextEditingValue(
      text: _kbSentinel,
      selection: TextSelection.collapsed(offset: _kbSentinel.length),
    );
    _kbResetting = false;
  }

  void _onKbChanged() {
    if (_kbResetting) return;
    final now = _kbController.value;
    if (now.text != _kbSent) {
      final (back, text) = ScreenPanel.typed(_kbSent, now.text);
      _kbSent = now.text;
      _sendEdit(back, text);
    }
    // A fresh start when the field ran empty, or grew long and no word is half written.
    final writing = now.composing.isValid && !now.composing.isCollapsed;
    if (!now.text.startsWith(_kbSentinel) || (now.text.length > 400 && !writing)) _resetKbToSentinel();
  }

  void _openKeyboard({bool auto = false}) {
    if (!auto) Haptic.tap();
    _resetKbToSentinel();
    setState(() {
      _takeover = true;
      _keyboardOpen = true;
      _kbAuto = auto;
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _kbFocus.requestFocus();
    });
  }

  void _closeKeyboard() {
    _kbFocus.unfocus();
    if (mounted) setState(() => _keyboardOpen = false);
  }

  Future<void> _load({bool forceReload = false}) async {
    final s = widget.store;
    final id = s.activeId;
    try {
      final url = '${asJson(await s.call('GET', '/api/bots/${Uri.encodeComponent(id ?? '')}/screen'))['url'] ?? ''}';
      if (!mounted || id != s.activeId) return;
      if (url.isEmpty) throw const ApiException('The screen is not running right now.');
      if (forceReload || url != _url || _error != null) {
        _url = url;
        final uri = ScreenPanel.viewerUri(s.api.resolve(url));
        await _syncWebViewCookie(uri, s.api);
        final web = _web ??= _controller();
        _loading = true;
        _error = null;
        if (mounted) setState(() {});
        await web.loadRequest(uri, headers: uri.origin == s.api.origin ? s.api.authHeaders : const {});
      }
      _error = null;
    } catch (e) {
      _url = null;
      _loading = false;
      _error = e is ApiException ? e.message : '$e';
    }
    if (mounted) setState(() {});
  }

  Future<void> _loadProfiles() async {
    try {
      final data = asJson(await widget.store.call('GET', '/api/browser/profiles'));
      if (!mounted) return;
      setState(() {
        _activeProfileId = '${data['active'] ?? ''}';
        _profiles = asList(data['profiles']);
      });
    } catch (_) {}
  }

  Future<void> _loadBookmarks() async {
    try {
      final data = asJson(await widget.store.call('GET', '/api/browser/bookmarks'));
      if (mounted) setState(() => _bookmarks = asList(data['bookmarks']));
    } catch (_) {}
  }

  Json? get _pageBookmark => _bookmarks.where((b) => b['url'] == _activeTab?['url']).firstOrNull;

  Future<void> _toggleBookmark() async {
    final tab = _activeTab, saved = _pageBookmark;
    try {
      if (saved != null) {
        await widget.store.call('DELETE', '/api/browser/bookmarks/${saved['id']}');
      } else {
        await widget.store.call('POST', '/api/browser/bookmarks', {'url': '${tab?['url'] ?? ''}', 'title': '${tab?['title'] ?? ''}'});
      }
      Haptic.tap();
      await _loadBookmarks();
      _showToast(saved != null ? 'Bookmark removed' : 'Bookmarked');
    } catch (e) {
      _showToast(e is ApiException ? e.message : 'Could not change the bookmark');
    }
  }

  Future<void> _openBookmarks(BuildContext from) async {
    Haptic.tap();
    _urlFocus.unfocus();
    await _loadBookmarks();
    if (!from.mounted) return;
    final page = '${_activeTab?['url'] ?? ''}'.startsWith('http');
    await showMenuAt(from, rectOf(from), [
      if (page) MenuItem(_pageBookmark != null ? 'Remove this page' : 'Bookmark this page', _toggleBookmark, icon: ZIcons.star),
      if (_bookmarks.isEmpty) MenuItem('No bookmarks yet', () {}),
      for (final b in _bookmarks) MenuItem('${b['title']}', () => _browser('go', url: '${b['url']}'), selected: b == _pageBookmark),
    ], alignRight: true, minWidth: 220);
  }

  Future<void> _openProfiles(BuildContext from) async {
    Haptic.tap();
    await _loadProfiles();
    if (!from.mounted) return;
    await showMenuAt(from, rectOf(from), [
      for (final p in _profiles)
        MenuItem('${p['name'] ?? p['id']}', () {
          if (p != _activeProfile) _switchProfile('${p['id']}');
        }, selected: p == _activeProfile),
      MenuItem('Add or remove profiles', _openProfilesSheet, icon: ZIcons.gear),
    ], alignRight: true, minWidth: 220);
  }

  Json? get _activeProfile {
    for (final p in _profiles) {
      if ('${p['id'] ?? ''}' == _activeProfileId || p['active'] == true) return p;
    }
    return _profiles.isNotEmpty ? _profiles.first : null;
  }

  Future<void> _switchProfile(String profileId) async {
    if (_switchingProfile) return;
    setState(() => _switchingProfile = true);
    try {
      await widget.store.call('POST', '/api/browser/profiles/${Uri.encodeComponent(profileId)}/switch', {
        'launch': true,
        'url': 'https://www.google.com',
      });
      await _loadProfiles();
      await _load(forceReload: true);
      final name = '${_activeProfile?['name'] ?? profileId}';
      _showToast('Switched to $name');
    } catch (e) {
      _showToast(e is ApiException ? e.message : 'Could not switch profile');
    } finally {
      if (mounted) setState(() => _switchingProfile = false);
    }
  }

  Future<void> _deleteProfile(String profileId) async {
    try {
      await widget.store.call('DELETE', '/api/browser/profiles/${Uri.encodeComponent(profileId)}');
      await _loadProfiles();
      _showToast('Profile removed');
    } catch (e) {
      _showToast(e is ApiException ? e.message : 'Could not remove profile');
    }
  }

  void _openProfilesSheet() {
    Haptic.tap();
    _loadProfiles();
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Z.surface,
      shape: const RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(20))),
      builder: (sheetCtx) => SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 12, 16, 16),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Center(
                child: Container(
                  width: 36,
                  height: 4,
                  margin: const EdgeInsets.only(bottom: 12),
                  decoration: BoxDecoration(color: Z.lineStrong, borderRadius: BorderRadius.circular(99)),
                ),
              ),
              Row(
                children: [
                  Expanded(child: Text('Browser Profiles', style: Z.t(17, weight: FontWeight.w600))),
                  Pressable(
                    onTap: () {
                      Navigator.of(sheetCtx).pop();
                      _openCreateProfileSheet();
                    },
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                      decoration: BoxDecoration(color: Z.blue, borderRadius: BorderRadius.circular(999)),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          ZIcon(ZIcons.plus, size: 15, color: Z.ink),
                          const SizedBox(width: 4),
                          Text('New', style: Z.t(13, color: Z.ink, weight: FontWeight.w600)),
                        ],
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 6),
              Text('Isolated Chrome sign-ins shared across your bots.', style: Z.t(13, color: Z.textDim)),
              const SizedBox(height: 12),
              if (_profiles.isEmpty)
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 20),
                  child: Center(child: Text('No browser profiles found.', style: Z.t(14, color: Z.textDim))),
                )
              else
                ConstrainedBox(
                  constraints: BoxConstraints(maxHeight: MediaQuery.of(sheetCtx).size.height * 0.5),
                  child: ListView.separated(
                    shrinkWrap: true,
                    itemCount: _profiles.length,
                    separatorBuilder: (_, _) => const SizedBox(height: 8),
                    itemBuilder: (_, idx) {
                      final p = _profiles[idx];
                      final id = '${p['id'] ?? ''}';
                      final name = '${p['name'] ?? id}';
                      final active = id == _activeProfileId || p['active'] == true;
                      final isDefault = p['isDefault'] == true;
                      final initialized = p['initialized'] == true;
                      final accounts = '${p['accounts'] ?? ''}'.trim();
                      final desc = '${p['description'] ?? ''}'.trim();
                      final sub = [if (accounts.isNotEmpty) accounts, if (desc.isNotEmpty) desc].join(' · ');
                      final badge = active ? 'Active' : (initialized ? 'Ready' : 'New');
                      return Container(
                        padding: const EdgeInsets.all(12),
                        decoration: BoxDecoration(
                          color: active ? Z.accentSoft : Z.cardHi,
                          borderRadius: BorderRadius.circular(14),
                          border: Border.all(color: active ? Z.blue : Z.line),
                        ),
                        child: Row(
                          children: [
                            Expanded(
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Row(
                                    children: [
                                      Flexible(child: Text(name, style: Z.t(14, weight: FontWeight.w600), maxLines: 1, overflow: TextOverflow.ellipsis)),
                                      const SizedBox(width: 6),
                                      Container(
                                        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                                        decoration: BoxDecoration(
                                          color: active ? Z.blue : Z.surface,
                                          borderRadius: BorderRadius.circular(999),
                                        ),
                                        child: Text(badge, style: Z.t(11, color: active ? Z.ink : Z.textDim, weight: FontWeight.w600)),
                                      ),
                                    ],
                                  ),
                                  if (sub.isNotEmpty) ...[
                                    const SizedBox(height: 3),
                                    Text(sub, style: Z.t(12, color: Z.textDim), maxLines: 2, overflow: TextOverflow.ellipsis),
                                  ],
                                ],
                              ),
                            ),
                            const SizedBox(width: 8),
                            if (!active)
                              Pressable(
                                onTap: () {
                                  Navigator.of(sheetCtx).pop();
                                  _switchProfile(id);
                                },
                                child: Container(
                                  padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
                                  decoration: BoxDecoration(color: Z.blue, borderRadius: BorderRadius.circular(999)),
                                  child: Text('Switch', style: Z.t(13, color: Z.ink, weight: FontWeight.w600)),
                                ),
                              ),
                            if (!active && !isDefault) ...[
                              const SizedBox(width: 6),
                              Pressable(
                                onTap: () {
                                  Navigator.of(sheetCtx).pop();
                                  _deleteProfile(id);
                                },
                                semantics: 'Remove $name',
                                child: Container(
                                  padding: const EdgeInsets.all(7),
                                  decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(999)),
                                  child: ZIcon(ZIcons.trash, size: 16, color: Z.danger),
                                ),
                              ),
                            ],
                          ],
                        ),
                      );
                    },
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }

  void _openCreateProfileSheet() {
    final nameCtrl = TextEditingController();
    final accountsCtrl = TextEditingController();
    final descCtrl = TextEditingController();
    bool saving = false;

    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Z.surface,
      shape: const RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(20))),
      builder: (sheetCtx) => StatefulBuilder(
        builder: (sheetCtx, setSheetState) => SafeArea(
          child: Padding(
            padding: EdgeInsets.fromLTRB(16, 16, 16, 16 + MediaQuery.of(sheetCtx).viewInsets.bottom),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text('New Browser Profile', style: Z.t(17, weight: FontWeight.w600)),
                const SizedBox(height: 12),
                TextField(
                  controller: nameCtrl,
                  autofocus: true,
                  style: Z.t(14),
                  decoration: InputDecoration(
                    hintText: 'Profile name (e.g. Research, Client X)',
                    hintStyle: Z.t(14, color: Z.textDim),
                    filled: true,
                    fillColor: Z.cardHi,
                    border: OutlineInputBorder(borderRadius: BorderRadius.circular(12), borderSide: BorderSide(color: Z.line)),
                    enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(12), borderSide: BorderSide(color: Z.line)),
                  ),
                ),
                const SizedBox(height: 10),
                TextField(
                  controller: accountsCtrl,
                  style: Z.t(14),
                  decoration: InputDecoration(
                    hintText: 'Signed-in accounts (e.g. name@example.com)',
                    hintStyle: Z.t(14, color: Z.textDim),
                    filled: true,
                    fillColor: Z.cardHi,
                    border: OutlineInputBorder(borderRadius: BorderRadius.circular(12), borderSide: BorderSide(color: Z.line)),
                    enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(12), borderSide: BorderSide(color: Z.line)),
                  ),
                ),
                const SizedBox(height: 10),
                TextField(
                  controller: descCtrl,
                  style: Z.t(14),
                  decoration: InputDecoration(
                    hintText: 'What bots should use it for',
                    hintStyle: Z.t(14, color: Z.textDim),
                    filled: true,
                    fillColor: Z.cardHi,
                    border: OutlineInputBorder(borderRadius: BorderRadius.circular(12), borderSide: BorderSide(color: Z.line)),
                    enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(12), borderSide: BorderSide(color: Z.line)),
                  ),
                ),
                const SizedBox(height: 14),
                Pressable(
                  onTap: saving
                      ? null
                      : () async {
                          final name = nameCtrl.text.trim();
                          if (name.isEmpty) return;
                          setSheetState(() => saving = true);
                          try {
                            await widget.store.call('POST', '/api/browser/profiles', {
                              'name': name,
                              'accounts': accountsCtrl.text.trim(),
                              'description': descCtrl.text.trim(),
                            });
                            await _loadProfiles();
                            if (sheetCtx.mounted) Navigator.of(sheetCtx).pop();
                            _showToast('Created profile $name');
                          } catch (e) {
                            setSheetState(() => saving = false);
                            _showToast(e is ApiException ? e.message : 'Could not create profile');
                          }
                        },
                  child: Container(
                    height: 44,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(color: Z.blue, borderRadius: BorderRadius.circular(999)),
                    child: Text(saving ? 'Creating…' : 'Create Profile', style: Z.t(15, color: Z.ink, weight: FontWeight.w600)),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    ).whenComplete(() {
      nameCtrl.dispose();
      accountsCtrl.dispose();
      descCtrl.dispose();
    });
  }

  Future<void> _setFull(bool on) async {
    if (on) {
      await SystemChrome.setPreferredOrientations([DeviceOrientation.landscapeLeft, DeviceOrientation.landscapeRight]);
      await SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
    } else {
      await SystemChrome.setPreferredOrientations(const []);
      await SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);
    }
  }

  void _toggleFull() {
    setState(() {
      _full = !_full;
      // Full screen is for using it, so it takes over at once.
      if (_full) _takeover = true;
    });
    _setFull(_full);
    WidgetsBinding.instance.addPostFrameCallback((_) => _nudge());
  }

  /// Hybrid composition draws the WebView as a real Android view, so the live canvas shows
  /// at the panel's full size (the texture mode could show it squashed to a line).
  Widget _webView() {
    final gestures = {Factory<OneSequenceGestureRecognizer>(() => EagerGestureRecognizer())};
    final platform = _web!.platform;
    if (platform is AndroidWebViewController) {
      return WebViewWidget.fromPlatformCreationParams(
        params: AndroidWebViewWidgetCreationParams(controller: platform, gestureRecognizers: gestures, displayWithHybridComposition: true),
      );
    }
    return WebViewWidget(controller: _web!, gestureRecognizers: gestures);
  }

  Widget _takeoverButton() => Pressable(
    onTap: () {
      Haptic.tap();
      setState(() {
        _takeover = !_takeover;
      });
      if (!_takeover) _closeKeyboard();
    },
    semantics: _takeover ? 'Give back' : 'Take over',
    child: AnimatedContainer(
      duration: const Duration(milliseconds: 150),
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
      decoration: BoxDecoration(color: _takeover ? Z.blue : Z.cardHi, borderRadius: BorderRadius.circular(999)),
      child: Text(_takeover ? 'Give back' : 'Take over', style: Z.t(14, color: _takeover ? Z.ink : Z.text, weight: FontWeight.w600)),
    ),
  );

  /// The browser's sign-ins (profiles), beside Take over.
  Widget _profileButton() => Builder(
    builder: (context) => Pressable(
      onTap: _switchingProfile ? null : () => _openProfiles(context),
      semantics: 'Browser profile: ${_activeProfile?['name'] ?? ''}',
      child: Container(
        width: 38,
        height: 38,
        alignment: Alignment.center,
        decoration: BoxDecoration(color: Z.cardHi, shape: BoxShape.circle),
        child: _switchingProfile
            ? SizedBox(width: 16, height: 16, child: CircularProgressIndicator(strokeWidth: 2, color: Z.textDim))
            : ZIcon(ZIcons.person, size: 19),
      ),
    ),
  );

  /// Opens the keyboard by hand, for a window that is not the browser. It lies on the picture.
  Widget _keyboardButton() => Pressable(
    onTap: _openKeyboard,
    semantics: 'Show keyboard',
    child: Container(
      width: 44,
      height: 44,
      alignment: Alignment.center,
      decoration: const BoxDecoration(color: Color(0xB3000000), shape: BoxShape.circle),
      child: const ZIcon(ZIcons.keyboard, size: 20, color: Colors.white),
    ),
  );

  Widget _keyChip(String label, VoidCallback onTap, {bool primary = false}) => Pressable(
    onTap: () {
      Haptic.tap();
      onTap();
    },
    child: Container(
      padding: const EdgeInsets.symmetric(horizontal: 12),
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: primary ? Z.blue : const Color(0xFF262626),
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: primary ? Z.blue : const Color(0xFF3A3A3A)),
      ),
      child: Text(label, style: Z.t(12, color: primary ? Z.ink : const Color(0xFFEEEEEE), weight: FontWeight.w600)),
    ),
  );

  /// The keys a phone's keyboard lacks. What is typed goes straight into the page, so the field
  /// that takes the typing is not seen.
  Widget _keyboardDock() => Container(
    color: const Color(0xFF161616),
    height: 46,
    child: Row(
      children: [
        SizedBox(
          width: 1,
          height: 1,
          child: Opacity(
            opacity: 0,
            child: TextField(
              controller: _kbController,
              focusNode: _kbFocus,
              autocorrect: false,
              enableIMEPersonalizedLearning: false,
              keyboardType: TextInputType.text,
              textInputAction: TextInputAction.go,
              showCursor: false,
              onEditingComplete: () {}, // stays open after Enter
              onSubmitted: (_) {
                _sendKey('Enter', 'Enter');
                _resetKbToSentinel();
              },
              decoration: const InputDecoration.collapsed(hintText: null),
            ),
          ),
        ),
        Expanded(
          child: ListView(
            scrollDirection: Axis.horizontal,
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 7),
            children: [
              for (final (label, action) in <(String, VoidCallback)>[
                ('Enter', () => _sendKey('Enter', 'Enter')),
                ('Tab', () => _sendKey('Tab', 'Tab')),
                ('Paste', _pasteClipboard),
                ('Select all', () => _sendKey('a', 'KeyA', ctrl: true)),
                ('Copy', () => _sendKey('c', 'KeyC', ctrl: true)),
                ('Undo', () => _sendKey('z', 'KeyZ', ctrl: true)),
                ('←', () => _sendKey('ArrowLeft', 'ArrowLeft')),
                ('↑', () => _sendKey('ArrowUp', 'ArrowUp')),
                ('↓', () => _sendKey('ArrowDown', 'ArrowDown')),
                ('→', () => _sendKey('ArrowRight', 'ArrowRight')),
                ('Esc', () => _sendKey('Escape', 'Escape')),
                ('Reset zoom', _resetZoom),
              ])
                Padding(padding: const EdgeInsets.only(right: 6), child: _keyChip(label, action)),
            ],
          ),
        ),
        Pressable(
          onTap: _closeKeyboard,
          semantics: 'Hide keyboard',
          child: const SizedBox(width: 46, height: 46, child: Center(child: ZIcon(ZIcons.chevronDown, size: 19, color: Color(0xFFDDDDDD)))),
        ),
      ],
    ),
  );

  Widget _navIcon(String icon, String label, VoidCallback onTap) => Pressable(
    onTap: onTap,
    semantics: label,
    child: SizedBox(width: 40, height: 42, child: Center(child: ZIcon(icon, size: 19))),
  );

  /// Back, reload, the address bar and the bookmarks, as in any phone browser.
  Widget _navBar() {
    return Padding(
      padding: const EdgeInsets.fromLTRB(6, 0, 6, 8),
      child: Row(
        children: [
          _navIcon(ZIcons.back, 'Back', () => _browser('back')),
          _navIcon(ZIcons.refresh, 'Reload page', () => _browser('reload')),
          const SizedBox(width: 2),
          Expanded(
            child: Container(
              height: 42,
              alignment: Alignment.center,
              padding: const EdgeInsets.symmetric(horizontal: 14),
              decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(999)),
              child: TextField(
                controller: _urlController,
                focusNode: _urlFocus,
                keyboardType: TextInputType.url,
                textInputAction: TextInputAction.go,
                autocorrect: false,
                maxLines: 1,
                style: Z.t(15),
                cursorColor: Z.blue,
                onSubmitted: _goToUrl,
                decoration: InputDecoration(isCollapsed: true, border: InputBorder.none, hintText: 'Search or enter address', hintStyle: Z.t(15, color: Z.textDim)),
              ),
            ),
          ),
          Builder(
            builder: (context) => Pressable(
              onTap: () => _openBookmarks(context),
              semantics: 'Bookmarks',
              child: SizedBox(width: 42, height: 42, child: Center(child: ZIcon(ZIcons.star, size: 20, fill: _pageBookmark != null, color: _pageBookmark != null ? Z.blue : Z.text))),
            ),
          ),
        ],
      ),
    );
  }

  Widget _tabStrip() => SizedBox(
    height: 44,
    child: ListView(
      scrollDirection: Axis.horizontal,
      padding: const EdgeInsets.fromLTRB(12, 0, 12, 8),
      children: [
        for (final t in _tabs)
          Padding(
            padding: const EdgeInsets.only(right: 4),
            child: AnimatedContainer(
              duration: const Duration(milliseconds: 160),
              constraints: const BoxConstraints(maxWidth: 190),
              padding: const EdgeInsets.only(left: 13),
              decoration: BoxDecoration(color: t['active'] == true ? Z.cardHi : Colors.transparent, borderRadius: BorderRadius.circular(12)),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Flexible(
                    child: Pressable(
                      onTap: () => _browser('tab', index: t['index']),
                      semantics: 'Tab ${_tabName(t)}',
                      child: SizedBox(
                        height: 36,
                        child: Align(
                          alignment: Alignment.centerLeft,
                          widthFactor: 1,
                          child: Text(
                            _tabName(t),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: Z.t(14, color: t['active'] == true ? Z.text : Z.textDim, weight: t['active'] == true ? FontWeight.w600 : FontWeight.w400),
                          ),
                        ),
                      ),
                    ),
                  ),
                  Pressable(
                    onTap: () => _browser('close', index: t['index']),
                    semantics: 'Close tab',
                    child: SizedBox(width: 34, height: 36, child: Center(child: ZIcon(ZIcons.close, size: 13, color: Z.textDim))),
                  ),
                ],
              ),
            ),
          ),
        _navIcon(ZIcons.plus, 'New tab', () => _browser('new')),
      ],
    ),
  );

  static String _tabName(Json t) {
    final title = '${t['title'] ?? ''}'.trim();
    if (title.isNotEmpty) return title;
    final host = Uri.tryParse('${t['url'] ?? ''}')?.host ?? '';
    return host.isEmpty ? 'New tab' : host;
  }

  String get _status => _error != null
      ? 'Not connected'
      : _loading || _web == null
      ? 'Connecting…'
      : _navigating
      ? 'Opening…'
      : _takeover
      ? 'You are in control'
      : widget.store.active?['working'] == true
      ? 'Bot is working'
      : 'Watching';

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    _tellControl();
    final mq = MediaQuery.of(context);
    final b = widget.store.active;
    final view = Stack(
      children: [
        if (_web != null && _url != null)
          Positioned.fill(
            // Every touch goes to the screen, not to ZevBot's own gestures.
            child: LayoutBuilder(
              builder: (context, c) {
                // The keyboard covers the picture instead of squeezing it: a new size would fit
                // the desktop anew and lose the owner's place while zoomed.
                final covered = _keyboardOpen || mq.viewInsets.bottom > 0;
                final rest = _restSize;
                final size = covered && rest != null && rest.width == c.maxWidth && rest.height >= c.maxHeight ? rest : c.biggest;
                if (!covered) _restSize = c.biggest;
                if (size != _viewSize) {
                  _viewSize = size;
                  WidgetsBinding.instance.addPostFrameCallback((_) => _nudge());
                }
                final lift = _keyboardOpen ? ScreenPanel.lift(tapped: _tappedY, rest: size.height, room: c.maxHeight) : 0.0;
                return ClipRect(
                  child: Stack(
                    children: [Positioned(left: 0, right: 0, top: -lift, height: size.height, child: _webView())],
                  ),
                );
              },
            ),
          ),
        if (_error != null)
          Center(
            child: Padding(
              padding: const EdgeInsets.all(24),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(_error!, textAlign: TextAlign.center, style: Z.t(15, color: Z.textDim)),
                  const SizedBox(height: 14),
                  Pressable(
                    onTap: () {
                      Haptic.tap();
                      _load(forceReload: true);
                    },
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 9),
                      decoration: BoxDecoration(color: Z.blue, borderRadius: BorderRadius.circular(999)),
                      child: Text('Retry', style: Z.t(14, color: Z.ink, weight: FontWeight.w600)),
                    ),
                  ),
                ],
              ),
            ),
          ),
        if (_error == null && (_web == null || _loading))
          Center(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                SizedBox(width: 24, height: 24, child: CircularProgressIndicator(strokeWidth: 2, color: Z.textDim)),
                const SizedBox(height: 10),
                Text('Connecting to screen…', style: Z.t(13, color: Z.textDim)),
              ],
            ),
          ),
        if (_toast != null)
          Positioned(
            left: 16,
            right: 16,
            top: 12,
            child: Center(
              child: IgnorePointer(
                child: Container(
                  padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                  decoration: BoxDecoration(color: const Color(0xCC000000), borderRadius: BorderRadius.circular(999)),
                  child: Text(_toast!, style: Z.t(12, color: Colors.white)),
                ),
              ),
            ),
          ),
        if (!_takeover && _web != null && _error == null && !_loading)
          Positioned(
            left: 0,
            right: 0,
            bottom: 14,
            child: Center(
              child: IgnorePointer(
                child: Container(
                  padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                  decoration: BoxDecoration(color: const Color(0xB3000000), borderRadius: BorderRadius.circular(999)),
                  child: Text('Pinch to zoom · Tap to take control', style: Z.t(13, color: const Color(0xFFDDDDDD))),
                ),
              ),
            ),
          ),
        if (_takeover && !_keyboardOpen && _web != null && _error == null && !_loading) Positioned(right: 12, bottom: 12, child: _keyboardButton()),
      ],
    );

    if (_full) {
      return PopScope(
        canPop: false,
        onPopInvokedWithResult: (didPop, _) {
          if (!didPop) _toggleFull();
        },
        child: ColoredBox(
          color: Colors.black,
          child: Padding(
            padding: EdgeInsets.only(bottom: mq.viewInsets.bottom),
            child: Column(
              children: [
                Expanded(
                  child: Stack(
                    children: [
                      Positioned.fill(child: view),
                      Positioned(
                        right: 10 + mq.padding.right,
                        top: 10,
                        child: Row(
                          children: [
                            _takeoverButton(),
                            const SizedBox(width: 8),
                            _profileButton(),
                            const SizedBox(width: 8),
                            GlassIconButton(icon: ZIcons.close, size: 38, iconSize: 18, label: 'Exit full screen', onTap: _toggleFull),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
                if (_takeover && _keyboardOpen) _keyboardDock(),
              ],
            ),
          ),
        ),
      );
    }

    return ColoredBox(
      color: Z.surface,
      child: Padding(
        padding: EdgeInsets.only(top: mq.padding.top, bottom: mq.viewInsets.bottom > 0 ? mq.viewInsets.bottom : mq.padding.bottom),
        child: Column(
          children: [
            SizedBox(
              height: 60,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 12),
                child: Row(
                  children: [
                    CardIconButton(icon: ZIcons.back, label: 'Back', onTap: widget.onClose),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Column(
                        mainAxisAlignment: MainAxisAlignment.center,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text('${b?['name'] ?? 'Bot'}', maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(16, weight: FontWeight.w600)),
                          Text(_status, maxLines: 1, style: Z.t(12.5, color: _takeover ? Z.blue : Z.textDim)),
                        ],
                      ),
                    ),
                    _takeoverButton(),
                    const SizedBox(width: 6),
                    _profileButton(),
                    const SizedBox(width: 6),
                    CardIconButton(icon: ZIcons.expand, label: 'Full screen', onTap: _toggleFull),
                  ],
                ),
              ),
            ),
            _navBar(),
            if (_tabs.isNotEmpty) _tabStrip(),
            Expanded(
              child: Container(
                margin: EdgeInsets.fromLTRB(10, 0, 10, 10),
                decoration: BoxDecoration(
                  color: Colors.black,
                  borderRadius: BorderRadius.circular(16),
                  border: Border.all(color: _takeover ? Z.blue : Z.line, width: _takeover ? 2 : 1),
                ),
                clipBehavior: Clip.antiAlias,
                child: view,
              ),
            ),
            if (_takeover && _keyboardOpen) _keyboardDock(),
          ],
        ),
      ),
    );
  }
}
