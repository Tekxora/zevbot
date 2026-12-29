import 'dart:async';
import 'dart:math' as math;
import 'package:flutter/widgets.dart';

/// 8 distinct glossy glowing AI character shapes matching web/avatars.js & Image 4.
const List<String> botCharacterShapes = [
  'orb',
  'squircle',
  'cloud',
  'droplet',
  'gem',
  'capsule',
  'clover',
  'hex',
];

const Map<String, String> botCharacterShapeLabels = {
  'orb': 'Orb',
  'squircle': 'Squircle',
  'cloud': 'Cloud',
  'droplet': 'Droplet',
  'gem': 'Gem',
  'capsule': 'Capsule',
  'clover': 'Clover',
  'hex': 'Hex',
};

const List<String> botCharacterColors = [
  '#059669',
  '#10b981',
  '#84cc16',
  '#0d9488',
  '#06b6d4',
  '#0ea5e9',
  '#2563eb',
  '#4f46e5',
  '#7c3aed',
  '#d946ef',
  '#ec4899',
  '#fb7185',
  '#e11d48',
  '#ef4444',
  '#f97316',
  '#f59e0b',
  '#eab308',
  '#475569',
];

const Map<String, String> _legacyShapeMap = {
  'waddle': 'orb',
  'round': 'orb',
  'drop': 'droplet',
  'egg': 'droplet',
  'bean': 'capsule',
  'wide': 'capsule',
  'peanut': 'capsule',
  'onigiri': 'gem',
  'triangle': 'gem',
  'pentagon': 'hex',
  'hexagon': 'hex',
  'pebble': 'squircle',
  'blob': 'squircle',
  'square': 'squircle',
  'jelly': 'cloud',
  'gear': 'clover',
  'star': 'clover',
  'flower': 'clover',
  'scallop': 'clover',
  'splat': 'clover',
  'heart': 'clover',
};

String resolveBotShape(String? shape) {
  if (shape == null || shape.isEmpty) return 'orb';
  if (botCharacterShapes.contains(shape)) return shape;
  return _legacyShapeMap[shape] ?? 'orb';
}

Color parseBotHex(String hex) {
  final clean = hex.replaceFirst('#', '').trim();
  if (clean.length == 6) {
    final v = int.tryParse(clean, radix: 16);
    if (v != null) return Color(0xFF000000 | v);
  }
  return const Color(0xFF059669);
}

/// One moment of the working routine: height, tilt in degrees, and squash.
class _Pose {
  const _Pose(this.at, this.dy, this.deg, this.sx, this.sy, [this.curve = Curves.easeInOut]);
  final double at, dy, deg, sx, sy;

  /// How the bot moves from this pose to the next one.
  final Curve curve;
}

/// The same 14 second routine as `zevMove` in web/styles.css: hops, a look around, a 3D turn,
/// a thinking tilt and a rolling jump.
const List<_Pose> _routine = [
  _Pose(0, 0, 0, 1, 1, Curves.easeOut),
  _Pose(.02, 1, 0, 1.06, .93, Curves.easeOut),
  _Pose(.05, -6, -3, .97, 1.04, Curves.easeIn),
  _Pose(.08, 1, 0, 1.06, .93, Curves.easeOut),
  _Pose(.11, -6, 3, .97, 1.04, Curves.easeIn),
  _Pose(.14, 0, 0, 1, 1),
  _Pose(.18, 0, 0, 1, 1),
  _Pose(.21, 0, -7, 1, 1),
  _Pose(.25, 0, -7, 1, 1),
  _Pose(.29, 0, 7, 1, 1),
  _Pose(.33, 0, 7, 1, 1),
  _Pose(.36, 0, 0, 1, 1),
  _Pose(.38, 0, 0, 1, 1),
  _Pose(.45, -3, 0, 1, 1),
  _Pose(.52, 0, 0, 1, 1),
  _Pose(.54, 0, 0, 1, 1),
  _Pose(.58, -1, 10, 1, 1),
  _Pose(.65, -1, 10, 1, 1),
  _Pose(.69, 0, 0, 1, 1),
  _Pose(.71, 0, 0, 1, 1, Curves.easeOut),
  _Pose(.73, 1, 0, 1.07, .92, Curves.easeOut),
  _Pose(.78, -7, 180, 1, 1, Curves.easeIn),
  _Pose(.83, 0, 360, 1, 1, Curves.easeOut),
  _Pose(.85, 1, 360, 1.06, .93),
  _Pose(.88, 0, 360, 1, 1),
  _Pose(.90, 0, 360, 1, 1),
  _Pose(.95, -3, 360, 1.02, 1.02),
  _Pose(1, 0, 360, 1, 1),
];

