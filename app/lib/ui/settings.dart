import 'dart:math';
import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:image_picker/image_picker.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../api.dart';
import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'about.dart';
import 'common.dart';
import 'computer_control.dart';
import 'details.dart';
import 'dialogs.dart' show ColabDetail;
import 'list.dart' show MeAvatar;

const settingsTitles = {'general': 'General', 'security': 'Account & security', 'usage': 'Usage', 'provider': 'AI connections', 'storage': 'Storage', 'integrations': 'APIs & Integrations', 'websites': 'Websites', 'media': 'Media generation', 'gpu': 'Video rendering', 'permissions': 'Permissions', 'computer': 'Computer Control', 'vault': 'Vault', 'about': 'About ZevBot'};

const permissionChoices = [('ask', 'Always ask'), ('allow', 'Always allow'), ('deny', 'Always deny')];

String errorText(Object e) => e is ApiException ? e.message : '$e';

String localTime(num seconds) {
  // Same as the web's toLocaleString(): 12/17/2026, 11:00:00 PM
  final d = DateTime.fromMillisecondsSinceEpoch((seconds * 1000).toInt());
  final h = d.hour % 12 == 0 ? 12 : d.hour % 12;
  String two(int n) => '$n'.padLeft(2, '0');
  return '${d.month}/${d.day}/${d.year}, $h:${two(d.minute)}:${two(d.second)} ${d.hour < 12 ? 'AM' : 'PM'}';
}

/// Icons for each Settings section in the desktop modal sidebar.
const _settingsIcons = <String, String>{
  'general': ZIcons.gear,
  'security': ZIcons.lock,
  'usage': ZIcons.usage,
  'provider': ZIcons.chip,
  'storage': ZIcons.usage, 'integrations': ZIcons.apps,
  'websites': ZIcons.websitesNav,
  'media': ZIcons.image,
  'gpu': ZIcons.video,
  'permissions': ZIcons.shield,
  'computer': ZIcons.desktop,
  'vault': ZIcons.key,
  'about': ZIcons.star,
};

/// Opens Settings as a centered desktop popup modal (matching the ZevBot website's
/// Settings dialog) over a dimmed backdrop.
Future<void> showSettingsModal(
  BuildContext context, {
  required Store store,
  required String tab,
  required bool restricted,
  required VoidCallback onReload,
  required VoidCallback onLoggedOut,
}) {
  return showGeneralDialog<void>(
    context: context,
    barrierDismissible: !restricted,
    barrierLabel: 'Close settings',
    barrierColor: const Color(0x66000000),
    transitionDuration: const Duration(milliseconds: 170),
    pageBuilder: (ctx, a, b) => PopScope(
      canPop: !restricted,
      child: Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 900, maxHeight: 640),
            child: SettingsScreen(
              store: store,
              tab: restricted ? 'security' : tab,
              restricted: restricted,
              modal: true,
              onClose: () {
                if (!restricted) Navigator.of(ctx).maybePop();
              },
              onReload: onReload,
              onLoggedOut: onLoggedOut,
            ),
          ),
        ),
      ),
    ),
    transitionBuilder: (ctx, a, b, child) {
      final curved = CurvedAnimation(parent: a, curve: Z.spring, reverseCurve: Z.ease);
      return FadeTransition(
        opacity: curved,
        child: ScaleTransition(
          scale: Tween<double>(begin: .96, end: 1).animate(curved),
          child: child,
        ),
      );
    },
  );
}

/// Settings (web `#settings`): centered two-pane popup modal on desktop (`modal: true`),
/// full screen on a phone with the section menu.
class SettingsScreen extends StatefulWidget {
  const SettingsScreen({
    super.key,
    required this.store,
    required this.tab,
    required this.restricted,
    required this.onClose,
    required this.onReload,
    required this.onLoggedOut,
    this.modal = false,
  });
  final Store store;
  final String tab;
  final bool restricted;
  final bool modal;
  final VoidCallback onClose, onReload, onLoggedOut;
  @override
  State<SettingsScreen> createState() => _SettingsScreenState();
}

class _SettingsScreenState extends State<SettingsScreen> {
  late String tab = widget.restricted ? 'security' : widget.tab;
  Store get s => widget.store;

