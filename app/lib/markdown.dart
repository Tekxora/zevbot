import 'dart:convert';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import 'theme.dart';

/// Opens a bot's local preview in its computer, full screen. Set by the app shell.
void Function(String url)? openPreviewLink;

/// The web's small, safe Markdown (web/app.js md()): code blocks, paragraphs, bullet and
/// numbered lists, one-line headings as bold, inline code, bold, italics and links.
class Markdown extends StatefulWidget {
  const Markdown(this.src, {super.key, this.style, this.onReply, this.document = false});

  /// A whole .md file rather than a chat reply: headings get their sizes, and quotes, rules,
  /// checkboxes and lists that touch the text around them are laid out as written.
  final bool document;
  final String src;
  final ValueChanged<String>? onReply;
  final TextStyle? style;

  @override
  State<Markdown> createState() => _MarkdownState();
}

class _MarkdownState extends State<Markdown> {
  final List<TapGestureRecognizer> _taps = [];

  @override
  void dispose() {
    for (final t in _taps) {
      t.dispose();
    }
    super.dispose();
  }

  static final _codeBlock = RegExp(r'```[^\n]*\n([\s\S]*?)```');
  static final _inline = RegExp(r'`([^`]+)`|\*\*([^*]+)\*\*|(^|[^*])\*([^*\n]+)\*|\[([^\]]+)\]\((https?://[^)\s]+)\)|(^|[\s(])(https?://[^\s<)]+)');

  /// Puts a blank line wherever the kind of line changes, since files often leave it out.
  static String _spread(String src) {
    final out = <String>[];
    var before = '';
    for (var line in src.replaceFirst(RegExp(r'^---\n[\s\S]*?\n---\n'), '').split('\n')) {
      final kind = line.trim().isEmpty
          ? ''
          : RegExp(r'^\s*\u0000\d+\u0000\s*$').hasMatch(line)
          ? 'code'
          : RegExp(r'^#{1,6} ').hasMatch(line)
          ? 'heading'
          : RegExp(r'^\s*([-*_])( *\1){2,}\s*$').hasMatch(line)
          ? 'rule'
          : line.startsWith('>')
          ? 'quote'
          : RegExp(r'^\s*[-*+] ').hasMatch(line)
          ? 'bullet'
          : RegExp(r'^\s*\d+[.)] ').hasMatch(line)
          ? 'number'
          : line.trimLeft().startsWith('|')
          ? 'table'
          : 'text';
      final inList = before == 'bullet' || before == 'number';
      if (kind == 'text' && inList && line.startsWith(' ')) {
        out.last = '${out.last} ${line.trim()}';
        continue;
      }
      if (kind == 'code') line = line.trim();
      if (kind == 'bullet') {
        line = line
            .replaceFirst(RegExp(r'^\s*[-*+] '), '- ')
            .replaceFirst(RegExp(r'^- \[ \] '), '- ☐ ')
            .replaceFirst(RegExp(r'^- \[[xX]\] '), '- ☑ ');
      }
      if (before.isNotEmpty && kind.isNotEmpty && (kind != before || kind == 'heading' || kind == 'code' || kind == 'rule')) out.add('');
      out.add(line);
      before = kind;
    }
    return out.join('\n').trim();
  }

  /// A table stands apart from the text around it, whether or not the reply left a blank line,
  /// and blank lines between its own rows do not break it.
  static String _aroundTables(String src) {
    if (!src.contains('|')) return src;
    final out = <String>[];
    bool row(String l) => l.trimLeft().startsWith('|');
    final lines = src.replaceAllMapped(RegExp(r'(\|[^\n]*\|)[ \t]*\n\s*\n(?=[ \t]*\|)'), (m) => '${m[1]}\n').split('\n');
    for (final line in lines) {
      if (out.isNotEmpty && line.trim().isNotEmpty && out.last.trim().isNotEmpty && row(line) != row(out.last)) out.add('');
      out.add(line);
    }
    return out.join('\n');
  }

  static const _headings = [1.6, 1.32, 1.14, 1.0, 1.0, 1.0];