/// The 3D turn: from [_turnAt] to [_turnEnd] the body keeps its shape while the face goes round
/// one side, narrowing as on a real ball, and comes back round the other.
const _turnAt = .38, _turnEnd = .52;

/// Where the eyes look (`zevEyes`): time, x, y.
const List<(double, double, double)> _gaze = [
  (0, 0, 0), (.18, 0, 0), (.21, -5, 1), (.25, -5, 1), (.29, 5, -1), (.33, 5, -1), (.36, 0, 0), //
  (.54, 0, 0), (.58, 3, -4), (.65, 3, -4), (.69, 0, 0), (1, 0, 0),
];

/// Reusable glossy 3D-gradient glowing AI character with 2 cute rounded-triangle white eyes.
/// Primary color dominates the character body. It moves and blinks only while [working]; an idle
/// bot is one still picture, so a list of bots costs no battery.
class BotCharacter extends StatefulWidget {
  const BotCharacter({
    super.key,
    required this.color,
    this.shape,
    this.size = 48,
    this.working = false,
    this.ring = false,
    this.seed = '',
  });

  final String color;
  final String? shape;
  final double size;
  final bool working;
  final bool ring;

  /// The bot's id: each bot starts at its own place in the routine, so a team is not in step.
  final String seed;

  @override
  State<BotCharacter> createState() => _BotCharacterState();
}

class _BotCharacterState extends State<BotCharacter> with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl = AnimationController(
    vsync: this,
    duration: const Duration(seconds: 14),
    // The owner wants working bots to move also when the phone removes other animations.
    animationBehavior: AnimationBehavior.preserve,
  );

  @override
  void initState() {
    super.initState();
    if (widget.working) _start();
  }

  void _start() {
    var n = 0;
    for (final unit in widget.seed.codeUnits) {
      n = (n * 31 + unit) % 1400;
    }
    _ctrl.value = n / 1400;
    if (widget.size >= 32) {
      _ctrl.repeat();
      return;
    }
    // A tiny one in a list or header needs no 60 pictures a second, which kept the whole
    // window drawing for as long as any bot worked.
    const step = Duration(milliseconds: 60);
    _slow = Timer.periodic(step, (_) {
      if (TickerMode.valuesOf(context).enabled) _ctrl.value = (_ctrl.value + step.inMilliseconds / 14000) % 1;
    });
  }

  @override
  void didUpdateWidget(covariant BotCharacter oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.working == widget.working) return;
    if (widget.working) {
      _start();
    } else {
      _slow?.cancel();
      _ctrl.stop();
      _ctrl.value = 0;
    }
  }

  Timer? _slow;

  @override
  void dispose() {
    _slow?.cancel();
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final baseColor = parseBotHex(widget.color);
    final shapeKey = resolveBotShape(widget.shape);
    return RepaintBoundary(
      child: SizedBox(
        width: widget.size,
        height: widget.size,
        child: AnimatedBuilder(
          animation: _ctrl,
          builder: (context, _) => CustomPaint(
            painter: _BotCharacterPainter(
              baseColor: baseColor,
              shape: shapeKey,
              t: _ctrl.value,
              working: widget.working,
              ring: widget.ring,
            ),
          ),
        ),
      ),
    );
  }
}

class _BotCharacterPainter extends CustomPainter {
  const _BotCharacterPainter({
    required this.baseColor,
    required this.shape,
    required this.t,
    required this.working,
    required this.ring,
  });

  final Color baseColor;
  final String shape;
  final double t;
  final bool working;
  final bool ring;