  List<String> get tabs => ['general', 'security', if (s.showsUsage) 'usage', 'provider', 'storage', 'integrations', 'websites', 'media', 'gpu', 'permissions', 'computer', 'vault', 'about'];

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final mq = MediaQuery.of(context);
    final body = switch (tab) {
      'general' => _General(store: s),
      'security' => _Security(store: s, onReload: widget.onReload, onLoggedOut: widget.onLoggedOut),
      'usage' => _Usage(store: s),
      'provider' => _Provider(store: s),
      'storage' => _Storage(store: s),
      'integrations' => _Integrations(store: s),
      'websites' => _Websites(store: s),
      'media' => _Media(store: s),
      'gpu' => SingleChildScrollView(padding: const EdgeInsets.all(16), child: ColabDetail(store: s)),
      'permissions' => _Permissions(store: s),
      'computer' => ComputerControlPanel(store: s),
      'about' => AboutPanel(store: s),
      _ => _Vault(store: s),
    };
    // Desktop centered popup modal layout (matching the ZevBot website's Settings dialog)
    if (widget.modal) {
      final dark = Z.isDark;
      final railBg = dark ? const Color(0xFF141416) : const Color(0xFFF7F8FA);
      return Material(
        color: Colors.transparent,
        child: Container(
          clipBehavior: Clip.antiAlias,
          decoration: BoxDecoration(
            color: Z.surface,
            borderRadius: BorderRadius.circular(20),
            border: Border.all(color: dark ? Z.lineStrong : const Color(0x1A0F172A)),
            boxShadow: [
              BoxShadow(
                color: dark ? const Color(0x99000000) : const Color(0x280F172A),
                blurRadius: 36,
                offset: const Offset(0, 16),
              ),
            ],
          ),
          child: Row(
            children: [
              // Left navigation rail inside the Settings popup modal
              Container(
                width: 224,
                decoration: BoxDecoration(
                  color: railBg,
                  border: Border(right: BorderSide(color: Z.line)),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Padding(
                      padding: const EdgeInsets.fromLTRB(18, 18, 14, 10),
                      child: Text('Settings', style: Z.t(16, weight: FontWeight.w700, spacing: -.2)),
                    ),
                    Expanded(
                      child: ListView(
                        padding: const EdgeInsets.fromLTRB(10, 2, 10, 14),
                        children: [
                          for (final t in tabs)
                            _SettingsModalNavItem(
                              icon: _settingsIcons[t] ?? ZIcons.gear,
                              label: settingsTitles[t]!,
                              selected: t == tab,
                              disabled: widget.restricted && t != 'security',
                              onTap: () => setState(() => tab = t),
                            ),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
              // Right scrollable content pane
              Expanded(
                child: Column(
                  children: [
                    Container(
                      height: 58,
                      padding: const EdgeInsets.fromLTRB(22, 0, 14, 0),
                      decoration: BoxDecoration(
                        border: Border(bottom: BorderSide(color: Z.line)),
                      ),
                      child: Row(
                        children: [
                          Expanded(
                            child: Text(
                              settingsTitles[tab]!,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: Z.t(18, weight: FontWeight.w600, spacing: -.2),
                            ),
                          ),
                          if (!widget.restricted)
                            Tooltip(
                              message: 'Close settings',
                              waitDuration: const Duration(milliseconds: 350),
                              child: CardIconButton(icon: ZIcons.close, label: 'Close settings', onTap: widget.onClose),
                            ),
                        ],
                      ),
                    ),
                    Expanded(
                      child: AnimatedSwitcher(
                        duration: const Duration(milliseconds: 140),
                        switchInCurve: Z.ease,
                        child: ListView(
                          key: ValueKey(tab),
                          padding: const EdgeInsets.fromLTRB(22, 16, 22, 24),
                          children: [body],
                        ),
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

    return ColoredBox(
      color: Z.surface,
      child: Column(
        children: [
          if (mq.size.width >= 900) SlidingPills(
            track: false,
            options: [for (final t in tabs) (t, settingsTitles[t]!)],
            value: tab,
            onChanged: (t) => setState(() => tab = t),
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
            gap: 6,
            disabled: widget.restricted
                ? {
                    for (final t in tabs)
                      if (t != 'security') t,
                  }
                : const {},
            scrollPadding: EdgeInsets.fromLTRB(14, 12 + mq.padding.top, 14, 0),
          ),
          Padding(
            padding: EdgeInsets.fromLTRB(16, 12 + (mq.size.width < 900 ? mq.padding.top : 0), 16, 4),
            child: Row(
              children: [
                Expanded(
                  child: Text(settingsTitles[tab]!, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(21, weight: FontWeight.w600, spacing: -.24)),
                ),
                if (!widget.restricted && mq.size.width < 900) ...[
                  Builder(builder: (ctx) => CardIconButton(
                    icon: ZIcons.filters,
                    label: 'Settings sections',
                    onTap: () => showMenuAt(ctx, rectOf(ctx), [
                      for (final t in tabs) MenuItem(settingsTitles[t]!, () => setState(() => tab = t), selected: t == tab),
                    ], alignRight: true),
                  )),
                  const SizedBox(width: 8),
                ],
                if (!widget.restricted) CardIconButton(icon: ZIcons.close, label: 'Close settings', onTap: widget.onClose),
              ],
            ),
          ),
          Expanded(
            child: AnimatedSwitcher(
              duration: const Duration(milliseconds: 150),
              switchInCurve: Z.ease,
              transitionBuilder: (child, a) => FadeTransition(
                opacity: a,
                child: SlideTransition(
                  position: Tween(begin: const Offset(0, .02), end: Offset.zero).animate(a),
                  child: child,
                ),
              ),
              child: ListView(key: ValueKey(tab), padding: EdgeInsets.fromLTRB(16, 0, 16, 30 + max(mq.padding.bottom, mq.viewInsets.bottom)), children: [body]),
            ),
          ),
        ],
      ),
    );
  }
}

class _Row extends StatelessWidget {
  const _Row(this.label, this.trailing);
  final String label;
  final Widget trailing;
  @override
  Widget build(BuildContext context) => ConstrainedBox(
    constraints: const BoxConstraints(minHeight: 58),
    child: Padding(
      padding: const EdgeInsets.fromLTRB(18, 6, 10, 6),
      child: Row(
        children: [
          Expanded(child: Text(label, style: Z.t(16))),
          trailing,
        ],
      ),
    ),
  );
}

// --- General ---------------------------------------------------------------------------

class _General extends StatefulWidget {
  const _General({required this.store});
  final Store store;
  @override
  State<_General> createState() => _GeneralState();
}

class _GeneralState extends State<_General> {
  late String harness = widget.store.defaultHarness;
  late String? model = widget.store.defaultModel;
  String status = '', runtime = '';
  String? shell;
  bool advanced = false, busy = false;

  @override
  void initState() {
    super.initState();
    widget.store
        .call('GET', '/api/preferences/permissions')
        .then((p) {
          if (mounted) setState(() => shell = asJson(p)['codexShell'] as String?);
        })
        .catchError((Object e) {
          if (mounted) setState(() => runtime = errorText(e));
        });
  }

  Future<void> _save() async {
    setState(() => busy = true);
    try {
      final saved = asJson(await widget.store.call('PATCH', '/api/preferences/default-model', {'harness': harness, 'model': model}));
      widget.store.defaultHarness = (saved['harness'] as String?) ?? harness;
      widget.store.defaultModel = saved['model'] as String?;
      status = 'Defaults saved.';
    } catch (e) {
      status = errorText(e);
    }
    if (mounted) setState(() => busy = false);
  }

  String photoStatus = '';
  bool photoBusy = false;

  /// A photo from the phone's gallery, made small (512 px) on the phone, then kept by ZevBot.
  Future<void> _choosePhoto() async {
    final XFile? picked;
    try {
      picked = await ImagePicker().pickImage(source: ImageSource.gallery, maxWidth: 512, maxHeight: 512, imageQuality: 88, requestFullMetadata: false);
    } catch (e) {
      if (mounted) setState(() => photoStatus = errorText(e));
      return;
    }
    if (picked == null) return;
    setState(() {
      photoBusy = true;
      photoStatus = '';
    });
    try {
      final bytes = await picked.readAsBytes();
      final name = picked.name.toLowerCase();
      final type = name.endsWith('.png')
          ? 'image/png'
          : name.endsWith('.webp')
          ? 'image/webp'
          : name.endsWith('.gif')
          ? 'image/gif'
          : 'image/jpeg';
      widget.store.setMe(asJson(await widget.store.api.putBytes('/api/me/photo', bytes, type)));
      photoStatus = 'Photo saved.';
    } catch (e) {
      photoStatus = errorText(e);
    }
    if (mounted) setState(() => photoBusy = false);
  }

  Future<void> _removePhoto() async {
    setState(() => photoBusy = true);
    try {
      widget.store.setMe(asJson(await widget.store.call('DELETE', '/api/me/photo')));
      photoStatus = 'Photo removed.';
    } catch (e) {
      photoStatus = errorText(e);
    }
    if (mounted) setState(() => photoBusy = false);
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final s = widget.store;
    final hasPhoto = '${s.me['photo'] ?? ''}'.isNotEmpty;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const GroupLabel('Profile'),
        ZCard(
          children: [
            Padding(
              padding: const EdgeInsets.all(14),
              child: Row(
                children: [
                  ListenableBuilder(listenable: s, builder: (_, _) => MeAvatar(store: s, size: 64)),
                  const SizedBox(width: 14),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text('${s.me['name'] ?? ''}', style: Z.t(17, weight: FontWeight.w600)),
                        const SizedBox(height: 10),
                        Wrap(
                          spacing: 8,
                          runSpacing: 8,
                          children: [
                            ZButton(hasPhoto ? 'Change photo' : 'Upload photo', primary: true, busy: photoBusy, onTap: _choosePhoto),
                            if (hasPhoto) ZButton('Remove', onTap: photoBusy ? null : _removePhoto),
                          ],
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
        Note(photoStatus),
        const SizedBox(height: 22),
        const GroupLabel('New bot defaults'),
        ZCard(
          children: [
            _Row(
              'Runs on',
              Picker(
                plain: true,
                label: 'Runs on',
                options: harnessOptions(s),
                value: harness,
                onChanged: (v) => setState(() {
                  harness = v;
                  model = null;
                }),
              ),
            ),
            _Row(
              'Model',
              FutureBuilder<List<Json>>(
                future: s.modelsFor(harness),
                builder: (context, snap) {
                  var options = Store.modelOptions(snap.data ?? const [], model);
                  if (s.enforcedActions) options = options.where((o) => '${o['id']}'.isNotEmpty).toList();
                  return Picker(
                    plain: true,
                    label: 'Default model',
                    options: [for (final m in options) ('${m['id']}', '${m['label'] ?? m['id']}')],
                    value: model ?? '',
                    onChanged: (v) => setState(() => model = v.isEmpty ? null : v),
                  );
                },
              ),
            ),
          ],
        ),
        const SizedBox(height: 16),
        Align(
          alignment: Alignment.centerLeft,
          child: ZButton('Save defaults', primary: true, busy: busy, onTap: _save),
        ),
        Note(status),
        const SizedBox(height: 22),
        Pressable(
          scale: .98,
          onTap: () => setState(() => advanced = !advanced),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 10),
            child: Row(
              children: [
                AnimatedRotation(
                  turns: advanced ? 0 : -.25,
                  duration: const Duration(milliseconds: 150),
                  curve: Z.spring,
                  child: ZIcon(ZIcons.chevronDown, size: 16, color: advanced ? Z.text : Z.textDim),
                ),
                const SizedBox(width: 6),
                Text('Advanced runtime options', style: Z.t(16, color: advanced ? Z.text : Z.textDim)),
              ],
            ),
          ),
        ),
        AnimatedSize(
          duration: const Duration(milliseconds: 150),
          curve: Z.ease,
          child: !advanced
              ? const SizedBox(width: double.infinity)
              : Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    ZCard(
                      children: [
                        _Row(
                          'Codex sandbox',
                          Picker(
                            plain: true,
                            label: 'Codex shell',
                            options: const [('current', 'Full access'), ('read-only', 'Read-only')],
                            value: shell,
                            onChanged: (v) async {
                              try {
                                final saved = asJson(await s.call('PUT', '/api/preferences/permissions', {'codexShell': v}));
                                shell = saved['codexShell'] as String?;
                                runtime = 'Permission saved.';
                              } catch (e) {
                                runtime = errorText(e);
                              }
                              if (mounted) setState(() {});
                            },
                          ),
                        ),
                      ],
                    ),
                    const Note('This optional sandbox applies to future Codex runs. ZevBot’s action permissions apply across providers.'),
                    Note(runtime),
                  ],
                ),
        ),
      ],
    );
  }
}

// --- Account & security ------------------------------------------------------------------

class _Security extends StatefulWidget {
  const _Security({required this.store, required this.onReload, required this.onLoggedOut});
  final Store store;
  final VoidCallback onReload, onLoggedOut;
  @override
  State<_Security> createState() => _SecurityState();
}

class _SecurityState extends State<_Security> {
  Json? status;
  String result = '';
  bool busy = false;
  Json? setup; // {qr, secret}
  List<String>? recovery;
  final pass = TextEditingController(), current = TextEditingController(), code = TextEditingController();
  final user = TextEditingController(), email = TextEditingController(), newPass = TextEditingController(), currentPass = TextEditingController(), accountCode = TextEditingController();

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    for (final c in [pass, current, code, user, email, newPass, currentPass, accountCode]) {
      c.dispose();
    }
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final a = asJson(await widget.store.api.call('GET', '/api/auth/status'));
      user.text = '${a['username'] ?? ''}';
      email.text = '${a['email'] ?? ''}';
      if (mounted) setState(() => status = a);
    } catch (e) {
      if (mounted) setState(() => result = errorText(e));
    }
  }

  Future<void> _run(Future<void> Function() work) async {
    setState(() {
      busy = true;
      result = '';
    });
    try {
      await work();
    } catch (e) {
      result = errorText(e);
    }
    if (mounted) setState(() => busy = false);
  }

  /// Authenticator shows its code as "123 456".
  String _digits(TextEditingController c) => c.text.replaceAll(RegExp(r'\s'), '');

  Widget _qr(String data) {
    try {
      final uri = UriData.parse(data.startsWith('data:') ? data.substring(5) : data);
      final bytes = uri.contentAsBytes();
      final svg = uri.mimeType.contains('svg');
      return Container(
        width: 224,
        height: 224,
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(color: Colors.white, borderRadius: BorderRadius.circular(12)),
        child: svg ? SvgPicture.memory(bytes) : Image.memory(bytes),
      );
    } catch (_) {
      return Note('The QR image could not load. Enter the setup key above manually in Google Authenticator.');
    }
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final a = status;
    final enabled = a?['totpEnabled'] == true;
    final fields = <Widget>[];
    Widget gap() => const SizedBox(height: 12);
    if (a != null) {
      fields.add(
        Note(
          enabled
              ? 'Authenticator is enabled. ${a['recoveryCodesRemaining']} recovery codes remain. Account changes require your current password and a fresh Authenticator code. Saving logs out every session.'
              : 'Set up Google Authenticator to unlock your private workspace. Your password alone cannot access chats, apps or the computer.',
        ),
      );
    }
    if (recovery != null) {
      fields.addAll([
        const GroupLabel('Save your recovery codes'),
        const Note('Each code works once if you lose your authenticator. Store these somewhere private. They will not be shown again.'),
        Container(
          padding: const EdgeInsets.all(14),
          decoration: BoxDecoration(
            color: Z.card,
            borderRadius: BorderRadius.circular(Z.rSm),
            border: Border.all(color: Z.line),
          ),
          child: SelectableText(
            recovery!.join('\n'),
            style: TextStyle(fontFamily: 'monospace', fontSize: 13, color: Z.text, height: 1.6),
          ),
        ),
        gap(),
        Row(
          children: [
            ZButton('Copy codes', onTap: () => Clipboard.setData(ClipboardData(text: recovery!.join('\n')))),
            const SizedBox(width: 8),
            ZButton("I've saved my codes", primary: true, onTap: widget.onReload),
          ],
        ),
      ]);
    } else if (setup != null) {
      fields.addAll([
        const GroupLabel('Google Authenticator'),
        const Note('Scan this QR code in Google Authenticator, or enter the setup key manually.'),
        _qr('${setup!['qr'] ?? ''}'),
        gap(),
        SelectableText(
          '${setup!['secret'] ?? ''}',
          style: TextStyle(fontFamily: 'monospace', fontSize: 13, color: Z.text),
        ),
        gap(),
        ZField(controller: code, label: 'New Authenticator code', keyboard: TextInputType.number, maxLength: 8, autofill: const [AutofillHints.oneTimeCode]),
        gap(),
        Align(
          alignment: Alignment.centerLeft,
          child: ZButton(
            'Verify and enable',
            primary: true,
            busy: busy,
            onTap: () => _run(() async {
              final data = asJson(await widget.store.api.call('POST', '/api/auth/confirm', {'code': _digits(code)}));
              code.clear();
              setup = null;
              recovery = ((data['recoveryCodes'] as List?) ?? []).map((x) => '$x').toList();
            }),
          ),
        ),
      ]);
    } else if (a != null) {
      if (enabled) {
        fields.addAll([
          const GroupLabel('Account details'),
          ZField(controller: user, label: 'Username', autofill: const [AutofillHints.username]),
          gap(),
          ZField(controller: email, label: 'Email (optional)', keyboard: TextInputType.emailAddress, autofill: const [AutofillHints.email]),
          gap(),
          ZField(controller: currentPass, label: 'Current password', obscure: true, autofill: const [AutofillHints.password]),
          gap(),
          ZField(controller: newPass, label: 'New password (leave blank to keep it)', obscure: true, autofill: const [AutofillHints.newPassword]),
          gap(),
          ZField(controller: accountCode, label: 'Authenticator code', keyboard: TextInputType.number, maxLength: 8, autofill: const [AutofillHints.oneTimeCode]),
          gap(),
          Align(
            alignment: Alignment.centerLeft,
            child: ZButton(
              'Save and log out',
              primary: true,
              busy: busy,
              onTap: () {
                if (newPass.text.isNotEmpty && newPass.text.length < 12) {
                  setState(() => result = 'The new password needs at least 12 characters.');
                  return;
                }
                _run(() async {
                  await widget.store.api.call('PATCH', '/api/auth/account', {
                    'username': user.text,
                    'email': email.text,
                    'password': newPass.text,
                    'currentPassword': currentPass.text,
                    'code': _digits(accountCode),
                  });
                  widget.onLoggedOut();
                });
              },
            ),
          ),
        ]);
      }
      fields.addAll([
        const GroupLabel('Google Authenticator'),
        ZField(controller: pass, label: 'Current password', obscure: true, autofill: const [AutofillHints.password]),
        if (enabled) ...[
          gap(),
          ZField(controller: current, label: 'Current Authenticator code', keyboard: TextInputType.number, maxLength: 8, autofill: const [AutofillHints.oneTimeCode]),
        ],
        gap(),
        ZButton(
          enabled ? 'Replace Authenticator' : 'Set up Authenticator',
          busy: busy,
          onTap: () => _run(() async {
            setup = asJson(await widget.store.api.call('POST', '/api/auth/setup', {'password': pass.text, 'code': _digits(current)}));
            pass.clear();
            current.clear();
          }),
        ),
      ]);
    }
    fields.add(Note(result));
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: fields);
  }
}

// --- Usage -------------------------------------------------------------------------------

/// Media generation (ADR 0031): which route ZevBot uses for images and video. Stored on the server.
class _Media extends StatefulWidget {
  const _Media({required this.store});
  final Store store;
  @override
  State<_Media> createState() => _MediaState();
}

class _MediaState extends State<_Media> {
  String? provider;
  List<Json> options = [];
  bool geminiMedia = false;
  String message = 'Loading…';

  /// Gemini waits until its switch under APIs & Integrations is on.
  bool _off(Json o) => o['id'] == 'gemini_api' && !geminiMedia;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    try {
      final d = asJson(await widget.store.call('GET', '/api/preferences/media'));
      if (!mounted) return;
      setState(() {
        provider = d['provider'] as String?;
        options = asList(d['options']);
        geminiMedia = d['geminiMedia'] == true;
        message = '';
      });
    } catch (e) {
      if (mounted) setState(() => message = 'Could not load media settings: ${errorText(e)}');
    }
  }

  Future<void> _pick(String id) async {
    final before = provider;
    setState(() => provider = id);
    try {
      await widget.store.call('PUT', '/api/preferences/media', {'provider': id});
      if (mounted) setState(() => message = 'Saved.');
    } catch (e) {
      if (mounted) {
        setState(() {
          provider = before;
          message = errorText(e);
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) => ListView(
    padding: const EdgeInsets.fromLTRB(16, 4, 16, 32),
    children: [
      Text('Choose how ZevBot makes images and video. Google Flow is the default.', style: Z.t(15, color: Z.textDim, height: 1.45)),
      const SizedBox(height: 14),
      for (final o in options)
        Padding(
          padding: const EdgeInsets.only(bottom: 10),
          child: Semantics(
            selected: o['id'] == provider,
            button: true,
            label: '${o['label']}',
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () => _off(o) ? setState(() => message = 'Gemini is off for images and videos.') : _pick('${o['id']}'),
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
                decoration: BoxDecoration(
                  color: Z.card,
                  borderRadius: BorderRadius.circular(Z.rLg),
                  border: Border.all(color: o['id'] == provider ? Z.textDim : Z.line),
                ),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Container(
                      width: 18,
                      height: 18,
                      margin: const EdgeInsets.only(top: 2),
                      alignment: Alignment.center,
                      decoration: BoxDecoration(shape: BoxShape.circle, border: Border.all(color: o['id'] == provider ? Z.white : Z.textFaint, width: 1.5)),
                      child: o['id'] == provider ? Container(width: 8, height: 8, decoration: BoxDecoration(color: Z.white, shape: BoxShape.circle)) : null,
                    ),
                    const SizedBox(width: 12),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text('${o['label']}', style: Z.t(15.5, weight: FontWeight.w500, color: _off(o) ? Z.textDim : null)),
                          const SizedBox(height: 3),
                          Text(_off(o) ? 'Off. Turn it on under APIs & Integrations, Gemini API.' : '${o['description'] ?? ''}', style: Z.t(13.5, color: Z.textDim, height: 1.4)),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      if (message.isNotEmpty) Text(message, style: Z.t(14, color: Z.textFaint)),
    ],
  );
}

class _Usage extends StatefulWidget {
  const _Usage({required this.store});
  final Store store;
  @override
  State<_Usage> createState() => _UsageState();
}

class _UsageState extends State<_Usage> {
  List<Widget>? rows;
  String message = 'Loading…';

  @override
  void initState() {
    super.initState();
    _load();
  }

  Widget _card(List<Widget> children) => Container(
    margin: const EdgeInsets.only(top: 18),
    padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 16),
    decoration: BoxDecoration(
      color: Z.card,
      borderRadius: BorderRadius.circular(Z.rLg),
      border: Border.all(color: Z.line),
    ),
    child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: children),
  );

  Future<void> _load() async {
    final s = widget.store;
    final out = <Widget>[];
    if (s.enforcedActions) {
      setState(() => message = 'Loading connected AI usage…');
      try {
        final state = asJson(await s.call('GET', '/api/ai'));
        final models = asList(state['models']);
        String name(String id) => '${models.where((m) => m['id'] == id).map((m) => m['label']).firstOrNull ?? id}';
        final tokens = asJson(state['tokens']);
        for (final c in asList(state['connections'])) {
          final lines = <Widget>[Text('${c['name']}', style: Z.t(16, weight: FontWeight.w600))];
          if (c['connected'] != true) {
            lines.add(Text('Not connected', style: Z.t(15, color: Z.textDim)));
          } else {
            final usage = asJson(c['usage']);
            final windows = asJson(usage['rateLimits']).values.where((w) => w is Map && w['usedPercent'] is num).map(asJson).toList();
            for (final w in windows) {
              lines.add(
                Text(
                  '${((w['windowDurationMins'] as num) / 60 * 10).round() / 10}h limit: ${(w['usedPercent'] as num).round()}% used${w['resetsAt'] is num ? ' · resets ${localTime(w['resetsAt'] as num)}' : ''}',
                  style: Z.t(15, color: Z.textDim),
                ),
              );
            }
            final info = usage['rate_limit_info'];
            if (info is Map) {
              lines.add(
                Text(
                  'Last reported account limit: ${info['status'] ?? 'unknown'}${info['resetsAt'] is num ? ' · resets ${localTime(info['resetsAt'] as num)}' : ''}',
                  style: Z.t(15, color: Z.textDim),
                ),
              );
            }
            for (final MapEntry(:key, :value) in tokens.entries.where((e) => e.key.startsWith('${c['id']}/'))) {
              final u = asJson(value);
              lines.add(Text('${name(key)}: ${NumberFormatLite.group(u['input'] ?? 0)} input / ${NumberFormatLite.group(u['output'] ?? 0)} output tokens', style: Z.t(15, color: Z.textDim)));
            }
            if (windows.isEmpty && info == null) {
              lines.add(
                Text(
                  'Quota percentages are not reported by this connection. Token counts start when ZevBot records usage; provider billing remains authoritative.',
                  style: Z.t(15, color: Z.textDim, height: 1.5),
                ),
              );
            }
          }
          out.add(_card(lines));
        }
      } catch (e) {
        message = errorText(e);
      }
      if (mounted) setState(() => rows = out);
      return;
    }
    setState(() => message = 'Loading Codex usage…');
    try {
      for (final w in asList(await s.call('GET', '/api/harnesses/codex/usage'))) {
        final mins = (w['windowDurationMins'] as num?) ?? 0;
        final label = mins == 10080 ? 'Weekly usage' : '${mins / 60 % 1 == 0 ? (mins ~/ 60) : mins / 60}-hour usage';
        final percent = ((w['usedPercent'] as num?) ?? 0).clamp(0, 100);
        out.add(
          _card([
            Row(
              children: [
                Expanded(
                  child: Text(label, style: Z.t(16, weight: FontWeight.w600)),
                ),
                Text('$percent% used', style: Z.t(16)),
              ],
            ),
            const SizedBox(height: 14),
            _Progress(value: percent / 100),
            if (w['resetsAt'] is num)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text('Resets ${localTime(w['resetsAt'] as num)}', style: Z.t(13, color: Z.textDim)),
              ),
          ]),
        );
      }
    } catch (e) {
      out.add(Note(errorText(e)));
    }
    if (s.harnesses.contains('claude')) {
      String report;
      try {
        report = '${asJson(await s.call('GET', '/api/harnesses/claude/usage'))['report'] ?? ''}';
      } catch (_) {
        report = 'No report available. Sign in to Claude Code on the ZevBot server.';
      }
      out.add(
        _card([
          Text('Claude Code', style: Z.t(16, weight: FontWeight.w600)),
          const SizedBox(height: 6),
          Text(report, style: Z.t(15, color: Z.textDim, height: 1.5)),
          const SizedBox(height: 8),
          Pressable(
            onTap: () => launchUrl(Uri.parse('https://claude.ai/settings/usage'), mode: LaunchMode.externalApplication),
            child: Text(
              'Open Claude usage',
              style: Z.t(16, color: Z.blueDot).copyWith(decoration: TextDecoration.underline, decorationColor: Z.blueDot),
            ),
          ),
        ]),
      );
    }
    if (mounted) setState(() => rows = out);
  }

  @override
  Widget build(BuildContext context) => rows == null ? Note(message) : Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: rows!);
}

/// Thousands separators without a locale (web toLocaleString).
class NumberFormatLite {
  static String group(Object n) {
    final s = '${(n is num ? n : num.tryParse('$n') ?? 0).round()}';
    return s.replaceAllMapped(RegExp(r'\B(?=(\d{3})+(?!\d))'), (_) => ',');
  }
}

class _Progress extends StatelessWidget {
  const _Progress({required this.value});
  final double value;
  @override
  Widget build(BuildContext context) => SizedBox(
    height: 6,
    width: double.infinity,
    child: Stack(
      children: [
        Positioned.fill(
          child: DecoratedBox(
            decoration: BoxDecoration(color: Z.lineStrong, borderRadius: BorderRadius.circular(999)),
          ),
        ),
        TweenAnimationBuilder<double>(
          tween: Tween(begin: 0, end: value),
          duration: const Duration(milliseconds: 150),
          curve: Z.ease,
          builder: (context, v, _) => FractionallySizedBox(
            alignment: Alignment.centerLeft,
            widthFactor: v,
            heightFactor: 1,
            child: DecoratedBox(
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(999),
                gradient: const LinearGradient(colors: [Color(0xFF4B8DF8), Color(0xFF7AA9FF)]),
              ),
            ),
          ),
        ),
      ],
    ),
  );
}

// --- AI connections ----------------------------------------------------------------------

class _Provider extends StatefulWidget {
  const _Provider({required this.store});
  final Store store;
  @override
  State<_Provider> createState() => _ProviderState();
}

class _ProviderState extends State<_Provider> {
  Json ai = {
    'connections': [],
    'models': [],
    'fallback': {'enabled': false, 'models': []},
  };
  String result = 'Loading connections…';
  final Set<String> busy = {};

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    try {
      ai = asJson(await widget.store.call('GET', '/api/ai'));
      result = '';
    } catch (e) {
      result = errorText(e);
    }
    if (mounted) setState(() {});
  }

  Future<void> _act(String key, Future<void> Function() work) async {
    setState(() => busy.add(key));
    try {
      await work();
      await _load();
    } catch (e) {
      result = errorText(e);
    }
    if (mounted) setState(() => busy.remove(key));
  }

  Widget _filter(String label, VoidCallback? onTap, {String? key}) => Pressable(
    onTap: key != null && busy.contains(key) ? null : onTap,
    semantics: label,
    child: AnimatedOpacity(
      opacity: onTap == null || (key != null && busy.contains(key)) ? .45 : 1,
      duration: const Duration(milliseconds: 150),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(999),
          border: Border.all(color: Z.lineStrong),
        ),
        child: Text(label, style: Z.t(15)),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final s = widget.store;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const Note("Connect your accounts or APIs. Choose a default in General and any connected model in each bot's settings."),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            ZButton('Add API', onTap: () => _openApi(null)),
            ZButton('Fallback order', onTap: _openFallback),
          ],
        ),
        const SizedBox(height: 14),
        for (final c in asList(ai['connections']))
          Container(
            margin: const EdgeInsets.only(bottom: 10),
            padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 16),
            decoration: BoxDecoration(
              color: Z.card,
              borderRadius: BorderRadius.circular(Z.rLg),
              border: Border.all(color: Z.line),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text('${c['name']}', style: Z.t(16, weight: FontWeight.w600)),
                const SizedBox(height: 5),
                Text(
                  c['connected'] == true
                      ? '${c['modelCount']} models connected'
                      : c['installed'] == false
                      ? 'CLI is not installed'
                      : 'Not connected',
                  style: Z.t(12, color: Z.textDim),
                ),
                if (asJson(asJson(c['usage'])['rateLimits']).isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(top: 5),
                    child: Text(
                      ['primary', 'secondary']
                          .map((k) => asJson(asJson(c['usage'])['rateLimits'])[k])
                          .whereType<Map>()
                          .map((w) => '${((w['usedPercent'] as num?) ?? 0).round()}% used · ${(((w['windowDurationMins'] as num?) ?? 0) / 60 * 10).round() / 10}h window')
                          .join(' · '),
                      style: Z.t(12, color: Z.textDim),
                    ),
                  ),
                const SizedBox(height: 12),
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    if (aiAccounts.containsKey(c['kind'])) ...[
                      _filter(c['connected'] == true ? 'Reconnect' : 'Connect', c['installed'] == false ? null : () => _login('${c['kind']}')),
                      if (c['connected'] == true) _filter('Refresh models', () => _act('r${c['kind']}', () => s.call('POST', '/api/ai/${c['kind']}/refresh', {})), key: 'r${c['kind']}'),
                    ] else
                      _filter('Edit', () => _openApi(c)),
                    if (c['connected'] == true) _filter('Disconnect', () => _act('d${c['id']}', () => s.call('DELETE', '/api/ai/${Uri.encodeComponent('${c['id']}')}')), key: 'd${c['id']}'),
                  ],
                ),
              ],
            ),
          ),
        Note(result),
      ],
    );
  }

  Future<void> _openApi(Json? connection) async {
    await showZDialog(context, (context) => _ApiDialog(store: widget.store, connection: connection));
    _load();
  }

  Future<void> _login(String kind) async {
    await showZDialog(context, (context) => _AiLoginDialog(store: widget.store, kind: kind));
    _load();
  }

  Future<void> _openFallback() async {
    await showZDialog(context, (context) => _FallbackDialog(store: widget.store, ai: ai));
    _load();
  }
}

class _ApiDialog extends StatefulWidget {
  const _ApiDialog({required this.store, this.connection});
  final Store store;
  final Json? connection;
  @override
  State<_ApiDialog> createState() => _ApiDialogState();
}

class _ApiDialogState extends State<_ApiDialog> {
  late final name = TextEditingController(text: '${widget.connection?['name'] ?? ''}');
  late final base = TextEditingController(text: '${widget.connection?['baseUrl'] ?? ''}');
  final key = TextEditingController();
  late String protocol = '${widget.connection?['kind'] ?? 'openai'}';
  String result = '';
  bool busy = false;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final editing = widget.connection != null;
    return ZDialog(
      title: 'Connect an API',
      children: [
        ZField(controller: name, label: 'Name', maxLength: 60),
        const SizedBox(height: 12),
        ZCard(
          children: [
            _Row(
              'Protocol',
              Picker(plain: true, label: 'Protocol', options: const [('openai', 'OpenAI compatible'), ('anthropic', 'Anthropic API')], value: protocol, onChanged: (v) => setState(() => protocol = v)),
            ),
          ],
        ),
        const SizedBox(height: 12),
        ZField(controller: base, label: 'API base URL', hint: 'https://api.example.com/v1', keyboard: TextInputType.url),
        const SizedBox(height: 12),
        ZField(controller: key, label: 'API key', obscure: true, maxLength: 8192),
        Note(editing ? 'Leave the key blank to keep it. Re-enter it when changing the endpoint or protocol.' : 'Your key stays encrypted on the server.'),
        ZButton(
          'Connect and fetch models',
          primary: true,
          busy: busy,
          onTap: () async {
            if (name.text.trim().isEmpty || base.text.trim().isEmpty || (!editing && key.text.isEmpty)) return;
            setState(() {
              busy = true;
              result = 'Checking the key and fetching models…';
            });
            try {
              await widget.store.call('POST', '/api/ai', {'id': widget.connection?['id'], 'name': name.text, 'kind': protocol, 'baseUrl': base.text, 'key': key.text});
              key.clear();
              if (context.mounted) Navigator.pop(context);
              return;
            } catch (e) {
              result = errorText(e);
            }
            if (mounted) setState(() => busy = false);
          },
        ),
        Note(result),
      ],
    );
  }
}

/// Accounts connected by signing in, through their own command line program on the server.
const aiAccounts = {'claude': 'Claude', 'codex': 'Codex', 'antigravity': 'Google Antigravity'};

class _AiLoginDialog extends StatefulWidget {
  const _AiLoginDialog({required this.store, required this.kind});
  final Store store;
  final String kind;
  @override
  State<_AiLoginDialog> createState() => _AiLoginDialogState();
}

class _AiLoginDialogState extends State<_AiLoginDialog> {
  String status = 'Starting secure sign-in…';
  String? url, code;
  bool done = false, busy = false;
  final authCode = TextEditingController();
  final token = TextEditingController();
  bool tokenBusy = false;
  Timer? timer;