  /// The blocks only a file shows; null when [para] is an ordinary one.
  Widget? _documentBlock(String para, List<String> lines, TextStyle base, bool first) {
    final h = RegExp(r'^(#{1,6}) (.*)$').firstMatch(para.trim());
    if (h != null && lines.length == 1) {
      final style = base.copyWith(fontSize: (base.fontSize ?? 16) * _headings[h.group(1)!.length - 1], fontWeight: FontWeight.w700, height: 1.3);
      return Padding(
        padding: EdgeInsets.only(top: first ? 0 : 14, bottom: 8),
        child: Text.rich(TextSpan(children: _spans(h.group(2)!.replaceFirst(RegExp(r' #+$'), ''), style), style: style)),
      );
    }
    if (lines.length == 1 && RegExp(r'^\s*([-*_])( *\1){2,}\s*$').hasMatch(para)) {
      return Container(height: 1, margin: const EdgeInsets.symmetric(vertical: 14), color: Z.line);
    }
    if (lines.every((l) => l.startsWith('>'))) {
      final style = base.copyWith(color: Z.textDim);
      return Container(
        margin: const EdgeInsets.only(top: 2, bottom: 10),
        padding: const EdgeInsets.fromLTRB(14, 4, 8, 4),
        decoration: BoxDecoration(border: Border(left: BorderSide(color: Z.accent, width: 3))),
        child: Text.rich(TextSpan(children: _spans([for (final l in lines) l.replaceFirst(RegExp(r'^>\s?'), '')].join('\n'), style), style: style)),
      );
    }
    final number = RegExp(r'^\s*(\d+)[.)] ');
    if (lines.every(number.hasMatch)) {
      return _list([for (final l in lines) l.replaceFirst(number, '')], base, int.tryParse(number.firstMatch(lines.first)!.group(1)!) ?? 1);
    }
    return null;
  }

