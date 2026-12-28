import 'package:material_ui/material_ui.dart';

import '../avatar.dart';
import '../desktop/desktop_controller.dart';
import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'live_call.dart';

/// Frameless, draggable floating desktop bot avatar with a compact iOS-inspired
/// Quick Control Popup (bot switcher, quick message / computer-control command, Live Call).
class FloatingAvatarShell extends StatefulWidget {
  const FloatingAvatarShell({super.key, required this.store, required this.onRestoreMain});
  final Store store;
  final VoidCallback onRestoreMain;

  @override
  State<FloatingAvatarShell> createState() => _FloatingAvatarShellState();
}

class _FloatingAvatarShellState extends State<FloatingAvatarShell> {
  final TextEditingController _inputCtrl = TextEditingController();
  bool _popupOpen = false;
  bool _sending = false;
  String? _selectedBotId;
  String? _feedback;

  Json? get _activeBot {
    final bots = widget.store.bots;
    if (bots.isEmpty) return null;
    if (_selectedBotId != null) {
      final hit = bots.where((b) => '${b['id']}' == _selectedBotId).firstOrNull;
      if (hit != null) return hit;
    }
    return widget.store.active ?? bots.first;
  }

  @override
  void dispose() {
    _inputCtrl.dispose();
    super.dispose();
  }

  void _togglePopup() {
    final next = !_popupOpen;
    setState(() => _popupOpen = next);
    DesktopController.instance.setFloatingPopupExpanded(next);
  }

  Future<void> _sendQuickCommand() async {
    final text = _inputCtrl.text.trim();
    final bot = _activeBot;
    if (text.isEmpty || bot == null || _sending) return;
    setState(() {
      _sending = true;
      _feedback = null;
    });
    try {
      await widget.store.call('POST', '/api/bots/${Uri.encodeComponent('${bot['id']}')}/messages', {'text': text});
      _inputCtrl.clear();
      if (mounted) setState(() => _feedback = 'Sent to ${bot['name']}');
    } catch (e) {
      if (mounted) setState(() => _feedback = 'Error: $e');
    } finally {
      if (mounted) setState(() => _sending = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final bot = _activeBot;
    final botId = '${bot?['id'] ?? 'zev'}';
    final botColor = '${bot?['color'] ?? '#2563eb'}';
    final botShape = bot?['shape'] as String?;

    return Material(
      color: Colors.transparent,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.end,
        children: [
          if (_popupOpen && bot != null)
            Container(
              width: 320,
              margin: const EdgeInsets.only(bottom: 10),
              padding: const EdgeInsets.all(14),
              decoration: BoxDecoration(
                color: Z.surface,
                borderRadius: BorderRadius.circular(22),
                border: Border.all(color: Z.line),
                boxShadow: const [BoxShadow(color: Color(0x33000000), blurRadius: 24, offset: Offset(0, 10))],
              ),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    children: [
                      Expanded(
                        child: SingleChildScrollView(
                          scrollDirection: Axis.horizontal,
                          child: Row(
                            children: [
                              for (final b in widget.store.bots)
                                Pressable(
                                  onTap: () => setState(() => _selectedBotId = '${b['id']}'),
                                  child: Container(
                                    margin: const EdgeInsets.only(right: 6),
                                    padding: const EdgeInsets.fromLTRB(4, 3, 10, 3),
                                    decoration: BoxDecoration(
                                      color: '${b['id']}' == botId ? Z.accentSoft : Z.cardHi,
                                      borderRadius: BorderRadius.circular(999),
                                      border: Border.all(color: '${b['id']}' == botId ? Z.blue : Z.line),
                                    ),
                                    child: Row(
                                      mainAxisSize: MainAxisSize.min,
                                      children: [
                                        BotAvatar(id: '${b['id']}', color: '${b['color']}', shape: b['shape'] as String?, working: b['working'] == true, size: 22, lift: 0),
                                        const SizedBox(width: 6),
                                        Text('${b['name']}', style: Z.t(12.5, weight: FontWeight.w600)),
                                      ],
                                    ),
                                  ),
                                ),
                            ],
                          ),
                        ),
                      ),
                      Tooltip(
                        message: 'Live Call',
                        child: Pressable(
                          onTap: () {
                            widget.onRestoreMain();
                            LiveCallScreen.open(context, widget.store, bot);
                          },
                          child: Container(
                            width: 32,
                            height: 32,
                            margin: const EdgeInsets.only(left: 6),
                            decoration: const BoxDecoration(color: Color(0xFF10B981), shape: BoxShape.circle),
                            alignment: Alignment.center,
                            child: const ZIcon(ZIcons.phone, size: 15, color: Colors.white),
                          ),
                        ),
                      ),
                      Tooltip(
                        message: 'Open Full App',
                        child: Pressable(
                          onTap: widget.onRestoreMain,
                          child: Padding(
                            padding: const EdgeInsets.only(left: 6),
                            child: ZIcon(ZIcons.expand, size: 17, color: Z.textDim),
                          ),
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 10),
                  Container(
                    padding: const EdgeInsets.fromLTRB(12, 4, 6, 4),
                    decoration: BoxDecoration(
                      color: Z.cardHi,
                      borderRadius: BorderRadius.circular(14),
                      border: Border.all(color: Z.line),
                    ),
                    child: Row(
                      children: [
                        Expanded(
                          child: TextField(
                            controller: _inputCtrl,
                            style: Z.t(13.5),
                            decoration: InputDecoration(
                              hintText: 'Ask ${bot['name']} or control computer…',
                              hintStyle: Z.t(13, color: Z.textDim),
                              border: InputBorder.none,
                              isDense: true,
                            ),
                            onSubmitted: (_) => _sendQuickCommand(),
                          ),
                        ),
                        const SizedBox(width: 8),
                        Pressable(
                          onTap: _sending ? null : _sendQuickCommand,
                          child: Container(
                            width: 30,
                            height: 30,
                            decoration: BoxDecoration(color: Z.blue, shape: BoxShape.circle),
                            alignment: Alignment.center,
                            child: const ZIcon(ZIcons.send, size: 14, color: Colors.white),
                          ),
                        ),
                      ],
                    ),
                  ),
                  if (_feedback != null)
                    Padding(
                      padding: const EdgeInsets.only(top: 6),
                      child: Text(_feedback!, style: Z.t(11.5, color: Z.textDim)),
                    ),
                ],
              ),
            ),

          // Draggable Floating Bot Avatar Bubble
          GestureDetector(
            onPanUpdate: (details) {
              DesktopController.instance.moveFloatingWindow(details.delta.dx, details.delta.dy);
            },
            onTap: _togglePopup,
            child: Tooltip(
              message: 'Click to talk or drag to move',
              child: Container(
                width: 60,
                height: 60,
                decoration: BoxDecoration(
                  color: Z.surface,
                  shape: BoxShape.circle,
                  border: Border.all(color: Z.line, width: 1.5),
                  boxShadow: const [BoxShadow(color: Color(0x38000000), blurRadius: 16, offset: Offset(0, 6))],
                ),
                alignment: Alignment.center,
                child: BotAvatar(id: botId, color: botColor, shape: botShape, working: bot?['working'] == true, size: 46, lift: .4),
              ),
            ),
          ),
        ],
      ),
    );
  }
}
