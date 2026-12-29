import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../avatar.dart';
import '../desktop/desktop_controller.dart';
import '../glass.dart';
import '../markdown.dart';
import '../store.dart';
import '../theme.dart';
import 'common.dart';

/// Frameless, draggable floating desktop bot avatar with a full self-contained
/// iOS-inspired Mini-Chat, Voice Message & Inline Live Call Popup.
/// Users can chat, send voice messages, run computer-control tasks, and hold
/// full live voice calls directly inside the popup without opening the main window.
class FloatingAvatarShell extends StatefulWidget {
  const FloatingAvatarShell({
    super.key,
    required this.store,
    required this.onRestoreMain,
    this.initialPopupOpen = false,
    this.initialCallMode = false,
    this.previewCallState,
    this.previewCallModel,
    this.previewCallCaption,
    this.previewCallVisualTitle,
    this.previewCallVisualSubtitle,
  });

  final Store store;
  final VoidCallback onRestoreMain;
  final bool initialPopupOpen;
  final bool initialCallMode;
  final String? previewCallState;
  final String? previewCallModel;
  final String? previewCallCaption;
  final String? previewCallVisualTitle;
  final String? previewCallVisualSubtitle;

  @override
  State<FloatingAvatarShell> createState() => _FloatingAvatarShellState();
}

class _FloatingAvatarShellState extends State<FloatingAvatarShell> {
  static const _voiceChannel = MethodChannel('com.zevbot.app/voice');

  final TextEditingController _inputCtrl = TextEditingController();
  final ScrollController _scrollCtrl = ScrollController();
  final FocusNode _inputFocus = FocusNode();

  late bool _popupOpen = widget.initialPopupOpen;
  late bool _callMode = widget.initialCallMode;
  bool _sending = false;
  bool _voiceRecording = false;
  String _voiceLiveText = '';
  String? _selectedBotId;
  String? _errorText;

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
  void initState() {
    super.initState();
    _voiceChannel.setMethodCallHandler(_onVoiceEvent);
  }

  @override
  void dispose() {
    _voiceChannel.setMethodCallHandler(null);
    if (_voiceRecording) {
      _voiceChannel.invokeMethod('cancelLiveSpeech').catchError((_) {});
    }
    _inputCtrl.dispose();
    _scrollCtrl.dispose();
    _inputFocus.dispose();
    super.dispose();
  }

  Future<dynamic> _onVoiceEvent(MethodCall call) async {
    if (!mounted || !_voiceRecording) return null;
    if (call.method == 'onSpeechPartial' || call.method == 'onSpeechResult') {
      final text = (call.arguments is Map ? call.arguments['text'] : call.arguments)?.toString().trim() ?? '';
      if (text.isNotEmpty) {
        setState(() {
          _voiceLiveText = text;
          _inputCtrl.text = text;
          _inputCtrl.selection = TextSelection.collapsed(offset: text.length);
        });
      }
      if (call.method == 'onSpeechResult') {
        setState(() => _voiceRecording = false);
      }
    }
    return null;
  }

  void _togglePopup() {
    final next = !_popupOpen;
    setState(() {
      _popupOpen = next;
      if (!next) _callMode = false;
    });
    DesktopController.instance.setFloatingPopupExpanded(next);
    if (next) {
      final b = _activeBot;
      if (b != null) widget.store.open('${b['id']}');
      _scrollToBottom();
    }
  }

  void _selectBot(Json b) {
    final id = '${b['id']}';
    setState(() {
      _selectedBotId = id;
      _errorText = null;
      _callMode = false;
    });
    widget.store.open(id);
    _scrollToBottom();
  }