  List<InlineSpan> _spans(String text, TextStyle base) {
    final out = <InlineSpan>[];
    var at = 0;
    for (final m in _inline.allMatches(text)) {
      if (m.start > at) out.add(TextSpan(text: text.substring(at, m.start)));
      if (m.group(1) != null) {
        out.add(
          WidgetSpan(
            alignment: PlaceholderAlignment.middle,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
              decoration: BoxDecoration(color: Z.cardHi, borderRadius: BorderRadius.circular(5)),
              child: Text(
                m.group(1)!,
                style: base.copyWith(fontFamily: 'monospace', fontSize: (base.fontSize ?? 16) * .92, height: 1.3),
              ),
            ),
          ),
        );
      } else if (m.group(2) != null) {
        out.add(
          TextSpan(
            text: m.group(2),
            style: const TextStyle(fontWeight: FontWeight.w600),
          ),
        );
      } else if (m.group(4) != null) {
        out.add(TextSpan(text: m.group(3)));
        out.add(
          TextSpan(
            text: m.group(4),
            style: const TextStyle(fontStyle: FontStyle.italic),
          ),
        );
      } else if (m.group(5) != null) {
        out.add(_link(m.group(5)!, m.group(6)!));
      } else {
        out.add(TextSpan(text: m.group(7)));
        out.add(_link(m.group(8)!, m.group(8)!));
      }
      at = m.end;
    }
    if (at < text.length) out.add(TextSpan(text: text.substring(at)));
    return out;
  }

  TextSpan _link(String label, String url) {
    final tap = TapGestureRecognizer()
      ..onTap = () {
        final uri = Uri.parse(url);
        // A preview lives inside the bot's computer, so it opens there, not in a phone browser.
        final preview = openPreviewLink;
        if (preview != null && uri.host.endsWith('.zev-preview.invalid')) return preview(url);
        launchUrl(uri, mode: LaunchMode.externalApplication);
      };
    _taps.add(tap);
    return TextSpan(
      text: label,
      style: TextStyle(color: Z.blueDot),
      recognizer: tap,
    );
  }

  // Parsing runs only when the text or style changes; a rebuild of the chat around an
  // unchanged message reuses the same widgets, so Flutter skips the whole subtree.
  String? _builtSrc;
  TextStyle? _builtStyle;
  Widget? _built;
  bool? _builtDark;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    if (_builtDark == Z.isDark && _built != null && _builtSrc == widget.src && _builtStyle == widget.style) return _built!;
    _builtDark = Z.isDark;
    _builtSrc = widget.src;
    _builtStyle = widget.style;
    return _built = _parse();
  }

  Widget _parse() {
    for (final t in _taps) {
      t.dispose();
    }
    _taps.clear();
    final base = widget.style ?? Z.t(16, height: 1.55);
    final blocks = <Widget>[];
    final plain = widget.src.replaceAllMapped(_codeBlock, (m) {
      final code = m.group(1)!;
      final card = m.group(0)!.startsWith('```zev-card\n') ? _card(code) : null;
      blocks.add(card ?? _pre(code, base));
      return '\u0000${blocks.length - 1}\u0000';
    });
    final children = <Widget>[];
    final src = widget.document ? _spread(plain) : _aroundTables(plain);
    final paras = src.split(RegExp(r'\n{2,}'));
    for (var i = 0; i < paras.length; i++) {
      final para = paras[i];
      final last = i == paras.length - 1;
      final lines = para.trimRight().split('\n');
      final whole = RegExp(r'^\u0000(\d+)\u0000$').firstMatch(para.trim());
      if (whole != null) {
        children.add(blocks[int.parse(whole.group(1)!)]);
        continue;
      }
      if (widget.document) {
        final block = _documentBlock(para, lines, base, children.isEmpty);
        if (block != null) {
          children.add(block);
          continue;
        }
      }
      if (lines.length >= 2 && lines.first.contains('|') &&
          RegExp(r'^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)+\|?\s*$').hasMatch(lines[1])) {
        final rows = [lines.first, ...lines.skip(2)]
            .map((line) => line.trim().replaceAll(RegExp(r'^\||\|$'), '').split('|'))
            .toList();
        // Models often leave a cell out or add one: the table still shows, never raw | --- | text.
        final cells = rows.map((row) => row.length).reduce(math.max);
        children.add(_table([for (final row in rows) [...row, for (var i = row.length; i < cells; i++) '']], base));
        continue;
      }
      if (lines.every((l) => RegExp(r'^\s*[-*] ').hasMatch(l))) {
        children.add(_list([for (final l in lines) l.replaceFirst(RegExp(r'^\s*[-*] '), '')], base, null));
        continue;
      }
      if (lines.every((l) => RegExp(r'^\s*\d+[.)] ').hasMatch(l))) {
        children.add(_list([for (final l in lines) l.replaceFirst(RegExp(r'^\s*\d+[.)] '), '')], base, 1));
        continue;
      }
      final h = RegExp(r'^#{1,4} (.*)$').firstMatch(para);
      if (h != null && lines.length == 1) {
        children.add(
          _p(
            [
              TextSpan(
                children: _spans(h.group(1)!, base),
                style: const TextStyle(fontWeight: FontWeight.w600),
              ),
            ],
            base,
            last,
          ),
        );
        continue;
      }
      // Code blocks inside a paragraph split it.
      final parts = para.split(RegExp(r'\u0000(\d+)\u0000'));
      final ids = RegExp(r'\u0000(\d+)\u0000').allMatches(para).map((m) => int.parse(m.group(1)!)).toList();
      for (var j = 0; j < parts.length; j++) {
        if (parts[j].trim().isNotEmpty) children.add(_p(_spans(parts[j].replaceAll(RegExp(r'^\n|\n$'), ''), base), base, last && j == parts.length - 1));
        if (j < ids.length) children.add(blocks[ids[j]]);
      }
    }
    return Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: children);
  }

  Widget _p(List<InlineSpan> spans, TextStyle base, bool last) => Padding(
    padding: EdgeInsets.only(bottom: last ? 0 : 6),
    child: Text.rich(TextSpan(children: spans, style: base)),
  );

  Widget _list(List<String> items, TextStyle base, int? start) => Padding(
    padding: const EdgeInsets.only(bottom: 3),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (var i = 0; i < items.length; i++)
          Padding(
            padding: EdgeInsets.only(top: i == 0 ? 0 : 3),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SizedBox(
                  width: 22,
                  child: Text(start == null ? '•' : '${start + i}.', style: base, textAlign: TextAlign.center),
                ),
                Flexible(
                  child: Text.rich(TextSpan(children: _spans(items[i], base), style: base)),
                ),
              ],
            ),
          ),
      ],
    ),
  );

  Widget? _card(String source) {
    final Object? value;
    try {
      value = jsonDecode(source);
    } on FormatException {
      return null;
    }
    if (value is! Map || value['title'] is! String) return null;
    Iterable<Map> entries(Object? values) => values is List ? values.whereType<Map>() : const [];
    final items = entries(value['items']).take(12).toList();
    final chart = value['chart'];
    final numbers = items.map((i) => i['value']).whereType<num>().map((n) => n.toDouble()).toList();
    final plot = ['pie','bar','line'].contains(chart) && numbers.length >= 2 && numbers.length == items.length &&
        numbers.every((n) => n.isFinite && n >= 0) && numbers.reduce((a,b) => a+b).isFinite && numbers.any((n) => n > 0);
    final actions = entries(value['actions']).where((a) => a['label'] is String).take(3);
    return Container(
      margin: const EdgeInsets.symmetric(vertical: 8),
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(color: Z.card, border: Border.all(color: Z.line), borderRadius: BorderRadius.circular(Z.rLg)),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        if (value['tag'] is String) Text(value['tag'] as String, style: Z.t(12, color: Z.accent)),
        Text(value['title'] as String, style: Z.t(16, weight: FontWeight.w600)),
        if (value['subtitle'] is String) Text(value['subtitle'] as String, style: Z.t(14, color: Z.textDim)),
        if (plot) Padding(
          padding: const EdgeInsets.symmetric(vertical: 14),
          child: CustomPaint(size: const Size(double.infinity, 120), painter: _Plot(chart as String, numbers)),
        ),
        for (final (index,item) in items.indexed) ...[
          Divider(color: Z.line),
          Row(children: [
            if (plot) Padding(padding: const EdgeInsets.only(right: 8), child: DecoratedBox(
              decoration: BoxDecoration(shape: BoxShape.circle, color: _Plot.color(index)), child: const SizedBox.square(dimension: 9))),
            Expanded(child: Text('${item['title'] ?? ''}', style: Z.t(15, weight: FontWeight.w500))),
            if (item['value'] is num) Flexible(child: Text("${item['value']} ${value['unit'] ?? ''}", style: Z.t(14))),
          ]),
          for (final field in ['detail', 'meta'])
            if (item[field] != null) Text('${item[field]}', style: Z.t(13, color: Z.textDim)),
        ],
        if (widget.onReply != null && actions.isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(top: 10),
            child: Wrap(spacing: 8, runSpacing: 6, children: [
              for (final action in actions)
                OutlinedButton(
                  onPressed: () => widget.onReply?.call('${action['reply'] ?? action['label']}'),
                  child: Text(action['label'] as String),
                ),
            ]),
          ),
      ]),
    );
  }

  Widget _table(List<List<String>> rows, TextStyle base) => SideScroll(
    child: Container(
      margin: const EdgeInsets.symmetric(vertical: 8),
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(border: Border.all(color: Z.line), borderRadius: BorderRadius.circular(Z.rMd)),
      child: Table(
        defaultColumnWidth: const IntrinsicColumnWidth(),
        border: TableBorder(horizontalInside: BorderSide(color: Z.line)),
        children: [
          for (final (index, row) in rows.indexed)
            TableRow(
              decoration: BoxDecoration(color: index == 0 ? Z.bgActive : Z.surface),
              children: [
                for (final cell in row)
                  Container(
                    constraints: const BoxConstraints(maxWidth: 240),
                    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
                    child: Text.rich(TextSpan(children: _spans(cell.trim(), base)),
                      style: base.copyWith(fontSize: 14, color: Z.text, fontWeight: index == 0 ? FontWeight.w600 : FontWeight.w400)),
                  ),
              ],
            ),
        ],
      ),
    ),
  );

  Widget _pre(String code, TextStyle base) => Container(
    width: double.infinity,
    margin: const EdgeInsets.symmetric(vertical: 6),
    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
    decoration: BoxDecoration(
      color: Z.cardHi,
      border: Border.all(color: Z.line),
      borderRadius: BorderRadius.circular(Z.rSm),
    ),
    child: SideScroll(
      child: Text(code.replaceAll(RegExp(r'\n$'), ''), style: base.copyWith(fontFamily: 'monospace', fontSize: 14, height: 1.45)),
    ),
  );
}