  @override
  void initState() {
    super.initState();
    _start();
  }

  @override
  void dispose() {
    timer?.cancel();
    authCode.dispose();
    token.dispose();
    super.dispose();
  }

  Future<void> _start() async {
    try {
      await widget.store.call('POST', '/api/ai/${widget.kind}/login', {});
      await _poll();
      timer = Timer.periodic(const Duration(seconds: 2), (_) => _poll());
    } catch (e) {
      if (mounted) setState(() => status = errorText(e));
    }
  }

  Future<void> _poll() async {
    try {
      final st = asJson(await widget.store.call('GET', '/api/ai/${widget.kind}/login'));
      status = st['status'] == 'connected'
          ? 'Connected. Your models are ready.'
          : st['status'] == 'error'
          ? '${st['message'] ?? ''}'
          : '${st['message'] ?? "Finish sign-in in the provider's browser page."}';
      url = st['url'] as String?;
      code = st['code'] as String?;
      done = st['status'] == 'connected' || st['status'] == 'error';
      if (done) timer?.cancel();
    } catch (e) {
      status = errorText(e);
      timer?.cancel();
    }
    if (mounted) setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return ZDialog(
      title: 'Connect ${aiAccounts[widget.kind]}',
      children: [
        Note(status),
        if (url != null)
          Align(
            alignment: Alignment.centerLeft,
            child: ZButton('Open sign-in', onTap: () => launchUrl(Uri.parse(url!), mode: LaunchMode.externalApplication)),
          ),
        if (code != null && code!.isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(top: 12),
            child: Row(
              children: [
                Expanded(
                  child: SelectableText(
                    code!,
                    style: TextStyle(fontFamily: 'monospace', fontSize: 15, color: Z.text),
                  ),
                ),
                CardIconButton(
                  icon: ZIcons.file,
                  label: 'Copy code',
                  onTap: () => Clipboard.setData(ClipboardData(text: code!)),
                ),
              ],
            ),
          ),
        if (widget.kind != 'codex' && url != null && !done) ...[
          const SizedBox(height: 14),
          if (widget.kind == 'antigravity') ...[
            const Note(
              "ZevBot runs Google's own Antigravity program with your subscription. Use it for yourself only: Google does not allow sharing one subscription, and may pause Antigravity access for use outside its terms.",
            ),
            const SizedBox(height: 10),
          ],
          ZField(controller: authCode, label: 'Authorization code from ${widget.kind == 'antigravity' ? 'Google' : 'Claude'}', obscure: true, maxLength: 8192),
          const SizedBox(height: 12),
          ZButton(
            'Complete connection',
            primary: true,
            busy: busy,
            onTap: () async {
              if (authCode.text.trim().isEmpty) return;
              setState(() => busy = true);
              try {
                await widget.store.call('POST', '/api/ai/${widget.kind}/code', {'code': authCode.text.trim()});
                authCode.clear();
                status = 'Verifying the account…';
              } catch (e) {
                status = errorText(e);
              }
              if (mounted) setState(() => busy = false);
            },
          ),
        ],
        if (widget.kind == 'claude' && !done) ...[
          const SizedBox(height: 22),
          const Note('Or use a token: on any computer with Claude Code, run claude setup-token, sign in, and paste the token it prints.'),
          const SizedBox(height: 10),
          ZField(controller: token, label: 'Claude token', obscure: true, maxLength: 8192),
          const SizedBox(height: 12),
          ZButton(
            'Save token',
            busy: tokenBusy,
            onTap: () async {
              if (token.text.trim().isEmpty) return;
              setState(() => tokenBusy = true);
              try {
                await widget.store.call('POST', '/api/ai/claude/token', {'token': token.text.trim()});
                token.clear();
                timer?.cancel();
                done = true;
                status = 'Connected. Your models are ready.';
              } catch (e) {
                status = errorText(e);
              }
              if (mounted) setState(() => tokenBusy = false);
            },
          ),
        ],
      ],
    );
  }
}

class _FallbackDialog extends StatefulWidget {
  const _FallbackDialog({required this.store, required this.ai});
  final Store store;
  final Json ai;
  @override
  State<_FallbackDialog> createState() => _FallbackDialogState();
}

class _FallbackDialogState extends State<_FallbackDialog> {
  late final fallback = asJson(widget.ai['fallback']);
  late bool enabled = fallback['enabled'] == true;
  late final List<String> order = ((fallback['models'] as List?) ?? []).map((x) => '$x').toList();
  String result = '';
  bool busy = false;

