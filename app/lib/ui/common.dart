import 'dart:math';

import 'package:material_ui/material_ui.dart';

import '../glass.dart';
import '../theme.dart';

/// The eye at the end of a password field: shows or hides what was typed.
class EyeButton extends StatelessWidget {
  const EyeButton({super.key, required this.hidden, required this.onTap});
  final bool hidden;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return IconButton(
      onPressed: onTap,
      tooltip: hidden ? 'Show password' : 'Hide password',
      icon: Icon(hidden ? Icons.visibility_outlined : Icons.visibility_off_outlined, size: 20, color: Z.textDim),
    );
  }
}

/// A plain secret field with an eye, for the places that style their own decoration.
class SecretField extends StatefulWidget {
  const SecretField({super.key, required this.controller, required this.decoration, this.style, this.secret = true});
  final TextEditingController? controller;
  final InputDecoration decoration;
  final TextStyle? style;
  final bool secret;

  @override
  State<SecretField> createState() => _SecretFieldState();
}

class _SecretFieldState extends State<SecretField> {
  bool _hidden = true;

  @override
  Widget build(BuildContext context) => TextField(
    controller: widget.controller,
    obscureText: widget.secret && _hidden,
    autocorrect: !widget.secret,
    enableSuggestions: !widget.secret,
    style: widget.style,
    decoration: widget.secret
        ? widget.decoration.copyWith(suffixIcon: EyeButton(hidden: _hidden, onTap: () => setState(() => _hidden = !_hidden)))
        : widget.decoration,
  );
}

/// `.account-form input` etc.: a card field with a soft blue focus ring.
class ZField extends StatefulWidget {
  const ZField({
    super.key,
    this.controller,
    this.label,
    this.hint,
    this.obscure = false,
    this.keyboard,
    this.autofill,
    this.maxLength,
    this.onSubmitted,
    this.autofocus = false,
    this.fill,
    this.border,
    this.radius = Z.rSm,
    this.padding = const EdgeInsets.symmetric(horizontal: 14, vertical: 11),
    this.labelColor,
    this.focusColor = const Color(0x2EFFFFFF),
    this.textInputAction,
  });
  final TextEditingController? controller;
  final String? label, hint;
  final bool obscure, autofocus;
  final TextInputType? keyboard;
  final Iterable<String>? autofill;
  final int? maxLength;
  final ValueChanged<String>? onSubmitted;
  final Color? fill, border, labelColor;
  final Color focusColor;
  final double radius;
  final EdgeInsets padding;
  final TextInputAction? textInputAction;

  @override
  State<ZField> createState() => _ZFieldState();
}

class _ZFieldState extends State<ZField> {
  final _focus = FocusNode();
  bool _hidden = true;

  @override
  void initState() {
    super.initState();
    _focus.addListener(() => setState(() {}));
  }

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final on = _focus.hasFocus;
    final field = AnimatedContainer(
      duration: const Duration(milliseconds: 150),
      curve: Z.ease,
      decoration: BoxDecoration(
        color: (widget.fill ?? Z.card),
        borderRadius: BorderRadius.circular(widget.radius),
        border: Border.all(color: on ? widget.focusColor : (widget.border ?? Z.lineStrong)),
        boxShadow: null,
      ),
      child: TextField(
        controller: widget.controller,
        focusNode: _focus,
        obscureText: widget.obscure && _hidden,
        keyboardType: widget.keyboard,
        autofillHints: widget.autofill,
        maxLength: widget.maxLength,
        autofocus: widget.autofocus,
        textInputAction: widget.textInputAction,
        onSubmitted: widget.onSubmitted,
        cursorColor: Z.text,
        style: Z.t(16),
        decoration: InputDecoration(
          isDense: true,
          counterText: '',
          border: InputBorder.none,
          hintText: widget.hint,
          hintStyle: Z.t(16, color: Z.textFaint),
          contentPadding: widget.padding,
          suffixIcon: widget.obscure ? EyeButton(hidden: _hidden, onTap: () => setState(() => _hidden = !_hidden)) : null,
          suffixIconConstraints: const BoxConstraints(minWidth: 44, minHeight: 40),
        ),
      ),
    );
    if (widget.label == null) return field;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(widget.label!, style: Z.t(14, color: (widget.labelColor ?? Z.textDim))),
        const SizedBox(height: 5),
        field,
      ],
    );
  }
}