/// Content wider than the message. While a finger is on one that can move sideways, that finger
/// belongs to it: the chat's swipe to reply leaves it alone.
class SideScroll extends StatefulWidget {
  const SideScroll({super.key, required this.child});
  final Widget child;

  /// The finger that went down on such content.
  static int? pointer;
  @override
  State<SideScroll> createState() => _SideScrollState();
}

class _SideScrollState extends State<SideScroll> {
  final _c = ScrollController();

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Listener(
    onPointerDown: (e) => SideScroll.pointer = _c.hasClients && _c.position.maxScrollExtent > 0 ? e.pointer : null,
    child: SingleChildScrollView(controller: _c, scrollDirection: Axis.horizontal, child: widget.child),
  );
}

class _Plot extends CustomPainter {
  _Plot(this.kind, this.data);
  final String kind;
  final List<double> data;
  static Color color(int i) => HSLColor.fromAHSL(1, (163.0+137*i)%360, .64, .46).toColor();
  @override
  void paint(Canvas canvas, Size size) {
    final total = data.reduce((a,b) => a+b);
    final max = data.reduce(math.max);
    final w = size.width/data.length;
    var angle = -math.pi/2;
    Offset? prior;
    for (var i=0; i<data.length; i++) {
      final brush = Paint()..color=color(i);
      final height = data[i]/max*(size.height-10);
      final point = Offset(w*(i+.5),size.height-5-height);
      if (kind=='pie') {
        final sweep = data[i]/total*2*math.pi;
        canvas.drawArc(Rect.fromCircle(center:size.center(Offset.zero), radius:size.shortestSide/2),angle,sweep,true,brush);
        angle+=sweep;
      } else if (kind=='line') {
        if (prior!=null) canvas.drawLine(prior,point,Paint()..color=Z.accent..strokeWidth=2);
        canvas.drawCircle(point,4,brush);
        prior=point;
      } else {
        canvas.drawRect(Rect.fromLTWH(i*w+w*.15,point.dy,.7*w,height), brush);
      }
    }
  }
  @override
  bool shouldRepaint(_Plot oldDelegate) => kind!=oldDelegate.kind || data!=oldDelegate.data;
}
