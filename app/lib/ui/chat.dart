import 'dart:async';
import 'dart:convert';
import 'dart:io' show File, WebSocket;
import 'dart:math';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:image_picker/image_picker.dart';
import 'package:intl/intl.dart' hide TextDirection;
import 'package:flutter_svg/flutter_svg.dart';
import 'package:material_ui/material_ui.dart';

import '../api.dart';
import '../avatar.dart';
import '../desktop/desktop_controller.dart';
import '../glass.dart';
import '../markdown.dart';
import '../store.dart';
import '../theme.dart';
import '../updater.dart';
import 'agents.dart';
import 'common.dart';
import 'desktop_sidebar.dart' show DesktopSidebar;
import 'live_call.dart';
import 'list.dart' show MeAvatar;
import 'pdf_reader.dart';
import 'previews.dart';
import 'report.dart';
import 'save.dart';
import 'video.dart';

const attachedLine = 'Attached workspace files:\n';
final _imageName = RegExp(r'\.(png|jpe?g|gif|webp|bmp)$', caseSensitive: false);
final _videoName = RegExp(r'\.(mp4|m4v|mov|webm|mkv|3gp)$', caseSensitive: false);
final _audioName = RegExp(r'\.(mp3|m4a|wav|ogg|opus|aac|flac)$', caseSensitive: false);
final _libraryPath = RegExp(r'^\.zev-files/([^/]+)/(sent|received)/([0-9a-f]{32})/(.+)$');

String fileUrl(String bot, String direction, String id) => '/api/bots/${Uri.encodeComponent(bot)}/files/${Uri.encodeComponent(direction)}/${Uri.encodeComponent(id)}';

/// A file named in a message, as the web renderUserText reads it.
class SentFile {
  const SentFile(this.url, this.name);
  final String url, name;
  bool get image => _imageName.hasMatch(name);
  bool get video => _videoName.hasMatch(name);
  bool get audio => _audioName.hasMatch(name);
}

ImageProvider netImage(Store s, SentFile f) => NetworkImage(s.api.resolve('${f.url}?inline=true').toString(), headers: s.api.authHeaders);

/// Pictures open large; a swipe goes to the next or previous one, pinch zooms.
void showGallery(BuildContext context, Store s, List<GalleryItem> items, int start, {void Function(GalleryItem)? onReply}) {
  if (items.isEmpty) return;
  showGeneralDialog(
    context: context,
    barrierDismissible: true,
    barrierLabel: 'Close',
    barrierColor: const Color(0xF0000000),
    transitionDuration: const Duration(milliseconds: 150),
    transitionBuilder: (context, a, _, child) => FadeTransition(
      opacity: CurvedAnimation(parent: a, curve: Z.ease),
      child: ScaleTransition(scale: Tween(begin: .94, end: 1.0).animate(CurvedAnimation(parent: a, curve: Z.ease)), child: child),
    ),
    pageBuilder: (context, _, _) => _Gallery(store: s, items: items, start: start, onReply: onReply, onDownload: (f) => saveToPhone(context, s.api, f.url, f.name)),
  );
}

/// Opens any file a bot sent: pictures, video, sound, PDF and text inside the app, and the rest
/// (Word, Excel, zip…) in whichever app on the phone reads it.
void openFile(BuildContext context, Store s, SentFile f) {
  if (f.image) return showGallery(context, s, [GalleryItem(netImage(s, f), f.name, file: f)], 0);
  if (!f.video && !f.audio && !readable(f.name)) {
    openElsewhere(context, s.api, f.url, f.name);
    return;
  }
  Navigator.of(context).push(PageRouteBuilder(
    transitionDuration: const Duration(milliseconds: 150),
    reverseTransitionDuration: const Duration(milliseconds: 150),
    pageBuilder: (context, _, _) {
      void save() => saveToPhone(context, s.api, f.url, f.name);
      if (f.video || f.audio) return VideoPage(url: s.api.resolve('${f.url}?inline=true'), headers: s.api.authHeaders, name: f.name, audio: f.audio, onDownload: save);
      return pdfViewable(f.name)
          ? PdfReader(name: f.name, load: () => s.api.download(f.url), onDownload: save)
          : FileReader(name: f.name, load: () => s.api.download(f.url), onDownload: save);
    },
    transitionsBuilder: (_, a, _, child) => FadeTransition(opacity: CurvedAnimation(parent: a, curve: Z.ease), child: child),
  ));
}

/// Splits a message into its text and the files listed after "Attached workspace files:".
(String, List<SentFile>) splitAttachments(String text) {
  int at;
  if (text.startsWith(attachedLine)) {
    at = 0;
  } else {
    final i = text.indexOf('\n$attachedLine');
    if (i < 0) return (text, const []);
    at = i + 1;
  }
  final files = <SentFile>[];
  for (final line in text.substring(at + attachedLine.length).split('\n')) {
    try {
      final path = jsonDecode(line);
      final m = path is String ? _libraryPath.firstMatch(path) : null;
      if (m != null) files.add(SentFile(fileUrl(m[1]!, m[2]!, m[3]!), m[4]!));
    } catch (_) {}
  }
  return (text.substring(0, at).trim(), files);
}

/// The time line between messages more than 30 minutes apart (web when()).
String whenLabel(num at) {
  final d = DateTime.fromMillisecondsSinceEpoch(at.toInt());
  final now = DateTime.now();
  final days = DateTime(now.year, now.month, now.day).difference(DateTime(d.year, d.month, d.day)).inHours ~/ 24;
  final time = DateFormat.jm().format(d);
  if (days == 0) return 'Today $time';
  if (days == 1) return 'Yesterday $time';
  return '${DateFormat.MMMd().format(d)} $time';
}

Color botAccent(Json? b) => Z.accentFor('${b?['color'] ?? ''}');

/// The bot's colour for buttons and accents, or the app accent when that colour would
/// barely show on the background (a near-white bot in light mode, near-black in dark).
Color botTint(Json? b) {
  final c = botAccent(b);
  final l = c.computeLuminance();
  // Very light or very dark bot colours (ZevBot's own white orb) use the app's green, as in the prototype.
  return l > .72 || (Z.isDark && l < .03) ? Z.accent : c;
}

/// Who wrote a message (web senderName).
String senderName(Store s, Json m) {
  if (m['role'] == 'user') {
    final n = '${s.me['name'] ?? ''}';
    return n.isEmpty ? 'You' : n;
  }
  if (m['fromBot'] != null && m['role'] != 'peer_reply') return '${s.bot(m['fromBot'] as String?)?['name'] ?? 'another Bot'}';
  return '${s.bot(m['botId'] as String?)?['name'] ?? 'Bot'}';
}

/// The centered tag for another Bot's message: "Message from Writer · 9:07 AM".
String peerLabel(Store s, Json m) {
  final at = m['at'] is num ? DateFormat.jm().format(DateTime.fromMillisecondsSinceEpoch((m['at'] as num).toInt())) : '';
  // The first line of a call's message names it: "Voice call, 5 min".
  if (m['role'] == 'call') {
    final title = '${m['text'] ?? ''}'.split('\n').first.replaceAll('*', '').trim();
    return '${title.isEmpty ? 'Voice call' : title}${at.isEmpty ? '' : ' · $at'}';
  }
  if (m['role'] == 'agent') {
    final q = m['question'] is Map ? m['question'] as Map : const {};
    const end = {'failed': 'stopped with a problem', 'stopped': 'was stopped'};
    return 'Sub-agent ${end[q['status']] ?? 'finished'}: ${q['title'] ?? 'task'}${at.isEmpty ? '' : ' · $at'}';
  }
  if (m['role'] == 'peer_reply') return 'Reply to ${s.bot(m['fromBot'] as String?)?['name'] ?? 'another Bot'}${at.isEmpty ? '' : ' · $at'}';
  return '${m['role'] == 'reply' ? 'Reply' : 'Message'} from ${senderName(s, m)}${at.isEmpty ? '' : ' · $at'}';
}

final _quoteBlock = RegExp(r'^(?:> .*(?:\n|$))+');

/// A message's own words: without the files list and without a quote it carries itself.
String ownWords(String text) {
  final body = text.startsWith(attachedLine) ? '' : text.split('\n$attachedLine')[0];
  return body.replaceFirst(RegExp(r'^(?:> .*\n)+\n?'), '').trim();
}

/// A reply's quote of the message it answers (web quoteOf), at most about 400 characters.
String quoteOf(String name, String text) {
  final own = ownWords(text);
  final t = own.isEmpty ? '(files)' : own;
  final cut = t.length > 400 ? '${t.substring(0, 400).trimRight()}…' : t;
  final lines = cut.split('\n').where((l) => l.trim().isNotEmpty).toList();
  return [for (var i = 0; i < lines.length; i++) i == 0 ? '> **$name:** ${lines[i]}' : '> ${lines[i]}'].join('\n');
}

/// Splits the owner's text into a quote on top (a reply) and their own words.
(List<String>, String) splitQuote(String text) {
  final m = _quoteBlock.firstMatch(text);
  if (m == null) return (const [], text);
  final lines = m[0]!.trimRight().split('\n').map((l) => l.length > 2 ? l.substring(2) : '').where((l) => l.trim().isNotEmpty).toList();
  return (lines, text.substring(m[0]!.length).replaceFirst(RegExp(r'^\n+'), ''));
}

class _Upload {
  _Upload(this.name, this.total, {this.thumb});
  final String name;
  final int total;
  final Uint8List? thumb;
  int sent = 0;
}

/// One picture in the gallery: from the server (a sent file) or from memory (an attachment).
class GalleryItem {
  const GalleryItem(this.image, this.name, {this.file, this.title, this.message});
  final ImageProvider image;
  final String name;
  final SentFile? file;

  /// What the bot wrote with it, and the message it came in (for Reply).
  final String? title;
  final Json? message;
  String get label => title == null || title!.isEmpty ? name : title!;
}

/// The chat (web `main.chat`): transparent header with the back button and the Bot pill,
/// pinned bar, messages, the progress row, the scroll-down button and the glass composer.
class ChatScreen extends StatefulWidget {
  const ChatScreen({super.key, required this.store, required this.onBack, required this.onDetails, required this.onOpenScreen});
  final Store store;

  /// Back to the Bot list (phones). Wide screens show the list beside the chat and pass null.
  final VoidCallback? onBack;
  final VoidCallback onDetails, onOpenScreen;

  @override
  State<ChatScreen> createState() => _ChatScreenState();
}

class _ChatScreenState extends State<ChatScreen> {
  final _input = TextEditingController();
  final _inputFocus = FocusNode();
  final _fieldKey = GlobalKey();
  final _scroll = ScrollController();
  final Map<String, List<Json>> _attachments = {};
  final Map<String, List<_Upload>> _uploads = {};
  final Map<String, Uint8List> _thumbs = {};
  final Map<String, Json> _replies = {};
  final Map<String, Set<Object>> _drawn = {};

  /// Only the newest messages become rows, more as the owner scrolls up. Every small change
  /// goes through all rows, which with thousands of messages made the app stutter.
  static const _page0 = 150;
  int _shown = _page0;
  String? _shownChat;
  bool _older = false;
  String? _drawnChat;
  String? _draftBotId;
  Timer? _draftTimer;
  bool _restoringDraft = false;
  int _chatEnter = 0;
  bool _showDown = false;
  bool _expanded = false;
  double _composerH = 62;
  static const _voiceChannel = MethodChannel('com.zevbot.app/voice_typing');
  String _voiceState = 'idle'; // idle | recording | cleaning
  bool _voiceLiveMode = false;
  String _voiceLiveText = '';
  double _voiceLastRms = 0;
  Timer? _voiceTimer;
  DateTime? _voiceStartedAt;
  int _voiceSec = 0;
  int _voiceTick = 0;
  double _voicePeak = .06;
  // Growable: every tick drops the oldest bar and adds the newest.
  final List<double> _voiceLevels = List<double>.filled(16, 0.12, growable: true);
  // Gemini Live voice typing: the phone streams 16 kHz PCM, the server relays it to Gemini with
  // the key from Settings > APIs and sends each phrase back cleaned into Roman Urdu or English.
  bool _voiceGemini = false;
  WebSocket? _liveWs;
  int _liveGen = 0;
  bool _liveReady = false;
  bool _liveFailed = false;
  String? _liveDoneText;
  Completer<void>? _liveDone;
  DateTime? _liveStartedAt;
  String _liveInterim = '';
  final List<Uint8List> _liveQueue = [];
  final Map<int, List<String>> _liveSegs = {};
  double _fieldWidth = 200;

  Store get s => widget.store;

  @override
  void initState() {
    super.initState();
    _scroll.addListener(() {
      final show = _scroll.hasClients && _scroll.offset > 80;
      if (show != _showDown) setState(() => _showDown = show);
      // Near the oldest message drawn: draw some more.
      if (_older && _scroll.hasClients && _scroll.position.extentAfter < 1500) setState(() => _shown += _page0);
    });
    _inputFocus.addListener(() => setState(() {}));
    _input.addListener(_fit);
    _input.addListener(_onDraftChanged);
    s.addListener(_onStoreChange);
    s.prefill.addListener(_prefill);
    _voiceChannel.setMethodCallHandler((call) async {
      if (!mounted) return;
      if (call.method == 'onPartial') {
        final t = (call.arguments is String) ? (call.arguments as String).trim() : '';
        if (_voiceState == 'recording' && t != _voiceLiveText) {
          _heardWords();
          setState(() => _voiceLiveText = t);
        }
      } else if (call.method == 'onSpeechEnded') {
        // The phone's recogniser gave up: keep what was said instead of listening to nothing.
        if (_voiceState == 'recording' && !_voiceGemini) _finishVoiceTyping();
      } else if (call.method == 'onPcm') {
        final data = call.arguments;
        if (data is Uint8List) _livePcm(data);
      } else if (call.method == 'onRms') {
        final v = (call.arguments is num) ? (call.arguments as num).toDouble().clamp(0.0, 1.0) : 0.0;
        _voiceLastRms = v;
      }
    });
    _syncDraftFor(s.activeId);
  }

  String _draftKey(String botId) => 'zev_draft_$botId';

  void _saveDraftNow(String? botId, String text) {
    if (botId == null || botId.isEmpty) return;
    final prefs = s.prefs;
    if (prefs == null) return;
    if (text.trim().isEmpty) {
      prefs.remove(_draftKey(botId));
    } else {
      prefs.setString(_draftKey(botId), text);
    }
  }

  void _onDraftChanged() {
    if (_restoringDraft) return;
    final botId = _draftBotId ?? s.activeId;
    if (botId == null) return;
    final text = _input.text;
    _draftTimer?.cancel();
    _draftTimer = Timer(const Duration(milliseconds: 250), () => _saveDraftNow(botId, text));
  }

  void _onStoreChange() {
    if (s.activeId != _draftBotId) _syncDraftFor(s.activeId);
  }

  void _syncDraftFor(String? nextBotId) {
    if (_draftBotId != null && _draftBotId != nextBotId) {
      _draftTimer?.cancel();
      _saveDraftNow(_draftBotId, _input.text);
    }
    _draftBotId = nextBotId;
    if (nextBotId == null) return;
    final saved = s.prefs?.getString(_draftKey(nextBotId)) ?? '';
    if (_input.text == saved) return;
    _restoringDraft = true;
    try {
      _input.value = TextEditingValue(
        text: saved,
        selection: TextSelection.collapsed(offset: saved.length),
      );
    } finally {
      _restoringDraft = false;
    }
  }

