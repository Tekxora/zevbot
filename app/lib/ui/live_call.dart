import 'dart:async';
import 'dart:convert';
import 'dart:io' show WebSocket;
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../avatar.dart';
import '../glass.dart';
import '../markdown.dart';
import '../store.dart';
import '../theme.dart';
import '../updater.dart';

/// Full-duplex Gemini Live Call overlay screen with organic animated bot orb
/// and an inline Live Visuals panel (articles, images, files, cards, links).
class LiveCallScreen extends StatefulWidget {
  const LiveCallScreen({super.key, required this.store, required this.bot});
  final Store store;
  final Json bot;

  static Future<void> open(BuildContext context, Store store, Json bot) {
    return Navigator.of(context).push(
      PageRouteBuilder<void>(
        opaque: true,
        transitionDuration: const Duration(milliseconds: 220),
        reverseTransitionDuration: const Duration(milliseconds: 180),
        pageBuilder: (_, _, _) => LiveCallScreen(store: store, bot: bot),
        transitionsBuilder: (_, a, _, child) => FadeTransition(
          opacity: CurvedAnimation(parent: a, curve: Z.ease),
          child: ScaleTransition(
            scale: Tween(begin: .96, end: 1.0).animate(CurvedAnimation(parent: a, curve: Z.ease)),
            child: child,
          ),
        ),
      ),
    );
  }

  @override
  State<LiveCallScreen> createState() => _LiveCallScreenState();
}

class _CallVisual {
  const _CallVisual({
    required this.id,
    required this.kind,
    required this.title,
    required this.subtitle,
    required this.content,
    required this.url,
    required this.mimeType,
  });

  final String id, kind, title, subtitle, content, url, mimeType;

  factory _CallVisual.fromJson(Map<String, dynamic> j) => _CallVisual(
        id: '${j['id'] ?? DateTime.now().microsecondsSinceEpoch}',
        kind: '${j['kind'] ?? 'card'}',
        title: '${j['title'] ?? 'Update'}',
        subtitle: '${j['subtitle'] ?? ''}',
        content: '${j['content'] ?? ''}',
        url: '${j['url'] ?? ''}',
        mimeType: '${j['mimeType'] ?? ''}',
      );
}

class _LiveCallScreenState extends State<LiveCallScreen> with TickerProviderStateMixin {
  static const _audioChannel = MethodChannel('com.zevbot.app/live_call_audio');

  late final AnimationController _orbCtrl;
  late final AnimationController _pulseCtrl;
  final TextEditingController _whisperCtrl = TextEditingController();

  WebSocket? _ws;
  StreamSubscription<dynamic>? _wsSub;
  Timer? _clockTimer;
  int _elapsedSecs = 0;

  String _state = 'connecting';
  String _activeModel = '';
  String _caption = '';
  String _captionRole = '';
  String? _error;

  bool _muted = false;
  bool _speaker = true;
  bool _showCaptions = true;
  bool _showWhisper = false;
  bool _visualsExpanded = true;

  final List<_CallVisual> _visuals = [];
  int _activeVisualIndex = 0;
  double _energy = 0.25;

  String get _botId => '${widget.bot['id'] ?? ''}';
  String get _botName => '${widget.bot['name'] ?? 'ZevBot'}';
  Color get _botColor => Z.parse('${widget.bot['color'] ?? ''}') ?? Z.blue;

  @override
  void initState() {
    super.initState();
    _orbCtrl = AnimationController(vsync: this, duration: const Duration(seconds: 6))..repeat();
    _pulseCtrl = AnimationController(vsync: this, duration: const Duration(milliseconds: 1100))..repeat(reverse: true);
    AppUpdater.instance.setBusy('live_call', true);
    _audioChannel.setMethodCallHandler(_onAudioEvent);
    _startCall();
  }

