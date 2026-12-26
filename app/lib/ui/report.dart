import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:webview_flutter/webview_flutter.dart';

import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'common.dart';
import 'previews.dart';
import 'save.dart';

/// The report a bot's message carries (ADR 0056), or null.
Json? reportOf(Json m) {
  final shown = m['shown'];
  return shown is Map && shown['report'] is Map ? asJson(shown['report']) : null;
}

/// A report in the chat: its title, its first words and what is on the page.
class ReportCard extends StatelessWidget {
  const ReportCard({super.key, required this.report, required this.onOpen});
  final Json report;
  final VoidCallback onOpen;

  @override
  Widget build(BuildContext context) {
    final title = '${report['title'] ?? 'Report'}', intro = '${report['intro'] ?? ''}'.replaceAll(RegExp('[*`]'), '');
    final contents = [for (final t in report['contents'] is List ? report['contents'] as List : const []) '$t'];
    return Pressable(
      scale: .985,
      onTap: onOpen,
      semantics: 'Open report $title',
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        children: [
          Container(
            constraints: const BoxConstraints(maxHeight: 290),
            padding: const EdgeInsets.fromLTRB(18, 18, 18, 0),
            child: ShaderMask(
              blendMode: BlendMode.dstIn,
              shaderCallback: (r) => const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, stops: [.7, 1], colors: [Colors.white, Colors.transparent]).createShader(r),
              child: SingleChildScrollView(
                physics: const NeverScrollableScrollPhysics(),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Text(title, style: Z.t(18, weight: FontWeight.w700, height: 1.25)),
                    if (intro.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 6), child: Text(intro, maxLines: 5, overflow: TextOverflow.ellipsis, style: Z.t(14.5, height: 1.45))),
                    if (contents.length > 1)
                      Container(
                        margin: const EdgeInsets.only(top: 14),
                        padding: const EdgeInsets.fromLTRB(14, 10, 14, 10),
                        decoration: BoxDecoration(borderRadius: BorderRadius.circular(12), border: Border.all(color: Z.line)),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text('On this page', style: Z.t(12, color: Z.textFaint)),
                            for (final t in contents.take(6)) Padding(padding: const EdgeInsets.only(top: 7), child: Text(t, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(13.5, color: Z.textDim))),
                          ],
                        ),
                      ),
                  ],
                ),
              ),
            ),
          ),
          Container(
            margin: const EdgeInsets.symmetric(horizontal: 18),
            padding: const EdgeInsets.symmetric(vertical: 12),
            decoration: BoxDecoration(border: Border(top: BorderSide(color: Z.line))),
            child: Row(
              children: [
                Container(
                  width: 34,
                  height: 40,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(8)),
                  child: ZIcon(ZIcons.usage, size: 18, color: Z.accent),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(14.5, weight: FontWeight.w600)),
                      Text('Report', style: Z.t(12.5, color: Z.textFaint)),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// Opens a report over the whole screen.
Future<void> openReport(BuildContext context, Store store, Json message) => Navigator.of(context).push(
  MaterialPageRoute<void>(fullscreenDialog: true, builder: (_) => ReportScreen(store: store, message: message)),
);

/// A report full screen: read it, comment on a part of it, pin or share it, and write to its bot
/// without leaving it. The page itself is the server's own (web/report.js), so it looks and works
/// the same on the web.
class ReportScreen extends StatefulWidget {
  const ReportScreen({super.key, required this.store, required this.message});
  final Store store;
  final Json message;
  @override
  State<ReportScreen> createState() => _ReportScreenState();
}

class _ReportScreenState extends State<ReportScreen> {
  WebViewController? _web;
  final _say = TextEditingController();
  final _sayFocus = FocusNode();
  final _since = DateTime.now().millisecondsSinceEpoch;
  String _section = '', _picked = '', _quote = '', _error = '';
  bool _ready = false, _busy = false;
  late int _from = _since;

  Store get s => widget.store;
  String get _botId => '${widget.message['botId']}';
  Json get _report => reportOf(widget.message) ?? const {};

  /// The message as it is now (its pin can change while the report is open).
  Json get _message => (s.messages[_botId] ?? const <Json>[]).where((m) => m['id'] == widget.message['id']).firstOrNull ?? widget.message;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _say.dispose();
    _sayFocus.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    setState(() {
      _error = '';
      _ready = false;
    });
    try {
      final page = utf8.decode(await s.api.download('/report/${_report['id']}?whole=true&theme=${Z.isDark ? 'dark' : 'light'}'));
      final web = WebViewController()
        ..setJavaScriptMode(JavaScriptMode.unrestricted)
        ..setBackgroundColor(Z.bgMain)
        ..addJavaScriptChannel('ZevReport', onMessageReceived: _heard)
        ..setNavigationDelegate(
          NavigationDelegate(
            // The page stays; a link in it opens in the phone's browser.
            onNavigationRequest: (r) {
              final to = Uri.tryParse(r.url);
              if (to == null || (to.scheme != 'http' && to.scheme != 'https')) return NavigationDecision.navigate;
              if (r.isMainFrame) launchUrl(to, mode: LaunchMode.externalApplication);
              return NavigationDecision.prevent;
            },
            onPageFinished: (_) {
              if (mounted) setState(() => _ready = true);
            },
          ),
        );
      if (!mounted) return;
      setState(() => _web = web);
      await web.loadHtmlString(page);
    } catch (e) {
      if (mounted) setState(() => _error = '$e');
    }
  }

  void _heard(JavaScriptMessage m) {
    if (!mounted) return;
    final d = asJson(jsonDecode(m.message));
    switch (d['type']) {
      case 'ready':
        setState(() => _ready = true);
      case 'section':
        _section = '${d['title'] ?? ''}';
      case 'selection':
        final text = '${d['text'] ?? ''}';
        _picked = text.length > 400 ? text.substring(0, 400) : text;
      case 'close':
        Navigator.of(context).maybePop();
    }
  }

  /// A comment is about the selected words, or the section on screen.
  void _comment() {
    Haptic.tap();
    setState(() => _quote = _picked.isNotEmpty ? _picked : _section);
    _sayFocus.requestFocus();
  }

  Future<void> _pin() async {
    final m = _message;
    Haptic.tap();
    try {
      await s.call('POST', '/api/bots/${Uri.encodeComponent(_botId)}/messages/${m['id']}/pin', {'pinned': m['pinned'] != true});
    } catch (e) {
      if (mounted) toast(context, '$e');
    }
  }

  void _share(BuildContext from) {
    final id = _report['id'];
    showMenuAt(from, rectOf(from), [
      MenuItem('Copy link', () async {
        await Clipboard.setData(ClipboardData(text: s.api.resolve('/report/$id').toString()));
        if (mounted) toast(context, 'Link copied');
      }, icon: ZIcons.copy),
      MenuItem('Save to phone', () => saveToPhone(context, s.api, '/report/$id?download=true', '${_report['title'] ?? 'Report'}.html'), icon: ZIcons.download),
    ], alignRight: true);
  }

  Future<void> _send() async {
    final text = _say.text.trim();
    if (text.isEmpty || _busy) return;
    setState(() => _busy = true);
    final about = '> **Report: ${_report['title']}**${_quote.isEmpty ? '' : '\n> ${_quote.replaceAll(RegExp(r'\s+'), ' ')}'}';
    try {
      await s.call('POST', '/api/bots/${Uri.encodeComponent(_botId)}/messages', {'text': '$about\n\n$text'});
      Haptic.tap();
      _say.clear();
      _quote = '';
      _from = DateTime.now().millisecondsSinceEpoch;
    } catch (e) {
      if (mounted) toast(context, '$e');
    }
    if (mounted) setState(() => _busy = false);
  }

  Widget _icon(String icon, String label, VoidCallback onTap, {bool on = false}) => Pressable(
    onTap: onTap,
    semantics: label,
    child: SizedBox(width: 42, height: 44, child: Center(child: ZIcon(icon, size: 20, color: on ? Z.accent : Z.text, fill: on))),
  );

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return Scaffold(
      backgroundColor: Z.bgMain,
      body: SafeArea(
        child: ListenableBuilder(
          listenable: s,
          builder: (context, _) {
            final bot = s.bot(_botId), said = (s.messages[_botId] ?? const <Json>[]).where((m) => m['role'] == 'bot' && ((m['at'] as num?) ?? 0) >= _from).lastOrNull;
            // What the bot does or says since then, above the line to write in.
            final line = bot?['working'] == true ? workLabel(bot!) : (said == null ? '' : wordsOf(said).replaceAll(RegExp(r'[*_`#>]'), '').replaceAll(RegExp(r'\s+'), ' ').trim());
            return Column(
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(18, 4, 6, 4),
                  child: Row(
                    children: [
                      Expanded(child: Text('${_report['title'] ?? 'Report'}', maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(16, weight: FontWeight.w600))),
                      _icon(ZIcons.comment, 'Comment', _comment),
                      _icon(ZIcons.pin, _message['pinned'] == true ? 'Unpin' : 'Pin', _pin, on: _message['pinned'] == true),
                      Builder(builder: (context) => _icon(ZIcons.share, 'Share', () => _share(context))),
                      _icon(ZIcons.close, 'Close', () => Navigator.of(context).maybePop()),
                    ],
                  ),
                ),
                Expanded(
                  child: _error.isNotEmpty
                      ? Center(
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Padding(padding: const EdgeInsets.all(20), child: Text(_error, textAlign: TextAlign.center, style: Z.t(14.5, color: Z.textDim))),
                              ZButton('Try again', onTap: _load),
                            ],
                          ),
                        )
                      : Stack(
                          fit: StackFit.expand,
                          children: [
                            if (_web != null) WebViewWidget(controller: _web!),
                            if (!_ready) ColoredBox(color: Z.bgMain, child: Center(child: SizedBox(width: 24, height: 24, child: CircularProgressIndicator(strokeWidth: 2.2, color: Z.textDim)))),
                          ],
                        ),
                ),
                if (line.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.fromLTRB(20, 8, 20, 0),
                    child: Text('${bot?['name'] ?? ''}: $line', maxLines: 2, overflow: TextOverflow.ellipsis, style: Z.t(13, color: Z.textDim)),
                  ),
                Padding(
                  padding: const EdgeInsets.fromLTRB(12, 8, 12, 10),
                  child: Container(
                    decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(26), border: Border.all(color: Z.line)),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        if (_quote.isNotEmpty)
                          Padding(
                            padding: const EdgeInsets.fromLTRB(18, 8, 4, 0),
                            child: Row(
                              children: [
                                Expanded(child: Text(_quote, maxLines: 2, overflow: TextOverflow.ellipsis, style: Z.t(13, color: Z.textDim))),
                                Pressable(
                                  onTap: () => setState(() => _quote = ''),
                                  semantics: 'Remove quote',
                                  child: SizedBox(width: 36, height: 32, child: Center(child: ZIcon(ZIcons.close, size: 15, color: Z.textDim))),
                                ),
                              ],
                            ),
                          ),
                        Row(
                          crossAxisAlignment: CrossAxisAlignment.end,
                          children: [
                            Expanded(
                              child: TextField(
                                controller: _say,
                                focusNode: _sayFocus,
                                minLines: 1,
                                maxLines: 5,
                                textCapitalization: TextCapitalization.sentences,
                                style: Z.t(16),
                                decoration: InputDecoration(
                                  border: InputBorder.none,
                                  hintText: 'Message ${bot?['name'] ?? 'the bot'}',
                                  hintStyle: Z.t(16, color: Z.textFaint),
                                  contentPadding: const EdgeInsets.fromLTRB(18, 13, 8, 13),
                                ),
                              ),
                            ),
                            Pressable(
                              onTap: _busy ? null : _send,
                              semantics: 'Send',
                              child: Container(
                                width: 38,
                                height: 38,
                                margin: const EdgeInsets.all(5),
                                alignment: Alignment.center,
                                decoration: BoxDecoration(color: Z.accent, shape: BoxShape.circle),
                                child: ZIcon(ZIcons.send, size: 18, color: Z.ink, stroke: 2.2),
                              ),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            );
          },
        ),
      ),
    );
  }
}
