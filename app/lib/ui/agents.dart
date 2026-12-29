import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../glass.dart';
import '../store.dart';
import '../theme.dart';

/// The right end of the chat header: sub-agents (ADR 0043) and the bot's computer in one glass
/// capsule. The sub-agents icon is always there; a count shows while work runs beside the chat.
class HeaderTools extends StatelessWidget {
  const HeaderTools({super.key, required this.store, required this.onComputer, this.flat = false});
  final Store store;
  final VoidCallback onComputer;

  /// Plain small buttons in the computer app's header bar.
  final bool flat;
  static const width = 92.0;

  @override
  Widget build(BuildContext context) {
    final row = Row(
      mainAxisSize: flat ? MainAxisSize.min : MainAxisSize.max,
      mainAxisAlignment: MainAxisAlignment.spaceEvenly,
      children: [
        AgentsButton(store: store, flat: flat),
        Tooltip(
          message: flat ? "Bot's computer" : '',
          child: Pressable(
            onTap: onComputer,
            semantics: "Bot's computer",
            child: SizedBox(
              width: flat ? 34 : 42,
              height: flat ? 34 : 46,
              child: Center(child: ZIcon(ZIcons.screen, size: flat ? 17 : 21, color: flat ? Z.textDim : null)),
            ),
          ),
        ),
      ],
    );
    return flat ? row : Glass(width: width, height: 46, child: row);
  }
}

class AgentsButton extends StatelessWidget {
  const AgentsButton({super.key, required this.store, this.flat = false});
  final Store store;
  final bool flat;

  @override
  Widget build(BuildContext context) {
    final n = store.activeAgents.length;
    return Stack(
      clipBehavior: Clip.none,
      children: [
        Pressable(
          onTap: () => showAgents(context, store),
          semantics: n == 0 ? 'Sub-agents' : '$n working beside this chat',
          child: SizedBox(
            width: flat ? 34 : 42,
            height: flat ? 34 : 46,
            child: Center(child: ZIcon(ZIcons.agents, size: flat ? 17 : 21, color: n > 0 ? Z.accentFill : (flat ? Z.textDim : null))),
          ),
        ),
        if (n > 0) Positioned(
          right: 1,
          top: 4,
          child: Container(
            constraints: const BoxConstraints(minWidth: 17),
            height: 17,
            padding: const EdgeInsets.symmetric(horizontal: 4),
            decoration: BoxDecoration(color: Z.accentFill, borderRadius: BorderRadius.circular(9)),
            alignment: Alignment.center,
            child: Text('$n', style: Z.t(11, weight: FontWeight.w700, color: Colors.white)),
          ),
        ),
      ],
    );
  }
}

String agentClock(num seconds) {
  final s = seconds.round().clamp(0, 1 << 31);
  if (s < 60) return '${s}s';
  final m = s ~/ 60;
  return m < 60 ? '${m}m ${(s % 60).toString().padLeft(2, '0')}s' : '${m ~/ 60}h ${(m % 60).toString().padLeft(2, '0')}m';
}

const _kind = {'worker': 'SUB-AGENT', 'helper': 'HELPER', 'render': 'RENDER', 'job': 'JOB', 'main': 'BOT'};

Future<void> showAgents(BuildContext context, Store store) => showModalBottomSheet<void>(
  context: context,
  isScrollControlled: true,
  useSafeArea: true,
  backgroundColor: Z.surface,
  shape: const RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(16))),
  builder: (_) => AgentsSheet(store: store),
);

class AgentsSheet extends StatefulWidget {
  const AgentsSheet({super.key, required this.store});
  final Store store;

  @override
  State<AgentsSheet> createState() => _AgentsSheetState();
}

class _AgentsSheetState extends State<AgentsSheet> {
  Timer? _tick;
  // Each agent's elapsed time as last heard, so the clocks keep ticking between updates.
  final Map<String, (num, DateTime)> _seen = {};
  final Set<String> _stopping = {};

  @override
  void initState() {
    super.initState();
    widget.store.addListener(_changed);
    _tick = Timer.periodic(const Duration(seconds: 1), (_) => setState(() {}));
    widget.store.loadAgents(widget.store.activeId);
  }

  @override
  void dispose() {
    _tick?.cancel();
    widget.store.removeListener(_changed);
    super.dispose();
  }

  void _changed() {
    if (!mounted) return;
    _seen.clear();
    setState(() {});
  }