  @override
  void dispose() {
    _clockTimer?.cancel();
    _wsSub?.cancel();
    _ws?.close();
    _audioChannel.setMethodCallHandler(null);
    _audioChannel.invokeMethod('stopCall').catchError((_) {});
    AppUpdater.instance.setBusy('live_call', false);
    _whisperCtrl.dispose();
    _orbCtrl.dispose();
    _pulseCtrl.dispose();
    super.dispose();
  }

  Future<dynamic> _onAudioEvent(MethodCall call) async {
    if (call.method == 'onMicChunk' && call.arguments is Uint8List) {
      final bytes = call.arguments as Uint8List;
      if (!_muted && _ws != null && _ws!.readyState == WebSocket.open) {
        // The call socket takes microphone PCM as binary frames (same as the web client).
        _ws!.add(bytes);
      }
      if (bytes.length >= 64 && mounted && _state == 'listening') {
        var sum = 0;
        for (var i = 0; i < math.min(bytes.length - 1, 256); i += 4) {
          final sample = (bytes[i] | (bytes[i + 1] << 8)).toSigned(16).abs();
          sum += sample;
        }
        final norm = (sum / 64 / 12000).clamp(0.18, 1.0);
        if ((norm - _energy).abs() > 0.06) {
          setState(() => _energy = norm);
        }
      }
    }
    return null;
  }

  Future<void> _startCall() async {
    setState(() {
      _state = 'connecting';
      _error = null;
    });
    try {
      try {
        await _audioChannel.invokeMethod('startCall');
      } on MissingPluginException {
        // Fallback when native audio channel is unavailable in tests
      }
      final uri = widget.store.api.resolve('/api/voice/call?bot_id=${Uri.encodeQueryComponent(_botId)}');
      final wsUri = uri.replace(scheme: uri.scheme == 'https' ? 'wss' : 'ws');
      final socket = await WebSocket.connect(wsUri.toString(), headers: widget.store.api.authHeaders);
      if (!mounted) {
        await socket.close();
        return;
      }
      _ws = socket;
      _clockTimer = Timer.periodic(const Duration(seconds: 1), (_) {
        if (mounted && _state != 'ended') setState(() => _elapsedSecs++);
      });
      _wsSub = socket.listen(
        _handleServerMessage,
        onError: (e) {
          if (mounted) setState(() => _error = 'Connection interrupted: $e');
        },
        onDone: () {
          if (mounted && _state != 'ended') {
            setState(() => _state = 'ended');
          }
        },
      );
    } catch (e) {
      if (mounted) {
        setState(() {
          _state = 'ended';
          _error = 'Could not start live call: $e';
        });
      }
    }
  }

  void _handleServerMessage(dynamic raw) {
    // Bot speech arrives as binary 24 kHz PCM16 frames.
    if (raw is List<int>) {
      if (raw.isNotEmpty) {
        final bytes = raw is Uint8List ? raw : Uint8List.fromList(raw);
        _audioChannel.invokeMethod('playPcm24k', {'bytes': bytes}).catchError((_) {});
      }
      return;
    }
    if (raw is! String) return;
    Map<String, dynamic> msg;
    try {
      msg = Map<String, dynamic>.from(jsonDecode(raw) as Map);
    } catch (_) {
      return;
    }
    final type = '${msg['type'] ?? ''}';
    switch (type) {
      case 'ready':
        if (mounted) {
          setState(() {
            _activeModel = '${msg['model'] ?? _activeModel}';
            _state = 'listening';
          });
        }
        break;
      case 'state':
        final next = '${msg['state'] ?? _state}';
        if (mounted) {
          setState(() {
            _state = next;
            if (msg['model'] is String && (msg['model'] as String).isNotEmpty) {
              _activeModel = msg['model'] as String;
            }
            _energy = switch (next) {
              'speaking' => 0.85,
              'thinking' => 0.55,
              'switching_model' => 0.45,
              'listening' => 0.32,
              _ => 0.15,
            };
          });
        }
        break;
      case 'audio':
        final b64 = msg['data'] as String?;
        if (b64 != null && b64.isNotEmpty) {
          final bytes = base64Decode(b64);
          _audioChannel.invokeMethod('playPcm24k', {'bytes': bytes}).catchError((_) {});
        }
        break;
      case 'interrupted':
        _audioChannel.invokeMethod('flushPlayback').catchError((_) {});
        if (mounted) setState(() => _state = 'listening');
        break;
      case 'transcript':
        final text = '${msg['text'] ?? ''}'.trim();
        if (text.isNotEmpty && mounted) {
          setState(() {
            _caption = text;
            _captionRole = '${msg['role'] ?? 'bot'}';
          });
        }
        break;
      case 'visual':
        final vis = _CallVisual.fromJson(msg);
        if (mounted) {
          setState(() {
            _visuals.add(vis);
            _activeVisualIndex = _visuals.length - 1;
            _visualsExpanded = true;
          });
        }
        break;
      case 'error':
        if (mounted) {
          setState(() => _error = '${msg['message'] ?? 'Live call error'}');
        }
        break;
    }
  }

