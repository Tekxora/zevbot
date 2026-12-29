import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../glass.dart';
import '../store.dart';
import '../theme.dart';
import 'details.dart';

/// Per-Bot Voice & Live Calling settings card embedded in Bot Details -> Settings.
class BotVoiceSettingsSection extends StatefulWidget {
  const BotVoiceSettingsSection({super.key, required this.store, required this.botId});
  final Store store;
  final String botId;

  @override
  State<BotVoiceSettingsSection> createState() => _BotVoiceSettingsSectionState();
}

class _BotVoiceSettingsSectionState extends State<BotVoiceSettingsSection> {
  static const _audioChannel = MethodChannel('com.zevbot.app/live_call_audio');

  final TextEditingController _styleCtrl = TextEditingController();
  bool _loading = true;
  bool _saving = false;
  String? _playingVoiceId;
  String? _loadingVoiceId;

  String _voiceName = 'Aoede';
  String _voiceGender = 'female';
  List<Map<String, dynamic>> _voices = const [];
  List<Map<String, dynamic>> _models = const [];
  List<String> _botModels = const [];

  @override
  void initState() {
    super.initState();
    _audioChannel.setMethodCallHandler((call) async {
      if (call.method == 'onPreviewEnded' && mounted) {
        setState(() => _playingVoiceId = null);
      }
    });
    _load();
  }

  @override
  void didUpdateWidget(BotVoiceSettingsSection old) {
    super.didUpdateWidget(old);
    if (old.botId != widget.botId) _load();
  }

  @override
  void dispose() {
    _stopPreview();
    _styleCtrl.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    setState(() => _loading = true);
    try {
      final results = await Future.wait([
        widget.store.call('GET', '/api/voice/catalog'),
        widget.store.call('GET', '/api/bots/${Uri.encodeComponent(widget.botId)}/voice'),
      ]);
      final cat = results[0] as Map? ?? const {};
      final cur = results[1] as Map? ?? const {};
      final voicesRaw = (cat['voices'] as List? ?? const []).map((e) => Map<String, dynamic>.from(e as Map)).toList();
      final modelsRaw = (cat['models'] as List? ?? const []).map((e) => Map<String, dynamic>.from(e as Map)).toList();
      if (!mounted) return;
      setState(() {
        _voices = voicesRaw;
        _models = modelsRaw;
        _voiceName = '${cur['voice_name'] ?? 'Aoede'}';
        _voiceGender = '${cur['voice_gender'] ?? 'female'}';
        _styleCtrl.text = '${cur['voice_style'] ?? ''}';
        _botModels = (cur['live_models'] as List? ?? const []).map((e) => '$e').toList();
        _loading = false;
      });
    } catch (_) {
      if (mounted) setState(() => _loading = false);
    }
  }