  List<Json> get models => asList(widget.ai['models']);
  String name(String id) => '${models.where((m) => m['id'] == id).map((m) => m['label']).firstOrNull ?? id}';

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final options = models.where((m) => !order.contains(m['id'])).toList();
    return ZDialog(
      title: 'Fallback order',
      children: [
        const Note(
          'When the selected AI reaches its limit, continue with these models in order. Your conversation and completed actions stay with the bot. New requests return to the selected AI after its limit resets.',
        ),
        ZCard(
          children: [_Row('Enable automatic fallback', ZSwitch(value: enabled, onChanged: (v) => setState(() => enabled = v)))],
        ),
        const SizedBox(height: 12),
        options.isEmpty
            ? const Note('Connect another model to add it here.')
            : Align(
                alignment: Alignment.centerLeft,
                child: Picker(
                  label: 'Add model',
                  options: [('', 'Add a fallback model'), for (final m in options) ('${m['id']}', '${m['label'] ?? m['id']}')],
                  value: '',
                  onChanged: (v) {
                    if (v.isNotEmpty && !order.contains(v)) setState(() => order.add(v));
                  },
                ),
              ),
        ReorderableListView(
          shrinkWrap: true,
          physics: const NeverScrollableScrollPhysics(),
          buildDefaultDragHandles: false,
          proxyDecorator: (child, _, a) => ScaleTransition(scale: Tween(begin: 1.0, end: 1.03).animate(a), child: child),
          onReorderItem: (from, to) => setState(() => order.insert(to, order.removeAt(from))),
          children: [
            for (var i = 0; i < order.length; i++)
              Container(
                key: ValueKey(order[i]),
                margin: const EdgeInsets.symmetric(vertical: 4),
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 8),
                decoration: BoxDecoration(
                  color: Z.card,
                  borderRadius: BorderRadius.circular(Z.rMd),
                  border: Border.all(color: Z.line),
                ),
                child: Row(
                  children: [
                    ReorderableDragStartListener(
                      index: i,
                      child: Padding(
                        padding: EdgeInsets.all(6),
                        child: ZIcon(ZIcons.grip, size: 18, color: Z.textDim, stroke: 3),
                      ),
                    ),
                    const SizedBox(width: 6),
                    Expanded(child: Text(name(order[i]), style: Z.t(13))),
                    _arrow('↑', i == 0 ? null : () => setState(() => order.insert(i - 1, order.removeAt(i)))),
                    _arrow('↓', i == order.length - 1 ? null : () => setState(() => order.insert(i + 1, order.removeAt(i)))),
                    _arrow('×', () => setState(() => order.removeAt(i))),
                  ],
                ),
              ),
          ],
        ),
        const Note('Drag the handles to reorder. Arrow buttons and keyboard arrows work too.'),
        ZButton(
          'Save fallback',
          primary: true,
          busy: busy,
          onTap: () async {
            setState(() => busy = true);
            try {
              await widget.store.call('PUT', '/api/ai/fallback', {'enabled': enabled, 'models': order});
              if (context.mounted) Navigator.pop(context);
              return;
            } catch (e) {
              result = errorText(e);
            }
            if (mounted) setState(() => busy = false);
          },
        ),
        Note(result),
      ],
    );
  }

  Widget _arrow(String t, VoidCallback? onTap) => Pressable(
    onTap: onTap,
    child: Opacity(
      opacity: onTap == null ? .35 : 1,
      child: SizedBox(
        width: 32,
        height: 32,
        child: Center(
          child: Text(t, style: Z.t(16, color: Z.textDim)),
        ),
      ),
    ),
  );
}