  Path _shapePath(double s) {
    // Coordinates designed on 64x64 space, scaled by s/64
    final k = s / 64.0;
    final p = Path();
    switch (shape) {
      case 'squircle':
        p.addRRect(RRect.fromRectAndRadius(
          Rect.fromLTWH(6 * k, 6 * k, 52 * k, 52 * k),
          Radius.circular(18 * k),
        ));
        return p;
      case 'cloud':
        p.moveTo(22 * k, 52 * k);
        p.cubicTo(12.5 * k, 52 * k, 6 * k, 45.8 * k, 6 * k, 37.5 * k);
        p.cubicTo(6 * k, 31.2 * k, 10.2 * k, 26 * k, 16 * k, 24.4 * k);
        p.cubicTo(17.8 * k, 14.8 * k, 25.6 * k, 8 * k, 35 * k, 8 * k);
        p.cubicTo(45.2 * k, 8 * k, 53.2 * k, 15.8 * k, 53.8 * k, 25.8 * k);
        p.cubicTo(56.8 * k, 28.4 * k, 58.5 * k, 32.4 * k, 58.5 * k, 36.8 * k);
        p.cubicTo(58.5 * k, 45.5 * k, 51.5 * k, 52 * k, 42.5 * k, 52 * k);
        p.close();
        return p;
      case 'droplet':
        p.moveTo(32 * k, 5 * k);
        p.cubicTo(35 * k, 5 * k, 55 * k, 24 * k, 55 * k, 37.5 * k);
        p.cubicTo(55 * k, 49.4 * k, 44.8 * k, 58 * k, 32 * k, 58 * k);
        p.cubicTo(19.2 * k, 58 * k, 9 * k, 49.4 * k, 9 * k, 37.5 * k);
        p.cubicTo(9 * k, 24 * k, 29 * k, 5 * k, 32 * k, 5 * k);
        p.close();
        return p;
      case 'gem':
        p.moveTo(32 * k, 5 * k);
        p.cubicTo(35 * k, 5 * k, 55 * k, 23 * k, 56.5 * k, 29 * k);
        p.cubicTo(58 * k, 35 * k, 45 * k, 58 * k, 32 * k, 58 * k);
        p.cubicTo(19 * k, 58 * k, 6 * k, 35 * k, 7.5 * k, 29 * k);
        p.cubicTo(9 * k, 23 * k, 29 * k, 5 * k, 32 * k, 5 * k);
        p.close();
        return p;
      case 'capsule':
        p.addRRect(RRect.fromRectAndRadius(
          Rect.fromLTWH(11 * k, 5 * k, 42 * k, 54 * k),
          Radius.circular(21 * k),
        ));
        return p;
      case 'clover':
        p.moveTo(32 * k, 14 * k);
        p.cubicTo(37 * k, 5 * k, 52 * k, 8 * k, 52 * k, 20 * k);
        p.cubicTo(52 * k, 24 * k, 50 * k, 28 * k, 47 * k, 31 * k);
        p.cubicTo(54 * k, 34 * k, 57 * k, 46 * k, 47 * k, 53 * k);
        p.cubicTo(39 * k, 58 * k, 32 * k, 54 * k, 32 * k, 50 * k);
        p.cubicTo(32 * k, 54 * k, 25 * k, 58 * k, 17 * k, 53 * k);
        p.cubicTo(7 * k, 46 * k, 10 * k, 34 * k, 17 * k, 31 * k);
        p.cubicTo(14 * k, 28 * k, 12 * k, 24 * k, 12 * k, 20 * k);
        p.cubicTo(12 * k, 8 * k, 27 * k, 5 * k, 32 * k, 14 * k);
        p.close();
        return p;
      case 'hex':
        p.moveTo(32 * k, 5 * k);
        p.cubicTo(35.5 * k, 5 * k, 52 * k, 14.2 * k, 54 * k, 17.8 * k);
        p.cubicTo(56 * k, 21.4 * k, 56 * k, 42.6 * k, 54 * k, 46.2 * k);
        p.cubicTo(52 * k, 49.8 * k, 35.5 * k, 59 * k, 32 * k, 59 * k);
        p.cubicTo(28.5 * k, 59 * k, 12 * k, 49.8 * k, 10 * k, 46.2 * k);
        p.cubicTo(8 * k, 42.6 * k, 8 * k, 21.4 * k, 10 * k, 17.8 * k);
        p.cubicTo(12 * k, 14.2 * k, 28.5 * k, 5 * k, 32 * k, 5 * k);
        p.close();
        return p;
      case 'orb':
      default:
        p.addOval(Rect.fromCircle(center: Offset(32 * k, 32 * k), radius: 26 * k));
        return p;
    }
  }

  void _drawTriangleEye(Canvas canvas, double cx, double cy, double k, double tiltRad, double scaleY) {
    canvas.save();
    canvas.translate(cx, cy);
    canvas.rotate(tiltRad);
    canvas.scale(1.0, scaleY);
    final eye = Path()
      ..moveTo(0, -5.2 * k)
      ..quadraticBezierTo(1.3 * k, -5.2 * k, 2.1 * k, -3.6 * k)
      ..lineTo(4.9 * k, 2.8 * k)
      ..quadraticBezierTo(5.6 * k, 4.5 * k, 3.6 * k, 4.5 * k)
      ..lineTo(-3.6 * k, 4.5 * k)
      ..quadraticBezierTo(-5.6 * k, 4.5 * k, -4.9 * k, 2.8 * k)
      ..lineTo(-2.1 * k, -3.6 * k)
      ..quadraticBezierTo(-1.3 * k, -5.2 * k, 0, -5.2 * k)
      ..close();

    // Soft white glow behind eye
    canvas.drawPath(
      eye,
      Paint()
        ..color = const Color(0xAAFFFFFF)
        ..maskFilter = MaskFilter.blur(BlurStyle.normal, 1.8 * k),
    );
    canvas.drawPath(eye, Paint()..color = const Color(0xFFFFFFFF));
    canvas.restore();
  }

