import 'package:material_ui/material_ui.dart';

import '../desktop/desktop_controller.dart';
import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'common.dart';
import 'details.dart';

/// Dedicated Computer Control settings screen:
/// - Connected macOS/Windows desktop nodes
/// - Master "Always Allow Full Computer Control" one-click toggle
/// - Granular per-capability Allow / Ask / Deny custom dropdowns
/// - Floating draggable screen avatar toggle (persists when main window is closed)
/// - macOS Accessibility & Screen Recording one-time grant helper
class ComputerControlPanel extends StatefulWidget {
  const ComputerControlPanel({super.key, required this.store});
  final Store store;

  @override
  State<ComputerControlPanel> createState() => _ComputerControlPanelState();
}

class _ComputerControlPanelState extends State<ComputerControlPanel> {
  static const _choices = [('allow', 'Always allow'), ('ask', 'Always ask'), ('deny', 'Always deny')];
  static const _caps = [
    ('files_read_write', 'Files (Read & Write)', 'Read, create, edit, and search files'),
    ('files_delete_move', 'Files (Delete / Move)', 'Delete, rename, or move files and folders'),
    ('external_apps', 'Open & Control External Apps', 'Launch, focus, list, or quit macOS/Windows apps'),
    ('mouse_keyboard', 'Mouse & Keyboard Automation', 'Click, scroll, type, and send hotkeys'),
    ('screen_capture', 'Screen Capture & Visual Reading', 'Take screenshots so bots can see your screen'),
    ('shell_commands', 'Terminal / Shell Commands', 'Run local shell or PowerShell commands'),
  ];

  bool _loading = true;
  bool _saving = false;
  List<Map<String, dynamic>> _nodes = const [];
  Map<String, dynamic>? _osPerms;