// --- Permissions -------------------------------------------------------------------------

class _Permissions extends StatefulWidget {
  const _Permissions({required this.store});
  final Store store;
  @override
  State<_Permissions> createState() => _PermissionsState();
}

class _PermissionsState extends State<_Permissions> {
  Json? p;
  String result = '';

  static const rows = [
    ('fileSharing', 'Share a bot file in Library'),
    ('fileReplace', 'Replace a workspace file'),
    ('fileDelete', 'Delete a workspace file'),
    ('commands', 'Run isolated commands'),
    ('apps', 'Connected app actions'),
    ('database', 'Database queries'),
    ('browser', 'Browser actions and recording'),
    ('savedLogins', 'Use saved logins'),
    ('server', 'Server changes (root)'),
  ];

  @override
  void initState() {
    super.initState();
    widget.store
        .call('GET', '/api/preferences/permissions')
        .then((v) {
          if (mounted) setState(() => p = asJson(v));
        })
        .catchError((Object e) {
          if (mounted) setState(() => result = errorText(e));
        });
  }

  Future<void> _save(String key, String value) async {
    try {
      p = asJson(await widget.store.call('PUT', '/api/preferences/permissions', {key: value}));
      result = 'Permission saved.';
    } catch (e) {
      result = errorText(e);
    }
    if (mounted) setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final policies = p;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const GroupLabel('Before a bot acts'),
        if (policies != null)
          ZCard(
            children: [
              for (final (key, label) in rows) _Row(label, Picker(plain: true, label: label, options: permissionChoices, value: '${policies[key] ?? 'ask'}', onChanged: (v) => _save(key, v))),
            ],
          ),
        if (policies != null)
          Note(
            policies['enforced'] == true
                ? 'Enforced isolation is active. Commands cannot edit project files, read Vault or browser credentials, or connect to the host network. Project edits, database queries, connected-app calls and browser actions use their own approval rules. Always allow applies to the entire selected category.'
                : 'Enforced isolation is disabled on this server. These additional rules require the broker runtime; CLI tools remain outside them.',
          ),
        if (policies != null) const Note("Always allow for server changes covers everyday work. Wiping a disk, databases, passwords, restarts of the whole server and other websites' folders still show a card each time."),
        Note(result),
      ],
    );
  }
}

// --- Vault -------------------------------------------------------------------------------

class _Vault extends StatefulWidget {
  const _Vault({required this.store});
  final Store store;
  @override
  State<_Vault> createState() => _VaultState();
}

class _VaultState extends State<_Vault> {
  List<Json>? items;
  String result = '';
  bool open = false, busy = false;
  final title = TextEditingController(), origin = TextEditingController(), user = TextEditingController(), pass = TextEditingController();

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    for (final c in [title, origin, user, pass]) {
      c.dispose();
    }
    super.dispose();
  }

  Future<void> _load() async {
    try {
      items = asList(await widget.store.call('GET', '/api/vault'));
    } catch (e) {
      result = errorText(e);
    }
    if (mounted) setState(() {});
  }

  Future<void> _delete(Json item) async {
    final ok = await showZDialog<bool>(
      context,
      (context) => ZDialog(
        maxWidth: 420,
        closable: false,
        children: [
          Text('Delete this saved login? Existing browser sessions will stay signed in until you sign out.', style: Z.t(16, height: 1.5)),
          const SizedBox(height: 20),
          Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: [
              ZButton('Cancel', onTap: () => Navigator.pop(context, false)),
              const SizedBox(width: 8),
              ZButton('Delete', danger: true, onTap: () => Navigator.pop(context, true)),
            ],
          ),
        ],
      ),
    );
    if (ok != true) return;
    try {
      await widget.store.call('DELETE', '/api/vault/${Uri.encodeComponent('${item['id']}')}');
      await _load();
    } catch (e) {
      if (mounted) setState(() => result = errorText(e));
    }
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const Note('Passwords are encrypted at rest and filled by the trusted browser broker. Models receive saved-login metadata and completion results, never password values.'),
        if (items != null && items!.isEmpty) const Note('No saved logins yet.'),
        for (final item in items ?? const <Json>[])
          Container(
            margin: const EdgeInsets.only(bottom: 10),
            padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 16),
            decoration: BoxDecoration(
              color: Z.card,
              borderRadius: BorderRadius.circular(Z.rLg),
              border: Border.all(color: Z.line),
            ),
            child: Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text('${item['title']}', style: Z.t(16, weight: FontWeight.w600)),
                      Text(
                        '${item['origin']}',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: Z.t(14.5, color: Z.textDim),
                      ),
                    ],
                  ),
                ),
                ZButton('Delete', onTap: () => _delete(item)),
              ],
            ),
          ),
        const SizedBox(height: 8),
        Pressable(
          scale: .98,
          onTap: () => setState(() => open = !open),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 10),
            child: Row(
              children: [
                AnimatedRotation(
                  turns: open ? 0 : -.25,
                  duration: const Duration(milliseconds: 150),
                  curve: Z.spring,
                  child: ZIcon(ZIcons.chevronDown, size: 16, color: open ? Z.text : Z.textDim),
                ),
                const SizedBox(width: 6),
                Text('New saved login', style: Z.t(16, color: open ? Z.text : Z.textDim)),
              ],
            ),
          ),
        ),
        AnimatedSize(
          duration: const Duration(milliseconds: 150),
          curve: Z.ease,
          child: !open
              ? const SizedBox(width: double.infinity)
              : AutofillGroup(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      ZField(controller: title, label: 'Title', hint: 'Website name', maxLength: 100),
                      const SizedBox(height: 12),
                      ZField(controller: origin, label: 'Website', hint: 'https://example.com', keyboard: TextInputType.url),
                      const SizedBox(height: 12),
                      ZField(controller: user, label: 'Email or username', maxLength: 1024),
                      const SizedBox(height: 12),
                      ZField(controller: pass, label: 'Password', obscure: true, maxLength: 4096),
                      const SizedBox(height: 14),
                      Align(
                        alignment: Alignment.centerLeft,
                        child: ZButton(
                          'Save login',
                          primary: true,
                          busy: busy,
                          onTap: () async {
                            if ([title, origin, user, pass].any((c) => c.text.isEmpty)) return;
                            setState(() => busy = true);
                            try {
                              await widget.store.call('POST', '/api/vault', {'title': title.text, 'origin': origin.text, 'username': user.text, 'password': pass.text});
                              for (final c in [title, origin, user]) {
                                c.clear();
                              }
                              await _load();
                              result = 'Login saved.';
                            } catch (e) {
                              result = errorText(e);
                            } finally {
                              pass.clear();
                            }
                            if (mounted) setState(() => busy = false);
                          },
                        ),
                      ),
                    ],
                  ),
                ),
        ),
        Note(result),
      ],
    );
  }
}


class _Integrations extends StatefulWidget {
  const _Integrations({required this.store});
  final Store store;
  @override
  State<_Integrations> createState() => _IntegrationsState();
}

class _IntegrationsState extends State<_Integrations> {
  Map<String, dynamic>? _data;
  bool _loading = true;
  String _status = '';

