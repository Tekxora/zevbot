import 'package:flutter/widgets.dart';
import 'ui/bot_character.dart';

/// Backward-compatible BotAvatar widget powered by the new glossy 3D-gradient [BotCharacter].
class BotAvatar extends StatelessWidget {
  const BotAvatar({
    super.key,
    this.id = '',
    required this.color,
    this.shape,
    this.size = 48,
    this.ring = false,
    this.working = false,
    this.idle = false,
    this.lift = 1.0,
  });

  final String id;
  final String color;
  final String? shape;
  final double size;
  final bool ring;
  final bool working;
  final bool idle;
  final double lift;

  @override
  Widget build(BuildContext context) => BotCharacter(
    color: color,
    shape: shape,
    size: size,
    working: working,
    ring: ring,
    seed: id,
  );
}

/// Alias used by NewBotDialog.
class ZAvatar extends StatelessWidget {
  const ZAvatar({
    super.key,
    required this.color,
    this.shape,
    this.size = 48,
    this.ring = false,
    this.working = false,
  });

  final String color;
  final String? shape;
  final double size;
  final bool ring;
  final bool working;

  @override
  Widget build(BuildContext context) => BotCharacter(
    color: color,
    shape: shape,
    size: size,
    ring: ring,
    working: working,
  );
}

const List<String> shapeNames = botCharacterShapes;
const List<String> botColors = botCharacterColors;
const List<String> avatarShapes = botCharacterShapes;
const List<String> avatarColors = botCharacterColors;