  /// The composer grows to full width, buttons on their own row below, a little before the
  /// text would wrap onto a second line; it goes back once the text is short again.
  void _fit() {
    final text = _input.text;
    bool expand;
    if (text.isEmpty) {
      expand = false;
    } else if (text.contains('\n')) {
      expand = true;
    } else {
      final tp = TextPainter(text: TextSpan(text: text, style: Z.t(16, height: 1.5)), textDirection: TextDirection.ltr, textScaler: MediaQuery.textScalerOf(context), maxLines: 1)..layout();
      final w = tp.width;
      tp.dispose();
      expand = _expanded ? w > _fieldWidth * .7 : w > _fieldWidth - 18;
    }
    if (expand != _expanded) setState(() => _expanded = expand);
  }

  void _prefill() {
    final text = s.prefill.value;
    if (text == null) return;
    s.prefill.value = null;
    _input.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
    _inputFocus.requestFocus();
  }

  @override
  void dispose() {
    _voiceTimer?.cancel();
    if (_voiceState == 'recording') {
      _voiceChannel.invokeMethod('cancelRecording').catchError((_) {});
    }
    _draftTimer?.cancel();
    _saveDraftNow(_draftBotId ?? s.activeId, _input.text);
    s.removeListener(_onStoreChange);
    _voiceChannel.setMethodCallHandler(null);
    _voiceTimer?.cancel();
    if (_voiceGemini) {
      _closeLiveSocket();
      _voiceChannel.invokeMethod('cancelPcmStream').catchError((_) {});
    } else if (_voiceState != 'idle') {
      _voiceChannel.invokeMethod(_voiceLiveMode ? 'cancelLiveSpeech' : 'cancelRecording').catchError((_) {});
    }
    s.prefill.removeListener(_prefill);
    _input.dispose();
    _inputFocus.dispose();
    _scroll.dispose();
    super.dispose();
  }

  String _formatVoiceTime(int sec) {
    final m = sec ~/ 60;
    final rem = sec % 60;
    return '$m:${rem.toString().padLeft(2, '0')}';
  }

  Uri? _liveUri() {
    try {
      final u = s.api.resolve('/api/voice-live');
      if (u.scheme != 'https' && u.scheme != 'http') return null;
      return u.replace(scheme: u.scheme == 'https' ? 'wss' : 'ws');
    } catch (_) {
      return null;
    }
  }

  String _liveJoined() {
    final keys = _liveSegs.keys.toList()..sort();
    final parts = <String>[
      for (final k in keys) (_liveSegs[k]![1].isNotEmpty ? _liveSegs[k]![1] : _liveSegs[k]![0]).trim(),
      _liveInterim.trim(),
    ];
    return parts.where((p) => p.isNotEmpty).join(' ');
  }

  /// New words are proof of speech: the wave moves even on phones that report no sound level.
  void _heardWords() => _voiceLastRms = max(_voiceLastRms, .45 + Random().nextDouble() * .4);

  void _liveShow() {
    if (!mounted || _voiceState != 'recording') return;
    final t = _liveJoined();
    if (t != _voiceLiveText) setState(() => _voiceLiveText = t);
  }

  void _livePcm(Uint8List pcm) {
    if (!_voiceGemini || _liveFailed) return;
    final ws = _liveWs;
    if (_liveReady && ws != null) {
      try {
        ws.add(pcm);
      } catch (_) {
        _liveFail();
      }
    } else if (_liveQueue.length < 300) {
      _liveQueue.add(pcm);
    }
  }

  /// Starts the phone's raw mic stream and the live connection. False when the device or the
  /// server can't do it, so the older voice typing starts instead.
  Future<bool> _startGeminiVoice() async {
    final uri = _liveUri();
    if (uri == null) return false;
    try {
      await _voiceChannel.invokeMethod<String>('startPcmStream');
    } on PlatformException catch (e) {
      if (e.code == 'PERMISSION_DENIED') rethrow;
      return false;
    } catch (_) {
      return false;
    }
    _voiceGemini = true;
    _liveReady = false;
    _liveFailed = false;
    _liveDoneText = null;
    _liveDone = null;
    _liveInterim = '';
    _liveQueue.clear();
    _liveSegs.clear();
    _liveStartedAt = DateTime.now();
    unawaited(_connectLive(uri));
    return true;
  }

  Future<void> _connectLive(Uri uri) async {
    final gen = ++_liveGen;
    try {
      final ws = await WebSocket.connect(
        uri.toString(),
        headers: {...s.api.authHeaders, 'Origin': s.api.origin},
      ).timeout(const Duration(seconds: 8));
      if (gen != _liveGen) {
        ws.close();
        return;
      }
      _liveWs = ws;
      ws.listen(
        (data) {
          if (gen == _liveGen) _onLive(data);
        },
        onDone: () {
          if (gen == _liveGen && _liveDoneText == null) _liveFail();
        },
        onError: (_) {
          if (gen == _liveGen) _liveFail();
        },
        cancelOnError: true,
      );
    } catch (_) {
      if (gen == _liveGen) _liveFail();
    }
  }

  void _onLive(dynamic data) {
    if (data is! String) return;
    Map m;
    try {
      m = jsonDecode(data) as Map;
    } catch (_) {
      return;
    }
    final seq = (m['seq'] is num) ? (m['seq'] as num).toInt() : _liveSegs.length + 1;
    switch (m['type']) {
      case 'ready':
        _liveReady = true;
        for (final pcm in _liveQueue) {
          _liveWs?.add(pcm);
        }
        _liveQueue.clear();
      case 'interim':
        _liveInterim = '${m['text'] ?? ''}';
        _liveShow();
      case 'final':
        _liveSegs[seq] = ['${m['text'] ?? ''}', ''];
        _liveInterim = '';
        _liveShow();
      case 'clean':
        final seg = _liveSegs[seq];
        if (seg != null) seg[1] = '${m['text'] ?? ''}';
        _liveShow();
      case 'done':
        _liveDoneText = '${m['text'] ?? ''}'.trim();
        final d = _liveDone;
        if (d != null && !d.isCompleted) d.complete();
      case 'error':
        if (m['code'] == 'limit') {
          if (_voiceState == 'recording') _finishVoiceTyping();
          return;
        }
        _liveFail(noKey: m['code'] == 'no_key');
    }
  }

  void _closeLiveSocket() {
    _liveGen++;
    final ws = _liveWs;
    _liveWs = null;
    try {
      ws?.close();
    } catch (_) {}
  }

  /// Live failed. Right at the start (no Gemini key, no connection) the phone's own live speech
  /// takes over; later on, the recording made alongside goes to the recorded voice typing.
  void _liveFail({bool noKey = false}) {
    if (_liveFailed || !_voiceGemini) return;
    _liveFailed = true;
    _closeLiveSocket();
    final d = _liveDone;
    if (d != null && !d.isCompleted) d.complete();
    final early = !_liveReady &&
        _liveStartedAt != null &&
        DateTime.now().difference(_liveStartedAt!) < const Duration(milliseconds: 1500);
    if ((early || noKey) && _voiceState == 'recording') _switchToNativeVoice();
  }

  Future<void> _switchToNativeVoice() async {
    _voiceGemini = false;
    try {
      await _voiceChannel.invokeMethod('cancelPcmStream');
    } catch (_) {}
    if (!mounted || _voiceState != 'recording') return;
    try {
      await _voiceChannel.invokeMethod('startLiveSpeech');
      if (mounted) {
        setState(() {
          _voiceLiveMode = true;
          _voiceLiveText = '';
        });
      }
      return;
    } catch (_) {}
    try {
      AppUpdater.instance.setBusy('recording', true);
      await _voiceChannel.invokeMethod<String>('startRecording');
      if (mounted) setState(() => _voiceLiveMode = false);
    } catch (_) {
      _voiceTimer?.cancel();
      if (!mounted) return;
      setState(() => _voiceState = 'idle');
      toast(context, 'Voice typing is unavailable on this device.');
    }
  }

  Future<void> _finishGeminiVoice() async {
    String? path;
    try {
      path = await _voiceChannel.invokeMethod<String>('stopPcmStream');
    } catch (_) {}
    // Let the last audio chunks from the phone reach the socket before saying stop.
    await Future<void>.delayed(const Duration(milliseconds: 80));
    String? text;
    final ws = _liveWs;
    if (!_liveFailed && _liveReady && ws != null) {
      final done = Completer<void>();
      _liveDone = done;
      try {
        ws.add(jsonEncode({'type': 'stop'}));
        await done.future.timeout(const Duration(seconds: 18), onTimeout: () {});
      } catch (_) {}
      if (!_liveFailed) {
        final t = (_liveDoneText ?? _liveJoined()).trim();
        if (t.isNotEmpty) text = t;
      }
    }
    _closeLiveSocket();
    _voiceGemini = false;
    if (text != null) {
      if (path != null) {
        try {
          await File(path).delete();
        } catch (_) {}
      }
      _voiceTimer?.cancel();
      if (!mounted) return;
      setState(() {
        _voiceState = 'idle';
        _voiceLiveText = '';
      });
      _insertVoiceText(text);
      return;
    }
    await _sendRecording(path, 'audio/wav', heard: _liveJoined());
  }

  Future<void> _startVoiceTyping() async {
    if (_voiceState != 'idle') return;
    bool liveMode = false;
    bool gemini = false;
    try {
      gemini = await _startGeminiVoice();
    } on PlatformException catch (e) {
      if (e.code == 'PERMISSION_DENIED') {
        if (!mounted) return;
        toast(context, 'Microphone permission denied.');
        return;
      }
    }
    if (gemini) {
      liveMode = true;
    } else {
    try {
      await _voiceChannel.invokeMethod('startLiveSpeech');
      liveMode = true;
    } on PlatformException catch (e) {
      if (e.code == 'PERMISSION_DENIED') {
        if (!mounted) return;
        toast(context, 'Microphone permission denied.');
        return;
      }
      try {
        await _voiceChannel.invokeMethod<String>('startRecording');
        liveMode = false;
      } on PlatformException catch (e2) {
        if (!mounted) return;
        toast(context, e2.code == 'PERMISSION_DENIED' ? 'Microphone permission denied.' : (e2.message ?? 'Could not start voice typing.'));
        return;
      } catch (_) {
        if (!mounted) return;
        toast(context, 'Voice typing is unavailable on this device.');
        return;
      }
    } catch (_) {
      try {
        await _voiceChannel.invokeMethod<String>('startRecording');
        liveMode = false;
      } catch (_) {
        if (!mounted) return;
        toast(context, 'Voice typing is unavailable on this device.');
        return;
      }
    }
    }
    if (!mounted) return;
    Haptic.light();
    setState(() {
      _voiceLiveMode = liveMode;
      _voiceLiveText = '';
      _voiceLastRms = 0;
      _voiceState = 'recording';
      _voiceStartedAt = DateTime.now();
      _voiceSec = 0;
      _voiceTick = 0;
      _voicePeak = .06;
      for (var i = 0; i < _voiceLevels.length; i++) {
        _voiceLevels[i] = 0.14;
      }
    });
    _voiceTimer?.cancel();
    _voiceTimer = Timer.periodic(const Duration(milliseconds: 65), (_) async {
      if (!mounted || _voiceState == 'idle') {
        _voiceTimer?.cancel();
        return;
      }
      _voiceTick++;
      if (_voiceState == 'recording') {
        double amp = 0.12;
        if (_voiceLiveMode) {
          // The phone's own recogniser reports a little sound even in a silent room.
          amp = _voiceGemini ? _voiceLastRms : max(0, _voiceLastRms - .1);
          _voiceLastRms *= .85;
        } else {
          try {
            final v = await _voiceChannel.invokeMethod<num>('getAmplitude');
            if (v != null) amp = v.toDouble().clamp(0.0, 1.0);
          } catch (_) {}
        }
        if (!mounted || _voiceState != 'recording') return;
        // Phones differ a lot in how loud the microphone is: the wave fills by this voice's own
        // loudest moment, and a quiet room stays low.
        _voicePeak = max(max(_voicePeak * .996, amp), .06);
        final boosted = (0.12 + pow(amp / _voicePeak, 0.65) * 0.88).toDouble().clamp(0.12, 1.0);
        setState(() {
          _voiceLevels.removeAt(0);
          _voiceLevels.add(boosted);
          if (_voiceStartedAt != null) {
            _voiceSec = DateTime.now().difference(_voiceStartedAt!).inSeconds;
          }
        });
      } else if (_voiceState == 'cleaning') {
        if (!mounted) return;
        setState(() {});
      }
    });
  }

  Future<void> _cancelVoiceTyping() async {
    _voiceTimer?.cancel();
    _voiceTimer = null;
    if (_voiceGemini) {
      _voiceGemini = false;
      _closeLiveSocket();
      try {
        await _voiceChannel.invokeMethod('cancelPcmStream');
      } catch (_) {}
    } else {
      try {
        await _voiceChannel.invokeMethod(_voiceLiveMode ? 'cancelLiveSpeech' : 'cancelRecording');
      } catch (_) {}
    }
    if (!mounted) return;
    setState(() {
      _voiceState = 'idle';
      _voiceLiveText = '';
    });
  }

  void _insertVoiceText(String text) {
    final existing = _input.text;
    final sep = existing.isNotEmpty && !RegExp(r'\s$').hasMatch(existing) ? ' ' : '';
    final combined = '$existing$sep$text';
    _input.value = TextEditingValue(
      text: combined,
      selection: TextSelection.collapsed(offset: combined.length),
    );
    _saveDraftNow(_draftBotId ?? s.activeId, combined);
    _fit();
    _inputFocus.requestFocus();
  }

  Future<void> _finishVoiceTyping() async {
    if (_voiceState != 'recording') return;
    setState(() => _voiceState = 'cleaning');

    if (_voiceGemini) {
      await _finishGeminiVoice();
      return;
    }

    if (_voiceLiveMode) {
      String spoken = _voiceLiveText.trim();
      try {
        final finalNative = await _voiceChannel.invokeMethod<String>('stopLiveSpeech');
        if (finalNative != null && finalNative.trim().isNotEmpty) {
          final candidate = finalNative.trim();
          final candWords = candidate.split(RegExp(r'\s+')).length;
          final liveWords = spoken.isEmpty ? 0 : spoken.split(RegExp(r'\s+')).length;
          if (candWords >= liveWords || candidate.length >= spoken.length) {
            spoken = candidate;
          }
        }
      } catch (_) {}
      if (spoken.isEmpty) {
        _voiceTimer?.cancel();
        if (mounted) {
          setState(() {
            _voiceState = 'idle';
            _voiceLiveText = '';
          });
          toast(context, 'No speech detected.');
        }
        return;
      }
      var text = '';
      var note = '';
      try {
        final res = await s
            .call('POST', '/api/voice-typing/clean', {'text': spoken})
            .timeout(const Duration(seconds: 60));
        if (res is Map && res['text'] is String) text = (res['text'] as String).trim();
      } catch (e) {
        if (e is! LoginRequired) note = 'Could not polish the text, so it is as it was heard.';
      }
      _voiceTimer?.cancel();
      if (!mounted) return;
      setState(() {
        _voiceState = 'idle';
        _voiceLiveText = '';
      });
      // Whatever goes wrong with the polishing, a long dictation is never thrown away.
      _insertVoiceText(text.isEmpty ? spoken : text);
      if (note.isNotEmpty) toast(context, note);
      return;
    }

    String? path;
    try {
      path = await _voiceChannel.invokeMethod<String>('stopRecording');
    } catch (_) {}
    AppUpdater.instance.setBusy('recording', false);
    await _sendRecording(path, 'audio/mp4');
  }

