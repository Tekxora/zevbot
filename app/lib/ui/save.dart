import 'dart:async';
import 'dart:io' show Directory, File;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import '../api.dart';
import '../glass.dart';
import '../theme.dart';

const _channel = MethodChannel('com.zevbot.app/files');
final Set<String> _busy = {}; // files being fetched now, so a double tap does not save twice

/// Downloads a file and puts it straight on the phone: photos and videos in the gallery, music
/// in Music, the rest in Downloads. No picker opens; a small pill shows how far it is, then
/// where the file went, with Open.
Future<void> saveToPhone(BuildContext context, Backend api, String url, String name) => _fetch(context, api, url, name, (pill, file) async {
  final saved = await _channel.invokeMapMethod<String, String>('save', {'path': file.path, 'name': name});
  Haptic.medium();
  pill.finish('Saved to ${saved?['where'] ?? 'your phone'}', action: 'Open', onAction: () => _openWith(pill, name, uri: saved?['uri']));
});

/// Opens a file this app has no reader for (Word, Excel, zip…) in another app on the phone.
Future<void> openElsewhere(BuildContext context, Backend api, String url, String name) => _fetch(context, api, url, name, (pill, file) async {
  if (await _openWith(pill, name, path: file.path)) pill.remove();
}, verb: 'Opening');

Future<bool> _openWith(_Pill pill, String name, {String? uri, String? path}) async {
  final ext = name.contains('.') ? '${name.split('.').last.toUpperCase()} files' : 'this file';
  try {
    if (await _channel.invokeMethod<bool>('open', {'name': name, 'uri': ?uri, 'path': ?path}) == true) return true;
    pill.finish('No app on this phone opens $ext', failed: true);
  } on PlatformException catch (e) {
    pill.finish(e.message ?? "The file couldn't be opened.", failed: true);
  }
  return false;
}

Future<void> _fetch(BuildContext context, Backend api, String url, String name, Future<void> Function(_Pill, File) then, {String verb = 'Saving'}) async {
  if (!_busy.add(url)) return;
  // The root overlay, so the pill also shows over the photo viewer and the readers.
  final pill = _Pill(Overlay.of(context, rootOverlay: true), '$verb $name');
  try {
    final safe = name.replaceAll(RegExp(r'[/\\\x00]'), '_');
    final root = Directory('${(await getTemporaryDirectory()).path}/files');
    if (await root.exists()) {
      // Yesterday's copies; the app one of them was opened in is done with it by now.
      final old = DateTime.now().subtract(const Duration(days: 1));
      await for (final d in root.list()) {
        if ((await d.stat()).modified.isBefore(old)) d.delete(recursive: true).ignore();
      }
    }
    final dir = await Directory('${root.path}/${DateTime.now().microsecondsSinceEpoch}').create(recursive: true);
    final file = File('${dir.path}/$safe');
    await api.downloadTo(url, file, (got, total) => pill.progress(total > 0 ? got / total : null));
    await then(pill, file);
  } on LoginRequired {
    pill.remove();
  } on PlatformException catch (e) {
    pill.finish(e.message ?? "The file couldn't be saved.", failed: true);
  } catch (e) {
    pill.finish(e is ApiException ? '$e' : "The file couldn't be downloaded. Try again.", failed: true);
  } finally {
    _busy.remove(url);
  }
}

typedef _PillState = ({String text, double? progress, bool done, bool failed, String? action, VoidCallback? onAction});

class _Pill {
  _Pill(OverlayState overlay, String text) : _state = ValueNotifier((text: text, progress: null, done: false, failed: false, action: null, onAction: null)) {
    _last?.remove(); // one pill at a time
    _last = this;
    overlay.insert(_entry);
  }
  static _Pill? _last;
  final ValueNotifier<_PillState> _state;
  Timer? _timer;
  bool _gone = false;
  late final OverlayEntry _entry = OverlayEntry(builder: (_) => _PillView(state: _state, onClose: remove));

  void progress(double? p) {
    // Whole percents only: a fast download reports thousands of times.
    if (_gone || p == null || ((_state.value.progress ?? -1) - p).abs() < .01 && p < 1) return;
    _state.value = (text: _state.value.text, progress: p, done: false, failed: false, action: null, onAction: null);
  }

  void finish(String text, {bool failed = false, String? action, VoidCallback? onAction}) {
    if (_gone) return;
    _state.value = (text: text, progress: null, done: true, failed: failed, action: action, onAction: onAction);
    _timer?.cancel();
    _timer = Timer(const Duration(seconds: 4), remove);
  }

  void remove() {
    if (_gone) return;
    _gone = true;
    _timer?.cancel();
    if (_last == this) _last = null;
    _entry.remove();
  }
}

class _PillView extends StatelessWidget {
  const _PillView({required this.state, required this.onClose});
  final ValueNotifier<_PillState> state;
  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return Positioned(
      left: 20,
      right: 20,
      top: MediaQuery.of(context).padding.top + 58,
      child: Center(
        child: TweenAnimationBuilder<double>(
          tween: Tween(begin: 0, end: 1),
          duration: const Duration(milliseconds: 220),
          curve: Z.spring,
          builder: (_, v, child) => Opacity(opacity: v.clamp(0, 1), child: Transform.translate(offset: Offset(0, -14 * (1 - v)), child: child)),
          child: Material(
            type: MaterialType.transparency,
            child: GestureDetector(
              onVerticalDragEnd: (d) {
                if ((d.primaryVelocity ?? 0) < 0) onClose();
              },
              child: Container(
                constraints: const BoxConstraints(minHeight: 48),
                padding: const EdgeInsets.fromLTRB(14, 6, 8, 6),
                decoration: BoxDecoration(
                  color: Z.cardHi,
                  borderRadius: BorderRadius.circular(24),
                  border: Border.all(color: Z.line),
                  boxShadow: const [BoxShadow(color: Color(0x40000000), blurRadius: 24, offset: Offset(0, 8))],
                ),
                child: ValueListenableBuilder<_PillState>(
                  valueListenable: state,
                  builder: (_, s, _) => Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      SizedBox(
                        width: 20,
                        height: 20,
                        child: s.done
                            ? ZIcon(s.failed ? ZIcons.close : ZIcons.check, size: 20, color: s.failed ? Z.textDim : Z.accent, stroke: 2.4)
                            : CircularProgressIndicator(value: s.progress, strokeWidth: 2.4, color: Z.accent, backgroundColor: Z.line),
                      ),
                      const SizedBox(width: 10),
                      Flexible(
                        child: Text(s.text, maxLines: s.failed ? 3 : 1, overflow: TextOverflow.ellipsis, style: Z.t(14.5, weight: FontWeight.w500)),
                      ),
                      if (s.progress != null) Padding(padding: const EdgeInsets.only(left: 8), child: Text('${(s.progress! * 100).round()}%', style: Z.t(13.5, color: Z.textDim))),
                      if (s.action != null)
                        Pressable(
                          onTap: s.onAction,
                          semantics: s.action,
                          child: Padding(padding: const EdgeInsets.fromLTRB(14, 8, 8, 8), child: Text(s.action!, style: Z.t(14.5, weight: FontWeight.w600, color: Z.accent))),
                        )
                      else
                        const SizedBox(width: 8),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