  @override
  void paint(Canvas canvas, Size size) {
    final s = math.min(size.width, size.height);
    final k = s / 64.0;
    final hsl = HSLColor.fromColor(baseColor);
    final isNeutral = hsl.saturation < 0.12;
    final hue = isNeutral ? 235.0 : hsl.hue;
    // Greys such as Slate stay grey; every real colour is made vivid.
    final sat = isNeutral ? 0.55 : hsl.saturation < 0.30 ? hsl.saturation : math.max(hsl.saturation, 0.70);
    final lit = isNeutral ? 0.56 : hsl.lightness.clamp(0.42, 0.60);

    // Yellows lean to gold instead of orange and green, so they still look yellow.
    final yellow = hue >= 43 && hue <= 70;
    double shift(double usual, double gold) => (hue + (yellow ? gold : usual) + 360) % 360;

    final core = HSLColor.fromAHSL(1, hue, sat, lit).toColor();
    final bright = HSLColor.fromAHSL(1, shift(-14, 6), (sat + 0.10).clamp(0, 1), (lit + 0.22).clamp(0, 0.85)).toColor();
    final deep = HSLColor.fromAHSL(1, shift(14, -8), (sat + 0.06).clamp(0, 1), (lit - 0.18).clamp(0.22, 1)).toColor();
    final rimWarm = HSLColor.fromAHSL(1, shift(42, -14), (sat + 0.12).clamp(0, 1), (lit + 0.14).clamp(0, 0.78)).toColor();
    final rimCool = HSLColor.fromAHSL(1, shift(-36, 10), (sat + 0.08).clamp(0, 1), (lit + 0.16).clamp(0, 0.80)).toColor();

    // The pose and gaze at this moment; an idle bot keeps the first, neutral one.
    var dy = 0.0, tilt = 0.0, scaleX = 1.0, scaleY = 1.0, eyeScaleY = 1.0;
    var look = Offset.zero;
    var turn = 0.0;
    var pulse = 0.0;
    if (working) {
      var i = _routine.length - 2;
      while (i > 0 && _routine[i].at > t) {
        i--;
      }
      final a = _routine[i], b = _routine[i + 1];
      final f = a.curve.transform(((t - a.at) / (b.at - a.at)).clamp(0.0, 1.0));
      double mix(double from, double to) => from + (to - from) * f;
      dy = mix(a.dy, b.dy) * k;
      tilt = mix(a.deg, b.deg) * math.pi / 180;
      scaleX = mix(a.sx, b.sx);
      scaleY = mix(a.sy, b.sy);
      if (t > _turnAt && t < _turnEnd) turn = (t - _turnAt) / (_turnEnd - _turnAt) * 2 * math.pi;
      var g = _gaze.length - 2;
      while (g > 0 && _gaze[g].$1 > t) {
        g--;
      }
      final (t0, x0, y0) = _gaze[g];
      final (t1, x1, y1) = _gaze[g + 1];
      final e = Curves.easeInOut.transform(((t - t0) / (t1 - t0)).clamp(0.0, 1.0));
      look = Offset(x0 + (x1 - x0) * e, y0 + (y1 - y0) * e) * k;
      // Two blinks close together, every 3.5 seconds.
      final b4 = (t * 4) % 1;
      final near = math.min((b4 - .63).abs(), (b4 - .77).abs());
      if (near < .03) eyeScaleY = .1 + near / .03 * .9;
      pulse = (1 - math.cos(t * 10 * math.pi)) / 2;
    }

    final bodyPath = _shapePath(s);

    // 1. A faint, blurred contact shadow that shrinks as the bot leaves the ground
    final lift = (-dy / (7 * k)).clamp(0.0, 1.0);
    canvas.drawOval(
      Rect.fromCenter(center: Offset(32 * k, 60.5 * k), width: 24 * k * (1 - .28 * lift), height: 3 * k),
      Paint()
        ..color = deep.withValues(alpha: .34 * (1 - .5 * lift))
        ..maskFilter = MaskFilter.blur(BlurStyle.normal, 2.2 * k),
    );

    canvas.save();
    canvas.translate(32 * k, 32 * k + dy);
    canvas.rotate(tilt);
    canvas.scale(scaleX, scaleY);
    canvas.translate(-32 * k, -32 * k);

    // 2. Pulsing radiant aura when working
    if (working) {
      canvas.drawPath(
        bodyPath,
        Paint()
          ..color = core.withValues(alpha: .14 + .2 * pulse)
          ..maskFilter = MaskFilter.blur(BlurStyle.normal, 5 * k),
      );
    }

    // 3. Selection ring if requested
    if (ring) {
      canvas.save();
      canvas.translate(32 * k, 32 * k);
      canvas.scale(1.08);
      canvas.translate(-32 * k, -32 * k);
      canvas.drawPath(
        bodyPath,
        Paint()
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2.6 * k
          ..color = core.withValues(alpha: 0.9),
      );
      canvas.restore();
    }

    final bounds = Rect.fromLTWH(4 * k, 4 * k, 56 * k, 56 * k);

    // 4. Primary dominant 3D radial gradient fill
    canvas.drawPath(
      bodyPath,
      Paint()
        ..shader = RadialGradient(
          center: const Alignment(-0.28, -0.36),
          radius: 0.92,
          colors: [bright, core, deep, rimWarm],
          stops: const [0.0, 0.46, 0.84, 1.0],
        ).createShader(bounds),
    );

    // 5. Warm secondary rim glow (bottom-right)
    canvas.drawPath(
      bodyPath,
      Paint()
        ..shader = RadialGradient(
          center: const Alignment(0.55, 0.55),
          radius: 0.72,
          colors: [rimWarm.withValues(alpha: 0.65), core.withValues(alpha: 0.0)],
        ).createShader(bounds),
    );

    // 6. Cool highlight rim (top-left)
    canvas.drawPath(
      bodyPath,
      Paint()
        ..shader = RadialGradient(
          center: const Alignment(-0.60, -0.52),
          radius: 0.62,
          colors: [rimCool.withValues(alpha: 0.55), core.withValues(alpha: 0.0)],
        ).createShader(bounds),
    );

    // 7. Glossy specular sheen
    canvas.save();
    canvas.clipPath(bodyPath);
    canvas.translate(23 * k, 18 * k);
    canvas.rotate(-0.42);
    canvas.drawOval(
      Rect.fromCenter(center: Offset.zero, width: 19 * k, height: 10.5 * k),
      Paint()
        ..shader = const LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [Color(0x80FFFFFF), Color(0x00FFFFFF)],
        ).createShader(Rect.fromCenter(center: Offset.zero, width: 19 * k, height: 10.5 * k)),
    );
    canvas.restore();