/// Use the same solid surface and short transition for every popup.
Future<T?> showZDialog<T>(BuildContext context, WidgetBuilder builder, {bool dismissible = true}) {
  return Navigator.of(context).push<T>(
    PageRouteBuilder<T>(
      opaque: false,
      barrierDismissible: dismissible,
      barrierColor: Colors.transparent,
      transitionDuration: const Duration(milliseconds: 190),
      reverseTransitionDuration: const Duration(milliseconds: 150),
      pageBuilder: (context, a, b) => builder(context),
      transitionsBuilder: (context, a, b, child) {
        final fade = CurvedAnimation(parent: a, curve: Z.ease);
        final spring = CurvedAnimation(parent: a, curve: Z.spring, reverseCurve: Z.ease);
        return Stack(
          children: [
            Positioned.fill(
              child: GestureDetector(
                onTap: dismissible ? () => Navigator.of(context).maybePop() : null,
                // A fixed blur that fades in: changing the blur radius every frame is costly on phones.
                child: FadeTransition(
                  opacity: fade,
                  child: const ColoredBox(color: Color(0x8C000000)),
                ),
              ),
            ),
            AnimatedBuilder(
              animation: spring,
              builder: (context, child) => Opacity(
                opacity: fade.value.clamp(0, 1),
                child: Transform.translate(
                  offset: Offset(0, 16 * (1 - spring.value)),
                  child: Transform.scale(scale: .96 + .04 * spring.value, child: child),
                ),
              ),
              child: child,
            ),
          ],
        );
      },
    ),
  );
}

