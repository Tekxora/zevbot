import 'dart:async';
import 'dart:io' show Directory, File;
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';
import '../api.dart' show LoginRequired;
import '../glass.dart';
import '../theme.dart';

/// Whether [name] is a PDF the in-app reader can show.
bool pdfViewable(String name) => name.toLowerCase().endsWith('.pdf');

/// Draws the pages of a PDF. The app uses Android's own PdfRenderer through a method channel;
/// tests pass a fake.
abstract class PdfPages {
  Future<int> open(Uint8List bytes);
  Future<Uint8List> page(int index, int width);
  void close() {}
}

class AndroidPdfPages extends PdfPages {
  static const _channel = MethodChannel('com.zevbot.app/pdf');
  String? _path;

  @override
  Future<int> open(Uint8List bytes) async {
    final dir = Directory('${(await getTemporaryDirectory()).path}/pdf');
    await dir.create(recursive: true);
    final file = File('${dir.path}/${DateTime.now().microsecondsSinceEpoch}.pdf');
    await file.writeAsBytes(bytes, flush: true);
    _path = file.path;
    final count = await _channel.invokeMethod<int>('pageCount', {'path': _path});
    return count ?? 0;
  }

  @override
  Future<Uint8List> page(int index, int width) async {
    final png = await _channel.invokeMethod<Uint8List>('renderPage', {'path': _path, 'index': index, 'width': width});
    if (png == null) throw 'This page couldn\'t be shown.';
    return png;
  }

  @override
  void close() {
    final p = _path;
    if (p != null) File(p).delete().ignore();
  }
}

/// What a reader shows while its file is on the way.
class ReaderLoading extends StatelessWidget {
  const ReaderLoading({super.key});
  @override
  Widget build(BuildContext context) => Center(child: SizedBox(width: 26, height: 26, child: CircularProgressIndicator(strokeWidth: 2.4, color: Z.textDim)));
}

/// Why a file did not open, with another try.
class ReaderError extends StatelessWidget {
  const ReaderError(this.text, {super.key, required this.onRetry});
  final String text;
  final VoidCallback onRetry;
  @override
  Widget build(BuildContext context) => Center(
    child: Padding(
      padding: const EdgeInsets.all(24),
      child: Column(mainAxisSize: MainAxisSize.min, children: [
        Text(text, textAlign: TextAlign.center, style: Z.t(15, color: Z.textDim)),
        const SizedBox(height: 14),
        ZButton('Try again', onTap: onRetry),
      ]),
    ),
  );
}

/// A full-screen PDF reader: pages scroll top to bottom, pinch zooms, a page count shows
/// where you are. Pages are drawn only when they come into view, so a long PDF opens fast.
class PdfReader extends StatefulWidget {
  const PdfReader({super.key, required this.name, required this.load, required this.onDownload, this.pages});
  final String name;
  final Future<Uint8List> Function() load;
  final VoidCallback onDownload;
  final PdfPages? pages;

  @override
  State<PdfReader> createState() => _PdfReaderState();
}

class _PdfReaderState extends State<PdfReader> {
  late final PdfPages _pages = widget.pages ?? AndroidPdfPages();
  final _scroll = ScrollController();
  final Map<int, Future<Uint8List>> _drawn = {};
  final Map<int, double> _aspect = {};
  int _at = 1;
  late Future<int> _count = _open();