  num _elapsed(Json a) {
    final id = '${a['id']}';
    final (base, at) = _seen.putIfAbsent(id, () => ((a['elapsed'] as num?) ?? 0, DateTime.now()));
    return base + DateTime.now().difference(at).inMilliseconds / 1000;
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.store;
    final list = s.activeAgents;
    final done = s.agentsDone[s.activeId] ?? const <Json>[];
    final name = '${s.bot(s.activeId)?['name'] ?? 'this bot'}';
    return ConstrainedBox(
      constraints: BoxConstraints(maxHeight: MediaQuery.of(context).size.height * .75),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(20, 18, 20, 8),
            child: Text(list.isEmpty ? 'Nothing running' : '${list.length} working', style: Z.t(17, weight: FontWeight.w700)),
          ),
          Flexible(
            child: ListView(
              shrinkWrap: true,
              padding: const EdgeInsets.fromLTRB(20, 4, 20, 24),
              children: [
                if (list.isEmpty) Text('Sub-agents, renders and deploys of $name show here while they work.', style: Z.t(14.5, color: Z.textDim)),
                for (final (i, a) in list.indexed) ...[if (i > 0) Divider(height: 22, color: Z.line), _item(a)],
                if (done.isNotEmpty) ...[
                  const SizedBox(height: 22),
                  Text('Finished', style: Z.t(13, weight: FontWeight.w600, color: Z.textDim)),
                  for (final a in done) _past(a),
                ],
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _past(Json a) {
    final (label, color) = switch ('${a['status']}') {
      'done' => ('Done', Z.ok),
      'failed' => ('Failed', Z.bad),
      _ => ('Stopped', Z.textDim),
    };
    return Padding(
      padding: const EdgeInsets.only(top: 12),
      child: Row(
        children: [
          Expanded(child: Text('${a['title'] ?? ''}', maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(15))),
          const SizedBox(width: 12),
          Text(label, style: Z.t(13, color: color, weight: FontWeight.w600)),
        ],
      ),
    );
  }

  Widget _item(Json a) {
    final id = '${a['id']}';
    final total = (a['total'] as num?) ?? 0;
    final done = (a['done'] as num?) ?? 0;
    final left = a['left'] as num?;
    final step = '${a['step'] ?? ''}';
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Text(_kind[a['kind']] ?? 'WORKING', style: Z.t(11.5, weight: FontWeight.w700, color: Z.accentFill, spacing: .4)),
            const Spacer(),
            Text(agentClock(_elapsed(a)), style: Z.t(12.5, color: Z.textDim)),
            if (a['canStop'] == true) ...[
              const SizedBox(width: 10),
              OutlinedButton(
                onPressed: _stopping.contains(id)
                    ? null
                    : () async {
                        setState(() => _stopping.add(id));
                        try {
                          await widget.store.stopAgent(id);
                        } catch (_) {
                          if (mounted) setState(() => _stopping.remove(id));
                        }
                      },
                style: OutlinedButton.styleFrom(
                  foregroundColor: Z.bad,
                  side: BorderSide(color: Z.lineStrong),
                  minimumSize: const Size(0, 30),
                  padding: const EdgeInsets.symmetric(horizontal: 12),
                  shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(9)),
                ),
                child: Text(_stopping.contains(id) ? 'Stopping' : 'Stop', style: Z.t(13, color: Z.bad)),
              ),
            ],
          ],
        ),
        const SizedBox(height: 4),
        Text('${a['title'] ?? ''}', style: Z.t(15.5, weight: FontWeight.w600)),
        if (step.isNotEmpty) ...[
          const SizedBox(height: 2),
          Text(step, maxLines: 1, overflow: TextOverflow.ellipsis, style: Z.t(13.5, color: Z.textDim)),
        ],
        if (total > 0) ...[
          const SizedBox(height: 9),
          ClipRRect(
            borderRadius: BorderRadius.circular(3),
            child: LinearProgressIndicator(value: (done / total).clamp(0, 1).toDouble(), minHeight: 5, backgroundColor: Z.cardHi, color: Z.accentFill),
          ),
        ],
        if (total > 0 || left != null) ...[
          const SizedBox(height: 5),
          Row(
            children: [
              if (total > 0) Text('${_n(done)} / ${_n(total)} ${a['unit'] ?? ''}', style: Z.t(12.5, color: Z.textDim)),
              const Spacer(),
              if (left != null) Text('${agentClock(left)} left', style: Z.t(12.5, color: Z.textDim)),
            ],
          ),
        ],
      ],
    );
  }
}

String _n(num v) {
  final s = v.round().toString();
  return s.replaceAllMapped(RegExp(r'\B(?=(\d{3})+(?!\d))'), (_) => ',');
}
