import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../glass.dart';
import '../markdown.dart';
import '../store.dart';
import '../theme.dart';
import '../updater.dart';
import 'common.dart';
import 'settings.dart' show errorText;

/// Other products by the maker of ZevBot (web `about.js`).
const _products = [('Bizlif', 'Build a website and online store, free', 'https://bizlif.com')];

Future<void> _visit(String url) => launchUrl(Uri.parse(url), mode: LaunchMode.externalApplication);

Widget _button(String label, VoidCallback? onTap, {bool primary = false}) => Opacity(
  opacity: onTap == null ? .5 : 1,
  child: Pressable(
    onTap: onTap ?? () {},
    child: Container(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
      decoration: BoxDecoration(color: primary ? Z.accentFill : Colors.transparent, borderRadius: BorderRadius.circular(22), border: Border.all(color: primary ? Z.accentFill : Z.line)),
      child: Text(label, style: Z.t(15, weight: FontWeight.w500, color: primary ? Colors.white : Z.text)),
    ),
  ),
);

/// Settings → About: the server's version, an update to install, and the project's page.
class AboutPanel extends StatefulWidget {
  const AboutPanel({super.key, required this.store, this.updater});
  final Store store;
  final AppUpdater? updater;
  @override
  State<AboutPanel> createState() => _AboutPanelState();
}

class _AboutPanelState extends State<AboutPanel> {
  Json? _about;
  String _result = '';
  bool _busy = false;
  Timer? _timer;

  Json get _progress => asJson(_about?['progress']);
  bool get _installing => const {'working', 'restarting'}.contains(_progress['state']);

  @override
  void initState() {
    super.initState();
    _run(() => widget.store.call('GET', '/api/about'));
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  Future<void> _run(Future<dynamic> Function() ask, {String Function()? done}) async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      final about = asJson(await ask());
      if (about['version'] != null) _about = about;
      _result = done?.call() ?? '';
      if (_installing) _follow();
    } catch (e) {
      _result = errorText(e);
    }
    if (mounted) setState(() => _busy = false);
  }

  Future<void> _install(String version) => _run(() async {
    await widget.store.call('POST', '/api/about/update', {'version': version});
    return {..._about!, 'progress': {'state': 'working', 'text': 'Starting…'}};
  });

  /// The server is away for a moment when it restarts, so a failed look is no error.
  void _follow() {
    _timer?.cancel();
    final from = _about?['version'];
    _timer = Timer.periodic(const Duration(seconds: 2), (timer) async {
      final Json now;
      try {
        now = asJson(await widget.store.call('GET', '/api/about'));
      } catch (_) {
        return;
      }
      if (!mounted || !timer.isActive) return;
      final restarted = _progress['state'] == 'restarting' && '${asJson(now['progress'])['state'] ?? ''}'.isEmpty;
      setState(() {
        _about = now;
        if (now['version'] != from) {
          _result = 'ZevBot ${now['version']} is installed.';
        } else if (restarted) {
          _result = 'The server restarted with the old version. Look at its log.';
        }
      });
      if (!_installing) timer.cancel();
    });
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final about = _about;
    if (about == null) return Note(_result.isEmpty ? 'Loading…' : _result);
    final update = about['update'] == null ? null : asJson(about['update']);
    final repository = '${about['repository'] ?? ''}';
    final byHand = '${about['byHand'] ?? ''}';
    final notes = '${update?['notes'] ?? ''}'.trim();
    final text = _installing || _result.isEmpty ? '${_progress['text'] ?? ''}' : _result;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const SizedBox(height: 12),
        ZCard(
          padding: const EdgeInsets.all(18),
          children: [
            Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(update == null ? 'ZevBot ${about['version']}' : 'ZevBot ${update['version']} is ready', style: Z.t(20, weight: FontWeight.w600)),
                const SizedBox(height: 4),
                Text(update == null ? 'Your own team of AI bots, on your own server.' : 'Your server has version ${about['version']}.', style: Z.t(15, color: Z.textDim)),
                if (notes.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 12), child: Markdown(notes)),
                if (update != null && byHand.isNotEmpty) Note('One click does not work on this server: $byHand Update by hand; the web app shows the commands.', margin: const EdgeInsets.only(top: 12)),
                const SizedBox(height: 16),
                Wrap(
                  spacing: 10,
                  runSpacing: 10,
                  children: [
                    if (update != null && byHand.isEmpty) _button(_installing ? 'Updating…' : 'Update now', _busy || _installing ? null : () => _install('${update['version']}'), primary: true),
                    if (update == null && repository.isNotEmpty)
                      _button('Check for updates', _busy ? null : () => _run(() => widget.store.call('POST', '/api/about/check', {}), done: () => _about?['update'] == null ? 'You have the newest version.' : ''), primary: true),
                    if (repository.isNotEmpty) _button('GitHub', () => _visit(repository)),
                  ],
                ),
                if (text.isNotEmpty) Note(text, color: Z.text, margin: const EdgeInsets.only(top: 14)),
              ],
            ),
          ],
        ),
        _AndroidAppUpdateCard(store: widget.store, updater: widget.updater),
        if (about['products'] == true) ...[
          const GroupLabel('From the maker of ZevBot'),
          ZCard(
            children: [
              for (final (name, line, url) in _products)
                Pressable(
                  scale: .99,
                  onTap: () => _visit(url),
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(18, 12, 14, 12),
                    child: Row(
                      children: [
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [Text(name, style: Z.t(16, weight: FontWeight.w500)), Text(line, style: Z.t(14, color: Z.textDim))],
                          ),
                        ),
                        ZIcon(ZIcons.chevron, size: 16, color: Z.textFaint),
                      ],
                    ),
                  ),
                ),
            ],
          ),
        ],
      ],
    );
  }
}