  Map<String, dynamic> _policy = {
    'always_allow_all': false,
    'files_read_write': 'ask',
    'files_delete_move': 'ask',
    'external_apps': 'ask',
    'mouse_keyboard': 'ask',
    'screen_capture': 'ask',
    'shell_commands': 'ask',
    'keep_floating_avatar_on_close': true,
  };

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    setState(() => _loading = true);
    try {
      final results = await Future.wait([
        widget.store.call('GET', '/api/desktop/policy').catchError((_) => null),
        widget.store.call('GET', '/api/desktop/nodes').catchError((_) => null),
        DesktopController.instance.checkLocalOsPermissions(),
      ]);
      if (!mounted) return;
      final pol = results[0];
      final nodesRes = results[1];
      final osPerms = results[2] as Map<String, dynamic>?;
      setState(() {
        if (pol is Map) _policy = Map<String, dynamic>.from(pol);
        if (nodesRes is Map && nodesRes['nodes'] is List) {
          _nodes = (nodesRes['nodes'] as List).map((e) => Map<String, dynamic>.from(e as Map)).toList();
        }
        _osPerms = osPerms;
        _loading = false;
      });
    } catch (_) {
      if (mounted) setState(() => _loading = false);
    }
  }

  Future<void> _updatePolicy(Map<String, dynamic> patch) async {
    final next = {..._policy, ...patch};
    setState(() {
      _policy = next;
      _saving = true;
    });
    if (patch.containsKey('keep_floating_avatar_on_close')) {
      DesktopController.instance.setKeepFloatingAvatarOnClose(next['keep_floating_avatar_on_close'] == true);
    }
    try {
      await widget.store.call('PUT', '/api/desktop/policy', next);
    } catch (_) {
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_loading) {
      return const Padding(
        padding: EdgeInsets.all(28),
        child: Center(child: CircularProgressIndicator(strokeWidth: 2)),
      );
    }
    final alwaysAll = _policy['always_allow_all'] == true;
    final keepAvatar = _policy['keep_floating_avatar_on_close'] != false;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const DSection('Connected Computers'),
        DCard(
          children: [
            if (_nodes.isEmpty)
              Padding(
                padding: const EdgeInsets.all(14),
                child: Row(
                  children: [
                    ZIcon(ZIcons.desktop, size: 20, color: Z.textDim),
                    const SizedBox(width: 10),
                    Expanded(
                      child: Text(
                        'No desktop app connected yet. Open ZevBot Desktop on macOS or Windows to pair automatically.',
                        style: Z.t(13.5, color: Z.textDim),
                      ),
                    ),
                    Pressable(
                      onTap: _load,
                      child: ZIcon(ZIcons.refresh, size: 18, color: Z.blue),
                    ),
                  ],
                ),
              )
            else
              for (final n in _nodes)
                DItem(
                  children: [
                    Container(
                      width: 9,
                      height: 9,
                      decoration: const BoxDecoration(color: Color(0xFF10B981), shape: BoxShape.circle),
                    ),
                    const SizedBox(width: 10),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text('${n['hostname'] ?? 'Desktop'}', style: Z.t(15, weight: FontWeight.w600)),
                          Text([if ('${n['os'] ?? ''}'.isNotEmpty) '${n['os']}', if ('${n['arch'] ?? ''}'.isNotEmpty) '${n['arch']}', 'v${n['version'] ?? '0.1.0'}'].join(' · '), style: Z.t(12.5, color: Z.textDim)),
                        ],
                      ),
                    ),
                  ],
                ),
          ],
        ),
        const DSection('Master Permission'),
        DCard(
          children: [
            DItem(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text('Always Allow Full Computer Control', style: Z.t(15.5, weight: FontWeight.w600)),
                      const SizedBox(height: 2),
                      Text('One-time grant allowing bots to control files, apps, input, screen, and terminal.', style: Z.t(12.5, color: Z.textDim)),
                    ],
                  ),
                ),
                Switch.adaptive(
                  activeThumbColor: Colors.white,
                  activeTrackColor: Z.blue,
                  value: alwaysAll,
                  onChanged: (v) => _updatePolicy({'always_allow_all': v}),
                ),
              ],
            ),
          ],
        ),
        const DSection('Per-Capability Permissions'),
        DCard(
          children: [
            for (final (key, title, sub) in _caps)
              DItem(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(title, style: Z.t(15, weight: FontWeight.w600)),
                        Text(sub, style: Z.t(12, color: Z.textDim)),
                      ],
                    ),
                  ),
                  const SizedBox(width: 8),
                  Opacity(
                    opacity: alwaysAll ? 0.55 : 1.0,
                    child: Picker(
                      label: title,
                      options: _choices,
                      value: alwaysAll ? 'allow' : '${_policy[key] ?? 'ask'}',
                      onChanged: (v) {
                        if (!alwaysAll) _updatePolicy({key: v});
                      },
                    ),
                  ),
                ],
              ),
          ],
        ),
        const DSection('Floating Screen Avatar'),
        DCard(
          children: [
            DItem(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text('Keep floating avatar on screen when main window is closed', style: Z.t(15, weight: FontWeight.w600)),
                      const SizedBox(height: 2),
                      Text('Drag anywhere on screen and click to chat, call, or control your computer over any app.', style: Z.t(12.5, color: Z.textDim)),
                    ],
                  ),
                ),
                Switch.adaptive(
                  activeThumbColor: Colors.white,
                  activeTrackColor: Z.blue,
                  value: keepAvatar,
                  onChanged: (v) => _updatePolicy({'keep_floating_avatar_on_close': v}),
                ),
              ],
            ),
            if (DesktopController.instance.isDesktop)
              DItem(
                children: [
                  Expanded(child: Text('Switch to Floating Avatar Now', style: Z.t(14.5, weight: FontWeight.w500))),
                  Pressable(
                    onTap: () => DesktopController.instance.enterFloatingAvatarMode(),
                    child: Text('Minimize to Avatar', style: Z.t(13.5, weight: FontWeight.w600, color: Z.blue)),
                  ),
                ],
              ),
          ],
        ),
        if (_osPerms != null && _osPerms!['os'] == 'macos') ...[
          const DSection('macOS System Grants'),
          DCard(
            children: [
              DItem(
                children: [
                  Expanded(child: Text('Accessibility (Mouse, Keyboard & Apps)', style: Z.t(14.5, weight: FontWeight.w600))),
                  if (_osPerms!['accessibility'] == true)
                    Text('Granted', style: Z.t(13, weight: FontWeight.w600, color: const Color(0xFF10B981)))
                  else
                    Pressable(
                      onTap: () => DesktopController.instance.openOsPermissionSettings('accessibility'),
                      child: Text('Open Settings', style: Z.t(13, weight: FontWeight.w600, color: Z.blue)),
                    ),
                ],
              ),
              DItem(
                children: [
                  Expanded(child: Text('Screen Recording (Screenshots)', style: Z.t(14.5, weight: FontWeight.w600))),
                  if (_osPerms!['screen_recording'] == true)
                    Text('Granted', style: Z.t(13, weight: FontWeight.w600, color: const Color(0xFF10B981)))
                  else
                    Pressable(
                      onTap: () => DesktopController.instance.openOsPermissionSettings('screen_recording'),
                      child: Text('Open Settings', style: Z.t(13, weight: FontWeight.w600, color: Z.blue)),
                    ),
                ],
              ),
            ],
          ),
        ],
        if (_saving)
          Padding(
            padding: const EdgeInsets.only(top: 8),
            child: Text('Syncing policy to connected computers…', textAlign: TextAlign.center, style: Z.t(12, color: Z.textDim)),
          ),
      ],
    );
  }
}