    // 8. Crisp soft white glass edge
    canvas.drawPath(
      bodyPath,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.1 * k
        ..color = const Color(0x55FFFFFF),
    );

    // 9. Two cute rounded-triangle glowing white eyes
    final eyeY = (shape == 'droplet' ? 36.0 : shape == 'cloud' ? 33.0 : 30.5) * k;
    final gap = 8.5 * k;
    // The back of the head: a soft sheen that passes across while the face is away.
    final away = -math.cos(turn);
    if (away > .02) {
      canvas.save();
      canvas.clipPath(bodyPath);
      canvas.translate((32 - 24 * math.sin(turn)) * k, 32 * k);
      canvas.scale(away, 1.46);
      canvas.drawCircle(
        Offset.zero,
        13 * k,
        Paint()
          ..shader = RadialGradient(
            colors: [bright.withValues(alpha: .72 * away), bright.withValues(alpha: 0)],
          ).createShader(Rect.fromCircle(center: Offset.zero, radius: 13 * k)),
      );
      canvas.restore();
    }
    if (away < -.02) {
      canvas.save();
      if (turn > 0) canvas.clipPath(bodyPath);
      canvas.translate((32 + 21 * math.sin(turn)) * k + look.dx, look.dy);
      canvas.scale(-away, 1);
      _drawTriangleEye(canvas, -gap, eyeY, k, -0.09, eyeScaleY);
      _drawTriangleEye(canvas, gap, eyeY, k, 0.09, eyeScaleY);
      canvas.restore();
    }

    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant _BotCharacterPainter old) =>
      old.t != t || old.baseColor != baseColor || old.shape != shape || old.working != working || old.ring != ring;
}