  /// The recorded voice typing: the whole recording goes to the server once speech ends.
  /// [heard] is what live voice typing already understood, kept if the recording fails too.
  Future<void> _sendRecording(String? path, String type, {String heard = ''}) async {
    void giveUp(String why) {
      _voiceTimer?.cancel();
      if (!mounted) return;
      setState(() {
        _voiceState = 'idle';
        _voiceLiveText = '';
      });
      if (heard.isNotEmpty) {
        _insertVoiceText(heard);
        toast(context, 'The connection broke. Please check the end of the text.');
      } else if (why.isNotEmpty) {
        toast(context, why);
      }
    }

    if (path == null || path.isEmpty) {
      giveUp('');
      return;
    }
    final file = File(path);
    try {
      if (!await file.exists()) {
        throw const ApiException('No speech recorded.');
      }
      final bytes = await file.readAsBytes();
      if (bytes.length < 400) {
        giveUp('No speech detected.');
        return;
      }
      final res = await s.api
          .postBytes('/api/voice-typing', bytes, type)
          .timeout(const Duration(seconds: 150));
      final text = (res is Map && res['text'] is String) ? (res['text'] as String).trim() : '';
      if (!mounted) return;
      if (text.isEmpty) {
        giveUp('No speech detected.');
        return;
      }
      _voiceTimer?.cancel();
      setState(() {
        _voiceState = 'idle';
        _voiceLiveText = '';
      });
      _insertVoiceText(text);
    } on TimeoutException {
      giveUp('Voice typing timed out. Please try again.');
    } catch (e) {
      giveUp(e is LoginRequired ? '' : '$e');
    } finally {
      try {
        if (await file.exists()) await file.delete();
      } catch (_) {}
    }
  }