  Future<void> _save() async {
    setState(() => _saving = true);
    try {
      await widget.store.call('PUT', '/api/bots/${Uri.encodeComponent(widget.botId)}/voice', {
        'voice_name': _voiceName,
        'voice_gender': _voiceGender,
        'voice_style': _styleCtrl.text.trim(),
        'live_models': _botModels,
      });
    } catch (_) {
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  Future<void> _stopPreview() async {
    try {
      await _audioChannel.invokeMethod('stopWavPreview');
    } catch (_) {}
    if (mounted) setState(() => _playingVoiceId = null);
  }

  Future<void> _previewVoice(String voiceId) async {
    if (_playingVoiceId == voiceId) {
      await _stopPreview();
      return;
    }
    await _stopPreview();
    setState(() => _loadingVoiceId = voiceId);
    try {
      final uri = widget.store.api.resolve('/api/voice/preview');
      final client = HttpClient()..connectionTimeout = const Duration(seconds: 20);
      final req = await client.postUrl(uri);
      widget.store.api.authHeaders.forEach(req.headers.set);
      req.headers.contentType = ContentType.json;
      req.headers.set('Origin', widget.store.api.origin);
      req.add(utf8.encode(jsonEncode({'voice_name': voiceId})));
      final res = await req.close();
      final chunks = <int>[];
      await for (final c in res) {
        chunks.addAll(c);
      }
      client.close();
      final wavBytes = res.statusCode == 200
          ? decodeVoicePreviewPayload(Uint8List.fromList(chunks))
          : null;
      if (wavBytes != null && wavBytes.length > 44 && mounted) {
        setState(() {
          _loadingVoiceId = null;
          _playingVoiceId = voiceId;
        });
        await _audioChannel.invokeMethod('playWavPreview', {'bytes': wavBytes});
      } else if (mounted) {
        setState(() => _loadingVoiceId = null);
      }
    } catch (_) {
      if (mounted) setState(() => _loadingVoiceId = null);
    }
  }

  void _openVoicePickerSheet() {
    var filter = 'all';
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Z.surface,
      shape: const RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(24))),
      builder: (ctx) => StatefulBuilder(
        builder: (ctx, setSheetState) {
          final filtered = filter == 'all'
              ? _voices
              : _voices.where((v) => '${v['gender']}'.toLowerCase() == filter).toList();
          return DraggableScrollableSheet(
            expand: false,
            initialChildSize: 0.72,
            minChildSize: 0.45,
            maxChildSize: 0.9,
            builder: (_, scrollCtrl) => Column(
              children: [
                const SizedBox(height: 10),
                Container(width: 38, height: 4, decoration: BoxDecoration(color: Z.line, borderRadius: BorderRadius.circular(99))),
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 14, 16, 10),
                  child: Row(
                    children: [
                      Expanded(child: Text('Choose Voice', style: Z.t(18, weight: FontWeight.w600))),
                      Pressable(
                        onTap: () => Navigator.of(ctx).pop(),
                        child: ZIcon(ZIcons.close, size: 20, color: Z.textDim),
                      ),
                    ],
                  ),
                ),
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
                  child: Segments(
                    options: const [('all', 'All'), ('female', 'Female'), ('male', 'Male')],
                    value: filter,
                    onChanged: (v) => setSheetState(() => filter = v),
                  ),
                ),
                Expanded(
                  child: ListView.builder(
                    controller: scrollCtrl,
                    padding: const EdgeInsets.fromLTRB(16, 0, 16, 20),
                    itemCount: filtered.length,
                    itemBuilder: (_, i) {
                      final v = filtered[i];
                      final id = '${v['id']}';
                      final selected = id == _voiceName;
                      final playing = _playingVoiceId == id;
                      final loading = _loadingVoiceId == id;
                      return Container(
                        margin: const EdgeInsets.only(bottom: 8),
                        decoration: BoxDecoration(
                          color: selected ? Z.accentSoft : Z.card,
                          borderRadius: BorderRadius.circular(14),
                          border: Border.all(color: selected ? Z.blue : Z.line),
                        ),
                        child: Row(
                          children: [
                            Expanded(
                              child: Pressable(
                                onTap: () {
                                  setState(() {
                                    _voiceName = id;
                                    final g = '${v['gender'] ?? ''}';
                                    if (g == 'female' || g == 'male') _voiceGender = g;
                                  });
                                  _save();
                                  Navigator.of(ctx).pop();
                                },
                                child: Padding(
                                  padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
                                  child: Column(
                                    crossAxisAlignment: CrossAxisAlignment.start,
                                    children: [
                                      Text('${v['name']}', style: Z.t(15, weight: FontWeight.w600)),
                                      const SizedBox(height: 2),
                                      Text('${v['tone'] ?? ''} · ${v['gender'] ?? ''}', style: Z.t(12.5, color: Z.textDim)),
                                    ],
                                  ),
                                ),
                              ),
                            ),
                            Pressable(
                              onTap: loading
                                  ? null
                                  : () async {
                                      await _previewVoice(id);
                                      setSheetState(() {});
                                    },
                              semantics: playing ? 'Stop preview' : 'Play preview',
                              child: Container(
                                margin: const EdgeInsets.only(right: 10),
                                width: 36,
                                height: 36,
                                decoration: BoxDecoration(
                                  color: playing ? Z.blue : Z.cardHi,
                                  shape: BoxShape.circle,
                                  border: Border.all(color: playing ? Z.blue : Z.line),
                                ),
                                alignment: Alignment.center,
                                child: loading
                                    ? SizedBox(width: 14, height: 14, child: CircularProgressIndicator(strokeWidth: 2, color: Z.blue))
                                    : ZIcon(playing ? ZIcons.stop : ZIcons.play, size: 15, color: playing ? Colors.white : Z.text),
                              ),
                            ),
                          ],
                        ),
                      );
                    },
                  ),
                ),
              ],
            ),
          );
        },
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final activeVoice = _voices.firstWhere(
      (v) => '${v['id']}' == _voiceName,
      orElse: () => {'id': _voiceName, 'name': _voiceName, 'tone': 'Official voice', 'gender': _voiceGender},
    );
    final chainNames = _models.isNotEmpty
        ? _models.map((m) => '${m['label'] ?? m['id']}').toList()
        : const ['Gemini Live 1', 'Gemini 4 Live', 'Gemini 3.8 Live', 'Gemini 3.1 Flash Live', '2.5 Flash (Fallback)'];

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const DSection('Voice & Live Calling'),
        if (_loading)
          const DCard(children: [Padding(padding: EdgeInsets.all(16), child: Center(child: CircularProgressIndicator(strokeWidth: 2)))])
        else
          DCard(
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(14, 12, 14, 10),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Persona', style: Z.t(12.5, color: Z.textDim, weight: FontWeight.w600)),
                    const SizedBox(height: 8),
                    Segments(
                      options: const [('female', 'Female'), ('male', 'Male'), ('neutral', 'Neutral')],
                      value: _voiceGender,
                      onChanged: (v) {
                        setState(() => _voiceGender = v);
                        _save();
                      },
                    ),
                  ],
                ),
              ),
              DItem(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text('Voice', style: Z.t(15, weight: FontWeight.w600)),
                        Text('${activeVoice['name']} · ${activeVoice['tone'] ?? ''}', style: Z.t(12.5, color: Z.textDim)),
                      ],
                    ),
                  ),
                  Pressable(
                    onTap: () => _previewVoice(_voiceName),
                    semantics: 'Preview voice',
                    child: Container(
                      width: 34,
                      height: 34,
                      margin: const EdgeInsets.only(right: 8),
                      decoration: BoxDecoration(
                        color: _playingVoiceId == _voiceName ? Z.blue : Z.cardHi,
                        shape: BoxShape.circle,
                        border: Border.all(color: Z.line),
                      ),
                      alignment: Alignment.center,
                      child: ZIcon(
                        _playingVoiceId == _voiceName ? ZIcons.stop : ZIcons.play,
                        size: 14,
                        color: _playingVoiceId == _voiceName ? Colors.white : Z.text,
                      ),
                    ),
                  ),
                  Pressable(
                    onTap: _openVoicePickerSheet,
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
                      decoration: BoxDecoration(
                        color: Z.cardHi,
                        borderRadius: BorderRadius.circular(10),
                        border: Border.all(color: Z.line),
                      ),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text('Choose', style: Z.t(13.5, weight: FontWeight.w600)),
                          const SizedBox(width: 4),
                          ZIcon(ZIcons.chevronDown, size: 14, color: Z.textDim),
                        ],
                      ),
                    ),
                  ),
                ],
              ),
              Padding(
                padding: const EdgeInsets.fromLTRB(14, 10, 14, 12),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Speaking Style & Personality', style: Z.t(12.5, color: Z.textDim, weight: FontWeight.w600)),
                    const SizedBox(height: 6),
                    TextField(
                      controller: _styleCtrl,
                      maxLines: 3,
                      minLines: 2,
                      style: Z.t(14),
                      decoration: InputDecoration(
                        hintText: 'e.g. Warm, concise, speaks natural Roman Urdu & English…',
                        hintStyle: Z.t(13.5, color: Z.textDim),
                        filled: true,
                        fillColor: Z.cardHi,
                        contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
                        border: OutlineInputBorder(borderRadius: BorderRadius.circular(12), borderSide: BorderSide(color: Z.line)),
                        enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(12), borderSide: BorderSide(color: Z.line)),
                      ),
                      onEditingComplete: _save,
                    ),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            'Auto-fallback: ${chainNames.take(3).join(' → ')}',
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: Z.t(11.5, color: Z.textDim),
                          ),
                        ),
                        const SizedBox(width: 10),
                        Pressable(
                          onTap: _saving ? null : _save,
                          child: Text(_saving ? 'Saving…' : 'Save', style: Z.t(13, weight: FontWeight.w600, color: Z.blue)),
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ],
          ),
      ],
    );
  }
}