  void _toggleMute() {
    setState(() => _muted = !_muted);
    _audioChannel.invokeMethod('setMuted', {'muted': _muted}).catchError((_) {});
  }

  void _toggleSpeaker() {
    setState(() => _speaker = !_speaker);
    _audioChannel.invokeMethod('setSpeaker', {'speaker': _speaker}).catchError((_) {});
  }

  void _interrupt() {
    _audioChannel.invokeMethod('flushPlayback').catchError((_) {});
    if (_ws != null && _ws!.readyState == WebSocket.open) {
      _ws!.add(jsonEncode({'type': 'interrupt'}));
    }
    setState(() => _state = 'listening');
  }

  void _sendWhisper() {
    final text = _whisperCtrl.text.trim();
    if (text.isEmpty || _ws == null || _ws!.readyState != WebSocket.open) return;
    _ws!.add(jsonEncode({'type': 'text', 'text': text}));
    _whisperCtrl.clear();
    setState(() {
      _caption = text;
      _captionRole = 'user';
      _state = 'thinking';
    });
  }

  Future<void> _endCall() async {
    try {
      if (_ws != null && _ws!.readyState == WebSocket.open) {
        _ws!.add(jsonEncode({'type': 'end'}));
        await _ws!.close();
      }
    } catch (_) {}
    await _audioChannel.invokeMethod('stopCall').catchError((_) {});
    if (mounted) Navigator.of(context).pop();
  }

  String get _clockText {
    final m = (_elapsedSecs ~/ 60).toString().padLeft(2, '0');
    final s = (_elapsedSecs % 60).toString().padLeft(2, '0');
    return '$m:$s';
  }

  String get _statusLabel => switch (_state) {
        'connecting' => 'Connecting…',
        'listening' => 'Listening',
        'thinking' => 'Thinking…',
        'speaking' => 'Speaking',
        'switching_model' => 'Switching Live model…',
        'ended' => 'Call ended',
        _ => _state,
      };

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final mq = MediaQuery.of(context);
    final accent = _botColor;
    final hasVisuals = _visuals.isNotEmpty;