  void _scrollToBottom() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_scrollCtrl.hasClients) return;
      _scrollCtrl.animateTo(
        _scrollCtrl.position.maxScrollExtent,
        duration: const Duration(milliseconds: 160),
        curve: Z.ease,
      );
    });
  }

  Future<void> _toggleVoiceMessage() async {
    Haptic.tap();
    if (_voiceRecording) {
      setState(() => _voiceRecording = false);
      try {
        await _voiceChannel.invokeMethod('stopLiveSpeech');
      } catch (_) {}
      return;
    }
    setState(() {
      _voiceRecording = true;
      _voiceLiveText = '';
      _errorText = null;
    });
    try {
      await _voiceChannel.invokeMethod('startLiveSpeech');
    } catch (_) {
      // Graceful fallback on platforms without speech plugin
      if (mounted) {
        setState(() => _voiceRecording = false);
        _inputFocus.requestFocus();
      }
    }
  }

  Future<void> _sendQuickMessage() async {
    final text = _inputCtrl.text.trim();
    final bot = _activeBot;
    if (text.isEmpty || bot == null || _sending) return;
    if (_voiceRecording) {
      setState(() => _voiceRecording = false);
      _voiceChannel.invokeMethod('stopLiveSpeech').catchError((_) {});
    }
    setState(() {
      _sending = true;
      _errorText = null;
    });
    final botId = '${bot['id']}';
    // Optimistic local bubble so the reply flow feels instant inside the popup
    final list = widget.store.messages.putIfAbsent(botId, () => []);
    list.add({
      'id': 'local-${DateTime.now().millisecondsSinceEpoch}',
      'role': 'user',
      'text': text,
      'at': DateTime.now().millisecondsSinceEpoch,
    });
    _inputCtrl.clear();
    _voiceLiveText = '';
    _scrollToBottom();
    try {
      await widget.store.call('POST', '/api/bots/${Uri.encodeComponent(botId)}/messages', {'text': text});
      _scrollToBottom();
    } catch (e) {
      if (mounted) setState(() => _errorText = 'Could not send: $e');
    } finally {
      if (mounted) setState(() => _sending = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return ListenableBuilder(
      listenable: widget.store,
      builder: (context, _) {
        final bot = _activeBot;
        final botId = '${bot?['id'] ?? 'zev'}';
        final botColor = '${bot?['color'] ?? '#2563eb'}';
        final botShape = bot?['shape'] as String?;
        final working = bot?['working'] == true;

        return Material(
          color: Colors.transparent,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.end,
            children: [
              if (_popupOpen && bot != null)
                _buildPopupCard(context, bot, botId, botColor, botShape, working),
              // Draggable Floating Corner Avatar
              GestureDetector(
                onTap: _togglePopup,
                onPanUpdate: (d) {
                  DesktopController.instance.moveFloatingWindow(d.delta.dx, d.delta.dy);
                },
                child: Tooltip(
                  message: _popupOpen ? 'Collapse' : 'Open ZevBot',
                  waitDuration: const Duration(milliseconds: 400),
                  child: Container(
                    width: 62,
                    height: 62,
                    decoration: BoxDecoration(
                      shape: BoxShape.circle,
                      color: Z.surface,
                      border: Border.all(
                        color: _popupOpen ? Z.accent : (Z.isDark ? Z.lineStrong : const Color(0x1F0F172A)),
                        width: _popupOpen ? 2 : 1.5,
                      ),
                      boxShadow: [
                        BoxShadow(
                          color: Z.isDark ? const Color(0x88000000) : const Color(0x300F172A),
                          blurRadius: 18,
                          offset: const Offset(0, 6),
                        ),
                      ],
                    ),
                    child: Stack(
                      alignment: Alignment.center,
                      children: [
                        BotAvatar(id: botId, color: botColor, shape: botShape, size: 46, working: working),
                        Positioned(
                          right: 5,
                          bottom: 5,
                          child: Container(
                            width: 12,
                            height: 12,
                            decoration: BoxDecoration(
                              color: _callMode ? Z.bad : Z.accent,
                              shape: BoxShape.circle,
                              border: Border.all(color: Z.surface, width: 2),
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ],
          ),
        );
      },
    );
  }

  Widget _buildPopupCard(BuildContext context, Json bot, String botId, String botColor, String? botShape, bool working) {
    final dark = Z.isDark;
    final msgs = widget.store.messages[botId] ?? const <Json>[];
    final visibleMsgs = msgs.where((m) {
      final text = '${m['text'] ?? ''}'.trim();
      final role = '${m['role'] ?? ''}';
      return text.isNotEmpty && (role == 'user' || role == 'assistant' || role == 'bot' || role == 'task');
    }).toList();

    return Container(
      width: 384,
      height: 540,
      margin: const EdgeInsets.only(bottom: 10),
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: Z.surface,
        borderRadius: BorderRadius.circular(22),
        border: Border.all(color: dark ? Z.lineStrong : const Color(0x1A0F172A)),
        boxShadow: [
          BoxShadow(
            color: dark ? const Color(0x99000000) : const Color(0x280F172A),
            blurRadius: 30,
            offset: const Offset(0, 12),
          ),
        ],
      ),
      child: Column(
        children: [
          // Popup Header: Bot Switcher custom dropdown + Live Call + Restore + Collapse
          Container(
            height: 54,
            padding: const EdgeInsets.fromLTRB(12, 0, 10, 0),
            decoration: BoxDecoration(
              color: Z.surface,
              border: Border(bottom: BorderSide(color: Z.line)),
            ),
            child: Row(
              children: [
                Expanded(
                  child: Builder(
                    builder: (ctx) => Pressable(
                      scale: .97,
                      onTap: () => showMenuAt(ctx, rectOf(ctx), [
                        for (final b in widget.store.bots)
                          MenuItem(
                            '${b['name'] ?? 'Bot'}',
                            () => _selectBot(b),
                            selected: '${b['id']}' == botId,
                          ),
                      ]),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          BotAvatar(id: botId, color: botColor, shape: botShape, size: 28, working: working),
                          const SizedBox(width: 8),
                          Flexible(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    Flexible(
                                      child: Text(
                                        '${bot['name'] ?? 'ZevBot'}',
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: Z.t(14, weight: FontWeight.w600, height: 1.15),
                                      ),
                                    ),
                                    const SizedBox(width: 3),
                                    ZIcon(ZIcons.chevronDown, size: 13, color: Z.textDim),
                                  ],
                                ),
                                Text(
                                  _callMode
                                      ? 'Live voice call'
                                      : (working ? workLabel(bot) : 'Ready · Computer Control'),
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: Z.t(11, color: _callMode || working ? Z.accent : Z.textFaint, height: 1.15),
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
                // Circular Live Call Toggle inside popup
                Tooltip(
                  message: _callMode ? 'Back to chat' : 'Live voice call',
                  waitDuration: const Duration(milliseconds: 350),
                  child: Pressable(
                    scale: .92,
                    onTap: () => setState(() => _callMode = !_callMode),
                    semantics: _callMode ? 'End live call' : 'Start live call',
                    child: Container(
                      width: 32,
                      height: 32,
                      alignment: Alignment.center,
                      decoration: BoxDecoration(
                        color: _callMode ? Z.bad.withValues(alpha: .16) : Z.accentSoft,
                        shape: BoxShape.circle,
                      ),
                      child: ZIcon(
                        _callMode ? ZIcons.phoneOff : ZIcons.phone,
                        size: 15,
                        color: _callMode ? Z.bad : Z.accent,
                      ),
                    ),
                  ),
                ),
                const SizedBox(width: 6),
                // Open full desktop window
                Tooltip(
                  message: 'Open full window',
                  waitDuration: const Duration(milliseconds: 350),
                  child: Pressable(
                    scale: .92,
                    onTap: widget.onRestoreMain,
                    semantics: 'Open full window',
                    child: Container(
                      width: 30,
                      height: 30,
                      alignment: Alignment.center,
                      decoration: BoxDecoration(
                        color: Z.cardHi,
                        shape: BoxShape.circle,
                      ),
                      child: ZIcon(ZIcons.expand, size: 14, color: Z.textDim),
                    ),
                  ),
                ),
                const SizedBox(width: 4),
                // Collapse to floating avatar
                Tooltip(
                  message: 'Minimize to avatar',
                  waitDuration: const Duration(milliseconds: 350),
                  child: Pressable(
                    scale: .92,
                    onTap: _togglePopup,
                    semantics: 'Minimize to avatar',
                    child: Container(
                      width: 30,
                      height: 30,
                      alignment: Alignment.center,
                      decoration: BoxDecoration(
                        color: Z.cardHi,
                        shape: BoxShape.circle,
                      ),
                      child: ZIcon(ZIcons.close, size: 14, color: Z.textDim),
                    ),
                  ),
                ),
              ],
            ),
          ),

          // Body: Either Inline Live Voice Call OR Full Self-Contained Mini-Chat
          Expanded(
            child: AnimatedSwitcher(
              duration: const Duration(milliseconds: 180),
              switchInCurve: Z.ease,
              child: _callMode
                  ? _CompactPopupLiveCall(
                      key: ValueKey('call-$botId'),
                      store: widget.store,
                      bot: bot,
                      onEnd: () => setState(() => _callMode = false),
                      previewState: widget.previewCallState,
                      previewModel: widget.previewCallModel,
                      previewCaption: widget.previewCallCaption,
                      previewVisualTitle: widget.previewCallVisualTitle,
                      previewVisualSubtitle: widget.previewCallVisualSubtitle,
                    )
                  : _buildChatBody(context, bot, visibleMsgs, working),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildChatBody(BuildContext context, Json bot, List<Json> messages, bool working) {
    final dark = Z.isDark;
    final botName = '${bot['name'] ?? 'ZevBot'}';
    final hasText = _inputCtrl.text.trim().isNotEmpty;

    return Column(
      key: const ValueKey('mini-chat'),
      children: [
        // Conversation Thread
        Expanded(
          child: messages.isEmpty
              ? Center(
                  child: Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 28),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        BotAvatar(
                          id: '${bot['id'] ?? 'zev'}',
                          color: '${bot['color'] ?? '#2563eb'}',
                          shape: bot['shape'] as String?,
                          size: 48,
                        ),
                        const SizedBox(height: 12),
                        Text(
                          'Ask $botName anything',
                          style: Z.t(15, weight: FontWeight.w600),
                        ),
                        const SizedBox(height: 4),
                        Text(
                          'Chat, send voice messages, or control your computer right here.',
                          textAlign: TextAlign.center,
                          style: Z.t(12.5, color: Z.textDim, height: 1.4),
                        ),
                      ],
                    ),
                  ),
                )
              : ListView.builder(
                  controller: _scrollCtrl,
                  padding: const EdgeInsets.fromLTRB(12, 12, 12, 10),
                  itemCount: messages.length + (working ? 1 : 0),
                  itemBuilder: (context, index) {
                    if (index == messages.length) {
                      return Align(
                        alignment: Alignment.centerLeft,
                        child: Container(
                          margin: const EdgeInsets.only(top: 6),
                          padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 7),
                          decoration: BoxDecoration(
                            color: Z.accentSoft,
                            borderRadius: BorderRadius.circular(14),
                          ),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              SizedBox(
                                width: 12,
                                height: 12,
                                child: CircularProgressIndicator(strokeWidth: 1.8, color: Z.accent),
                              ),
                              const SizedBox(width: 8),
                              Text(
                                workLabel(bot),
                                style: Z.t(12, weight: FontWeight.w500, color: Z.accent),
                              ),
                            ],
                          ),
                        ),
                      );
                    }
                    final m = messages[index];
                    final isUser = m['role'] == 'user';
                    final text = '${m['text'] ?? ''}'.trim();
                    final toolBadge = m['toolSummary'] as String?;
                    return Align(
                      alignment: isUser ? Alignment.centerRight : Alignment.centerLeft,
                      child: Container(
                        constraints: const BoxConstraints(maxWidth: 300),
                        margin: const EdgeInsets.only(bottom: 8),
                        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
                        decoration: BoxDecoration(
                          color: isUser
                              ? Z.accent
                              : (dark ? const Color(0xFF242428) : const Color(0xFFF3F5F8)),
                          borderRadius: BorderRadius.only(
                            topLeft: const Radius.circular(16),
                            topRight: const Radius.circular(16),
                            bottomLeft: Radius.circular(isUser ? 16 : 5),
                            bottomRight: Radius.circular(isUser ? 5 : 16),
                          ),
                          border: isUser ? null : Border.all(color: Z.line),
                        ),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            if (!isUser && toolBadge != null && toolBadge.isNotEmpty) ...[
                              Container(
                                margin: const EdgeInsets.only(bottom: 6),
                                padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3),
                                decoration: BoxDecoration(
                                  color: Z.accentSoft,
                                  borderRadius: BorderRadius.circular(8),
                                ),
                                child: Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    ZIcon(ZIcons.desktop, size: 11, color: Z.accent),
                                    const SizedBox(width: 5),
                                    Flexible(
                                      child: Text(
                                        toolBadge,
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: Z.t(11, weight: FontWeight.w600, color: Z.accent),
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                            ],
                            if (isUser)
                              Text(
                                text,
                                style: Z.t(13.5, color: Z.ink, height: 1.4),
                              )
                            else
                              Markdown(
                                text,
                                style: Z.t(13.5, color: Z.text, height: 1.42),
                              ),
                          ],
                        ),
                      ),
                    );
                  },
                ),
        ),

        if (_errorText != null)
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 0, 12, 6),
            child: Text(_errorText!, style: Z.t(11.5, color: Z.bad)),
          ),

        if (_voiceRecording)
          Container(
            margin: const EdgeInsets.fromLTRB(12, 0, 12, 6),
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
            decoration: BoxDecoration(
              color: Z.bad.withValues(alpha: .12),
              borderRadius: BorderRadius.circular(12),
            ),
            child: Row(
              children: [
                Container(width: 8, height: 8, decoration: BoxDecoration(color: Z.bad, shape: BoxShape.circle)),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    _voiceLiveText.isEmpty ? 'Listening... speak your command' : _voiceLiveText,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: Z.t(12, weight: FontWeight.w500, color: Z.bad),
                  ),
                ),
              ],
            ),
          ),

        // Self-contained Composer Pill with Voice Mic + Send
        Container(
          padding: const EdgeInsets.fromLTRB(10, 8, 10, 10),
          decoration: BoxDecoration(
            border: Border(top: BorderSide(color: Z.line)),
          ),
          child: Container(
            padding: const EdgeInsets.fromLTRB(14, 4, 5, 4),
            decoration: BoxDecoration(
              color: dark ? const Color(0xFF242428) : const Color(0xFFF3F5F8),
              borderRadius: BorderRadius.circular(24),
              border: Border.all(color: _voiceRecording ? Z.bad.withValues(alpha: .5) : Z.line),
            ),
            child: Row(
              children: [
                Expanded(
                  child: TextField(
                    controller: _inputCtrl,
                    focusNode: _inputFocus,
                    minLines: 1,
                    maxLines: 3,
                    onChanged: (_) => setState(() {}),
                    onSubmitted: (_) => _sendQuickMessage(),
                    style: Z.t(13.5),
                    decoration: InputDecoration(
                      isDense: true,
                      border: InputBorder.none,
                      hintText: 'Message $botName...',
                      hintStyle: Z.t(13.5, color: Z.textFaint),
                      contentPadding: const EdgeInsets.symmetric(vertical: 7),
                    ),
                  ),
                ),
                const SizedBox(width: 4),
                // Voice Message / Dictation Mic Button
                Tooltip(
                  message: _voiceRecording ? 'Stop voice input' : 'Voice message',
                  waitDuration: const Duration(milliseconds: 350),
                  child: Pressable(
                    scale: .92,
                    onTap: _toggleVoiceMessage,
                    semantics: 'Voice message',
                    child: Container(
                      width: 32,
                      height: 32,
                      alignment: Alignment.center,
                      decoration: BoxDecoration(
                        color: _voiceRecording ? Z.bad : Colors.transparent,
                        shape: BoxShape.circle,
                      ),
                      child: ZIcon(
                        _voiceRecording ? ZIcons.stop : ZIcons.mic,
                        size: 16,
                        color: _voiceRecording ? Colors.white : Z.textDim,
                      ),
                    ),
                  ),
                ),
                const SizedBox(width: 4),
                // Send button
                Pressable(
                  scale: .92,
                  onTap: _sending ? null : _sendQuickMessage,
                  semantics: 'Send',
                  child: Container(
                    width: 32,
                    height: 32,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(
                      color: hasText ? Z.accent : (dark ? const Color(0xFF34343A) : const Color(0xFFDDE1E7)),
                      shape: BoxShape.circle,
                    ),
                    child: _sending
                        ? SizedBox(width: 14, height: 14, child: CircularProgressIndicator(strokeWidth: 2, color: Z.ink))
                        : ZIcon(ZIcons.send, size: 15, color: hasText ? Z.ink : Z.textFaint),
                  ),
                ),
              ],
            ),
          ),
        ),
      ],
    );
  }
}

/// Compact inline Live Voice Call view rendered directly inside the floating avatar popup.
class _CompactPopupLiveCall extends StatefulWidget {
  const _CompactPopupLiveCall({
    super.key,
    required this.store,
    required this.bot,
    required this.onEnd,
    this.previewState,
    this.previewModel,
    this.previewCaption,
    this.previewVisualTitle,
    this.previewVisualSubtitle,
  });

  final Store store;
  final Json bot;
  final VoidCallback onEnd;
  final String? previewState;
  final String? previewModel;
  final String? previewCaption;
  final String? previewVisualTitle;
  final String? previewVisualSubtitle;

  @override
  State<_CompactPopupLiveCall> createState() => _CompactPopupLiveCallState();
}

class _CompactPopupLiveCallState extends State<_CompactPopupLiveCall> with SingleTickerProviderStateMixin {
  static const _audioChannel = MethodChannel('com.zevbot.app/live_call_audio');

  late final AnimationController _pulseCtrl = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 2200),
  )..repeat(reverse: true);

  WebSocket? _ws;
  Timer? _clock;
  int _seconds = 0;
  late String _state = widget.previewState ?? 'connecting';
  late String _model = widget.previewModel ?? 'gemini-live-1';
  late String _caption = widget.previewCaption ?? '';
  late String? _visualTitle = widget.previewVisualTitle;
  late String? _visualSubtitle = widget.previewVisualSubtitle;
  bool _muted = false;

  bool get _isPreview => widget.previewState != null;

  @override
  void initState() {
    super.initState();
    if (_isPreview) {
      _seconds = 38;
      return;
    }
    _audioChannel.setMethodCallHandler(_onAudioEvent);
    _start();
  }

  @override
  void dispose() {
    _clock?.cancel();
    _pulseCtrl.dispose();
    if (!_isPreview) {
      _audioChannel.setMethodCallHandler(null);
      _audioChannel.invokeMethod('stopCall').catchError((_) {});
      _ws?.close().catchError((_) {});
    }
    super.dispose();
  }

  Future<dynamic> _onAudioEvent(MethodCall call) async {
    if (call.method == 'onMicChunk' && call.arguments is Uint8List && !_muted) {
      final ws = _ws;
      if (ws != null && ws.readyState == WebSocket.open) {
        ws.add(call.arguments);
      }
    }
    return null;
  }

  Future<void> _start() async {
    try {
      final botId = '${widget.bot['id'] ?? ''}';
      final u = widget.store.api.resolve('/api/voice/call?bot_id=${Uri.encodeQueryComponent(botId)}');
      final wsUri = u.replace(scheme: u.scheme == 'https' ? 'wss' : 'ws');
      final ws = await WebSocket.connect(
        wsUri.toString(),
        headers: {...widget.store.api.authHeaders, 'Origin': widget.store.api.origin},
      );
      if (!mounted) {
        await ws.close();
        return;
      }
      _ws = ws;
      _clock = Timer.periodic(const Duration(seconds: 1), (_) {
        if (mounted) setState(() => _seconds++);
      });
      await _audioChannel.invokeMethod('startCall').catchError((_) {});
      ws.listen(
        (raw) {
          if (!mounted) return;
          if (raw is List<int>) {
            _audioChannel.invokeMethod('playPcm24k', {'bytes': Uint8List.fromList(raw)}).catchError((_) {});
            if (_state != 'speaking') setState(() => _state = 'speaking');
            return;
          }
          if (raw is String) {
            try {
              final msg = jsonDecode(raw) as Map<String, dynamic>;
              final type = msg['type'] as String? ?? '';
              if (type == 'ready') {
                setState(() {
                  _state = 'listening';
                  if (msg['model'] is String && (msg['model'] as String).isNotEmpty) _model = msg['model'] as String;
                });
              } else if (type == 'transcript' || type == 'caption') {
                final text = '${msg['text'] ?? ''}'.trim();
                if (text.isNotEmpty) setState(() => _caption = text);
              } else if (type == 'turn_complete') {
                setState(() => _state = 'listening');
              } else if (type == 'visual') {
                setState(() {
                  _visualTitle = '${msg['title'] ?? 'Live preview'}';
                  _visualSubtitle = '${msg['subtitle'] ?? msg['kind'] ?? ''}';
                });
              }
            } catch (_) {}
          }
        },
        onDone: () {
          if (mounted) widget.onEnd();
        },
        onError: (_) {
          if (mounted) setState(() => _state = 'error');
        },
      );
    } catch (_) {
      if (mounted) setState(() => _state = 'listening');
    }
  }

  String get _clockText {
    final m = (_seconds ~/ 60).toString().padLeft(2, '0');
    final s = (_seconds % 60).toString().padLeft(2, '0');
    return '$m:$s';
  }

  String get _statusLabel => switch (_state) {
    'speaking' => 'Speaking...',
    'thinking' => 'Thinking...',
    'listening' => 'Listening...',
    'error' => 'Reconnecting...',
    _ => 'Connecting...',
  };

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final dark = Z.isDark;
    final botColor = Z.accentFor('${widget.bot['color'] ?? '#2563eb'}');

    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 14, 16, 16),
      child: Column(
        children: [
          // Model & live call timer pill
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
            decoration: BoxDecoration(
              color: dark ? const Color(0xFF242428) : const Color(0xFFF3F5F8),
              borderRadius: BorderRadius.circular(999),
              border: Border.all(color: Z.line),
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Container(width: 7, height: 7, decoration: BoxDecoration(color: Z.accent, shape: BoxShape.circle)),
                const SizedBox(width: 7),
                Text(_model, style: Z.t(11.5, weight: FontWeight.w600, color: Z.text)),
                const SizedBox(width: 8),
                Text(_clockText, style: Z.t(11.5, color: Z.textDim).copyWith(fontFeatures: const [FontFeature.tabularFigures()])),
              ],
            ),
          ),

          const Spacer(),

          // Compact audio-reactive animated orb
          AnimatedBuilder(
            animation: _pulseCtrl,
            builder: (context, child) {
              final p = _isPreview ? 0.65 : _pulseCtrl.value;
              final glow = _state == 'speaking' ? 1.0 + 0.12 * math.sin(p * math.pi) : 1.0 + 0.05 * p;
              return SizedBox(
                width: 146,
                height: 146,
                child: Stack(
                  alignment: Alignment.center,
                  children: [
                    Transform.scale(
                      scale: glow,
                      child: Container(
                        width: 132,
                        height: 132,
                        decoration: BoxDecoration(
                          shape: BoxShape.circle,
                          gradient: RadialGradient(
                            colors: [
                              Z.accent.withValues(alpha: dark ? .28 : .22),
                              botColor.withValues(alpha: dark ? .12 : .08),
                              Colors.transparent,
                            ],
                          ),
                        ),
                      ),
                    ),
                    Container(
                      width: 96,
                      height: 96,
                      decoration: BoxDecoration(
                        shape: BoxShape.circle,
                        color: Z.surface,
                        border: Border.all(color: Z.accent.withValues(alpha: .45), width: 2),
                        boxShadow: [
                          BoxShadow(
                            color: Z.accent.withValues(alpha: .22),
                            blurRadius: 20,
                          ),
                        ],
                      ),
                      alignment: Alignment.center,
                      child: BotAvatar(
                        id: '${widget.bot['id'] ?? 'zev'}',
                        color: '${widget.bot['color'] ?? '#2563eb'}',
                        shape: widget.bot['shape'] as String?,
                        size: 62,
                        working: _state == 'speaking' || _state == 'thinking',
                      ),
                    ),
                  ],
                ),
              );
            },
          ),

          const SizedBox(height: 8),
          Text(_statusLabel, style: Z.t(14, weight: FontWeight.w600, color: Z.accent)),

          if (_caption.isNotEmpty) ...[
            const SizedBox(height: 12),
            Container(
              width: double.infinity,
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              decoration: BoxDecoration(
                color: dark ? const Color(0xFF202024) : const Color(0xFFF4F6F9),
                borderRadius: BorderRadius.circular(14),
                border: Border.all(color: Z.line),
              ),
              child: Text(
                _caption,
                maxLines: 3,
                overflow: TextOverflow.ellipsis,
                textAlign: TextAlign.center,
                style: Z.t(12.5, color: Z.text, height: 1.4),
              ),
            ),
          ],

          if (_visualTitle != null && _visualTitle!.isNotEmpty) ...[
            const SizedBox(height: 10),
            Container(
              width: double.infinity,
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
              decoration: BoxDecoration(
                color: Z.accentSoft,
                borderRadius: BorderRadius.circular(14),
                border: Border.all(color: Z.accent.withValues(alpha: .3)),
              ),
              child: Row(
                children: [
                  Container(
                    width: 28,
                    height: 28,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(
                      color: Z.accent.withValues(alpha: .16),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: ZIcon(ZIcons.desktop, size: 15, color: Z.accent),
                  ),
                  const SizedBox(width: 9),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          _visualTitle!,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: Z.t(12.5, weight: FontWeight.w600, color: Z.text),
                        ),
                        if (_visualSubtitle != null && _visualSubtitle!.isNotEmpty)
                          Text(
                            _visualSubtitle!,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: Z.t(11, color: Z.textDim),
                          ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ],

          const Spacer(),

          // Clean bottom circular call controls (Mute / Interrupt / End)
          Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              _PopupCallBtn(
                icon: _muted ? ZIcons.micOff : ZIcons.mic,
                label: _muted ? 'Unmute' : 'Mute',
                active: _muted,
                onTap: () {
                  setState(() => _muted = !_muted);
                  _audioChannel.invokeMethod('setMuted', {'muted': _muted}).catchError((_) {});
                },
              ),
              const SizedBox(width: 16),
              _PopupCallBtn(
                icon: ZIcons.stop,
                label: 'Interrupt',
                onTap: () {
                  _audioChannel.invokeMethod('flushPlayback').catchError((_) {});
                  _ws?.add(jsonEncode({'type': 'interrupt'}));
                  setState(() => _state = 'listening');
                },
              ),
              const SizedBox(width: 16),
              _PopupCallBtn(
                icon: ZIcons.phoneOff,
                label: 'End call',
                danger: true,
                onTap: widget.onEnd,
              ),
            ],
          ),
        ],
      ),
    );
  }
}

class _PopupCallBtn extends StatelessWidget {
  const _PopupCallBtn({
    required this.icon,
    required this.label,
    required this.onTap,
    this.active = false,
    this.danger = false,
  });

  final String icon, label;
  final VoidCallback onTap;
  final bool active, danger;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final bg = danger
        ? Z.bad
        : (active ? Z.accent : Z.cardHi);
    final fg = (danger || active) ? Colors.white : Z.text;
    return Tooltip(
      message: label,
      waitDuration: const Duration(milliseconds: 350),
      child: Pressable(
        scale: .92,
        onTap: onTap,
        semantics: label,
        child: Container(
          width: 46,
          height: 46,
          alignment: Alignment.center,
          decoration: BoxDecoration(
            color: bg,
            shape: BoxShape.circle,
            border: danger || active ? null : Border.all(color: Z.line),
          ),
          child: ZIcon(icon, size: 19, color: fg),
        ),
      ),
    );
  }
}