/// `.ai-dialog`: the surface card used by every popup.
class ZDialog extends StatelessWidget {
  const ZDialog({super.key, this.title, required this.children, this.padding = const EdgeInsets.all(24), this.closable = true, this.maxWidth = 560});
  final String? title;
  final List<Widget> children;
  final EdgeInsets padding;
  final bool closable;
  final double maxWidth;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final mq = MediaQuery.of(context);
    return Center(
      child: Padding(
        padding: EdgeInsets.only(left: 8, right: 8, top: mq.padding.top + 12, bottom: mq.viewInsets.bottom + mq.padding.bottom + 12),
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: maxWidth),
          child: Material(
            type: MaterialType.transparency,
            child: Container(
              decoration: BoxDecoration(
                color: Z.surface,
                borderRadius: BorderRadius.circular(Z.rXl),
                border: Border.all(color: Z.lineStrong),
                boxShadow: Z.shadowPop,
              ),
              child: ClipRRect(
                borderRadius: BorderRadius.circular(Z.rXl),
                child: SingleChildScrollView(
                  padding: padding,
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      if (title != null || closable)
                        Row(
                          children: [
                            Expanded(
                              child: Text(title ?? '', style: Z.t(22, weight: FontWeight.w500)),
                            ),
                            if (closable) CardIconButton(icon: ZIcons.close, onTap: () => Navigator.of(context).pop(), label: 'Close'),
                          ],
                        ),
                      ...children,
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

/// `.permission-note` and status lines.
class Note extends StatelessWidget {
  const Note(this.text, {super.key, this.color, this.margin = const EdgeInsets.symmetric(horizontal: 6, vertical: 10)});
  final String text;
  final Color? color;
  final EdgeInsets margin;
  @override
  Widget build(BuildContext context) => text.isEmpty
      ? const SizedBox.shrink()
      : Padding(
          padding: margin,
          child: Text(text, style: Z.t(14, color: color ?? Z.textDim, height: 1.55)),
        );
}

/// `.settings-group`
class GroupLabel extends StatelessWidget {
  const GroupLabel(this.text, {super.key});
  final String text;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(6, 22, 6, 8),
    child: Text(
      text.toUpperCase(),
      style: Z.t(13, color: Z.textFaint, weight: FontWeight.w500, spacing: 13 * .06),
    ),
  );
}

/// `.settings-card`: grouped rows split by hairlines.
class ZCard extends StatelessWidget {
  const ZCard({super.key, required this.children, this.padding = EdgeInsets.zero});
  final List<Widget> children;
  final EdgeInsets padding;
  @override
  Widget build(BuildContext context) => Container(
    padding: padding,
    decoration: BoxDecoration(
      color: Z.card,
      borderRadius: BorderRadius.circular(Z.rLg),
      border: Border.all(color: Z.line),
    ),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (var i = 0; i < children.length; i++) ...[if (i > 0) Divider(height: 1, thickness: 1, color: Z.line), children[i]],
      ],
    ),
  );
}

/// `.switch`: springy, green when on.
class ZSwitch extends StatelessWidget {
  const ZSwitch({super.key, required this.value, required this.onChanged});
  final bool value;
  final ValueChanged<bool>? onChanged;
  @override
  Widget build(BuildContext context) => Pressable(
    haptic: false,
    onTap: onChanged == null
        ? null
        : () {
            Haptic.light();
            onChanged!(!value);
          },
    child: AnimatedContainer(
      duration: const Duration(milliseconds: 150),
      curve: Z.ease,
      width: 46,
      height: 28,
      decoration: BoxDecoration(
        color: value ? Z.accent : Z.lineStrong,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: const Color(0x0FFFFFFF)),
      ),
      child: AnimatedAlign(
        duration: const Duration(milliseconds: 150),
        curve: Z.spring,
        alignment: value ? Alignment.centerRight : Alignment.centerLeft,
        child: Container(
          margin: const EdgeInsets.all(2),
          width: 22,
          height: 22,
          decoration: const BoxDecoration(
            color: Colors.white,
            shape: BoxShape.circle,
            boxShadow: [BoxShadow(color: Color(0x66000000), offset: Offset(0, 2), blurRadius: 6)],
          ),
        ),
      ),
    ),
  );
}

/// A floating glass menu (`.picker-options`, `.sidebar-menu`) that springs in from its anchor.
class MenuItem {
  const MenuItem(this.label, this.run, {this.selected = false, this.danger = false, this.icon});
  final String label;
  final String? icon;
  final VoidCallback run;
  final bool selected, danger;
}

/// [keepFocus] leaves the keyboard open (the composer's +), as the menu takes no focus.
Future<void> showMenuAt(BuildContext context, Rect anchor, List<MenuItem> items, {bool above = false, bool alignRight = false, double minWidth = 200, bool keepFocus = false}) {
  return Navigator.of(context).push(
    PageRouteBuilder(
      requestFocus: !keepFocus,
      opaque: false,
      barrierDismissible: true,
      barrierColor: Colors.transparent,
      transitionDuration: const Duration(milliseconds: 150),
      reverseTransitionDuration: const Duration(milliseconds: 150),
      pageBuilder: (ctx, a, b) {
        final size = MediaQuery.of(ctx).size;
        final menu = _Menu(items: items, minWidth: minWidth);
        final left = alignRight ? null : anchor.left.clamp(8.0, size.width - minWidth - 8);
        final right = alignRight ? (size.width - anchor.right).clamp(8.0, size.width - minWidth - 8) : null;
        return Stack(
          children: [
            Positioned.fill(
              child: GestureDetector(behavior: HitTestBehavior.opaque, onTap: () => Navigator.of(ctx).pop()),
            ),
            Positioned(
              left: left,
              right: right,
              top: above ? null : anchor.bottom + 8,
              bottom: above ? size.height - anchor.top + 8 : null,
              child: AnimatedBuilder(
                animation: a,
                builder: (context, child) {
                  final s = Z.spring.transform(a.value);
                  return Opacity(
                    opacity: Z.ease.transform(a.value),
                    child: Transform.translate(
                      offset: Offset(0, -4 * (1 - s)),
                      child: Transform.scale(scale: .92 + .08 * s, alignment: Alignment(alignRight ? 1 : -1, above ? 1 : -1), child: child),
                    ),
                  );
                },
                child: menu,
              ),
            ),
          ],
        );
      },
    ),
  );
}

class _Menu extends StatelessWidget {
  const _Menu({required this.items, required this.minWidth});
  final List<MenuItem> items;
  final double minWidth;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    return Container(
      constraints: BoxConstraints(minWidth: minWidth, maxWidth: 320, maxHeight: MediaQuery.of(context).size.height * .6),
      decoration: BoxDecoration(borderRadius: BorderRadius.circular(Z.rMd), boxShadow: Z.shadowPop),
      child: ClipRRect(
        borderRadius: BorderRadius.circular(Z.rMd),
        child: Container(
            padding: const EdgeInsets.all(6),
            decoration: BoxDecoration(
              color: Z.surface,
              borderRadius: BorderRadius.circular(Z.rMd),
              border: Border.all(color: Z.lineStrong),
            ),
            child: IntrinsicWidth(
              child: SingleChildScrollView(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    for (final item in items)
                      Pressable(
                        onTap: () {
                          Navigator.of(context).pop();
                          item.run();
                        },
                        child: Container(
                          constraints: const BoxConstraints(minHeight: 40),
                          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
                          alignment: Alignment.centerLeft,
                          decoration: BoxDecoration(color: item.selected ? Z.accentSoft : Colors.transparent, borderRadius: BorderRadius.circular(10)),
                          child: item.icon == null
                              ? Text(item.label, style: Z.t(16, color: item.danger ? Z.bad : Z.text))
                              : Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    ZIcon(item.icon!, size: 20, color: Z.textDim),
                                    const SizedBox(width: 12),
                                    Flexible(child: Text(item.label, style: Z.t(16, color: item.danger ? Z.bad : Z.text))),
                                  ],
                                ),
                        ),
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

Rect rectOf(BuildContext context) {
  final box = context.findRenderObject() as RenderBox;
  return box.localToGlobal(Offset.zero) & box.size;
}

/// `.picker`: a label with a chevron that opens a menu of choices.
class Picker extends StatelessWidget {
  const Picker({super.key, required this.options, required this.value, required this.onChanged, this.label, this.above = false, this.compact = false, this.plain = false});
  final List<(String, String)> options; // (id, label)
  final String? value;
  final ValueChanged<String> onChanged;
  final String? label;
  final bool above, compact, plain;

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final current = options.where((o) => o.$1 == value).map((o) => o.$2).firstOrNull ?? (value ?? '');
    return Builder(
      builder: (ctx) {
        return Pressable(
          onTap: () => showMenuAt(ctx, rectOf(ctx), [for (final o in options) MenuItem(o.$2, () => onChanged(o.$1), selected: o.$1 == value)], above: above, alignRight: true, minWidth: 180),
          child: Container(
            constraints: BoxConstraints(maxWidth: compact ? 104 : 240),
            padding: EdgeInsets.symmetric(horizontal: compact ? 8 : 10, vertical: 8),
            decoration: BoxDecoration(
              borderRadius: BorderRadius.circular(999),
              border: plain ? null : Border.all(color: Z.lineStrong),
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Flexible(
                  child: Text(
                    current,
                    overflow: TextOverflow.ellipsis,
                    style: Z.t(compact ? 12 : 15, color: Z.textDim),
                  ),
                ),
                const SizedBox(width: 4),
                ZIcon(plain ? ZIcons.chevron : ZIcons.chevronDown, size: plain ? 16 : 14, color: Z.textDim, stroke: plain ? 2.2 : 1.8),
              ],
            ),
          ),
        );
      },
    );
  }
}

void toast(BuildContext context, String text) {
  final messenger = ScaffoldMessenger.maybeOf(context);
  if (messenger == null) return;
  messenger.showSnackBar(
    SnackBar(
      content: Text(text, style: Z.t(15)),
      behavior: SnackBarBehavior.floating,
      backgroundColor: Z.cardHi,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(Z.rMd),
        side: BorderSide(color: Z.lineStrong),
      ),
    ),
  );
}

/// A spring entrance used for list rows, panels and pop-ins.
class SpringIn extends StatefulWidget {
  const SpringIn({super.key, required this.child, this.dy = 14, this.dx = 0, this.scale = .96, this.duration = 160, this.curve, this.alignment = Alignment.center, this.delay = 0});
  final Widget child;
  final double dy, dx, scale;
  final int duration, delay;
  final Curve? curve;
  final Alignment alignment;

  @override
  State<SpringIn> createState() => _SpringInState();
}

class _SpringInState extends State<SpringIn> with SingleTickerProviderStateMixin {
  late final AnimationController _c = AnimationController(
    vsync: this,
    duration: Duration(milliseconds: widget.duration),
  );

  @override
  void initState() {
    super.initState();
    if (widget.delay == 0) {
      _c.forward();
    } else {
      Future.delayed(Duration(milliseconds: widget.delay), () {
        if (mounted) _c.forward();
      });
    }
  }

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: _c,
    builder: (context, child) {
      final s = (widget.curve ?? Z.spring).transform(_c.value);
      return Opacity(
        opacity: Z.ease.transform(_c.value).clamp(0, 1),
        child: Transform.translate(
          offset: Offset(widget.dx * (1 - s), widget.dy * (1 - s)),
          child: Transform.scale(scale: widget.scale + (1 - widget.scale) * s, alignment: widget.alignment, child: child),
        ),
      );
    },
    child: widget.child,
  );
}

/// A row of pills whose highlight slides to the chosen one (web `.d-tabs` and the settings
/// nav, with motion). [track] draws them inside one rounded track (segmented control);
/// without it each pill has its own background, as in the settings nav.
class SlidingPills extends StatefulWidget {
  const SlidingPills({
    super.key,
    required this.options,
    required this.value,
    required this.onChanged,
    this.track = true,
    this.fontSize = 15,
    this.padding = const EdgeInsets.symmetric(horizontal: 16, vertical: 7),
    this.gap = 2,
    this.disabled = const {},
    this.scrollPadding,
  });
  final List<(String, String)> options;
  final String value;
  final ValueChanged<String> onChanged;
  final bool track;
  final double fontSize, gap;
  final EdgeInsets padding;
  final Set<String> disabled;

  /// When set, the pills scroll sideways inside this padding and keep the chosen one in view.
  final EdgeInsets? scrollPadding;

  @override
  State<SlidingPills> createState() => _SlidingPillsState();
}

class _SlidingPillsState extends State<SlidingPills> {
  final _scroll = ScrollController();
  List<Rect> _rects = const [];

  @override
  void didUpdateWidget(SlidingPills old) {
    super.didUpdateWidget(old);
    if (old.value != widget.value && widget.scrollPadding != null) WidgetsBinding.instance.addPostFrameCallback((_) => _reveal());
  }

  @override
  void initState() {
    super.initState();
    if (widget.scrollPadding != null) WidgetsBinding.instance.addPostFrameCallback((_) => _reveal(jump: true));
  }

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  void _reveal({bool jump = false}) {
    final i = widget.options.indexWhere((o) => o.$1 == widget.value);
    if (!mounted || i < 0 || i >= _rects.length || !_scroll.hasClients) return;
    final pos = _scroll.position;
    final pad = widget.scrollPadding!;
    final r = _rects[i].shift(Offset(pad.left, 0));
    var target = pos.pixels;
    if (r.left - 24 < target) target = r.left - 24 - pad.left;
    if (r.right + 24 > target + pos.viewportDimension) target = r.right + 24 - pos.viewportDimension + pad.right;
    target = target.clamp(0, pos.maxScrollExtent);
    if (target == pos.pixels) return;
    jump ? _scroll.jumpTo(target) : _scroll.animateTo(target, duration: Duration(milliseconds: 150), curve: Z.ease);
  }

  TextStyle _style(bool on) => Z.t(widget.fontSize, color: on ? Z.text : Z.textDim);

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final scaler = MediaQuery.textScalerOf(context);
    final p = widget.padding;
    final rects = <Rect>[];
    var x = 0.0, h = 0.0;
    for (final (_, label) in widget.options) {
      final tp = TextPainter(
        text: TextSpan(text: label, style: _style(true)),
        textDirection: TextDirection.ltr,
        textScaler: scaler,
        maxLines: 1,
      )..layout();
      final w = tp.width.ceilToDouble() + p.horizontal;
      h = max(h, tp.height.ceilToDouble() + p.vertical);
      rects.add(Rect.fromLTWH(x, 0, w, 0));
      x += w + widget.gap;
      tp.dispose();
    }
    _rects = [for (final r in rects) Rect.fromLTWH(r.left, 0, r.width, h)];
    final width = x - widget.gap;
    final i = widget.options.indexWhere((o) => o.$1 == widget.value);
    final on = i < 0 ? null : _rects[i];

    final pills = SizedBox(
      width: width,
      height: h,
      child: Stack(
        clipBehavior: Clip.none,
        children: [
          if (!widget.track)
            for (final r in _rects)
              Positioned.fromRect(
                rect: r,
                child: DecoratedBox(
                  decoration: BoxDecoration(color: Z.card, borderRadius: BorderRadius.all(Radius.circular(999))),
                ),
              ),
          if (on != null)
            AnimatedPositioned(
              duration: const Duration(milliseconds: 150),
              curve: Z.spring,
              left: on.left,
              top: 0,
              width: on.width,
              height: h,
              child: DecoratedBox(
                decoration: BoxDecoration(
                  color: Z.cardHi,
                  borderRadius: BorderRadius.circular(999),
                  border: widget.track ? null : Border.all(color: Z.lineStrong),
                  boxShadow: widget.track ? const [BoxShadow(color: Color(0x59000000), offset: Offset(0, 2), blurRadius: 8)] : null,
                ),
              ),
            ),
          for (var j = 0; j < widget.options.length; j++)
            Positioned.fromRect(
              rect: _rects[j],
              child: Opacity(
                opacity: widget.disabled.contains(widget.options[j].$1) ? .4 : 1,
                child: Pressable(
                  scale: .94,
                  semantics: widget.options[j].$2,
                  onTap: widget.disabled.contains(widget.options[j].$1) || widget.options[j].$1 == widget.value ? null : () => widget.onChanged(widget.options[j].$1),
                  child: Center(
                    child: AnimatedDefaultTextStyle(duration: Duration(milliseconds: 150), curve: Z.ease, style: _style(j == i), child: Text(widget.options[j].$2, maxLines: 1, softWrap: false)),
                  ),
                ),
              ),
            ),
        ],
      ),
    );

    if (widget.scrollPadding != null) {
      return SingleChildScrollView(controller: _scroll, scrollDirection: Axis.horizontal, padding: widget.scrollPadding, child: pills);
    }
    if (!widget.track) return pills;
    return Container(
      padding: const EdgeInsets.all(4),
      decoration: BoxDecoration(
        color: Z.card,
        borderRadius: BorderRadius.circular(999),
        border: Border.all(color: Z.line),
      ),
      child: pills,
    );
  }
}