/// One friendly question about a star on GitHub. The server decides when and counts each showing,
/// the web's and the phone's together: two in all. [free] says whether nothing else is open.
Future<void> askForStar(BuildContext context, Store store, bool Function() free) async {
  final Json about;
  try {
    about = asJson(await store.call('GET', '/api/about'));
    if (about['askForStar'] != true || !free()) return;
    await store.call('POST', '/api/about/star', {'answer': 'shown'});
  } catch (_) {
    return; // an older server, or no connection
  }
  if (!context.mounted) return;
  final answer = await showZDialog<String>(
    context,
    (context) => ZDialog(
      title: 'Is ZevBot useful to you?',
      closable: false,
      maxWidth: 420,
      children: [
        const Note('ZevBot is free and open source. A star on GitHub helps other people find it.', margin: EdgeInsets.symmetric(vertical: 12)),
        Wrap(
          spacing: 10,
          runSpacing: 10,
          children: [
            _button('Star on GitHub', () => Navigator.of(context).pop('opened'), primary: true),
            _button('Later', () => Navigator.of(context).pop('later')),
            _button('No thanks', () => Navigator.of(context).pop('never')),
          ],
        ),
      ],
    ),
  );
  if (answer == 'opened') unawaited(_visit('${about['repository']}'));
  try {
    await store.call('POST', '/api/about/star', {'answer': answer ?? 'later'});
  } catch (_) {}
}

class _AndroidAppUpdateCard extends StatefulWidget {
  const _AndroidAppUpdateCard({required this.store, this.updater});
  final Store store;
  final AppUpdater? updater;
  @override
  State<_AndroidAppUpdateCard> createState() => _AndroidAppUpdateCardState();
}

class _AndroidAppUpdateCardState extends State<_AndroidAppUpdateCard> {
  AppUpdater get _u => widget.updater ?? AppUpdater.instance;

  @override
  void initState() {
    super.initState();
    _u.addListener(_onUpdate);
    unawaited(_u.loadInstalledInfo());
  }

  @override
  void dispose() {
    _u.removeListener(_onUpdate);
    super.dispose();
  }

  void _onUpdate() {
    if (mounted) setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    if (!_u.supported) return const SizedBox.shrink();
    final info = _u.installed;
    final avail = _u.available;
    final phase = _u.phase;
    final busy = phase == UpdatePhase.checking ||
        phase == UpdatePhase.downloading ||
        phase == UpdatePhase.verifying ||
        phase == UpdatePhase.installing;
    final title = avail != null ? 'App update ${avail.versionName}' : 'Android app';
    final subtitle = info != null && info.versionName.isNotEmpty
        ? 'Version ${info.versionName} (${info.versionCode})'
        : 'Installed on this device';
    final progressPct = _u.downloadProgress != null ? ' ${(_u.downloadProgress! * 100).round()}%' : '';
    final statusLine = phase == UpdatePhase.downloading ? 'Downloading$progressPct…' : _u.message;

    return Padding(
      padding: const EdgeInsets.only(top: 12),
      child: ZCard(
        padding: const EdgeInsets.all(18),
        children: [
          Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(title, style: Z.t(18, weight: FontWeight.w600)),
              const SizedBox(height: 4),
              Text(subtitle, style: Z.t(14, color: Z.textDim)),
              if (avail != null && avail.notes.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(top: 8),
                  child: Text(avail.notes, style: Z.t(14, color: Z.textDim)),
                ),
              const SizedBox(height: 14),
              Wrap(
                spacing: 10,
                runSpacing: 10,
                children: [
                  if (phase == UpdatePhase.needsPermission) ...[
                    _button('Allow app installs', () => _u.openInstallPermissionSettings(), primary: true),
                    _button('Install', () => _u.installDownloaded()),
                  ] else if (phase == UpdatePhase.readyToInstall || phase == UpdatePhase.available) ...[
                    _button('Install update', () => _u.installDownloaded(), primary: true),
                  ] else ...[
                    _button(
                      busy ? 'Checking…' : 'Check for app update',
                      busy ? null : () => _u.checkForUpdate(widget.store.api, manual: true, autoDownloadAndInstall: true),
                      primary: true,
                    ),
                  ],
                ],
              ),
              if (statusLine.isNotEmpty)
                Note(statusLine, color: phase == UpdatePhase.error ? Z.danger : Z.text, margin: const EdgeInsets.only(top: 12)),
            ],
          ),
        ],
      ),
    );
  }
}