  final _gId = TextEditingController();
  final _gSec = TextEditingController();
  final _mId = TextEditingController();
  final _mSec = TextEditingController();
  final _mAd = TextEditingController();
  final _gAdsDev = TextEditingController();
  final _gAdsCid = TextEditingController();
  final _el = TextEditingController();
  final _gem = TextEditingController();
  final _gh = TextEditingController();
  final _cx = TextEditingController();
  final _liId = TextEditingController();
  final _liSec = TextEditingController();
  final _liOrg = TextEditingController();
  final _ttKey = TextEditingController();
  final _ttSec = TextEditingController();

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    for (final c in [_gId, _gSec, _mId, _mSec, _mAd, _gAdsDev, _gAdsCid, _el, _gem, _gh, _cx, _liId, _liSec, _liOrg, _ttKey, _ttSec]) {
      c.dispose();
    }
    super.dispose();
  }

  Future<void> _load() async {
    setState(() { _loading = true; _status = ''; });
    try {
      final d = asJson(await widget.store.call('GET', '/api/settings/integrations'));
      _gId.text = '${d['google']?['clientId'] ?? ''}';
      _mId.text = '${d['meta']?['appId'] ?? ''}';
      _mAd.text = '${d['meta']?['adAccountId'] ?? ''}';
      _gAdsCid.text = '${d['googleAds']?['customerId'] ?? ''}';
      _liId.text = '${d['linkedin']?['clientId'] ?? ''}';
      _liOrg.text = '${d['linkedin']?['orgId'] ?? ''}';
      _ttKey.text = '${d['tiktok']?['clientKey'] ?? ''}';
      if (mounted) setState(() { _data = d; _loading = false; });
    } catch (e) {
      if (mounted) setState(() { _status = errorText(e); _loading = false; });
    }
  }

  bool _testingVoice = false;
  String _voiceNote = '';

  /// Asks the server to open a Gemini session: does voice typing work, with which model, how fast.
  Future<void> _testVoice() async {
    setState(() {
      _testingVoice = true;
      _voiceNote = '';
    });
    String note;
    try {
      note = '${asJson(await widget.store.call('GET', '/api/voice-live/check'))['message'] ?? ''}';
    } catch (e) {
      note = errorText(e);
    }
    if (!mounted) return;
    setState(() {
      _testingVoice = false;
      _voiceNote = note;
    });
  }

  Future<void> _geminiMedia(bool on) async {
    void show(bool v) => setState(() => _data = {..._data!, 'gemini': {...?(_data!['gemini'] as Map?), 'media': v}});
    show(on);
    try {
      await widget.store.call('PUT', '/api/preferences/media', {'geminiMedia': on});
    } catch (e) {
      if (!mounted) return;
      show(!on);
      setState(() => _status = errorText(e));
    }
  }

  Future<void> _save(Map<String, String> payload) async {
    final clean = <String, String>{};
    payload.forEach((k, v) { if (v.trim().isNotEmpty) clean[k] = v.trim(); });
    if (clean.isEmpty) { setState(() => _status = 'Enter a value to save.'); return; }
    setState(() => _status = 'Saving…');
    try {
      await widget.store.call('PUT', '/api/settings/integrations', clean);
      for (final c in [_gSec, _mSec, _gAdsDev, _el, _gem, _gh, _cx, _liSec, _ttSec]) { c.clear(); }
      await _load();
      if (mounted) setState(() => _status = 'Saved securely.');
    } catch (e) {
      if (mounted) setState(() => _status = errorText(e));
    }
  }

  Future<void> _connect(String path) async {
    setState(() => _status = 'Opening sign-in…');
    try {
      final r = asJson(await widget.store.call('POST', path, {}));
      final url = Uri.tryParse('${r['url'] ?? ''}');
      if (url != null) await launchUrl(url, mode: LaunchMode.externalApplication);
      if (mounted) setState(() => _status = 'Finish sign-in in the browser, then return here.');
    } catch (e) {
      if (mounted) setState(() => _status = errorText(e));
    }
  }

  Future<void> _disconnect(String path) async {
    setState(() => _status = 'Disconnecting…');
    try {
      await widget.store.call('DELETE', path);
      await _load();
      if (mounted) setState(() => _status = 'Disconnected.');
    } catch (e) {
      if (mounted) setState(() => _status = errorText(e));
    }
  }

  void _showHelp(String title, List<String> steps, List<(String, String)> links) {
    showModalBottomSheet(
      context: context,
      backgroundColor: Z.surface,
      isScrollControlled: true,
      shape: const RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(20))),
      builder: (ctx) => SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(18, 14, 18, 22),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Center(child: Container(width: 36, height: 4, decoration: BoxDecoration(color: Z.lineStrong, borderRadius: BorderRadius.circular(99)))),
              const SizedBox(height: 14),
              Text(title, style: Z.t(16, weight: FontWeight.w700)),
              const SizedBox(height: 10),
              for (var i = 0; i < steps.length; i++)
                Padding(
                  padding: const EdgeInsets.only(bottom: 6),
                  child: Text('${i + 1}. ${steps[i]}', style: Z.t(13.5, color: Z.textDim, height: 1.4)),
                ),
              const SizedBox(height: 10),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  for (final l in links)
                    GestureDetector(
                      onTap: () => launchUrl(Uri.parse(l.$2), mode: LaunchMode.externalApplication),
                      child: Container(
                        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
                        decoration: BoxDecoration(color: Z.accentSoft, borderRadius: BorderRadius.circular(10)),
                        child: Text('${l.$1} ↗', style: Z.t(12.5, color: Z.accent, weight: FontWeight.w600)),
                      ),
                    ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _copyRow(String label, String uri) => Padding(
    padding: const EdgeInsets.only(bottom: 6),
    child: Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
      decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(10), border: Border.all(color: Z.line)),
      child: Row(
        children: [
          Text(label, style: Z.t(11.5, color: Z.textDim, weight: FontWeight.w600)),
          const SizedBox(width: 8),
          Expanded(child: Text(uri, style: Z.t(11.5), overflow: TextOverflow.ellipsis)),
          const SizedBox(width: 6),
          GestureDetector(
            onTap: () {
              Clipboard.setData(ClipboardData(text: uri));
              setState(() => _status = 'Copied $label');
            },
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
              decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(8), border: Border.all(color: Z.line)),
              child: Text('Copy', style: Z.t(11.5, weight: FontWeight.w600)),
            ),
          ),
        ],
      ),
    ),
  );

  Widget _card({
    required String title,
    required bool configured,
    required String source,
    required VoidCallback onHelp,
    required List<Widget> children,
    required VoidCallback onSave,
  }) => Container(
    margin: const EdgeInsets.only(bottom: 14),
    padding: const EdgeInsets.all(14),
    decoration: BoxDecoration(color: Z.card, borderRadius: BorderRadius.circular(14), border: Border.all(color: Z.line)),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Expanded(child: Text(title, style: Z.t(15, weight: FontWeight.w700))),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
              decoration: BoxDecoration(color: configured ? Z.accentSoft : Z.cardHi, borderRadius: BorderRadius.circular(99)),
              child: Text(
                configured ? (source == 'env' ? 'Configured · Env' : 'Configured') : 'Not set',
                style: Z.t(11, color: configured ? Z.accent : Z.textDim, weight: FontWeight.w600),
              ),
            ),
            const SizedBox(width: 8),
            GestureDetector(
              onTap: onHelp,
              child: Container(
                width: 26,
                height: 26,
                decoration: BoxDecoration(color: Z.cardHi, shape: BoxShape.circle, border: Border.all(color: Z.lineStrong)),
                alignment: Alignment.center,
                child: Text('?', style: Z.t(13, weight: FontWeight.w700)),
              ),
            ),
          ],
        ),
        const SizedBox(height: 10),
        ...children,
        const SizedBox(height: 10),
        Align(
          alignment: Alignment.centerLeft,
          child: GestureDetector(
            onTap: onSave,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 9),
              decoration: BoxDecoration(color: Z.accent, borderRadius: BorderRadius.circular(10)),
              child: Text('Save', style: Z.t(13, color: Z.ink, weight: FontWeight.w600)),
            ),
          ),
        ),
      ],
    ),
  );

  Widget _input(TextEditingController c, String label, {bool secret = false, String? hint}) => Padding(
    padding: const EdgeInsets.only(bottom: 8),
    child: SecretField(
      controller: c,
      secret: secret,
      style: Z.t(13.5),
      decoration: InputDecoration(
        labelText: label,
        hintText: hint,
        labelStyle: Z.t(12.5, color: Z.textDim),
        hintStyle: Z.t(12.5, color: Z.textFaint),
        filled: true,
        fillColor: Z.cardHi,
        contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        border: OutlineInputBorder(borderRadius: BorderRadius.circular(10), borderSide: BorderSide(color: Z.line)),
        enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(10), borderSide: BorderSide(color: Z.line)),
        focusedBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(10), borderSide: BorderSide(color: Z.accent)),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    if (_loading) return Padding(padding: const EdgeInsets.only(top: 40), child: Center(child: CircularProgressIndicator(color: Z.accent)));
    final d = _data ?? {};
    final r = (d['redirectUris'] as Map?) ?? {};
    final g = (d['google'] as Map?) ?? {};
    final m = (d['meta'] as Map?) ?? {};
    final ga = (d['googleAds'] as Map?) ?? {};
    final el = (d['elevenlabs'] as Map?) ?? {};
    final gm = (d['gemini'] as Map?) ?? {};
    final gh = (d['github'] as Map?) ?? {};
    final cx = (d['composio'] as Map?) ?? {};
    final li = (d['linkedin'] as Map?) ?? {};
    final tt = (d['tiktok'] as Map?) ?? {};

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (_status.isNotEmpty) Padding(padding: const EdgeInsets.only(bottom: 10), child: Text(_status, style: Z.t(13, color: Z.accent, weight: FontWeight.w600))),
        _card(
          title: 'Google OAuth (Gmail, YouTube, Websites)',
          configured: g['configured'] == true,
          source: '${g['source'] ?? 'none'}',
          onHelp: () => _showHelp(
            'Google OAuth Setup',
            [
              'Open Google Cloud Console and select or create a project.',
              'Enable Gmail API, YouTube Data API v3, Search Console API, and Analytics Data API.',
              'Add your Gmail as a Test User in OAuth Consent Screen.',
              'Create OAuth Client ID (Web application) and paste all the Redirect URIs shown here.',
              'Paste Client ID and Client Secret below and tap Save.',
            ],
            const [
              ('Cloud Credentials', 'https://console.cloud.google.com/apis/credentials'),
              ('APIs Library', 'https://console.cloud.google.com/apis/library'),
            ],
          ),
          children: [
            _copyRow('Gmail', '${r['gmail'] ?? ''}'),
            _copyRow('YouTube', '${r['youtube'] ?? ''}'),
            _copyRow('Websites', '${r['googleSites'] ?? ''}'),
            _copyRow('Colab', '${r['colab'] ?? ''}'),
            _input(_gId, 'Google Client ID', hint: '123456.apps.googleusercontent.com'),
            _input(_gSec, 'Google Client Secret', secret: true, hint: g['clientSecretConfigured'] == true ? 'Saved (${g['clientSecretHint']})' : 'GOCSPX-...'),
          ],
          onSave: () => _save({'googleClientId': _gId.text, 'googleClientSecret': _gSec.text}),
        ),
        _card(
          title: 'Meta (Facebook, Instagram & Ads)',
          configured: m['configured'] == true,
          source: '${m['source'] ?? 'none'}',
          onHelp: () => _showHelp(
            'Meta App Setup',
            [
              'Open Meta for Developers -> Create App (Business type).',
              'Add Facebook Login, Instagram Graph API, and Marketing API.',
              'Paste the Meta Redirect URI into Valid OAuth Redirect URIs.',
              'Copy App ID and App Secret from App Settings -> Basic.',
            ],
            const [('Meta Developers', 'https://developers.facebook.com/apps/')],
          ),
          children: [
            _copyRow('Meta URI', '${r['meta'] ?? ''}'),
            _input(_mId, 'Meta App ID'),
            _input(_mSec, 'Meta App Secret', secret: true, hint: m['appSecretConfigured'] == true ? 'Saved (${m['appSecretHint']})' : 'Paste secret'),
            _input(_mAd, 'Ad Account ID (optional)', hint: 'act_123456789'),
          ],
          onSave: () => _save({'metaAppId': _mId.text, 'metaAppSecret': _mSec.text, 'metaAdAccountId': _mAd.text}),
        ),
        _card(
          title: 'LinkedIn',
          configured: li['configured'] == true,
          source: '${li['source'] ?? 'none'}',
          onHelp: () => _showHelp(
            'LinkedIn App Setup',
            [
              'Open LinkedIn Developers -> Create app.',
              'Add Sign In with LinkedIn using OpenID Connect and Share on LinkedIn.',
              'Paste the LinkedIn Redirect URI under Auth.',
              'Copy Client ID and Client Secret. Optional: add a Company Page Organization ID.',
            ],
            const [('LinkedIn Developers', 'https://www.linkedin.com/developers/apps')],
          ),
          children: [
            _copyRow('LinkedIn', '${r['linkedin'] ?? ''}'),
            _input(_liId, 'LinkedIn Client ID'),
            _input(_liSec, 'LinkedIn Client Secret', secret: true, hint: li['clientSecretConfigured'] == true ? 'Saved (${li['clientSecretHint']})' : 'Paste secret'),
            _input(_liOrg, 'Organization ID (optional)', hint: 'Company Page numeric ID'),
            if (li['connected'] == true) Padding(padding: const EdgeInsets.only(bottom: 8), child: Text('Connected${li['account'] != null && '${li['account']}'.isNotEmpty ? ' as ${li['account']}' : ''}. Linked planner profiles post through the API.', style: Z.t(12.5, color: Z.textDim))),
            Wrap(spacing: 8, runSpacing: 8, children: [
              if (li['configured'] == true)
                GestureDetector(
                  onTap: () => _connect('/api/connections/linkedin/connect'),
                  child: Text(li['connected'] == true ? 'Reconnect LinkedIn' : 'Connect LinkedIn', style: Z.t(13, color: Z.accent, weight: FontWeight.w600)),
                ),
              if (li['connected'] == true)
                GestureDetector(
                  onTap: () => _disconnect('/api/connections/linkedin'),
                  child: Text('Disconnect', style: Z.t(13, color: Z.textDim, weight: FontWeight.w600)),
                ),
            ]),
          ],
          onSave: () => _save({'linkedinClientId': _liId.text, 'linkedinClientSecret': _liSec.text, 'linkedinOrgId': _liOrg.text}),
        ),
        _card(
          title: 'TikTok',
          configured: tt['configured'] == true,
          source: '${tt['source'] ?? 'none'}',
          onHelp: () => _showHelp(
            'TikTok App Setup',
            [
              'Open TikTok for Developers -> Manage apps.',
              'Add Login Kit and Content Posting API, and turn on Direct Post.',
              'Paste the TikTok Redirect URI. Request user.info.basic, user.info.profile, user.info.stats, video.upload, video.publish and video.list.',
              'Copy Client Key and Client Secret, then Connect TikTok.',
            ],
            const [('TikTok for Developers', 'https://developers.tiktok.com/apps')],
          ),
          children: [
            _copyRow('TikTok', '${r['tiktok'] ?? ''}'),
            _input(_ttKey, 'TikTok Client Key'),
            _input(_ttSec, 'TikTok Client Secret', secret: true, hint: tt['clientSecretConfigured'] == true ? 'Saved (${tt['clientSecretHint']})' : 'Paste secret'),
            if (tt['connected'] == true) Padding(padding: const EdgeInsets.only(bottom: 8), child: Text('Connected${tt['account'] != null && '${tt['account']}'.isNotEmpty ? ' as ${tt['account']}' : ''}. Linked planner profiles post through the API.', style: Z.t(12.5, color: Z.textDim))),
            Wrap(spacing: 8, runSpacing: 8, children: [
              if (tt['configured'] == true)
                GestureDetector(
                  onTap: () => _connect('/api/connections/tiktok/connect'),
                  child: Text(tt['connected'] == true ? 'Reconnect TikTok' : 'Connect TikTok', style: Z.t(13, color: Z.accent, weight: FontWeight.w600)),
                ),
              if (tt['connected'] == true)
                GestureDetector(
                  onTap: () => _disconnect('/api/connections/tiktok'),
                  child: Text('Disconnect', style: Z.t(13, color: Z.textDim, weight: FontWeight.w600)),
                ),
            ]),
          ],
          onSave: () => _save({'tiktokClientKey': _ttKey.text, 'tiktokClientSecret': _ttSec.text}),
        ),
        _card(
          title: 'Google Ads',
          configured: ga['configured'] == true,
          source: '${ga['source'] ?? 'none'}',
          onHelp: () => _showHelp(
            'Google Ads Setup',
            [
              'Open Google Ads Manager (MCC) -> Tools -> Setup -> API Center.',
              'Copy your Developer Token and 10-digit Customer ID.',
            ],
            const [('Google Ads API Center', 'https://ads.google.com/aw/apicenter')],
          ),
          children: [
            _input(_gAdsDev, 'Developer Token', secret: true, hint: ga['developerTokenConfigured'] == true ? 'Saved (${ga['developerTokenHint']})' : 'Paste token'),
            _input(_gAdsCid, 'Customer ID', hint: '123-456-7890'),
          ],
          onSave: () => _save({'googleAdsDeveloperToken': _gAdsDev.text, 'googleAdsCustomerId': _gAdsCid.text}),
        ),
        _card(
          title: 'ElevenLabs (Voiceover)',
          configured: el['configured'] == true,
          source: '${el['source'] ?? 'none'}',
          onHelp: () => _showHelp(
            'ElevenLabs API Key',
            ['Open ElevenLabs -> Profile -> API Keys -> Create API Key. Used for voiceovers and word timings.'],
            const [('ElevenLabs API Keys', 'https://elevenlabs.io/app/settings/api-keys')],
          ),
          children: [
            _input(_el, 'ElevenLabs API Key', secret: true, hint: el['configured'] == true ? 'Saved (${el['apiKeyHint']})' : 'sk_...'),
          ],
          onSave: () => _save({'elevenlabsApiKey': _el.text}),
        ),
        _card(
          title: 'Gemini API (Voice typing)',
          configured: gm['configured'] == true,
          source: '${gm['source'] ?? 'none'}',
          onHelp: () => _showHelp(
            'Gemini API Key',
            [
              'Open Google AI Studio -> Get API key -> Create API key.',
              'Paste it here and tap Save, then Test. Voice typing starts using it at once.',
              'Voice typing has a free tier. Google may use free-tier audio to improve its products; a paid key keeps it out.',
            ],
            const [('Google AI Studio', 'https://aistudio.google.com/app/apikey')],
          ),
          children: [
            _input(_gem, 'Gemini API Key', secret: true, hint: gm['configured'] == true ? 'Saved (${gm['apiKeyHint']})' : 'AIza...'),
            Padding(
              padding: const EdgeInsets.only(top: 4, bottom: 6),
              child: Row(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text('Also use it for AI images and videos', style: Z.t(14.5, weight: FontWeight.w500)),
                        const SizedBox(height: 3),
                        Text(
                          'Off: this key is only for voice typing, and no bot can make a paid image or video with it.',
                          style: Z.t(13, color: Z.textDim, height: 1.4),
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(width: 12),
                  ZSwitch(value: gm['media'] == true, onChanged: _geminiMedia),
                ],
              ),
            ),
            if (gm['configured'] == true)
              GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: _testingVoice ? null : _testVoice,
                child: Padding(
                  padding: const EdgeInsets.symmetric(vertical: 10),
                  child: Text(_testingVoice ? 'Asking Gemini…' : 'Test voice typing', style: Z.t(14, color: Z.accent, weight: FontWeight.w600)),
                ),
              ),
            if (_voiceNote.isNotEmpty) Text(_voiceNote, style: Z.t(13, color: Z.textDim, height: 1.4)),
          ],
          onSave: () => _save({'geminiApiKey': _gem.text}),
        ),
        _card(
          title: 'Composio (Slack, Notion, Google Sheets and more)',
          configured: cx['configured'] == true,
          source: '${cx['source'] ?? 'none'}',
          onHelp: () => _showHelp(
            'Composio API Key',
            [
              'Sign in to your own Composio account (there is a free plan) and open your project.',
              'Open Settings -> Project Settings -> API Keys and copy the project API key (it starts with ak_).',
              'Paste it here and save, then connect your apps in Connect apps.',
            ],
            const [('Composio', 'https://dashboard.composio.dev')],
          ),
          children: [
            _input(_cx, 'Composio API Key', secret: true, hint: cx['configured'] == true ? 'Saved (${cx['apiKeyHint']})' : 'ak_...'),
          ],
          onSave: () => _save({'composioApiKey': _cx.text}),
        ),
        _card(
          title: 'GitHub Token',
          configured: gh['configured'] == true,
          source: '${gh['source'] ?? 'none'}',
          onHelp: () => _showHelp(
            'GitHub Personal Access Token',
            ['Open GitHub -> Settings -> Developer settings -> Personal access tokens.'],
            const [('GitHub Tokens', 'https://github.com/settings/tokens')],
          ),
          children: [
            _input(_gh, 'GitHub Token', secret: true, hint: gh['configured'] == true ? 'Active (${gh['tokenHint']})' : 'ghp_...'),
          ],
          onSave: () => _save({'githubToken': _gh.text}),
        ),
      ],
    );
  }
}