    return Scaffold(
      backgroundColor: Z.bgMain,
      body: SafeArea(
        child: Column(
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 10, 16, 6),
              child: Row(
                children: [
                  BotAvatar(
                    id: _botId,
                    color: '${widget.bot['color'] ?? '#2563eb'}',
                    shape: widget.bot['shape'] as String?,
                    working: _state == 'thinking' || _state == 'speaking',
                    size: 36,
                    lift: .3,
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(_botName, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(16.5, weight: FontWeight.w600)),
                        Row(
                          children: [
                            Container(
                              width: 7,
                              height: 7,
                              decoration: BoxDecoration(
                                shape: BoxShape.circle,
                                color: _state == 'ended' ? Z.textDim : const Color(0xFF10B981),
                              ),
                            ),
                            const SizedBox(width: 6),
                            Text('$_statusLabel · $_clockText', style: Z.t(12.5, color: Z.textDim, weight: FontWeight.w500)),
                          ],
                        ),
                      ],
                    ),
                  ),
                  if (_activeModel.isNotEmpty)
                    Container(
                      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                      decoration: BoxDecoration(
                        color: Z.cardHi,
                        borderRadius: BorderRadius.circular(999),
                        border: Border.all(color: Z.line),
                      ),
                      child: Text(
                        _activeModel.replaceAll('-preview', ''),
                        style: Z.t(11, color: Z.textDim, weight: FontWeight.w600),
                      ),
                    ),
                ],
              ),
            ),
            if (_error != null)
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
                child: Container(
                  padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
                  decoration: BoxDecoration(
                    color: const Color(0x1AEF4444),
                    borderRadius: BorderRadius.circular(14),
                    border: Border.all(color: const Color(0x44EF4444)),
                  ),
                  child: Row(
                    children: [
                      Expanded(child: Text(_error!, style: Z.t(13, color: const Color(0xFFDC2626)))),
                      Pressable(
                        onTap: _startCall,
                        child: Text('Retry', style: Z.t(13, weight: FontWeight.w600, color: Z.blue)),
                      ),
                    ],
                  ),
                ),
              ),
            Expanded(
              flex: hasVisuals && _visualsExpanded ? 4 : 7,
              child: Center(
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    AnimatedBuilder(
                      animation: Listenable.merge([_orbCtrl, _pulseCtrl]),
                      builder: (context, _) {
                        final size = hasVisuals && _visualsExpanded ? 156.0 : 220.0;
                        return SizedBox(
                          width: size,
                          height: size,
                          child: CustomPaint(
                            painter: _LiveOrbPainter(
                              phase: _orbCtrl.value * math.pi * 2,
                              pulse: _pulseCtrl.value,
                              energy: _energy,
                              accent: accent,
                              state: _state,
                            ),
                            child: Center(
                              child: BotAvatar(
                                id: _botId,
                                color: '${widget.bot['color'] ?? '#2563eb'}',
                                shape: widget.bot['shape'] as String?,
                                working: _state == 'speaking' || _state == 'thinking',
                                size: hasVisuals && _visualsExpanded ? 64 : 84,
                                lift: .5,
                              ),
                            ),
                          ),
                        );
                      },
                    ),
                    if (_showCaptions && _caption.isNotEmpty) ...[
                      const SizedBox(height: 14),
                      Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 24),
                        child: Container(
                          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
                          decoration: BoxDecoration(
                            color: Z.cardHi,
                            borderRadius: BorderRadius.circular(16),
                            border: Border.all(color: Z.line),
                          ),
                          child: Text(
                            _caption,
                            maxLines: 3,
                            overflow: TextOverflow.ellipsis,
                            textAlign: TextAlign.center,
                            style: Z.t(14, color: _captionRole == 'user' ? Z.textDim : Z.text, height: 1.35),
                          ),
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            ),
            if (hasVisuals)
              Expanded(
                flex: _visualsExpanded ? 5 : 1,
                child: _buildVisualsPanel(),
              ),
            if (_showWhisper)
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 4, 16, 6),
                child: Glass(
                  height: 46,
                  padding: const EdgeInsets.fromLTRB(14, 0, 6, 0),
                  child: Row(
                    children: [
                      Expanded(
                        child: TextField(
                          controller: _whisperCtrl,
                          style: Z.t(14.5),
                          decoration: InputDecoration(
                            hintText: 'Whisper a note or link to $_botName…',
                            hintStyle: Z.t(14, color: Z.textDim),
                            border: InputBorder.none,
                            isDense: true,
                          ),
                          onSubmitted: (_) => _sendWhisper(),
                        ),
                      ),
                      Pressable(
                        onTap: _sendWhisper,
                        semantics: 'Send note',
                        child: Container(
                          width: 34,
                          height: 34,
                          decoration: BoxDecoration(color: Z.blue, shape: BoxShape.circle),
                          alignment: Alignment.center,
                          child: const ZIcon(ZIcons.send, size: 17, color: Colors.white),
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            Padding(
              padding: EdgeInsets.fromLTRB(16, 10, 16, math.max(16, mq.padding.bottom + 8)),
              child: Row(
                mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                children: [
                  _CallControlButton(icon: _muted ? ZIcons.micOff : ZIcons.mic, label: _muted ? 'Unmute' : 'Mute', active: _muted, onTap: _toggleMute),
                  _CallControlButton(icon: ZIcons.stop, label: 'Interrupt', onTap: _interrupt),
                  _CallControlButton(icon: ZIcons.keyboard, label: 'Whisper', active: _showWhisper, onTap: () => setState(() => _showWhisper = !_showWhisper)),
                  _CallControlButton(icon: ZIcons.captions, label: 'Captions', active: _showCaptions, onTap: () => setState(() => _showCaptions = !_showCaptions)),
                  _CallControlButton(icon: ZIcons.volume, label: _speaker ? 'Speaker' : 'Earpiece', active: _speaker, onTap: _toggleSpeaker),
                  _CallControlButton(icon: ZIcons.phoneOff, label: 'End call', danger: true, onTap: _endCall),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildVisualsPanel() {
    final current = _visuals[_activeVisualIndex.clamp(0, _visuals.length - 1)];
    return Container(
      margin: const EdgeInsets.fromLTRB(14, 4, 14, 6),
      decoration: BoxDecoration(
        color: Z.card,
        borderRadius: BorderRadius.circular(20),
        border: Border.all(color: Z.line),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 8, 8, 6),
            child: Row(
              children: [
                Expanded(
                  child: SingleChildScrollView(
                    scrollDirection: Axis.horizontal,
                    child: Row(
                      children: [
                        for (var i = 0; i < _visuals.length; i++)
                          Pressable(
                            onTap: () => setState(() {
                              _activeVisualIndex = i;
                              _visualsExpanded = true;
                            }),
                            child: Container(
                              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                              margin: const EdgeInsets.only(right: 6),
                              decoration: BoxDecoration(
                                color: i == _activeVisualIndex ? Z.accentSoft : Z.cardHi,
                                borderRadius: BorderRadius.circular(999),
                                border: Border.all(color: i == _activeVisualIndex ? Z.blue : Z.line),
                              ),
                              child: Text(
                                _visuals[i].title,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: Z.t(12, weight: FontWeight.w600, color: i == _activeVisualIndex ? Z.blue : Z.text),
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
                ),
                if (current.content.isNotEmpty)
                  Tooltip(
                    message: 'Copy',
                    child: Pressable(
                      onTap: () => Clipboard.setData(ClipboardData(text: current.content)),
                      child: Padding(padding: const EdgeInsets.all(6), child: ZIcon(ZIcons.copy, size: 17, color: Z.textDim)),
                    ),
                  ),
                if (current.url.isNotEmpty && !current.url.startsWith('data:'))
                  Tooltip(
                    message: 'Open',
                    child: Pressable(
                      onTap: () {
                        final target = current.url.startsWith('http')
                            ? Uri.tryParse(current.url)
                            : widget.store.api.resolve(current.url);
                        if (target != null) launchUrl(target, mode: LaunchMode.externalApplication);
                      },
                      child: Padding(padding: const EdgeInsets.all(6), child: ZIcon(ZIcons.expand, size: 17, color: Z.textDim)),
                    ),
                  ),
                Tooltip(
                  message: _visualsExpanded ? 'Collapse' : 'Expand',
                  child: Pressable(
                    onTap: () => setState(() => _visualsExpanded = !_visualsExpanded),
                    child: Padding(
                      padding: const EdgeInsets.all(6),
                      child: ZIcon(_visualsExpanded ? ZIcons.chevronDown : ZIcons.chevron, size: 17, color: Z.textDim),
                    ),
                  ),
                ),
              ],
            ),
          ),
          if (_visualsExpanded)
            Expanded(
              child: SingleChildScrollView(
                padding: const EdgeInsets.fromLTRB(14, 0, 14, 12),
                child: _buildVisualBody(current),
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildVisualBody(_CallVisual v) {
    if (v.kind == 'image' && v.url.isNotEmpty) {
      if (v.url.startsWith('data:image/') && v.url.contains(',')) {
        final b64 = v.url.substring(v.url.indexOf(',') + 1);
        return ClipRRect(borderRadius: BorderRadius.circular(14), child: Image.memory(base64Decode(b64), fit: BoxFit.contain));
      }
      final imgUrl = v.url.startsWith('http') ? v.url : widget.store.api.resolve('${v.url}?inline=true').toString();
      return ClipRRect(
        borderRadius: BorderRadius.circular(14),
        child: Image.network(imgUrl, headers: widget.store.api.authHeaders, fit: BoxFit.contain),
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (v.subtitle.isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(bottom: 6),
            child: Text(v.subtitle, style: Z.t(12, color: Z.textDim, weight: FontWeight.w500)),
          ),
        if (v.content.isNotEmpty)
          Markdown(v.content, document: true)
        else if (v.url.isNotEmpty)
          Text(v.url, style: Z.t(13, color: Z.blue)),
      ],
    );
  }
}

class _CallControlButton extends StatelessWidget {
  const _CallControlButton({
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
    final bg = danger ? const Color(0xFFEF4444) : active ? Z.blue : Z.cardHi;
    final fg = (danger || active) ? Colors.white : Z.text;
    return Tooltip(
      message: label,
      child: Pressable(
        onTap: onTap,
        semantics: label,
        child: Container(
          width: 48,
          height: 48,
          decoration: BoxDecoration(
            color: bg,
            shape: BoxShape.circle,
            border: danger || active ? null : Border.all(color: Z.line),
          ),
          alignment: Alignment.center,
          child: ZIcon(icon, size: 20, color: fg),
        ),
      ),
    );
  }
}

class _LiveOrbPainter extends CustomPainter {
  _LiveOrbPainter({
    required this.phase,
    required this.pulse,
    required this.energy,
    required this.accent,
    required this.state,
  });

  final double phase, pulse, energy;
  final Color accent;
  final String state;

  @override
  void paint(Canvas canvas, Size size) {
    final center = size.center(Offset.zero);
    final baseR = size.width * 0.34;

    for (var ring = 2; ring >= 0; ring--) {
      final amp = (6.0 + energy * 16.0) * (1 + ring * 0.35);
      final r = baseR + ring * 16.0 + pulse * amp * 0.55;
      final path = Path();
      const steps = 48;
      for (var i = 0; i <= steps; i++) {
        final theta = (i / steps) * math.pi * 2;
        final wobble = math.sin(theta * 3 + phase + ring) * (energy * 5.0) +
            math.cos(theta * 2 - phase * 1.4 + ring) * (energy * 3.5);
        final rr = r + wobble;
        final pt = Offset(center.dx + math.cos(theta) * rr, center.dy + math.sin(theta) * rr);
        if (i == 0) {
          path.moveTo(pt.dx, pt.dy);
        } else {
          path.lineTo(pt.dx, pt.dy);
        }
      }
      path.close();
      final paint = Paint()
        ..color = accent.withValues(alpha: (0.14 - ring * 0.035).clamp(0.03, 0.22))
        ..style = PaintingStyle.fill;
      canvas.drawPath(path, paint);
    }
  }

  @override
  bool shouldRepaint(_LiveOrbPainter old) =>
      old.phase != phase || old.pulse != pulse || old.energy != energy || old.state != state || old.accent != accent;
}