  Widget _voiceTypingBar(Color accent, Color onAccent) {
    final cleaning = _voiceState == 'cleaning';
    final bar = SizedBox(
      height: 44,
      child: Row(
        children: [
          const SizedBox(width: 6),
          if (cleaning)
            SizedBox(width: 12, height: 12, child: CircularProgressIndicator(strokeWidth: 2, color: Z.textDim))
          else
            AnimatedContainer(
              duration: const Duration(milliseconds: 150),
              width: 10,
              height: 10,
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: const Color(0xFFFF4D4F),
                boxShadow: [
                  BoxShadow(
                    color: const Color(0xFFFF4D4F).withValues(alpha: (_voiceTick % 12 < 6) ? .65 : .2),
                    blurRadius: 8,
                    spreadRadius: (_voiceTick % 12 < 6) ? 2 : 0,
                  ),
                ],
              ),
            ),
          const SizedBox(width: 8),
          Text(
            cleaning ? 'Writing…' : _formatVoiceTime(_voiceSec),
            style: Z.t(13.5, weight: FontWeight.w500, color: Z.text),
          ),
          const SizedBox(width: 10),
          Expanded(
            // The wave belongs to the voice: it moves while the user speaks and lies flat after.
            child: SizedBox(
              height: 28,
              child: Row(
                key: const ValueKey('voice-wave'),
                mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                children: [
                  for (final level in _voiceLevels)
                    AnimatedContainer(
                      duration: const Duration(milliseconds: 65),
                      width: 3,
                      height: cleaning ? 4 : 4 + level * 22,
                      decoration: BoxDecoration(
                        color: cleaning ? Z.textFaint : accent.withValues(alpha: .92),
                        borderRadius: BorderRadius.circular(99),
                      ),
                    ),
                ],
              ),
            ),
          ),
          const SizedBox(width: 8),
          Pressable(
            onTap: _cancelVoiceTyping,
            semantics: 'Cancel voice typing',
            child: Container(
              width: 36,
              height: 36,
              alignment: Alignment.center,
              decoration: BoxDecoration(color: Z.cardHi, shape: BoxShape.circle),
              child: ZIcon(ZIcons.close, size: 17, color: Z.textDim),
            ),
          ),
          const SizedBox(width: 6),
          Opacity(
            opacity: cleaning ? .45 : 1,
            child: Pressable(
              onTap: cleaning ? null : _finishVoiceTyping,
              semantics: 'Finish voice typing',
              child: Container(
                width: 38,
                height: 38,
                alignment: Alignment.center,
                decoration: BoxDecoration(shape: BoxShape.circle, color: accent),
                child: ZIcon(ZIcons.check, size: 19, color: onAccent, stroke: 2.2),
              ),
            ),
          ),
        ],
      ),
    );
    if (_voiceLiveText.isEmpty) return bar;
    // What was understood so far, as it comes in; the newest words stay in view.
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ConstrainedBox(
          constraints: const BoxConstraints(maxHeight: 132),
          child: SingleChildScrollView(
            reverse: true,
            padding: const EdgeInsets.fromLTRB(6, 10, 10, 2),
            child: Text(_voiceLiveText, style: Z.t(16, height: 1.45, color: cleaning ? Z.textDim : Z.text)),
          ),
        ),
        bar,
      ],
    );
  }

  /// The composer's +: photos and videos (the phone's gallery), the camera, or any file.
  /// The keyboard stays as it is; the menu opens right above the +.
  /// The reasoning-effort picker lives here now, so the field itself stays clean.
  Future<void> _attachMenu(BuildContext anchor) async {
    final b = s.active;
    var efforts = const <String>[];
    if (b != null) {
      try {
        final models = await s.modelsFor('${b['harness'] ?? ''}');
        efforts = ((Store.currentModel(models, b['model'] as String?)['efforts'] as List?) ?? const []).cast<String>();
      } catch (_) {}
    }
    if (!anchor.mounted) return;
    final effort = '${b?['effort'] ?? ''}';
    String cap(String e) => e.isEmpty ? 'Auto' : e[0].toUpperCase() + e.substring(1);
    showMenuAt(
      anchor,
      rectOf(anchor),
      [
        MenuItem('Photos & videos', _gallery, icon: ZIcons.image),
        MenuItem('Camera', _camera, icon: ZIcons.camera),
        MenuItem('Files', _files, icon: ZIcons.file),
        if (efforts.isNotEmpty) MenuItem('Reasoning effort · ${cap(effort)}', () => _effortMenu(anchor, b!, efforts, effort), icon: ZIcons.chip),
      ],
      above: true,
      minWidth: 230,
      keepFocus: true,
    );
  }

  void _effortMenu(BuildContext anchor, Json b, List<String> efforts, String current) {
    if (!anchor.mounted) return;
    void pick(String v) => s.patchBot(b['id'] as String, {'effort': v}).catchError((Object e) {
      if (mounted) toast(context, '$e');
    });
    showMenuAt(
      anchor,
      rectOf(anchor),
      [
        MenuItem('Auto', () => pick(''), selected: current.isEmpty),
        for (final e in efforts) MenuItem(e[0].toUpperCase() + e.substring(1), () => pick(e), selected: e == current),
      ],
      above: true,
      minWidth: 200,
      keepFocus: true,
    );
  }

  Future<void> _gallery() async {
    try {
      await _attach(await ImagePicker().pickMultipleMedia(imageQuality: 92));
    } catch (e) {
      if (mounted) toast(context, '$e');
    }
  }

  Future<void> _files() async {
    try {
      final picked = await FilePicker.pickFiles(type: FileType.any);
      await _attach([for (final f in picked) f.xFile]);
    } catch (e) {
      if (mounted) toast(context, '$e');
    }
  }

  Future<void> _camera() async {
    try {
      final shot = await ImagePicker().pickImage(source: ImageSource.camera, imageQuality: 92);
      if (shot != null) await _attach([shot]);
    } catch (e) {
      if (mounted) toast(context, '$e');
    }
  }

  Future<void> _attach(List<XFile> picked) async {
    final id = s.activeId;
    if (id == null || picked.isEmpty) return;
    final sending = _uploads.putIfAbsent(id, () => []);
    final entries = <_Upload>[];
    final sizes = <int>[];
    for (final f in picked) {
      final size = await f.length();
      sizes.add(size);
      Uint8List? thumb;
      if (_imageName.hasMatch(f.name) && size <= 25 * 1024 * 1024) {
        try {
          thumb = await f.readAsBytes();
        } catch (_) {}
      }
      entries.add(_Upload(f.name, size, thumb: thumb));
    }
    setState(() => sending.addAll(entries));
    try {
      for (var i = 0; i < picked.length; i++) {
        final f = picked[i], entry = entries[i];
        final stored = await s.api.uploadFile(
          id,
          f.name,
          sizes[i],
          (start, end) async {
            final b = BytesBuilder(copy: false);
            await for (final chunk in f.openRead(start, end)) {
              b.add(chunk);
            }
            return b.takeBytes();
          },
          (sent) {
            entry.sent = sent;
            if (mounted) setState(() {});
          },
        );
        sending.remove(entry);
        if (entry.thumb != null) _thumbs['${stored['path']}'] = entry.thumb!;
        _attachments.putIfAbsent(id, () => []).add(stored);
        if (mounted) setState(() {});
      }
    } catch (e) {
      if (mounted && e is! LoginRequired) toast(context, '$e');
    } finally {
      sending.removeWhere(entries.contains);
      if (mounted) setState(() {});
    }
  }

  /// Return on a computer. While an input method is still composing a word it only ends that word.
  void _return() {
    if (_input.value.composing.isValid) return;
    _send();
  }

  void _send() {
    final id = s.activeId;
    if (id == null) return;
    final text = _input.text.trim();
    final files = _attachments[id] ?? [];
    if (text.isEmpty && files.isEmpty) return;
    if ((_uploads[id] ?? []).isNotEmpty) {
      toast(context, 'Files are still uploading. Send once they finish.');
      return;
    }
    Haptic.light();
    final paths = files.map((f) => jsonEncode(f['path'])).join('\n');
    // A reply carries a short quote of the message it answers, above the owner's own words.
    final reply = _replies.remove(id);
    final said = reply == null ? text : [quoteOf('${reply['name']}', '${reply['text']}'), text].where((x) => x.isNotEmpty).join('\n\n');
    _attachments.remove(id);
    _draftTimer?.cancel();
    _saveDraftNow(id, '');
    _input.clear();
    setState(() {});
    final body = paths.isEmpty ? said : [said, 'Attached workspace files:', paths].where((x) => x.isNotEmpty).join('\n');
    s.send(body).catchError((Object e) {
      if (mounted && e is! LoginRequired) toast(context, '$e');
    });
    _toBottom();
  }

  void _toBottom() {
    if (_scroll.hasClients) _scroll.animateTo(0, duration: Duration(milliseconds: 150), curve: Z.ease);
  }

  Future<void> _download(SentFile f) => saveToPhone(context, s.api, f.url, f.name);

  ImageProvider _net(SentFile f) => netImage(s, f);

  void _showGallery(List<GalleryItem> items, int start) => showGallery(context, s, items, start, onReply: _replyToItem);

  /// Reply to exactly this picture: the quote carries its title and file name.
  void _replyToItem(GalleryItem item) {
    final m = item.message;
    if (m == null) return;
    final said = item.title ?? '';
    setState(() => _replies['${m['botId'] ?? s.activeId}'] = {'id': m['id'], 'name': senderName(s, m), 'text': said.isEmpty || said == item.name ? item.name : '$said (${item.name})'});
    _inputFocus.requestFocus();
  }

  // --- Message sheet: Reply, Pin, Copy ------------------------------------------------

  /// Reply to one message: the chip above the composer, as the sheet's Reply does.
  void _replyTo(Json m) {
    final botId = '${m['botId'] ?? s.activeId}';
    Haptic.tap();
    setState(() => _replies[botId] = {'id': m['id'], 'name': senderName(s, m), 'text': wordsOf(m)});
    _inputFocus.requestFocus();
  }

  void _openSheet(Json m) {
    final botId = '${m['botId'] ?? s.activeId}';
    Haptic.medium();
    showGeneralDialog(
      context: context,
      barrierDismissible: true,
      barrierLabel: 'Close',
      barrierColor: const Color(0x8C000000),
      transitionDuration: const Duration(milliseconds: 150),
      transitionBuilder: (context, a, _, child) {
        final c = CurvedAnimation(parent: a, curve: Z.ease);
        return FadeTransition(
          opacity: c,
          child: SlideTransition(position: Tween(begin: const Offset(0, .08), end: Offset.zero).animate(c), child: child),
        );
      },
      pageBuilder: (ctx, _, _) => _MessageSheet(
        store: s,
        botId: botId,
        messageId: m['id'] as Object,
        onReply: (msg) {
          setState(() => _replies[botId] = {'id': msg['id'], 'name': senderName(s, msg), 'text': wordsOf(msg)});
          _inputFocus.requestFocus();
        },
        onOpenMedia: (items, i) => showGallery(ctx, s, items, i, onReply: (item) {
          Navigator.of(ctx).pop();
          _replyToItem(item);
        }),
        onError: (e) => toast(context, e),
      ),
    );
  }

  // --- Rows -----------------------------------------------------------------------------

  Widget _filesRow(List<SentFile> files, {required bool user, Color? fg, Json? message}) {
    final images = files.where((f) => f.image && !f.video).toList();
    final chipFg = fg ?? Z.text;
    final chipBg = user && fg != null ? fg.withValues(alpha: .15) : const Color(0x33000000);
    void open(SentFile f) => _showGallery([for (final x in images) GalleryItem(_net(x), x.name, file: x, message: message, title: images.length == 1 && message != null ? ownWords(wordsOf(message)) : null)], images.indexOf(f));
    return Wrap(
    spacing: 8,
    runSpacing: 8,
    children: [
      for (final f in files)
        if (f.video)
          ChatVideo(key: ValueKey(f.url), url: s.api.resolve('${f.url}?inline=true'), headers: s.api.authHeaders, poster: posterImage(s, f), name: f.name, user: user, onDownload: () => _download(f))
        else if (f.audio)
          ChatAudio(key: ValueKey(f.url), url: s.api.resolve('${f.url}?inline=true'), headers: s.api.authHeaders, name: f.name, onDownload: () => _download(f))
        else if (f.image)
          Pressable(
            scale: .97,
            onTap: () => open(f),
            semantics: f.name,
            child: ClipRRect(
              borderRadius: BorderRadius.circular(16),
              child: Container(
                // One picture shows whole, in its own shape; several are small tiles, never cropped.
                width: images.length == 1 ? null : 108,
                height: images.length == 1 ? null : 108,
                constraints: images.length == 1 ? const BoxConstraints(minWidth: 120, minHeight: 90, maxHeight: 340) : null,
                color: const Color(0x33000000),
                child: Image(image: _net(f), fit: BoxFit.contain, gaplessPlayback: true, errorBuilder: (_, _, _) => const SizedBox()),
              ),
            ),
          )
        else
          Pressable(
            scale: .97,
            onTap: () => openFile(context, s, f),
            semantics: 'Open ${f.name}',
            child: Container(
              padding: const EdgeInsets.fromLTRB(8, 4, 4, 4),
              decoration: user && fg != null
                  ? BoxDecoration(color: chipBg, borderRadius: BorderRadius.circular(14))
                  : BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(14), border: Border.all(color: Z.line, width: .5)),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Container(
                    width: 30,
                    height: 30,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(color: user && fg != null ? fg.withValues(alpha: .18) : Z.accentSoft, borderRadius: BorderRadius.circular(9)),
                    child: ZIcon(ZIcons.file, size: 16, color: user && fg != null ? chipFg : Z.accent, stroke: 2),
                  ),
                  const SizedBox(width: 9),
                  Flexible(
                    child: Text(f.name, maxLines: 2, overflow: TextOverflow.ellipsis, style: Z.t(15, color: chipFg, weight: FontWeight.w500)),
                  ),
                  Pressable(
                    onTap: () => _download(f),
                    semantics: 'Download ${f.name}',
                    child: SizedBox(width: 40, height: 40, child: Center(child: ZIcon(ZIcons.download, size: 18, color: chipFg.withValues(alpha: .7), stroke: 2))),
                  ),
                ],
              ),
            ),
          ),
    ],
  );
  }

  void _cardReply(String reply) {
    final existing = _input.text;
    final next = existing.isEmpty ? reply : '$existing\n$reply';
    _input.value = TextEditingValue(text: next, selection: TextSelection.collapsed(offset: next.length));
    _inputFocus.requestFocus();
  }

  Widget _text(String text, {required bool user, required bool markdown, Color? fg, Json? message}) {
    final (all, files) = splitAttachments(text);
    final (quote, body) = markdown ? (const <String>[], all) : splitQuote(all);
    final textColor = fg ?? Z.text;
    final style = Z.t(16, height: 1.55, color: textColor);
    final Color? botFg = user ? fg : null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        if (quote.isNotEmpty)
          Container(
            margin: const EdgeInsets.only(bottom: 6),
            padding: const EdgeInsets.fromLTRB(10, 6, 10, 6),
            decoration: BoxDecoration(
              color: botFg != null ? botFg.withValues(alpha: .16) : Z.cardHi,
              borderRadius: BorderRadius.circular(10),
              border: Border(left: BorderSide(color: botFg != null ? botFg.withValues(alpha: .75) : Z.accent, width: 2.5)),
            ),
            child: Markdown(quote.join('\n'), style: Z.t(14, height: 1.45, color: botFg != null ? botFg.withValues(alpha: .88) : Z.textDim)),
          ),
        // Holding a message opens its sheet (emoji, reply, copy, and the text to select there).
        if (body.isNotEmpty) markdown ? Markdown(body, style: style, onReply: _cardReply) : Text(body, style: style),
        if (files.isNotEmpty)
          Padding(
            padding: EdgeInsets.only(top: body.isEmpty ? 0 : 8),
            child: _filesRow(files, user: user, fg: fg, message: message),
          ),
        if (message != null && message['shown'] is Map) FilePreviews(store: s, message: message, onOpen: _showGallery),
      ],
    );
  }

  BoxDecoration _bubble({Color? color, Color? border, BorderRadius? radius}) => BoxDecoration(
    color: color ?? Z.bgBubble,
    border: Border.all(color: border ?? Z.line, width: .5),
    borderRadius: radius ?? BorderRadius.circular(20),
  );

  /// Which side a message's bubble is on; '' for cards, tags and questions.
  static String _side(Json? m) => m == null
      ? ''
      : m['role'] == 'user'
          ? 'user'
          : m['role'] == 'bot' && '${m['text'] ?? ''}'.isNotEmpty && m['question'] is! Map
              ? 'bot'
              : '';

  /// Bubbles sent one after another from the same side sit close, as one group.
  static bool _joined(Json? a, Json? b) =>
      _side(a).isNotEmpty && _side(a) == _side(b) && ((b!['at'] as num?) ?? 0) - ((a!['at'] as num?) ?? 0) <= 30 * 60000;

  static Color get _replyFill => Z.isDark ? const Color(0xFF232326) : const Color(0xFFE3E3E8);
  static BorderRadius _replyCorners(bool joined) =>
      BorderRadius.only(topLeft: Radius.circular(joined ? 6 : 20), topRight: const Radius.circular(20), bottomLeft: const Radius.circular(6), bottomRight: const Radius.circular(20));

  /// The owner's emoji on a bubble's edge.
  Widget _reacted(String emoji, bool user, Widget bubble) => emoji.isEmpty
      ? bubble
      : Padding(
          padding: const EdgeInsets.only(bottom: 12),
          child: Stack(
            clipBehavior: Clip.none,
            children: [
              bubble,
              Positioned(
                bottom: -14,
                left: user ? 12 : null,
                right: user ? null : 12,
                child: Container(
                  padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                  decoration: BoxDecoration(
                    color: Z.cardHi,
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(color: Z.bgMain, width: 2),
                  ),
                  child: Text(emoji, style: Z.t(13)),
                ),
              ),
            ],
          ),
        );

  // A message's row is built once and reused while it is unchanged, so new messages,
  // streaming drafts and status updates don't rebuild the whole conversation.
  final Map<String, (Object, Widget)> _rowCache = {};

  Widget _memo(String key, Object signature, Widget Function() make) {
    signature = (signature, Z.isDark);
    final hit = _rowCache[key];
    if (hit != null && hit.$1 == signature) return hit.$2;
    final w = make();
    _rowCache[key] = (signature, w);
    return w;
  }

  // Rows whose next bubble belongs to the same group, so they sit close.
  final Set<Object> _close = {};

  List<(Object, Widget)> _rows(Json b) {
    var list = (s.messages[b['id']] ?? const <Json>[]).where(isChatMessage).toList();
    if (_shownChat != b['id']) {
      _shownChat = b['id'] as String?;
      _shown = _page0;
    }
    _older = list.length > _shown;
    if (_older) list = list.sublist(list.length - _shown);
    final rows = <(Object, Widget)>[];
    _close.clear();
    final width = (_desk ? _pane - 2 * _side0 : MediaQuery.sizeOf(context).width - 24);
    final accent = botTint(b);
    final onAccent = accent.computeLuminance() > .4 ? const Color(0xFF04210F) : const Color(0xFFFFFFFF);
    for (var i = 0; i < list.length; i++) {
      final m = list[i];
      final prev = i > 0 ? list[i - 1] : null;
      final id = m['id'];
      if (m['at'] is num && (prev == null || (m['at'] as num) - ((prev['at'] as num?) ?? 0) > 30 * 60000)) {
        rows.add((
          't$id',
          Center(
            child: Padding(
              padding: const EdgeInsets.only(top: 6, bottom: 2),
              child: Text(whenLabel(m['at'] as num), style: Z.t(12.5, color: Z.textFaint)),
            ),
          ),
        ));
      }
      final role = m['role'];
      final text = '${m['text'] ?? ''}';
      final pinned = m['pinned'] == true;
      final emoji = '${m['reaction'] ?? ''}';
      final joined = _joined(prev, m);
      if (joined) _close.add('m${prev!['id']}');
      // Work this Bot handed to a teammate: one card that follows the task to its end.
      if (role == 'task') {
        final q = asJson(m['question']);
        final d = s.delegations.firstWhere((x) => x['id'] == q['delegation'], orElse: () => q);
        final to = s.bot((d['toBot'] ?? q['to'] ?? m['fromBot']) as String?);
        final status = '${d['status'] ?? q['status'] ?? 'queued'}';
        final summary = '${d['summary'] ?? q['summary'] ?? ''}';
        final raw = '${d['activity'] ?? ''}';
        final activity = to != null && to['working'] == true ? workLabel(to) : shortLabel(raw);
        rows.add((
          'm$id',
          _memo(
            '${b['id']}/m$id',
            (role, status, summary, activity, to?['name'], width),
            () => Align(
              alignment: Alignment.centerLeft,
              child: ConstrainedBox(
                constraints: BoxConstraints(maxWidth: min(width - 30, 460)),
                child: _TaskCard(
                  to: to,
                  task: '${q['task'] ?? d['task'] ?? ''}',
                  status: status,
                  summary: summary,
                  activity: activity,
                  at: (d['finishedAt'] ?? d['updatedAt'] ?? m['at']) as num?,
                  onTap: to == null ? null : () => s.open(to['id'] as String),
                ),
              ),
            ),
          ),
        ));
        continue;
      }
      // Another Bot's message is a small centered tag, like the time lines; a tap opens it.
      if (role == 'peer' || role == 'peer_reply' || role == 'reply' || role == 'agent' || role == 'call') {
        final from = s.bot(m['fromBot'] as String?);
        final label = peerLabel(s, m);
        rows.add((
          'm$id',
          _memo(
            '${b['id']}/m$id',
            (role, label, pinned, from?['color'], from?['shape']),
            () => Center(
              child: Padding(
                padding: const EdgeInsets.symmetric(vertical: 2),
                child: Pressable(
                  scale: .96,
                  onTap: () => _openSheet(m),
                  onLongPress: () => _openSheet(m),
                  semantics: '$label. Open message',
                  child: Container(
                    constraints: BoxConstraints(maxWidth: width - 40),
                    padding: const EdgeInsets.fromLTRB(12, 5, 12, 5),
                    decoration: BoxDecoration(
                      color: pinned ? Z.accentSoft : Z.surface,
                      borderRadius: BorderRadius.circular(999),
                      border: Border.all(color: pinned ? Z.accent : Z.line),
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        if (role == 'call') ...[ZIcon(ZIcons.phone, size: 13, color: Z.textDim), const SizedBox(width: 6)],
                        Flexible(
                          child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(12.5, color: Z.textDim)),
                        ),
                        if (pinned) ...[SizedBox(width: 5), ZIcon(ZIcons.pin, size: 13, color: Z.textDim)],
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),
        ));
        continue;
      }
      if (role == 'user') {
        rows.add((
          'm$id',
          _memo(
            '${b['id']}/m$id',
            (role, text, width, accent, pinned, emoji, joined),
            () => _SwipeReply(
              accent: accent,
              onReply: () => _replyTo(m),
              child: Align(
              alignment: Alignment.centerRight,
              child: ConstrainedBox(
                constraints: BoxConstraints(maxWidth: width * .9),
                child: GestureDetector(
                  onLongPress: () => _openSheet(m),
                  onSecondaryTap: () => _openSheet(m),
                  child: _reacted(emoji, true, Container(
                  padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
                  decoration: BoxDecoration(
                    color: accent,
                    borderRadius: BorderRadius.only(topLeft: const Radius.circular(20), topRight: Radius.circular(joined ? 6 : 20), bottomLeft: const Radius.circular(20), bottomRight: const Radius.circular(6)),
                    border: Border.all(color: pinned ? onAccent.withValues(alpha: .75) : accent),
                  ),
                  child: _text(text, user: true, markdown: false, fg: onAccent, message: m),
                )),
                ),
              ),
            ),
            ),
          ),
        ));
        continue;
      }
      // Pictures sent one after another are one album.
      if (sameAlbum(prev, m)) continue;
      if (i + 1 < list.length && sameAlbum(m, list[i + 1])) {
        final group = [m];
        for (var k = i + 1; k < list.length && sameAlbum(list[k - 1], list[k]); k++) {
          group.add(list[k]);
        }
        rows.add((
          'm$id',
          _memo(
            '${b['id']}/m$id',
            ('album', group.map((x) => '${x['id']}/${x['pinned']}/${x['reaction']}').join(','), width, joined),
            () => Align(
              alignment: Alignment.centerLeft,
              child: Container(
                constraints: BoxConstraints(maxWidth: min(width, 760)),
                padding: const EdgeInsets.fromLTRB(0, 11, 0, 13),
                clipBehavior: Clip.antiAlias,
                decoration: _bubble(color: _replyFill, border: _replyFill, radius: _replyCorners(joined)),
                child: AlbumStrip(store: s, group: group, onOpen: _showGallery, onHold: _openSheet),
              ),
            ),
          ),
        ));
        continue;
      }
      final report = role == 'bot' ? reportOf(m) : null;
      if (report != null) {
        rows.add((
          'm$id',
          _memo(
            '${b['id']}/m$id',
            ('report', report['id'], report['title'], width, pinned, emoji, joined),
            () => Align(
              alignment: Alignment.centerLeft,
              child: ConstrainedBox(
                constraints: BoxConstraints(maxWidth: min(width - 30, 520)),
                child: GestureDetector(
                  onLongPress: () => _openSheet(m),
                  child: _reacted(emoji, false, Container(
                    clipBehavior: Clip.antiAlias,
                    decoration: _bubble(color: _replyFill, border: pinned ? accent.withValues(alpha: .5) : _replyFill, radius: _replyCorners(joined)),
                    child: ReportCard(report: report, onOpen: () => openReport(context, s, m)),
                  )),
                ),
              ),
            ),
          ),
        ));
        continue;
      }
      if (text.isNotEmpty) {
        final error = m['error'] == true;
        rows.add((
          'm$id',
          _memo(
            '${b['id']}/m$id',
            (role, text, error, width, pinned, accent, emoji, joined),
            () => _SwipeReply(
              accent: accent,
              onReply: () => _replyTo(m),
              child: Align(
                alignment: Alignment.centerLeft,
                child: ConstrainedBox(
                  constraints: BoxConstraints(maxWidth: width - 30),
                  child: GestureDetector(
                    onLongPress: () => _openSheet(m),
                    onSecondaryTap: () => _openSheet(m),
                    child: _reacted(emoji, false, Container(
                      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
                      decoration: error
                          ? _bubble(color: Z.bad.withValues(alpha: .12), border: Z.bad.withValues(alpha: .4), radius: _replyCorners(joined))
                          : _bubble(color: _replyFill, border: pinned ? accent.withValues(alpha: .5) : _replyFill, radius: _replyCorners(joined)),
                      child: _text(wordsOf(m), user: false, markdown: true, message: m),
                    )),
                  ),
                ),
              ),
            ),
          ),
        ));
      }
      final q = m['question'];
      if (_isApproval(m) && (_isApproval(prev) || (i + 1 < list.length && _isApproval(list[i + 1])))) {
        // Several approvals in a row are one tag; opening it shows every card.
        if (_isApproval(prev)) continue;
        var end = i + 1;
        while (end < list.length && _isApproval(list[end])) {
          end++;
        }
        final group = list.sublist(i, end);
        rows.add((
          'a$id',
          _ApprovalGroup(
            key: ValueKey('a$id'),
            group: group,
            card: (m) => _QuestionCard(key: ValueKey('q${m['id']}'), message: m, question: asJson(m['question']), store: s, accent: accent, onOpenScreen: widget.onOpenScreen, onError: (e) => toast(context, e)),
          ),
        ));
        continue;
      }
      if (q is Map) {
        rows.add(('q$id', _QuestionCard(key: ValueKey('q$id'), message: m, question: asJson(q), store: s, accent: accent, onOpenScreen: widget.onOpenScreen, onError: (e) => toast(context, e))));
      }
    }
    final draft = s.drafts[b['id']];
    // Keep a streamed bubble until the saved message replaces it, even if working
    // flips off a moment earlier.
    if (draft != null && draft.isNotEmpty) {
      if (_side(list.lastOrNull) == 'bot') _close.add('m${list.last['id']}');
      rows.add((
        'draft',
        Align(
          alignment: Alignment.centerLeft,
          child: ConstrainedBox(
            constraints: BoxConstraints(maxWidth: width - 30),
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
              decoration: _bubble(color: _replyFill, border: _replyFill, radius: _replyCorners(_side(list.lastOrNull) == 'bot')),
              child: Markdown(draft, style: Z.t(16, height: 1.55)),
            ),
          ),
        ),
      ));
    }
    if (b['working'] == true) {
      rows.add((
        'progress',
        // Only a typing pill: writing "stop" ends the bot's work and its sub-agents' too.
        Align(
          alignment: Alignment.centerLeft,
          child: Container(
            constraints: BoxConstraints(maxWidth: width - 30),
            padding: const EdgeInsets.fromLTRB(14, 10, 16, 10),
            decoration: BoxDecoration(color: _replyFill, borderRadius: BorderRadius.circular(999)),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [const _TypingDots(), const SizedBox(width: 10), Flexible(child: _Shimmer(text: workLabel(b)))],
            ),
          ),
        ),
      ));
    }
    return rows;
  }

  /// The pinned bar under the header: the latest pinned message and how many there are.
  Widget _pinnedBar(Json b) {
    final pinned = (s.messages[b['id']] ?? const <Json>[]).where((m) => m['pinned'] == true && isChatMessage(m)).toList();
    if (pinned.isEmpty) return const SizedBox.shrink(key: ValueKey('nopin'));
    final last = pinned.last;
    final line = ownWords(wordsOf(last)).split('\n').firstWhere((l) => l.trim().isNotEmpty, orElse: () => 'Files').replaceAll(RegExp(r'[*_`#>]'), '');
    return Pressable(
      key: const ValueKey('pins'),
      scale: .98,
      onTap: () => _openSheet(last),
      semantics: 'Pinned message',
      child: Glass(
        radius: 16,
        padding: const EdgeInsets.fromLTRB(12, 8, 14, 8),
        child: Row(
          children: [
            ZIcon(ZIcons.pin, size: 16, color: Z.textDim),
            const SizedBox(width: 8),
            Text('Pinned', style: Z.t(13.5, weight: FontWeight.w600)),
            if (pinned.length > 1) Text(' ${pinned.length}', style: Z.t(12.5, color: Z.textDim)),
            Text(':  ', style: Z.t(13.5, color: Z.textDim)),
            Expanded(
              child: Text(line, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(13.5, color: Z.textDim)),
            ),
          ],
        ),
      ),
    );
  }

  /// What waits to be sent: thumbnails for pictures, a tile for other files; inside the
  /// composer, so the composer never hides them.
  Widget _attachmentStrip(String id, List<Json> files, List<_Upload> sending) {
    final images = [for (final f in files) if (_thumbs['${f['path']}'] != null) f];
    void open(Json f) => _showGallery([for (final x in images) GalleryItem(MemoryImage(_thumbs['${x['path']}']!), '${x['name']}')], images.indexOf(f));
    Widget tile({required Widget child, VoidCallback? onTap, VoidCallback? onRemove, double? progress, String? label}) => Padding(
      padding: const EdgeInsets.only(right: 8),
      child: SpringIn(
        scale: .85,
        dy: 0,
        duration: 150,
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            Pressable(
              scale: .96,
              onTap: onTap,
              semantics: label,
              child: ClipRRect(
                borderRadius: BorderRadius.circular(14),
                child: Container(
                  width: 64,
                  height: 64,
                  decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(14)),
                  child: Stack(
                    fit: StackFit.expand,
                    children: [
                      child,
                      if (progress != null) ...[
                        const ColoredBox(color: Color(0x80000000)),
                        Center(
                          child: SizedBox(
                            width: 26,
                            height: 26,
                            child: CircularProgressIndicator(value: progress.clamp(.02, 1), strokeWidth: 2.6, color: Colors.white, backgroundColor: const Color(0x33FFFFFF)),
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
              ),
            ),
            if (onRemove != null)
              Positioned(
                right: -6,
                top: -6,
                child: Pressable(
                  onTap: onRemove,
                  semantics: 'Remove $label',
                  child: Container(
                    width: 22,
                    height: 22,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(color: Z.cardHi, shape: BoxShape.circle, border: Border.all(color: Z.bgMain, width: 1.5)),
                    child: const ZIcon(ZIcons.close, size: 12, color: Colors.white, stroke: 2.4),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
    Widget fileFace(String name) => Padding(
      padding: const EdgeInsets.all(6),
      child: Column(
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          ZIcon(_videoName.hasMatch(name) ? ZIcons.video : ZIcons.file, size: 22, color: Z.textDim),
          const SizedBox(height: 4),
          Text(name, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(10.5, color: Z.textDim)),
        ],
      ),
    );
    return SizedBox(
      height: 72,
      child: ListView(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.fromLTRB(4, 8, 4, 0),
        clipBehavior: Clip.none,
        children: [
          for (final f in files)
            tile(
              label: '${f['name'] ?? ''}',
              onTap: _thumbs['${f['path']}'] != null ? () => open(f) : null,
              onRemove: () => setState(() => files.remove(f)),
              child: _thumbs['${f['path']}'] != null ? Image.memory(_thumbs['${f['path']}']!, fit: BoxFit.cover, cacheWidth: 192, gaplessPlayback: true) : fileFace('${f['name'] ?? ''}'),
            ),
          for (final u in sending)
            tile(
              label: u.name,
              progress: u.total == 0 ? 0 : u.sent / u.total,
              child: u.thumb != null ? Image.memory(u.thumb!, fit: BoxFit.cover, cacheWidth: 192, gaplessPlayback: true) : fileFace(u.name),
            ),
        ],
      ),
    );
  }

  /// The chat's own width on a computer, beside the sidebar and an open panel.
  double _pane = 900;
  static const _column = 820.0;
  double get _side0 => max(20, (_pane - _column) / 2);

  bool get _desk => widget.onBack == null && DesktopController.instance.isDesktop;

  /// The computer app's header: one flat bar in line with the sidebar's, small plain buttons,
  /// and the page starts under it instead of behind it.
  Widget _deskHeader(Json b) => WindowDragArea(
    child: Container(
      height: DesktopSidebar.topBar,
      padding: const EdgeInsets.only(left: 14, right: 10),
      decoration: BoxDecoration(color: Z.bgMain, border: Border(bottom: BorderSide(color: Z.line, width: .5))),
      child: Row(
        children: [
          Expanded(
            child: Align(
              alignment: Alignment.centerLeft,
              child: Pressable(
                scale: .98,
                onTap: widget.onDetails,
                semantics: '${b['name']} settings',
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    BotAvatar(id: '${b['id']}', color: '${b['color']}', shape: b['shape'] as String?, working: b['working'] == true, size: 26, lift: .4),
                    const SizedBox(width: 9),
                    Flexible(child: Text('${b['name']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(15.5, weight: FontWeight.w600, spacing: -.2))),
                  ],
                ),
              ),
            ),
          ),
          Tooltip(
            message: 'Call ${b['name']}',
            child: Pressable(
              onTap: () => LiveCallScreen.open(context, s, b),
              semantics: 'Call ${b['name']}',
              child: SizedBox(width: 34, height: 34, child: Center(child: ZIcon(ZIcons.phone, size: 16, color: Z.textDim))),
            ),
          ),
          HeaderTools(store: s, onComputer: widget.onOpenScreen, flat: true),
        ],
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    if (!_desk) return _page(context);
    return LayoutBuilder(
      builder: (context, box) {
        _pane = box.maxWidth;
        return _page(context);
      },
    );
  }

  Widget _page(BuildContext context) {
    Theme.of(context);
    final b = s.active;
    final mq = MediaQuery.of(context);
    if (b == null) return ColoredBox(color: Z.bgMain);
    final id = b['id'] as String;
    final accent = botTint(b);
    // Text on the bot's colour: dark on light colours, white on the rest.
    final onAccent = accent.computeLuminance() > .4 ? const Color(0xFF04210F) : const Color(0xFFFFFFFF);
    final rows = _rows(b);
    // Only rows new since the last draw rise in.
    final seen = _drawn[id];
    final fresh = _drawnChat != id;
    if (fresh) {
      _chatEnter++;
      _expanded = false;
    }
    final keys = rows.map((r) => r.$1).toSet();
    // Older messages come in above those already there and do not rise in.
    final firstSeen = seen == null ? 0 : rows.indexWhere((r) => seen.contains(r.$1));
    _drawn[id] = keys;
    _drawnChat = id;

    final children = <Widget>[];
    final index = <Key, int>{};
    for (var i = rows.length - 1; i >= 0; i--) {
      final (key, w) = rows[i];
      final isNew = !fresh && seen != null && i > firstSeen && !seen.contains(key);
      // A saved reply that replaces the streaming draft must not fade in from zero:
      // that looked like the message appeared, vanished, then came back.
      final replacedDraft = seen != null && seen.contains('draft') && !keys.contains('draft') && '$key'.startsWith('m');
      final k = ValueKey('$id/$key');
      index[k] = children.length;
      children.add(
        Padding(
          key: k,
          padding: EdgeInsets.only(bottom: _close.contains(key) ? 4 : 12),
          child: isNew && !replacedDraft ? SpringIn(dy: 14, scale: .96, duration: 150, alignment: key == 'progress' || '$key'.startsWith('q') ? Alignment.bottomLeft : Alignment.bottomCenter, child: w) : w,
        ),
      );
    }
    final files = _attachments[id] ?? [];
    final sending = _uploads[id] ?? [];
    final reply = _replies[id];
    final phone = widget.onBack != null;
    final desk = _desk;
    // The composer rides on top of the keyboard: Home doesn't resize for it, so lift by the
    // keyboard's height here (everything below positions from this).
    final keyboard = mq.viewInsets.bottom;
    final bottom = keyboard > 0 ? keyboard + 8 : max(16.0, mq.padding.bottom);
    final hasPins = (s.messages[id] ?? const <Json>[]).any((m) => m['pinned'] == true);

    // On a computer the chat keeps to a readable column in the middle of a wide window.
    final side = desk ? _side0 : 12.0;

    // Messages build lazily: only the rows on screen are laid out, so long chats open fast.
    Widget messages = ListView.builder(
      controller: _scroll,
      reverse: true,
      keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
      padding: EdgeInsets.fromLTRB(side, (desk ? 64 : 80) + mq.padding.top + (hasPins ? 50 : 0), side, _composerH + bottom + 14),
      itemCount: children.length,
      findChildIndexCallback: (k) => index[k],
      itemBuilder: (_, i) => children[i],
    );
    // On phones the chat slides in from the side, which is its entrance; wide screens fade it in.
    if (!phone) messages = SpringIn(key: ValueKey('chat$_chatEnter'), dy: 10, scale: 1, duration: 260, curve: Z.ease, child: messages);

    final send = Pressable(
      onTap: _send,
      haptic: false,
      semantics: 'Send',
      child: Container(
        width: 36,
        height: 36,
        alignment: Alignment.center,
        decoration: BoxDecoration(
          shape: BoxShape.circle,
          color: accent,
          boxShadow: [BoxShadow(color: accent.withValues(alpha: .28), blurRadius: 10, offset: const Offset(0, 3))],
        ),
        child: ZIcon(ZIcons.send, size: 20, color: onAccent, stroke: 2),
      ),
    );
    final plus = Builder(
      builder: (ctx) => GlassIconButton(icon: ZIcons.plus, size: desk ? 40 : 46, iconSize: desk ? 19 : 22, label: 'Add photos, camera or files', onTap: () => _attachMenu(ctx)),
    );
    // Past one line the + moves inside the field, bottom left, across from the mic and send.
    final innerPlus = Builder(
      builder: (ctx) => Transform.translate(
        offset: const Offset(-8, 0),
        child: Pressable(
          onTap: () => _attachMenu(ctx),
          semantics: 'Add photos, camera or files',
          child: SizedBox(width: 36, height: 36, child: Center(child: ZIcon(ZIcons.plus, size: 21, color: Z.textDim))),
        ),
      ),
    );
    Widget field = TextField(
      key: _fieldKey,
      controller: _input,
      focusNode: _inputFocus,
      onTap: widget.store.getReady,
      onChanged: (_) => widget.store.getReady(),
      minLines: 1,
      maxLines: _expanded ? 8 : 1,
      keyboardType: TextInputType.multiline,
      textCapitalization: TextCapitalization.sentences,
      cursorColor: accent,
      style: Z.t(16, height: 1.5),
      decoration: InputDecoration(
        isDense: true,
        border: InputBorder.none,
        hintText: 'Message ${b['name']}',
        hintStyle: Z.t(16, height: 1.5, color: Z.textFaint),
        contentPadding: EdgeInsets.symmetric(vertical: desk ? 6 : 8),
      ),
    );
    // With a real keyboard Return sends, and Shift+Return starts a new line.
    if (desk) {
      field = CallbackShortcuts(
        bindings: {
          const SingleActivator(LogicalKeyboardKey.enter): _return,
          const SingleActivator(LogicalKeyboardKey.numpadEnter): _return,
        },
        child: field,
      );
    }
    final mic = Pressable(
      onTap: _startVoiceTyping,
      semantics: 'Voice typing',
      child: SizedBox(width: 36, height: 36, child: Center(child: ZIcon(ZIcons.mic, size: 20, color: Z.textDim))),
    );
    // The mic turns into send once there is something to send (the prototype's morph).
    final micOrSend = ValueListenableBuilder<TextEditingValue>(
      valueListenable: _input,
      builder: (context, v, _) {
        final ready = v.text.trim().isNotEmpty || files.isNotEmpty;
        return AnimatedSwitcher(
          duration: const Duration(milliseconds: 110),
          transitionBuilder: (c, a) => ScaleTransition(scale: Tween(begin: .7, end: 1.0).animate(a), child: FadeTransition(opacity: a, child: c)),
          child: ready ? KeyedSubtree(key: const ValueKey('send'), child: send) : KeyedSubtree(key: const ValueKey('mic'), child: mic),
        );
      },
    );
    return BackdropGroup(
      child: ColoredBox(
        color: Z.bgMain,
        child: Stack(
          children: [
            Positioned.fill(child: messages),
            if (desk) Positioned(left: 0, right: 0, top: 0, child: _deskHeader(b)) else ...[
            // One header row over the chat as it fades out: back, the bot in the middle (a tap
            // opens everything about it), and its sub-agents and computer on the right.
            Positioned(
              left: 0,
              right: 0,
              top: 0,
              // Clear, as on iOS: the chat scrolls under the header, softly blurred at the edge.
              child: ClearEdge(height: 66 + mq.padding.top),
            ),
            Positioned(
              left: 0,
              right: 0,
              top: mq.padding.top + 4,
              child: SizedBox(
                height: 46,
                child: Stack(
                  children: [
                    if (phone) Positioned(left: 12, top: 1, child: GlassIconButton(icon: ZIcons.back, label: 'Back to bots', onTap: widget.onBack!)),
                    Align(
                      alignment: phone ? Alignment.center : Alignment.centerLeft,
                      child: Padding(
                        padding: phone
                            ? const EdgeInsets.symmetric(horizontal: HeaderTools.width + 20)
                            : const EdgeInsets.fromLTRB(16, 0, HeaderTools.width + 20, 0),
                        child: Glass(
                          height: 46,
                          padding: const EdgeInsets.fromLTRB(6, 0, 6, 0),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Flexible(
                                child: Pressable(
                                  scale: .97,
                                  onTap: widget.onDetails,
                                  semantics: '${b['name']} settings',
                                  child: Row(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      BotAvatar(id: id, color: '${b['color']}', shape: b['shape'] as String?, working: b['working'] == true, size: 34, lift: .4),
                                      const SizedBox(width: 9),
                                      Flexible(
                                        child: Text('${b['name']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(16, weight: FontWeight.w600, spacing: -.2)),
                                      ),
                                    ],
                                  ),
                                ),
                              ),
                              const SizedBox(width: 8),
                              Tooltip(
                                message: 'Call ${b['name']}',
                                child: Pressable(
                                  scale: .92,
                                  onTap: () => LiveCallScreen.open(context, s, b),
                                  semantics: 'Call ${b['name']}',
                                  child: Container(
                                    width: 34,
                                    height: 34,
                                    decoration: BoxDecoration(
                                      color: Z.accentSoft,
                                      shape: BoxShape.circle,
                                      border: Border.all(color: Z.blue.withValues(alpha: .28)),
                                    ),
                                    alignment: Alignment.center,
                                    child: ZIcon(ZIcons.phone, size: 16, color: Z.blue),
                                  ),
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),
                    Positioned(right: 12, top: 0, child: HeaderTools(store: s, onComputer: widget.onOpenScreen)),
                  ],
                ),
              ),
            ),
            ],
            Positioned(
              left: side,
              right: side,
              top: (desk ? 54 : 60) + mq.padding.top,
              child: AnimatedSwitcher(
                duration: const Duration(milliseconds: 150),
                switchInCurve: Z.ease,
                switchOutCurve: Z.ease,
                child: _pinnedBar(b),
              ),
            ),
            // Scroll-down button
            AnimatedPositioned(
              duration: const Duration(milliseconds: 150),
              curve: Z.ease,
              left: 0,
              right: 0,
              bottom: _composerH + bottom + 12,
              child: Center(
                child: AnimatedScale(
                  scale: _showDown ? 1 : .6,
                  duration: const Duration(milliseconds: 150),
                  curve: Z.ease,
                  child: AnimatedOpacity(
                    opacity: _showDown ? 1 : 0,
                    duration: const Duration(milliseconds: 150),
                    child: IgnorePointer(
                      ignoring: !_showDown,
                      child: GlassIconButton(icon: ZIcons.arrowDown, size: 42, iconSize: 20, label: 'Scroll to bottom', onTap: _toBottom),
                    ),
                  ),
                ),
              ),
            ),
            // Composer: the reply chip, the files waiting to go, and the field with its buttons.
            Positioned(
              left: side,
              right: side,
              bottom: bottom,
              child: _MeasureHeight(
                onHeight: (h) {
                  if ((h - _composerH).abs() > .5) setState(() => _composerH = h);
                },
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    // A round + on its own, then the pill field (the prototype's composer). Past one
                    // line the field grows upward and its buttons move to a row underneath.
                    Row(
                      crossAxisAlignment: (!_expanded && reply == null && files.isEmpty && sending.isEmpty && _voiceState == 'idle')
                          ? CrossAxisAlignment.center
                          : CrossAxisAlignment.end,
                      children: [
                        if (!_expanded) ...[plus, const SizedBox(width: 8)],
                        Expanded(
                          child: Glass(
                            radius: _expanded || _voiceLiveText.isNotEmpty || reply != null || files.isNotEmpty || sending.isNotEmpty ? 24 : 999,
                            padding: EdgeInsets.fromLTRB(reply != null ? 6 : 16, reply != null ? 6 : 5, 5, 5),
                            focused: _inputFocus.hasFocus,
                            child: AnimatedSize(
                              duration: const Duration(milliseconds: 120),
                              curve: Z.ease,
                              alignment: Alignment.bottomCenter,
                              child: Column(
                                mainAxisSize: MainAxisSize.min,
                                crossAxisAlignment: CrossAxisAlignment.stretch,
                                children: [
                                  // What this message answers, inside the box and above the words.
                                  if (reply != null)
                                    Padding(
                                      padding: const EdgeInsets.only(top: 1, bottom: 4),
                                      child: SpringIn(
                                        scale: .96,
                                        dy: 4,
                                        duration: 160,
                                        child: Container(
                                          padding: const EdgeInsets.fromLTRB(12, 7, 4, 7),
                                          decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(18)),
                                          child: Row(
                                          children: [
                                            ZIcon(ZIcons.reply, size: 18, color: accent),
                                            const SizedBox(width: 10),
                                            Expanded(
                                              child: Column(
                                                crossAxisAlignment: CrossAxisAlignment.start,
                                                mainAxisSize: MainAxisSize.min,
                                                children: [
                                                  Text('Replying to ${reply['name']}', style: Z.t(13.5, weight: FontWeight.w600)),
                                                  Text(
                                                    () {
                                                      final w = ownWords('${reply['text']}').replaceAll(RegExp(r'\s+'), ' ');
                                                      return w.isEmpty ? 'Files' : w;
                                                    }(),
                                                    maxLines: 1,
                                                    overflow: TextOverflow.ellipsis,
                                                    style: Z.t(13, color: Z.textDim),
                                                  ),
                                                ],
                                              ),
                                            ),
                                            Pressable(
                                              onTap: () => setState(() => _replies.remove(id)),
                                              semantics: 'Cancel reply',
                                              child: SizedBox(width: 34, height: 34, child: Center(child: ZIcon(ZIcons.close, size: 16, color: Z.textDim))),
                                            ),
                                          ],
                                        ),
                                        ),
                                      ),
                                    ),
                                  Padding(
                                    padding: EdgeInsets.only(left: reply != null ? 10 : 0),
                                    child: Column(
                                      mainAxisSize: MainAxisSize.min,
                                      crossAxisAlignment: CrossAxisAlignment.stretch,
                                      children: [
                                        if (files.isNotEmpty || sending.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 6, right: 6), child: _attachmentStrip(id, files, sending)),
                                        if (_voiceState != 'idle')
                                          _voiceTypingBar(accent, onAccent)
                                        else if (_expanded) ...[
                                          Padding(padding: const EdgeInsets.only(top: 4, right: 10), child: field),
                                          Row(children: [innerPlus, const Spacer(), micOrSend]),
                                        ] else
                                          Row(
                                            crossAxisAlignment: CrossAxisAlignment.center,
                                            children: [
                                              Expanded(
                                                child: LayoutBuilder(
                                                  builder: (context, c) {
                                                    _fieldWidth = c.maxWidth;
                                                    return field;
                                                  },
                                                ),
                                              ),
                                              const SizedBox(width: 4),
                                              micOrSend,
                                            ],
                                          ),
                                      ],
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          ),
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// Drag a message to the right to reply to it: the bubble follows the finger, a reply icon
/// fills in the bot's colour, and letting go past the mark sets the reply chip.
class _SwipeReply extends StatefulWidget {
  const _SwipeReply({required this.child, required this.onReply, required this.accent});
  final Widget child;
  final VoidCallback onReply;
  final Color accent;
  @override
  State<_SwipeReply> createState() => _SwipeReplyState();
}

class _SwipeReplyState extends State<_SwipeReply> with SingleTickerProviderStateMixin {
  static const _mark = 64.0;
  static const _max = 96.0;
  double _dx = 0;
  bool _armed = false;
  late final AnimationController _back = AnimationController(vsync: this, duration: const Duration(milliseconds: 150))
    ..addListener(() => setState(() => _dx = _from * (1 - Curves.easeOutCubic.transform(_back.value))));
  double _from = 0;

  @override
  void initState() {
    super.initState();
    _back; // Made now: first made in dispose(), a row that was never swiped would look up a dead context.
  }

  @override
  void dispose() {
    _back.dispose();
    super.dispose();
  }

  // Raw pointer events, so the drag works on the text too (the text's own selection
  // gestures would win the gesture arena). A mostly-sideways drag to the right starts it;
  // an up or down move first leaves the list to scroll.
  Offset? _start;
  bool _tracking = false, _ignored = false;

  void _down(PointerDownEvent e) {
    _start = e.position;
    _tracking = false;
    // A finger on a wide table or code block scrolls that, it does not answer the message.
    _ignored = SideScroll.pointer == e.pointer;
  }

  void _move(PointerMoveEvent e) {
    final start = _start;
    if (start == null || _ignored) return;
    final d = e.position - start;
    if (!_tracking) {
      if (d.dy.abs() > 12 || d.dx < -12) {
        _ignored = true;
        return;
      }
      if (d.dx > 14 && d.dx > d.dy.abs() * 1.6) {
        _tracking = true;
        if (_back.isAnimating) _back.stop();
      } else {
        return;
      }
    }
    final raw = max(0.0, d.dx - 14);
    // Past the mark the bubble slows down, so the drag feels held.
    final next = (raw <= _mark ? raw : _mark + (raw - _mark) * .35).clamp(0.0, _max);
    final armed = next >= _mark;
    if (armed && !_armed) Haptic.light();
    setState(() {
      _dx = next;
      _armed = armed;
    });
  }

  void _up([PointerEvent? _]) {
    _start = null;
    if (!_tracking) return;
    _tracking = false;
    if (_armed) widget.onReply();
    _armed = false;
    _from = _dx;
    _back.forward(from: 0);
  }

  @override
  Widget build(BuildContext context) {
    final t = (_dx / _mark).clamp(0.0, 1.0);
    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: _down,
      onPointerMove: _move,
      onPointerUp: _up,
      onPointerCancel: _up,
      child: Stack(
        alignment: Alignment.centerLeft,
        children: [
          if (_dx > 2)
            Positioned(
              left: 4,
              child: Opacity(
                opacity: t,
                child: Transform.scale(
                  scale: .6 + .4 * t,
                  child: Container(
                    width: 32,
                    height: 32,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(
                      shape: BoxShape.circle,
                      color: _armed ? widget.accent : widget.accent.withValues(alpha: .14),
                    ),
                    child: ZIcon(ZIcons.reply, size: 16, color: _armed ? Colors.white : widget.accent),
                  ),
                ),
              ),
            ),
          Transform.translate(offset: Offset(_dx, 0), child: widget.child),
        ],
      ),
    );
  }
}

/// Reports its child's height after each layout (the composer's, for the list's padding).
class _MeasureHeight extends SingleChildRenderObjectWidget {
  const _MeasureHeight({required this.onHeight, super.child});
  final ValueChanged<double> onHeight;
  @override
  RenderObject createRenderObject(BuildContext context) => _RenderMeasure(onHeight);
  @override
  void updateRenderObject(BuildContext context, _RenderMeasure r) => r.onHeight = onHeight;
}

class _RenderMeasure extends RenderProxyBox {
  _RenderMeasure(this.onHeight);
  ValueChanged<double> onHeight;
  double? _last;
  @override
  void performLayout() {
    super.performLayout();
    final h = size.height;
    if (h != _last) {
      _last = h;
      WidgetsBinding.instance.addPostFrameCallback((_) => onHeight(h));
    }
  }
}

/// Pictures, large: swipe between them, pinch to zoom, a tap on the dark closes.
class _Gallery extends StatefulWidget {
  const _Gallery({required this.store, required this.items, required this.start, required this.onDownload, this.onReply});
  final Store store;
  final void Function(GalleryItem)? onReply;
  final List<GalleryItem> items;
  final int start;
  final Future<void> Function(SentFile) onDownload;
  @override
  State<_Gallery> createState() => _GalleryState();
}

class _GalleryState extends State<_Gallery> {
  late final _pages = PageController(initialPage: widget.start.clamp(0, widget.items.length - 1));
  late int _at = widget.start.clamp(0, widget.items.length - 1);
  final _strip = ScrollController();
  double _drag = 0;

  void _show(int i) {
    setState(() => _at = i);
    if (!_strip.hasClients) return;
    final p = _strip.position;
    _strip.animateTo((i * 86.0 + 55 - p.viewportDimension / 2).clamp(0, p.maxScrollExtent), duration: const Duration(milliseconds: 180), curve: Z.ease);
  }

  @override
  void dispose() {
    _strip.dispose();
    _pages.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final mq = MediaQuery.of(context);
    final item = widget.items[_at];
    return Material(
      type: MaterialType.transparency,
      child: Stack(
        children: [
          // A drag down closes it, like photo apps.
          Positioned.fill(
            child: GestureDetector(
              onTap: item.file?.video == true ? null : () => Navigator.pop(context),
              onVerticalDragUpdate: (d) => setState(() => _drag = (_drag + d.primaryDelta!).clamp(0, 400)),
              onVerticalDragEnd: (d) {
                if (_drag > 120 || (d.primaryVelocity ?? 0) > 700) {
                  Navigator.pop(context);
                } else {
                  setState(() => _drag = 0);
                }
              },
              child: Transform.translate(
                offset: Offset(0, _drag),
                child: Opacity(
                  opacity: (1 - _drag / 500).clamp(.3, 1),
                  child: PageView.builder(
                    controller: _pages,
                    itemCount: widget.items.length,
                    onPageChanged: _show,
                    itemBuilder: (_, i) => widget.items[i].file?.video == true
                        ? GalleryVideo(store: widget.store, file: widget.items[i].file!, onDownload: () => widget.onDownload(widget.items[i].file!))
                        : InteractiveViewer(
                      maxScale: 5,
                      child: Padding(
                        padding: EdgeInsets.only(top: mq.padding.top + 70, bottom: widget.items.length > 1 ? mq.padding.bottom + 84 : 0),
                        child: Image(image: widget.items[i].image, fit: BoxFit.contain, gaplessPlayback: true, errorBuilder: (_, _, _) => Center(child: ZIcon(ZIcons.image, size: 40, color: Z.textDim))),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
          Positioned(
            left: 16,
            right: 16,
            top: mq.padding.top + 12,
            child: Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(item.label, maxLines: 3, overflow: TextOverflow.ellipsis, style: Z.t(15.5, weight: FontWeight.w600, height: 1.35, color: Colors.white)),
                      if (widget.items.length > 1) Text('${_at + 1} / ${widget.items.length}', style: Z.t(13, color: const Color(0xB3FFFFFF))),
                    ],
                  ),
                ),
                const SizedBox(width: 10),
                if (item.message != null && widget.onReply != null) ...[
                  GlassIconButton(
                    icon: ZIcons.reply,
                    label: 'Reply',
                    onTap: () {
                      Navigator.pop(context);
                      widget.onReply!(item);
                    },
                  ),
                  const SizedBox(width: 10),
                ],
                if (item.file != null) ...[GlassIconButton(icon: ZIcons.download, label: 'Download', onTap: () => widget.onDownload(item.file!)), const SizedBox(width: 10)],
                GlassIconButton(icon: ZIcons.close, label: 'Close', onTap: () => Navigator.pop(context)),
              ],
            ),
          ),
          // Small previews of the others: a tap goes straight to one.
          if (widget.items.length > 1)
            Positioned(
              left: 0,
              right: 0,
              bottom: mq.padding.bottom + 18,
              height: 56,
              child: Center(
                child: ListView.separated(
                  controller: _strip,
                  scrollDirection: Axis.horizontal,
                  shrinkWrap: true,
                  padding: const EdgeInsets.symmetric(horizontal: 16),
                  itemCount: widget.items.length,
                  separatorBuilder: (_, _) => const SizedBox(width: 8),
                  itemBuilder: (_, i) => Pressable(
                    scale: .95,
                    onTap: () => _pages.animateToPage(i, duration: const Duration(milliseconds: 180), curve: Z.ease),
                    semantics: widget.items[i].label,
                    child: AnimatedOpacity(
                      duration: const Duration(milliseconds: 150),
                      opacity: i == _at ? 1 : .5,
                      child: Container(
                        width: 78,
                        clipBehavior: Clip.antiAlias,
                        decoration: BoxDecoration(
                          color: const Color(0xFF222222),
                          borderRadius: BorderRadius.circular(10),
                          border: Border.all(color: i == _at ? Colors.white : Colors.transparent, width: 2),
                        ),
                        child: Stack(
                          fit: StackFit.expand,
                          children: [
                            Image(image: widget.items[i].image, fit: BoxFit.contain, gaplessPlayback: true, errorBuilder: (_, _, _) => const SizedBox()),
                            if (widget.items[i].file?.video == true) const Center(child: PlayBadge(size: 20)),
                          ],
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// Another Bot's message, or any bubble that was held: the whole message, with Reply, Pin
/// and Copy (web #msg-sheet).
class _MessageSheet extends StatefulWidget {
  const _MessageSheet({required this.store, required this.botId, required this.messageId, required this.onReply, required this.onOpenMedia, required this.onError});
  final void Function(List<GalleryItem>, int) onOpenMedia;
  final Store store;
  final String botId;
  final Object messageId;
  final ValueChanged<Json> onReply;
  final ValueChanged<String> onError;
  @override
  State<_MessageSheet> createState() => _MessageSheetState();
}

class _MessageSheetState extends State<_MessageSheet> {
  bool _busy = false, _copied = false;

  Json? get m {
    for (final x in widget.store.messages[widget.botId] ?? const <Json>[]) {
      if (x['id'] == widget.messageId) return x;
    }
    return null;
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final s = widget.store;
    final msg = m;
    final mq = MediaQuery.of(context);
    if (msg == null) return const SizedBox();
    final role = msg['role'];
    final from = role == 'user' ? null : s.bot((msg['fromBot'] ?? msg['botId']) as String?);
    final kind = role == 'peer' ? 'Message' : role == 'reply' || role == 'peer_reply' ? 'Reply' : role == 'agent' ? 'Sub-agent report' : role == 'call' ? 'Voice call' : '';
    final text = wordsOf(msg);
    final (body, _) = splitAttachments(text);
    final pinned = msg['pinned'] == true;
    Widget action(String icon, String label, VoidCallback onTap, {bool on = false}) => Expanded(
      child: Pressable(
        scale: .95,
        onTap: _busy ? null : onTap,
        semantics: label,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 150),
          padding: const EdgeInsets.symmetric(vertical: 12),
          decoration: BoxDecoration(color: on ? Z.bgActive : Z.cardHi, borderRadius: BorderRadius.circular(16)),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [ZIcon(icon, size: 20), SizedBox(height: 5), Text(label, style: Z.t(13.5))],
          ),
        ),
      ),
    );
    return Align(
      alignment: Alignment.bottomCenter,
      child: Padding(
        padding: EdgeInsets.fromLTRB(10, mq.padding.top + 40, 10, mq.padding.bottom + 10),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 560),
          child: Material(
            type: MaterialType.transparency,
            child: Container(
              decoration: BoxDecoration(
                color: Z.surface,
                borderRadius: BorderRadius.circular(26),
                border: Border.all(color: Z.line),
                boxShadow: Z.shadowPop,
              ),
              padding: const EdgeInsets.fromLTRB(16, 14, 16, 14),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Center(
                    child: Container(width: 36, height: 4, margin: const EdgeInsets.only(bottom: 12), decoration: BoxDecoration(color: const Color(0x33FFFFFF), borderRadius: BorderRadius.circular(2))),
                  ),
                  Row(
                    children: [
                      if (from != null)
                        BotAvatar(id: '${from['id']}', color: '${from['color']}', shape: from['shape'] as String?, working: false, size: 38, lift: .4)
                      else
                        MeAvatar(store: s, size: 38),
                      const SizedBox(width: 10),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(senderName(s, msg), style: Z.t(16, weight: FontWeight.w600)),
                            Text([kind, if (msg['at'] is num) whenLabel(msg['at'] as num)].where((x) => x.isNotEmpty).join(' · '), style: Z.t(12.5, color: Z.textDim)),
                          ],
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 12),
                  ConstrainedBox(
                    constraints: BoxConstraints(maxHeight: mq.size.height * (role == 'call' ? .64 : .5)),
                    child: SingleChildScrollView(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          SelectionArea(child: role == 'user' ? Text(body, style: Z.t(15.5, height: 1.55)) : Markdown(body, style: Z.t(15.5, height: 1.55))),
                          FilePreviews(store: s, message: msg, onOpen: widget.onOpenMedia),
                        ],
                      ),
                    ),
                  ),
                  const SizedBox(height: 14),
                  if (role == 'user' || role == 'bot' || role == 'quick_reply') ...[
                    Row(
                      mainAxisAlignment: MainAxisAlignment.spaceBetween,
                      children: [
                        for (final e in const ['👍', '❤️', '😂', '😮', '🙏', '🔥'])
                          Pressable(
                            scale: .85,
                            semantics: 'React $e',
                            onTap: () {
                              Haptic.light();
                              Navigator.pop(context);
                              s.reactMessage(widget.botId, msg['id'] as Object, msg['reaction'] == e ? null : e).catchError((Object err) {
                                if (err is! LoginRequired) widget.onError(err is ApiException ? err.message : '$err');
                              });
                            },
                            child: Container(
                              width: 46,
                              height: 46,
                              alignment: Alignment.center,
                              decoration: BoxDecoration(color: msg['reaction'] == e ? Z.bgActive : Z.cardHi, shape: BoxShape.circle),
                              child: Text(e, style: const TextStyle(fontSize: 23)),
                            ),
                          ),
                      ],
                    ),
                    const SizedBox(height: 10),
                  ],
                  Row(
                    children: [
                      action(ZIcons.reply, 'Reply', () {
                        Navigator.pop(context);
                        widget.onReply(msg);
                      }),
                      const SizedBox(width: 8),
                      action(ZIcons.pin, pinned ? 'Unpin' : 'Pin', () async {
                        setState(() => _busy = true);
                        try {
                          await s.pinMessage(widget.botId, msg['id'] as Object, !pinned);
                        } catch (e) {
                          if (e is! LoginRequired) widget.onError(e is ApiException ? e.message : '$e');
                        } finally {
                          if (mounted) setState(() => _busy = false);
                        }
                      }, on: pinned),
                      const SizedBox(width: 8),
                      action(ZIcons.copy, _copied ? 'Copied' : 'Copy', () async {
                        await Clipboard.setData(ClipboardData(text: body));
                        Haptic.light();
                        if (!mounted) return;
                        setState(() => _copied = true);
                        Future.delayed(const Duration(milliseconds: 1400), () {
                          if (mounted) setState(() => _copied = false);
                        });
                      }),
                    ],
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Three dots that hop one after another while the bot works.
class _TypingDots extends StatefulWidget {
  const _TypingDots();
  @override
  State<_TypingDots> createState() => _TypingDotsState();
}

class _TypingDotsState extends State<_TypingDots> with SingleTickerProviderStateMixin {
  late final _c = AnimationController(vsync: this, duration: const Duration(milliseconds: 1200))..repeat();
  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: _c,
    builder: (_, _) => Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        for (var i = 0; i < 3; i++)
          Builder(builder: (_) {
            final t = (_c.value - i * .125) % 1.0;
            final up = t < .6 ? sin(t / .6 * pi) : 0.0;
            return Container(
              width: 6,
              height: 6,
              margin: EdgeInsets.only(right: i < 2 ? 4 : 0),
              transform: Matrix4.translationValues(0, -3 * up, 0),
              decoration: BoxDecoration(color: Z.textDim.withValues(alpha: .35 + .65 * up), shape: BoxShape.circle),
            );
          }),
      ],
    ),
  );
}

class _Shimmer extends StatefulWidget {
  const _Shimmer({required this.text});
  final String text;
  @override
  State<_Shimmer> createState() => _ShimmerState();
}

class _ShimmerState extends State<_Shimmer> with SingleTickerProviderStateMixin {
  late final _c = AnimationController(vsync: this, duration: const Duration(seconds: 2))..repeat();
  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: _c,
    builder: (context, child) {
      // CSS: a 220%-wide gradient sliding from 200% to -20%.
      final shift = 2.0 - 2.2 * _c.value;
      return ShaderMask(
        blendMode: BlendMode.srcIn,
        shaderCallback: (r) => LinearGradient(
          colors: [Z.textDim, Z.text, Z.textDim],
          stops: const [.35, .5, .65],
          transform: _Slide(shift),
        ).createShader(Rect.fromLTWH(0, 0, r.width * 2.2, r.height)),
        child: child,
      );
    },
    child: Text(
      widget.text,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: Z.t(14, color: Colors.white),
    ),
  );
}

class _Slide extends GradientTransform {
  const _Slide(this.f);
  final double f;
  @override
  Matrix4? transform(Rect bounds, {TextDirection? textDirection}) => Matrix4.translationValues(-bounds.width * (f - 1) / 2.2, 0, 0);
}

/// A Bot's question, permission request or secure login card (web renderMessage).
bool _isApproval(Json? m) => m != null && m['question'] is Map && (m['question'] as Map)['type'] == 'file_approval' && '${m['text'] ?? ''}'.isEmpty;

/// Permission cards that follow each other, as one tag. The newest waiting one can be answered
/// without opening it.
class _ApprovalGroup extends StatefulWidget {
  const _ApprovalGroup({super.key, required this.group, required this.card});
  final List<Json> group;
  final Widget Function(Json) card;
  @override
  State<_ApprovalGroup> createState() => _ApprovalGroupState();
}

class _ApprovalGroupState extends State<_ApprovalGroup> {
  bool _open = false;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    List<Json> having(String state) => [for (final m in widget.group) if (asJson(m['question'])['state'] == state) m];
    final waiting = having('pending');
    final said = [
      if (waiting.isNotEmpty) '${waiting.length} waiting',
      for (final (state, word) in const [('approved', 'approved'), ('denied', 'denied'), ('expired', 'closed')])
        if (having(state).isNotEmpty) '${having(state).length} $word',
    ].join(', ');
    final shown = _open ? widget.group : waiting.reversed.take(1).toList();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Center(
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 2),
            child: Pressable(
              scale: .96,
              onTap: () => setState(() => _open = !_open),
              semantics: '${widget.group.length} permission requests, $said',
              child: Container(
                padding: const EdgeInsets.fromLTRB(12, 5, 10, 5),
                decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(999), border: Border.all(color: Z.line)),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Flexible(
                      child: Text(
                        '${widget.group.length} permission requests · $said',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: Z.t(12.5, color: waiting.isEmpty ? Z.textDim : Z.text, weight: waiting.isEmpty ? FontWeight.w400 : FontWeight.w600),
                      ),
                    ),
                    const SizedBox(width: 5),
                    AnimatedRotation(turns: _open ? .25 : 0, duration: const Duration(milliseconds: 180), child: ZIcon(ZIcons.chevron, size: 12, color: Z.textDim)),
                  ],
                ),
              ),
            ),
          ),
        ),
        for (final m in shown) Padding(padding: const EdgeInsets.only(top: 6), child: widget.card(m)),
      ],
    );
  }
}

class _QuestionCard extends StatefulWidget {
  const _QuestionCard({super.key, required this.message, required this.question, required this.store, required this.accent, required this.onOpenScreen, required this.onError});
  final Json message, question;
  final Store store;
  final Color accent;
  final VoidCallback onOpenScreen;
  final ValueChanged<String> onError;
  @override
  State<_QuestionCard> createState() => _QuestionCardState();
}

class _QuestionCardState extends State<_QuestionCard> {
  bool _busy = false;
  final _user = TextEditingController();
  final _pass = TextEditingController();
  final _answer = TextEditingController();
  bool _save = false;
  String _result = '';

  Json get q => widget.question;
  Json get m => widget.message;
  String get _path => '/api/bots/${Uri.encodeComponent(widget.store.activeId ?? '')}';

  @override
  void dispose() {
    _user.dispose();
    _pass.dispose();
    _answer.dispose();
    super.dispose();
  }

  Future<void> _post(String path, Object body) async {
    setState(() => _busy = true);
    try {
      await widget.store.call('POST', path, body);
    } catch (e) {
      if (e is! LoginRequired) widget.onError('$e');
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _login() async {
    if (_user.text.isEmpty || _pass.text.isEmpty) return;
    setState(() {
      _busy = true;
      _result = q['saveOnly'] == true ? 'Saving…' : 'Filling credentials securely…';
    });
    try {
      await widget.store.call('POST', '$_path/logins/${m['id']}', {'username': _user.text, 'password': _pass.text, 'save': _save || q['saveOnly'] == true});
      _user.clear();
      _result = q['saveOnly'] == true ? 'Saved in Vault.' : 'Credentials filled.';
    } catch (e) {
      _result = e is ApiException ? e.message : '$e';
      _busy = false;
    } finally {
      _pass.clear();
      if (mounted) setState(() {});
    }
  }

  Widget _pill(String label, VoidCallback onTap, {bool primary = false}) => Pressable(
    onTap: _busy ? null : onTap,
    semantics: label,
    child: AnimatedOpacity(
      opacity: _busy ? .5 : 1,
      duration: const Duration(milliseconds: 150),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 7),
        decoration: BoxDecoration(color: primary ? Z.blue : Z.cardHi, borderRadius: BorderRadius.circular(999)),
        child: Text(label, style: Z.t(16, color: primary ? Z.ink : Z.text)),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final pending = q['picked'] == null && (q['state'] == null || q['state'] == 'pending');
    final type = q['type'];
    final children = <Widget>[];
    Widget label(String t) => Padding(
      padding: const EdgeInsets.only(bottom: 4),
      child: Text(t, style: Z.t(13, color: Z.textDim)),
    );
    Widget title() => Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Text(
        '${q['title'] ?? ''}',
        style: Z.t(16.5, weight: FontWeight.w500, color: Z.text),
      ),
    );
    Widget note(String t) => Padding(
      padding: const EdgeInsets.only(bottom: 4),
      child: Text(t, style: Z.t(15, color: Z.textDim)),
    );
    var border = Z.line;

    if (type == 'secure_login') {
      children.addAll([label('Secure login'), title(), note('${q['origin'] ?? ''}')]);
      if (q['state'] == 'pending') {
        Widget field(String l, TextEditingController c, {bool secret = false}) => Padding(
          padding: const EdgeInsets.only(top: 12),
          child: ZField(
            controller: c,
            label: l,
            obscure: secret,
            autofill: secret ? const [AutofillHints.password] : const [AutofillHints.username],
            fill: Z.card,
            border: Z.lineStrong,
            radius: Z.rSm,
          ),
        );
        children.addAll([
          field('Email or username', _user),
          field('Website password', _pass, secret: true),
          if (q['saveOnly'] != true)
          Padding(
            padding: const EdgeInsets.only(top: 12),
            child: GestureDetector(
              onTap: () => setState(() => _save = !_save),
              child: Row(
                children: [
                  AnimatedContainer(
                    duration: const Duration(milliseconds: 150),
                    width: 18,
                    height: 18,
                    decoration: BoxDecoration(
                      color: _save ? Z.white : Colors.transparent,
                      borderRadius: BorderRadius.circular(4),
                      border: Border.all(color: _save ? Z.white : Z.textDim, width: 1.5),
                    ),
                    child: _save ? ZIcon(ZIcons.check, size: 14, color: Z.ink, stroke: 2.4) : null,
                  ),
                  const SizedBox(width: 8),
                  Text('Save in Vault', style: Z.t(14, color: Z.textDim)),
                ],
              ),
            ),
          ),
          Padding(
            padding: const EdgeInsets.only(top: 12),
            child: ZButton(q['saveOnly'] == true ? 'Save in Vault' : 'Fill securely', primary: true, busy: _busy, onTap: _busy ? null : _login),
          ),
          if (_result.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(_result, style: Z.t(14, color: Z.textDim)),
            ),
        ]);
      } else {
        children.add(note(q['state'] == 'saved' ? 'Saved in Vault.' : q['state'] == 'filled' ? 'Credentials filled. ZevBot will check the page to confirm sign-in.' : 'This login request has closed.'));
      }
    } else if (type == 'file_approval') {
      border = Z.lineStrong;
      const always = {
        'share': 'Always allow sharing',
        'replace': 'Always allow editing files',
        'delete': 'Always allow deleting files',
        'command': 'Always allow commands',
        'app': 'Always allow app actions',
        'database': 'Always allow database queries',
        'browser': 'Always allow browser actions',
        'login': 'Always allow saved logins',
        'server': 'Always allow server changes',
      };
      children.addAll([label(q['action'] == 'server' ? 'Server change (root)' : 'Permission request'), title()]);
      if ('${q['detail'] ?? ''}'.isNotEmpty) {
        children.add(
          ConstrainedBox(
            constraints: const BoxConstraints(maxHeight: 320),
            child: Container(
              width: double.infinity,
              padding: const EdgeInsets.all(10),
              decoration: BoxDecoration(
                color: Z.cardHi,
                borderRadius: BorderRadius.circular(Z.rSm),
                border: Border.all(color: Z.line),
              ),
              child: SingleChildScrollView(
                child: SelectableText(
                  '${q['detail']}',
                  style: TextStyle(fontFamily: 'monospace', fontSize: 13, height: 1.6, color: Z.text),
                ),
              ),
            ),
          ),
        );
      }
      if (q['state'] == 'pending') {
        String approval(String kind) => '$_path/approvals/${m['id']}';
        children.add(
          Padding(
            padding: const EdgeInsets.only(top: 10),
            child: Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                _pill('Deny', () => _post(approval('deny'), {'allow': false, 'remember': false})),
                // What could not be undone is approved one at a time.
                if (q['once'] != true) _pill(always[q['action']] ?? 'Always allow this category', () => _post(approval('remember'), {'allow': true, 'remember': true})),
                _pill('Allow once', () => _post(approval('allow'), {'allow': true, 'remember': false}), primary: true),
              ],
            ),
          ),
        );
      } else {
        children.add(Padding(padding: const EdgeInsets.only(top: 8), child: note(const {'approved': 'Approved', 'denied': 'Denied', 'expired': 'Expired'}[q['state']] ?? 'Closed')));
      }
    } else {
      final answered = q['picked'] != null || q['state'] != null;
      children.add(title());
      if (q['state'] != null) children.add(note(q['state'] == 'answered' ? 'Answered' : q['state'] == 'skipped' ? 'Skipped' : 'Closed'));
      if (q['handoff'] == true && q['picked'] == null && q['state'] == null) {
        children.add(note('The bot is continuing other work. Open the screen when you can.'));
        children.add(
          Padding(
            padding: const EdgeInsets.only(top: 4, bottom: 6),
            child: Align(alignment: Alignment.centerLeft, child: _pill('Open screen', widget.onOpenScreen, primary: true)),
          ),
        );
      }
      final options = ((q['options'] as List?) ?? const []).map((o) => '$o').toList();
      if (q['state'] == null) {
        for (var k = 0; k < options.length; k++) {
          final picked = q['picked'] == k;
          children.add(
            AnimatedOpacity(
              opacity: answered && !picked ? .8 : 1,
              duration: const Duration(milliseconds: 150),
              child: Pressable(
                scale: .98,
                onTap: answered
                    ? null
                    : () {
                        setState(() => q['picked'] = k);
                        widget.store.send(options[k], answer: {'messageId': m['id'], 'option': k}).catchError((Object e) {
                          if (e is! LoginRequired) widget.onError('$e');
                        });
                      },
                semantics: options[k],
                child: Container(
                  padding: const EdgeInsets.symmetric(vertical: 10),
                  child: Row(
                    children: [
                      AnimatedContainer(
                        duration: const Duration(milliseconds: 150),
                        width: 30,
                        height: 30,
                        alignment: Alignment.center,
                        decoration: BoxDecoration(
                          color: picked ? Z.blue : Z.cardHi,
                          shape: BoxShape.circle,
                        ),
                        child: Text('ABCDEF'[min(k, 5)], style: Z.t(13, color: picked ? Z.ink : Z.textDim)),
                      ),
                      const SizedBox(width: 10),
                      Expanded(
                        child: Text(options[k], style: Z.t(15, color: picked ? Z.text : Z.textDim)),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          );
        }
        if (!answered && q['handoff'] != true) {
          children.add(Row(children: [
            Expanded(child: ZField(controller: _answer, label: 'Custom answer')),
            const SizedBox(width: 8),
            _pill('Send', () async {
              final value = _answer.text.trim();
              if (value.isEmpty || widget.store.activeId != m['botId']) return;
              setState(() => _busy = true);
              try {
                await widget.store.send(value, answer: {'messageId': m['id']});
                if (mounted) setState(() => q['state'] = 'answered');
              } catch (e) {
                if (mounted) { setState(() => _busy = false); widget.onError('$e'); }
              }
            }),
          ]));
        }
      }
    }

    return Align(
      alignment: Alignment.centerLeft,
      child: ConstrainedBox(
        constraints: BoxConstraints(maxWidth: MediaQuery.sizeOf(context).width - 24),
        child: Stack(
          children: [
            Container(
              width: double.infinity,
              padding: const EdgeInsets.fromLTRB(13, 13, 40, 13),
              decoration: BoxDecoration(
                color: Z.surface,
                border: Border.all(color: border),
                borderRadius: BorderRadius.only(topLeft: Radius.circular(Z.rLg), topRight: Radius.circular(Z.rLg), bottomRight: Radius.circular(Z.rLg), bottomLeft: Radius.circular(8)),
              ),
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: children),
            ),
            if (pending)
              Positioned(
                right: 10,
                top: 10,
                child: Pressable(
                  onTap: _busy ? null : () => _post('$_path/questions/${m['id']}/skip', {}),
                  semantics: 'Skip request',
                  child: SizedBox(
                    width: 26,
                    height: 26,
                    child: Center(
                      child: ZIcon(ZIcons.close, size: 18, color: Z.textDim),
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}


/// A hand-off from this Bot to a teammate (web `.task-card`): who has it, where it stands,
/// and the first line of the answer once it is back. A tap opens the teammate's chat.
class _TaskCard extends StatelessWidget {
  const _TaskCard({required this.to, required this.task, required this.status, required this.summary, required this.activity, required this.at, required this.onTap});
  final Json? to;
  final String task, status, summary, activity;
  final num? at;
  final VoidCallback? onTap;

  static const _labels = {'queued': 'Waiting', 'paused': 'Paused', 'running': 'Working', 'done': 'Done', 'failed': 'Could not finish', 'stopped': 'Stopped'};

  Color get _tone => switch (status) {
    'running' || 'queued' || 'paused' => Z.blueDot,
    'done' => const Color(0xFF5BC489),
    'failed' => Z.danger,
    _ => Z.textFaint,
  };

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final name = '${to?['name'] ?? 'A teammate'}';
    final open = status == 'queued' || status == 'running' || status == 'paused';
    final now = status == 'paused'
        ? 'Waits for the AI limit, then goes on by itself'
        : open
        ? (activity.trim().isNotEmpty ? activity.trim().split('\n').first : (status == 'queued' ? 'Waiting for $name to start' : '$name is on it'))
        : (status == 'stopped' ? 'Stopped before it finished' : summary);
    final time = at == null ? '' : DateFormat.jm().format(DateTime.fromMillisecondsSinceEpoch(at!.toInt()));
    return Pressable(
      scale: .98,
      onTap: onTap,
      semantics: 'Task for $name, ${_labels[status] ?? status}. Open $name',
      child: Container(
        padding: const EdgeInsets.fromLTRB(14, 12, 14, 13),
        decoration: BoxDecoration(
          color: Z.surface,
          borderRadius: BorderRadius.circular(Z.rMd),
          border: Border.all(color: Z.lineStrong),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            Row(
              children: [
                if (to != null) ...[BotAvatar(id: '${to!['id']}', color: '${to!['color']}', shape: to!['shape'] as String?, working: open && status != 'paused', size: 24, lift: 0), const SizedBox(width: 8)],
                Expanded(child: Text(name, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(14.5, weight: FontWeight.w500))),
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                  decoration: BoxDecoration(color: _tone.withValues(alpha: .12), borderRadius: BorderRadius.circular(999)),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Container(width: 6, height: 6, decoration: BoxDecoration(color: _tone, shape: BoxShape.circle)),
                      const SizedBox(width: 5),
                      Text(_labels[status] ?? status, style: Z.t(12, weight: FontWeight.w500, color: _tone)),
                    ],
                  ),
                ),
                if (time.isNotEmpty) ...[SizedBox(width: 8), Text(time, style: Z.t(12, color: Z.textFaint))],
              ],
            ),
            const SizedBox(height: 8),
            Text(task, maxLines: 2, overflow: TextOverflow.ellipsis, style: Z.t(14, color: Z.textDim, height: 1.4)),
            if (now.trim().isNotEmpty) ...[
              const SizedBox(height: 6),
              Text(now.replaceAll('\n', ' '), maxLines: 3, overflow: TextOverflow.ellipsis, style: Z.t(15, height: 1.45, color: open ? Z.textDim : Z.text)),
            ],
          ],
        ),
      ),
    );
  }
}


final _textFile = RegExp(r'\.(txt|md|markdown|csv|tsv|json|jsonl|log|srt|vtt|ya?ml|xml|svg|html?|css|scss|js|mjs|ts|tsx|jsx|vue|py|rs|go|java|kt|swift|dart|php|rb|c|cc|cpp|h|cs|sh|bat|ps1|sql|toml|ini|cfg|conf|env|properties|diff|patch|tex|text)$', caseSensitive: false);

/// Whether [name] is a text file the reader can show.
bool textViewable(String name) => _textFile.hasMatch(name);

/// Whether [name] opens in one of the in-app readers (text or PDF).
bool readable(String name) => textViewable(name) || pdfViewable(name);

/// A full-screen reader for a text file: Markdown renders, CSV shows as a table, anything
/// else as plain monospace text. Big files are cut so the phone stays quick.
class FileReader extends StatefulWidget {
  const FileReader({super.key, required this.name, required this.load, required this.onDownload});
  final String name;
  final Future<Uint8List> Function() load;
  final VoidCallback onDownload;

  @override
  State<FileReader> createState() => _FileReaderState();
}

class _FileReaderState extends State<FileReader> {
  late Future<String> _text = _read();

  Future<String> _read() async {
    final bytes = await widget.load();
    if (bytes.length > 3000000) throw 'This file is too big to show here. Download it instead.';
    var text = utf8.decode(bytes, allowMalformed: true).replaceFirst('\uFEFF', '').replaceAll('\r\n', '\n');
    // JSON saved on one line is unreadable; lay it out.
    if (_ext == 'json' && !text.trim().contains('\n')) {
      try {
        text = const JsonEncoder.withIndent('  ').convert(jsonDecode(text));
      } catch (_) {}
    }
    return text.length > 600000 ? '${text.substring(0, 600000)}\n\n…' : text;
  }

  String get _ext => widget.name.contains('.') ? widget.name.split('.').last.toLowerCase() : '';

  /// Written words read best in the app's own type; code and logs keep their columns.
  bool get _plain => _ext == 'txt' || _ext == 'text' || _ext == 'srt' || _ext == 'vtt';

  Widget _body(String text) {
    if (_ext == 'md' || _ext == 'markdown') {
      return SingleChildScrollView(
        padding: const EdgeInsets.fromLTRB(18, 16, 18, 40),
        child: SizedBox(width: double.infinity, child: SelectionArea(child: Markdown(text.replaceAll('```zev-card', '```text'), document: true, style: Z.t(16, height: 1.55)))),
      );
    }
    if (_ext == 'csv' || _ext == 'tsv') {
      final split = _ext == 'tsv' ? RegExp('\t') : RegExp(r',(?=(?:[^"]*"[^"]*")*[^"]*$)');
      final rows = [
        for (final line in const LineSplitter().convert(text).where((l) => l.trim().isNotEmpty).take(2000))
          [for (final c in line.split(split)) c.replaceAll(RegExp(r'^"|"$'), '').replaceAll('""', '"')],
      ];
      if (rows.isEmpty) return Center(child: Text('This file is empty.', style: Z.t(15, color: Z.textDim)));
      final cols = rows.map((r) => r.length).reduce(max);
      return SingleChildScrollView(
        padding: const EdgeInsets.all(14),
        child: Align(
          alignment: Alignment.topLeft,
          child: SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          child: Container(
            clipBehavior: Clip.antiAlias,
            decoration: BoxDecoration(color: Z.surface, borderRadius: BorderRadius.circular(14), border: Border.all(color: Z.line, width: .5)),
            child: Table(
              defaultColumnWidth: const IntrinsicColumnWidth(),
              border: TableBorder(horizontalInside: BorderSide(color: Z.line, width: .5)),
              children: [
                for (var i = 0; i < rows.length; i++)
                  TableRow(
                    decoration: i == 0 ? BoxDecoration(color: Z.cardHi) : null,
                    children: [
                      for (var c = 0; c < cols; c++)
                        Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
                          child: Text(c < rows[i].length ? rows[i][c] : '', style: Z.t(14, weight: i == 0 ? FontWeight.w600 : FontWeight.w400)),
                        ),
                    ],
                  ),
              ],
            ),
          ),
        ),
        ),
      );
    }
    if (text.trim().isEmpty) return Center(child: Text('This file is empty.', style: Z.t(15, color: Z.textDim)));
    if (_ext == 'svg') {
      return InteractiveViewer(
        maxScale: 6,
        child: Center(
          child: Container(
            margin: const EdgeInsets.all(20),
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(color: Colors.white, borderRadius: BorderRadius.circular(14)),
            child: SvgPicture.string(text, errorBuilder: (_, _, _) => Text("This picture couldn't be shown.", style: Z.t(15, color: Colors.black54))),
          ),
        ),
      );
    }
    // Forty lines a block, drawn as they scroll in, so a long log opens at once.
    final lines = text.split('\n');
    final style = Z.t(_plain ? 16 : 13.5, height: 1.5).copyWith(fontFamily: _plain ? null : 'monospace');
    return SelectionArea(
      child: ListView.builder(
        padding: const EdgeInsets.fromLTRB(18, 16, 18, 40),
        itemCount: (lines.length / 40).ceil(),
        itemBuilder: (_, i) => Text(lines.sublist(i * 40, min(lines.length, i * 40 + 40)).join('\n'), style: style),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final mq = MediaQuery.of(context);
    return ColoredBox(
      color: Z.bgMain,
      child: Column(
        children: [
          Container(
            height: 60 + mq.padding.top,
            padding: EdgeInsets.fromLTRB(16, mq.padding.top, 10, 0),
            decoration: BoxDecoration(color: Z.bgMain, border: Border(bottom: BorderSide(color: Z.line, width: .5))),
            child: Row(
              children: [
                Expanded(child: Text(widget.name, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(20, weight: FontWeight.w600, spacing: -.3))),
                GlassIconButton(icon: ZIcons.download, label: 'Download', onTap: widget.onDownload),
                const SizedBox(width: 8),
                GlassIconButton(icon: ZIcons.close, label: 'Close', onTap: () => Navigator.of(context).maybePop()),
              ],
            ),
          ),
          Expanded(
            child: Material(
              type: MaterialType.transparency,
              child: FutureBuilder<String>(
                future: _text,
                builder: (context, snap) {
                  if (snap.hasError) {
                    return ReaderError(snap.error is LoginRequired ? 'Please sign in again.' : '${snap.error}', onRetry: () => setState(() => _text = _read()));
                  }
                  if (snap.connectionState != ConnectionState.done) return const ReaderLoading();
                  return _body(snap.data!);
                },
              ),
            ),
          ),
        ],
      ),
    );
  }
}