/// The owner's own websites, each with its Content API. A saved token is never shown again.
class _Websites extends StatefulWidget {
  const _Websites({required this.store});
  final Store store;
  @override
  State<_Websites> createState() => _WebsitesState();
}

class _WebsitesState extends State<_Websites> {
  List<Map<String, dynamic>>? _sites;
  String _status = '';

  @override
  void initState() {
    super.initState();
    _run(() => widget.store.call('GET', '/api/content-sites'), '');
  }

  Future<bool> _run(Future<dynamic> Function() call, String done) async {
    try {
      final sites = asList(asJson(await call())['sites']);
      if (mounted) setState(() { _sites = sites; _status = done; });
      return true;
    } catch (e) {
      if (mounted) setState(() { _sites ??= const []; _status = errorText(e); });
      return false;
    }
  }

  Future<bool> _save(String? id, Map<String, dynamic> v) async {
    final key = id ?? '${v['name']}'.toLowerCase().replaceAll(RegExp('[^a-z0-9]+'), '-').replaceAll(RegExp(r'^-|-$'), '');
    if (key.isEmpty) {
      setState(() => _status = 'Give the website a name with letters or digits.');
      return false;
    }
    if (id == null && _sites!.any((s) => s['id'] == key)) {
      setState(() => _status = 'A website with this name is already connected.');
      return false;
    }
    return _run(() => widget.store.call('PUT', '/api/content-sites/${Uri.encodeComponent(key)}', v), 'Saved.');
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    if (_sites == null) return Padding(padding: const EdgeInsets.only(top: 40), child: Center(child: CircularProgressIndicator(color: Z.accent)));
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const Note('Connect as many websites as you like, each with its own Content API and token. Tokens stay on the server and are never given to a model.'),
        for (final s in _sites!)
          _SiteForm(
            key: ValueKey('${s['id']}'),
            site: s,
            onSave: (v) => _save('${s['id']}', v),
            onRemove: () => _run(() => widget.store.call('DELETE', '/api/content-sites/${Uri.encodeComponent('${s['id']}')}'), 'Removed.'),
          ),
        _SiteForm(key: ValueKey('new${_sites!.length}'), another: _sites!.isNotEmpty, onSave: (v) => _save(null, v)),
        if (_status.isNotEmpty) Note(_status),
      ],
    );
  }
}

class _SiteForm extends StatefulWidget {
  const _SiteForm({super.key, this.site, this.another = false, required this.onSave, this.onRemove});
  final Map<String, dynamic>? site;
  final bool another;
  final Future<bool> Function(Map<String, dynamic>) onSave;
  final Future<bool> Function()? onRemove;
  @override
  State<_SiteForm> createState() => _SiteFormState();
}

class _SiteFormState extends State<_SiteForm> {
  late final _c = {for (final k in ['name', 'domain', 'api', 'token', 'author']) k: TextEditingController(text: '${widget.site?[k] ?? ''}')};
  late bool _scheduling = widget.site?['scheduling'] == true;
  bool _busy = false;
  bool _sure = false;

  @override
  void dispose() {
    for (final c in _c.values) { c.dispose(); }
    super.dispose();
  }

  Future<void> _do(Future<bool> Function() call) async {
    setState(() => _busy = true);
    final ok = await call();
    if (!mounted) return;
    if (ok) _c['token']!.clear();
    setState(() => _busy = false);
  }

  Widget _field(String key, String label, String hint) => Padding(
    padding: const EdgeInsets.only(bottom: 8),
    child: SecretField(
      controller: _c[key],
      secret: key == 'token',
      style: Z.t(13.5),
      decoration: InputDecoration(
        labelText: label,
        hintText: hint,
        labelStyle: Z.t(12.5, color: Z.textDim),
        hintStyle: Z.t(12.5, color: Z.textFaint),
        filled: true,
        fillColor: Z.cardHi,
        contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        border: OutlineInputBorder(borderRadius: BorderRadius.circular(10), borderSide: BorderSide(color: Z.line)),
        enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(10), borderSide: BorderSide(color: Z.line)),
        focusedBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(10), borderSide: BorderSide(color: Z.accent)),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final saved = widget.site != null;
    return Container(
      margin: const EdgeInsets.only(bottom: 14),
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(color: Z.card, borderRadius: BorderRadius.circular(14), border: Border.all(color: Z.line)),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(saved ? '${widget.site!['name']}' : widget.another ? 'Add another website' : 'Add a website', style: Z.t(15, weight: FontWeight.w700)),
          const SizedBox(height: 10),
          _field('name', 'Name', 'My Shop'),
          _field('domain', 'Domain', 'example.com'),
          _field('api', 'Content API address', 'https://example.com/api/content/v1'),
          _field('token', 'API token', saved ? 'Leave blank to keep the saved token' : 'Paste the token'),
          _field('author', 'Author shown on articles', 'Example Team'),
          Row(
            children: [
              Expanded(child: Text('The website schedules posts itself', style: Z.t(13.5))),
              ZSwitch(value: _scheduling, onChanged: (v) => setState(() => _scheduling = v)),
            ],
          ),
          const SizedBox(height: 10),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              ZButton(
                saved ? 'Save' : 'Connect website',
                primary: true,
                busy: _busy,
                onTap: _busy ? null : () => _do(() => widget.onSave({for (final e in _c.entries) e.key: e.value.text.trim(), 'scheduling': _scheduling})),
              ),
              if (widget.onRemove != null)
                ZButton(_sure ? 'Tap again to disconnect' : 'Remove', onTap: _busy ? null : () => _sure ? _do(widget.onRemove!) : setState(() => _sure = true)),
            ],
          ),
        ],
      ),
    );
  }
}