  Future<int> _open() async {
    final bytes = await widget.load();
    if (bytes.length > 60000000) throw 'This PDF is too big to show here. Download it instead.';
    return _pages.open(bytes);
  }

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_track);
  }

  @override
  void dispose() {
    _scroll.dispose();
    _pages.close();
    super.dispose();
  }

  void _track() {
    final box = context.findRenderObject() as RenderBox?;
    if (box == null || !_scroll.hasClients) return;
    // Pages are about as tall as the width times their shape; a rough guess is enough here.
    final w = box.size.width - 24;
    final avg = _aspect.isEmpty ? 1.414 : _aspect.values.reduce((a, b) => a + b) / _aspect.length;
    // The last page is often too short to reach the top, so the end of the scroll counts as it.
    final end = _scroll.offset > 0 && _scroll.offset >= _scroll.position.maxScrollExtent - 1;
    final at = end ? 1 << 20 : (_scroll.offset / (w * avg + 12)).floor() + 1;
    if (at != _at) setState(() => _at = at);
  }

  Future<Uint8List> _draw(int i, int width) {
    // Far pages are dropped and drawn again when needed, so a long PDF does not fill the memory.
    _drawn.removeWhere((page, _) => (page - i).abs() > 15);
    return _drawn[i] ??= _pages.page(i, width);
  }

  Widget _page(BuildContext context, int i, double width) {
    final px = (width * MediaQuery.of(context).devicePixelRatio).round().clamp(300, 2000);
    return FutureBuilder<Uint8List>(
      future: _draw(i, px),
      builder: (context, snap) {
        final aspect = _aspect[i] ?? 1.414;
        final Widget child;
        if (snap.hasError) {
          child = Center(child: Text('Page ${i + 1} couldn\'t be shown.', style: Z.t(14, color: Z.textDim)));
        } else if (!snap.hasData) {
          child = const SizedBox.shrink();
        } else {
          child = Image.memory(snap.data!, fit: BoxFit.fitWidth, gaplessPlayback: true);
          _measure(i, snap.data!);
        }
        return Container(
          margin: const EdgeInsets.only(bottom: 12),
          constraints: BoxConstraints(minHeight: snap.hasData ? 0 : width * aspect),
          decoration: BoxDecoration(color: const Color(0xFFFFFFFF), borderRadius: BorderRadius.circular(6), border: Border.all(color: Z.line, width: .5)),
          clipBehavior: Clip.antiAlias,
          child: Semantics(label: 'Page ${i + 1}', child: child),
        );
      },
    );
  }

  void _measure(int i, Uint8List png) {
    if (_aspect.containsKey(i) || png.length < 24) return;
    // PNG header: width and height are big-endian at bytes 16 and 20.
    final d = ByteData.sublistView(png);
    final w = d.getUint32(16), h = d.getUint32(20);
    if (w > 0) _aspect[i] = h / w;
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
              child: FutureBuilder<int>(
                future: _count,
                builder: (context, snap) {
                  if (snap.hasError) {
                    final e = snap.error;
                    final text = e is LoginRequired ? 'Please sign in again.' : e is PlatformException ? (e.message ?? 'This PDF couldn\'t be opened.') : '$e';
                    return ReaderError(text, onRetry: () => setState(() => _count = _open()));
                  }
                  if (snap.connectionState != ConnectionState.done) return const ReaderLoading();
                  final count = snap.data!;
                  if (count == 0) return Center(child: Text('This PDF has no pages.', style: Z.t(15, color: Z.textDim)));
                  return Stack(
                    children: [
                      LayoutBuilder(
                        builder: (context, box) => InteractiveViewer(
                          minScale: 1,
                          maxScale: 4,
                          child: ListView.builder(
                            controller: _scroll,
                            padding: EdgeInsets.fromLTRB(12, 12, 12, 40 + mq.padding.bottom),
                            itemCount: count,
                            itemBuilder: (context, i) => _page(context, i, box.maxWidth - 24),
                          ),
                        ),
                      ),
                      Positioned(
                        right: 14,
                        bottom: 14 + mq.padding.bottom,
                        child: Container(
                          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                          decoration: BoxDecoration(color: const Color(0xCC1C1C1E), borderRadius: BorderRadius.circular(20)),
                          child: Text('${_at.clamp(1, count)} / $count', style: Z.t(13, weight: FontWeight.w600, color: const Color(0xFFFFFFFF))),
                        ),
                      ),
                    ],
                  );
                },
              ),
            ),
          ),
        ],
      ),
    );
  }
}