/// Decodes the response from `POST /api/voice/preview`, which returns JSON
/// `{"audio_base64": "...", "mime_type": "audio/wav"}` (or raw RIFF/WAVE bytes).
/// Returns valid RIFF/WAVE bytes, or null if the payload cannot be decoded.
Uint8List? decodeVoicePreviewPayload(Uint8List rawBytes) {
  if (rawBytes.length < 12) return null;
  // Direct RIFF/WAVE payload
  if (rawBytes[0] == 0x52 &&
      rawBytes[1] == 0x49 &&
      rawBytes[2] == 0x46 &&
      rawBytes[3] == 0x46 &&
      rawBytes[8] == 0x57 &&
      rawBytes[9] == 0x41 &&
      rawBytes[10] == 0x56 &&
      rawBytes[11] == 0x45) {
    return rawBytes;
  }
  try {
    final decoded = jsonDecode(utf8.decode(rawBytes));
    if (decoded is Map) {
      final b64 = decoded['audio_base64'];
      if (b64 is String && b64.isNotEmpty) {
        final wav = base64Decode(b64);
        if (wav.length > 44 &&
            wav[0] == 0x52 &&
            wav[1] == 0x49 &&
            wav[2] == 0x46 &&
            wav[3] == 0x46) {
          return wav;
        }
      }
    }
  } catch (_) {}
  return null;
}