class _SettingsModalNavItem extends StatefulWidget {
  const _SettingsModalNavItem({
    required this.icon,
    required this.label,
    required this.selected,
    required this.disabled,
    required this.onTap,
  });
  final String icon, label;
  final bool selected, disabled;
  final VoidCallback onTap;

  @override
  State<_SettingsModalNavItem> createState() => _SettingsModalNavItemState();
}

class _SettingsModalNavItemState extends State<_SettingsModalNavItem> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final sel = widget.selected;
    return MouseRegion(
      onEnter: (_) => setState(() => _hover = true),
      onExit: (_) => setState(() => _hover = false),
      cursor: widget.disabled ? SystemMouseCursors.basic : SystemMouseCursors.click,
      child: Opacity(
        opacity: widget.disabled ? .4 : 1,
        child: GestureDetector(
          onTap: widget.disabled ? null : () {
            Haptic.tap();
            widget.onTap();
          },
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 110),
            margin: const EdgeInsets.only(bottom: 2),
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
            decoration: BoxDecoration(
              color: sel
                  ? Z.accentSoft
                  : (_hover ? Z.bgHover.withValues(alpha: .55) : Colors.transparent),
              borderRadius: BorderRadius.circular(10),
            ),
            child: Row(
              children: [
                ZIcon(widget.icon, size: 15.5, color: sel ? Z.accent : Z.textDim),
                const SizedBox(width: 9),
                Expanded(
                  child: Text(
                    widget.label,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: Z.t(
                      13.5,
                      weight: sel ? FontWeight.w600 : FontWeight.w500,
                      color: sel ? Z.accent : Z.text,
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _Storage extends StatefulWidget {
  const _Storage({required this.store});
  final Store store;
  @override
  State<_Storage> createState() => _StorageState();
}

class _StorageState extends State<_Storage> {
  Map<String, dynamic>? _data;
  bool _loading = true;
  bool _busy = false;
  String _status = '';
  String _provider = 'local';
  bool _eviction = false;
  Timer? _poll;

  final _keyId = TextEditingController();
  final _secret = TextEditingController();
  final _bucket = TextEditingController();
  final _region = TextEditingController();
  final _endpoint = TextEditingController();
  final _prefix = TextEditingController();
  final _evictDays = TextEditingController(text: '14');
  final _cacheGb = TextEditingController(text: '10');

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _poll?.cancel();
    for (final c in [_keyId, _secret, _bucket, _region, _endpoint, _prefix, _evictDays, _cacheGb]) {
      c.dispose();
    }
    super.dispose();
  }

  String _fmtBytes(num n) {
    final v = n.toDouble();
    if (v >= 1073741824) return '${(v / 1073741824).toStringAsFixed(2)} GB';
    if (v >= 1048576) return '${(v / 1048576).toStringAsFixed(1)} MB';
    if (v >= 1024) return '${(v / 1024).toStringAsFixed(0)} KB';
    return '${n.toInt()} B';
  }

  Map<String, dynamic> _payload() => {
        'provider': _provider,
        'keyId': _keyId.text.trim(),
        'secretKey': _secret.text,
        'bucket': _bucket.text.trim(),
        'region': _region.text.trim(),
        'endpoint': _endpoint.text.trim(),
        'prefix': _prefix.text.trim(),
        'evictionEnabled': _eviction,
        'evictAfterDays': int.tryParse(_evictDays.text.trim()) ?? 14,
        'localCacheMaxGb': double.tryParse(_cacheGb.text.trim()) ?? 10.0,
      };

  Future<void> _load({bool silent = false}) async {
    if (!silent) setState(() { _loading = true; _status = ''; });
    try {
      final d = asJson(await widget.store.call('GET', '/api/settings/storage'));
      if (!silent || _data == null) {
        _provider = '${d['provider'] ?? 'local'}';
        _eviction = d['evictionEnabled'] == true;
        _keyId.text = '${d['keyId'] ?? ''}';
        _bucket.text = '${d['bucket'] ?? ''}';
        _region.text = '${d['region'] ?? ''}';
        _endpoint.text = '${d['endpoint'] ?? ''}';
        _prefix.text = '${d['prefix'] ?? ''}';
        _evictDays.text = '${d['evictAfterDays'] ?? 14}';
        _cacheGb.text = '${d['localCacheMaxGb'] ?? 10}';
      }
      _poll?.cancel();
      if (d['job']?['state'] == 'running') {
        _poll = Timer(const Duration(milliseconds: 1500), () { if (mounted) _load(silent: true); });
      }
      if (mounted) setState(() { _data = d; _loading = false; });
    } catch (e) {
      if (mounted) setState(() { _status = errorText(e); _loading = false; });
    }
  }

  Future<void> _test() async {
    setState(() { _busy = true; _status = 'Running write/read/delete probe…'; });
    try {
      final r = asJson(await widget.store.call('POST', '/api/settings/storage/test', _payload()));
      if (mounted) setState(() => _status = 'Connected (${r['latencyMs'] ?? 0} ms) — verified write, read & delete.');
    } catch (e) {
      if (mounted) setState(() => _status = errorText(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _save() async {
    setState(() { _busy = true; _status = _provider == 'local' ? 'Saving…' : 'Validating & testing connection…'; });
    try {
      final d = asJson(await widget.store.call('PUT', '/api/settings/storage', _payload()));
      _secret.clear();
      if (mounted) setState(() { _data = d; _status = 'Storage settings saved.'; });
    } catch (e) {
      if (mounted) setState(() => _status = errorText(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _action(String path, [Map<String, dynamic>? body]) async {
    setState(() { _busy = true; _status = 'Working…'; });
    try {
      final r = asJson(await widget.store.call('POST', path, body ?? {}));
      if (path.endsWith('/evict')) {
        _status = 'Evicted ${r['evictedCount'] ?? 0} file(s) (${_fmtBytes((r['evictedBytes'] as num?) ?? 0)}).';
      } else {
        _status = 'Started.';
      }
      await _load(silent: true);
    } catch (e) {
      if (mounted) setState(() => _status = errorText(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Widget _field(String label, TextEditingController ctrl, String hint, {bool obscure = false, TextInputType? keyboard}) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 10),
      child: TextField(
        controller: ctrl,
        obscureText: obscure,
        keyboardType: keyboard,
        decoration: InputDecoration(labelText: label, hintText: hint),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    if (_loading) return const Center(child: Padding(padding: EdgeInsets.all(24), child: CircularProgressIndicator()));
    final d = _data ?? {};
    final usage = (d['usage'] as Map?) ?? {};
    final job = (d['job'] as Map?) ?? {};
    final isRemote = _provider == 'backblaze' || _provider == 'wasabi';
    final savedRemote = d['provider'] != null && d['provider'] != 'local';
    final remoteOnly = (usage['remoteOnlyCount'] as num?)?.toInt() ?? 0;
    final jobRunning = job['state'] == 'running';

    return ListView(
      padding: const EdgeInsets.all(16),
      children: [
        ZCard(
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
          children: [
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [
                const Text('Provider'),
                Picker(
                  label: 'Provider',
                  value: _provider,
                  options: const [('local', 'Local server'), ('backblaze', 'Backblaze B2'), ('wasabi', 'Wasabi')],
                  onChanged: (v) => setState(() => _provider = v),
                ),
              ],
            ),
          ],
        ),
        if (isRemote) ...[
          const SizedBox(height: 14),
          _field('Access Key ID', _keyId, _provider == 'backblaze' ? '004a1b2c3d...' : 'AKIA...'),
          _field('Secret Key', _secret, d['secretConfigured'] == true ? 'Saved (${d['secretHint'] ?? '••••'})' : 'Enter secret key', obscure: true),
          _field('Bucket', _bucket, 'my-zevbot-bucket'),
          _field('Region', _region, _provider == 'backblaze' ? 'us-west-004' : 'us-east-1'),
          _field('Endpoint (optional)', _endpoint, 'Auto-derived from region'),
          _field('Prefix (optional)', _prefix, 'zevbot'),
          const SizedBox(height: 6),
          ZCard(
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
            children: [
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  const Text('Auto-evict local copies'),
                  Picker(
                    label: 'Auto-evict',
                    value: _eviction ? 'on' : 'off',
                    options: const [('off', 'Off (keep local)'), ('on', 'On (offload old files)')],
                    onChanged: (v) => setState(() => _eviction = v == 'on'),
                  ),
                ],
              ),
            ],
          ),
          if (_eviction) ...[
            const SizedBox(height: 10),
            _field('Evict after (days)', _evictDays, '14', keyboard: TextInputType.number),
            _field('Local cache max (GB)', _cacheGb, '10', keyboard: const TextInputType.numberWithOptions(decimal: true)),
          ],
        ],
        const SizedBox(height: 12),
        Wrap(
          spacing: 10,
          runSpacing: 10,
          children: [
            if (isRemote) OutlinedButton(onPressed: _busy ? null : _test, child: const Text('Test connection')),
            FilledButton(onPressed: _busy ? null : _save, child: const Text('Save')),
          ],
        ),
        if (_status.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 10), child: Text(_status)),
        const SizedBox(height: 16),
        ZCard(
          children: [
            ListTile(title: const Text('Synced in bucket'), trailing: Text('${usage['syncedCount'] ?? 0} · ${_fmtBytes((usage['remoteBytes'] as num?) ?? 0)}')),
            ListTile(title: const Text('Local cache'), trailing: Text('${usage['localCachedCount'] ?? 0} · ${_fmtBytes((usage['localCachedBytes'] as num?) ?? 0)}')),
            ListTile(title: const Text('Remote only'), trailing: Text('$remoteOnly · ${_fmtBytes((usage['remoteOnlyBytes'] as num?) ?? 0)}')),
          ],
        ),
        if (savedRemote) ...[
          const SizedBox(height: 12),
          Wrap(
            spacing: 10,
            runSpacing: 10,
            children: [
              OutlinedButton(onPressed: _busy || jobRunning ? null : () => _action('/api/settings/storage/migrate'), child: const Text('Migrate existing files')),
              if (remoteOnly > 0) OutlinedButton(onPressed: _busy || jobRunning ? null : () => _action('/api/settings/storage/recall'), child: const Text('Restore all to server')),
              if (d['evictionEnabled'] == true) OutlinedButton(onPressed: _busy || jobRunning ? null : () => _action('/api/settings/storage/evict', {'dryRun': false}), child: const Text('Run eviction now')),
              if (jobRunning) OutlinedButton(onPressed: () => _action('/api/settings/storage/cancel'), child: const Text('Cancel')),
            ],
          ),
        ],
      ],
    );
  }
}
