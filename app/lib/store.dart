import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'api.dart';

typedef Json = Map<String, dynamic>;

Json asJson(dynamic v) => v is Map ? Map<String, dynamic>.from(v) : <String, dynamic>{};
List<Json> asList(dynamic v) => v is List ? v.map(asJson).toList() : <Json>[];

/// The pill text for a Bot's progress row: its own note, else the current tool.
String progressLabel(String? status) {
  final s = ((status ?? '').isEmpty ? 'Making progress' : status!).split(':')[0];
  return s == 'Running' ? 'Running commands' : s;
}

/// A live-line label is a few words. Sentences are assistant prose and must not show there.
String shortLabel(String? text) {
  final s = (text ?? '').trim().split('\n')[0];
  if (s.isEmpty || s.length > 42 || s.contains(RegExp(r'[.!?]')) || s.split(RegExp(r'\s+')).length > 6) return '';
  return s;
}

String workLabel(Json b) {
  final a = shortLabel(b['activity'] as String?);
  if (a.isNotEmpty) return a;
  final st = shortLabel(b['status'] as String?);
  if (st.isNotEmpty) return st;
  final fallback = shortLabel(progressLabel(b['status'] as String?));
  return fallback.isNotEmpty ? fallback : 'Working';
}

bool isChatMessage(Json? m) => m != null && m['role'] != 'plan' && m['role'] != 'routine';

/// What the app knows, kept like the web console's state, with the same live-update rules.
class Store extends ChangeNotifier {
  Store(this.api, {this.prefs});
  final Backend api;
  final SharedPreferences? prefs;

  static const streamStale = Duration(seconds: 35);
  static const streamQuiet = Duration(seconds: 20);
  static const streamHello = Duration(seconds: 8);
  static const fallbackPoll = Duration(seconds: 5);

  Json me = {'name': ''};
  List<String> harnesses = [];
  String defaultHarness = 'claude';
  String? defaultModel;
  bool screensAvailable = false;
  bool enforcedActions = false;
  List<Json> bots = [];
  List<Json> sections = [];

  /// Bumped when the server says Planner, Stats, Projects or Ads data changed, so open pages reload.
  final workspaceTick = ValueNotifier<int>(0);

  /// Work one Bot handed to another (server delegations, newest first).
  List<Json> delegations = [];
  final Map<String, List<Json>> messages = {};
  final Map<String, String> drafts = {};
  final Map<String, DateTime> fetchedAt = {};
  final Map<String, List<Json>> _syncing = {};
  final Map<String, Future<void>> _fetching = {};
  String? activeId;

  /// Wide screens open a chat beside the list (the last one used, else the primary Bot).
  /// Phones start on the Bot list with nothing open: a chat opens only on a tap.
  bool autoOpen = true;
  bool loaded = false;
  bool loginEnded = false;
  bool foreground = true;
  String? error;

  /// Text a details shortcut puts in the composer (web data-prefill).
  final prefill = ValueNotifier<String?>(null);

  /// Called when a new message arrives for a Bot (for local notifications).
  void Function(Json bot, Json message)? onIncoming;
  /// Called when the Library of the open Bot changes.
  void Function(String botId)? onLibrary;

  Json? bot(String? id) {
    for (final b in bots) {
      if (b['id'] == id) return b;
    }
    return null;
  }

  Json? get primary {
    for (final b in bots) {
      if (b['primary'] == true) return b;
    }
    return bots.isEmpty ? null : bots.first;
  }

  Json? get active => bot(activeId);

  void upsertBot(Json b) {
    final i = bots.indexWhere((x) => x['id'] == b['id']);
    if (i >= 0) {
      bots[i] = {...bots[i], ...b};
    } else {
      bots.add(b);
    }
  }

  static bool isOpenWork(Json d) => d['status'] == 'queued' || d['status'] == 'paused' || d['status'] == 'running';

  /// Tasks a Bot handed out that are not finished yet.
  List<Json> openWork(String? fromBot) => delegations.where((d) => d['fromBot'] == fromBot && isOpenWork(d)).toList();

  /// Work running beside each bot's chat: sub-agents, renders, deploys (ADR 0043).
  final Map<String, List<Json>> agents = {};
  List<Json> get activeAgents => agents[activeId] ?? const [];

  /// The last few sub-agents that ended, per bot.
  final Map<String, List<Json>> agentsDone = {};

  /// A preview link the owner tapped; the bot's computer opens it full screen.
  String? pendingPreview;

  Future<void> loadAgents(String? id) async {
    if (id == null) return;
    try {
      final r = asJson(await api.call('GET', '/api/agents?bot=${Uri.encodeQueryComponent(id)}'));
      agents[id] = [for (final a in (r['running'] as List? ?? const [])) asJson(a)];
      agentsDone[id] = [for (final a in (r['recent'] as List? ?? const [])) asJson(a)].where((a) => a['status'] != 'running').take(5).toList();
      notifyListeners();
    } catch (_) {
      // An older server has no sub-agents.
    }
  }

  Future<void> stopAgent(String id) async {
    await api.call('POST', '/api/agents/${Uri.encodeComponent(id)}/stop');
    await loadAgents(activeId);
  }

  void upsertDelegation(Json d) {
    final i = delegations.indexWhere((x) => x['id'] == d['id']);
    if (i >= 0) {
      delegations[i] = d;
    } else {
      delegations.insert(0, d);
    }
  }

  Future<void> fetchDelegations() async {
    try {
      delegations = asList(await call('GET', '/api/delegations'));
    } on LoginRequired {
      rethrow;
    } catch (_) {
      // An older server has no ledger; the list just shows no team work.
    }
  }

  void addSection(Json s) {
    if (!sections.any((x) => x['id'] == s['id'])) sections.add(s);
  }

  static void upsertMessage(List<Json> list, Json m) {
    final i = list.indexWhere((x) => x['id'] == m['id']);
    if (i != -1) {
      list[i] = m;
    } else if (list.isEmpty || (list.last['id'] as num) < (m['id'] as num)) {
      list.add(m);
    } else {
      list.add(m);
      list.sort((a, b) => (a['id'] as num).compareTo(b['id'] as num));
    }
  }

  /// The harness badge in the chat header.
  String harnessBadge(Json b) {
    if (!enforcedActions) return (b['harness'] as String?) ?? '';
    final m = (b['activeModel'] ?? b['model'] ?? defaultModel ?? '') as String;
    if (m.startsWith('codex/')) return 'Codex';
    if (m.startsWith('claude/')) return 'Claude';
    if (m.startsWith('antigravity/')) return 'Antigravity';
    return 'API';
  }

  final Map<String, Future<List<Json>>> _models = {};

  /// The models a harness offers (web modelsFor), cached until a fetch fails.
  Future<List<Json>> modelsFor(String harness) => _models[harness] ??= () async {
        try {
          return asList(await call('GET', '/api/harnesses/${Uri.encodeComponent(harness)}/models'));
        } catch (_) {
          _models.remove(harness);
          return <Json>[];
        }
      }();

  /// Web modelOptions: "Provider default" first, and the Bot's own model if the list lacks it.
  static List<Json> modelOptions(List<Json> list, String? selected) {
    final options = <Json>[
      {'id': '', 'label': 'Provider default', 'efforts': list.isEmpty ? <String>[] : (list.first['efforts'] ?? <String>[])},
      ...list,
    ];
    if (selected != null && selected.isNotEmpty && !list.any((m) => m['id'] == selected || ((m['aliases'] as List?) ?? []).contains(selected))) {
      options.add({'id': selected, 'label': selected, 'efforts': <String>[]});
    }
    return options;
  }

  static Json currentModel(List<Json> list, String? selected) {
    final options = modelOptions(list, selected);
    return options.firstWhere((m) => m['id'] == (selected ?? '') || ((m['aliases'] as List?) ?? []).contains(selected), orElse: () => options.first);
  }

  bool get showsUsage => enforcedActions || harnesses.contains('codex') || harnesses.contains('claude');

  Future<dynamic> call(String method, String path, [Object? body]) async {
    try {
      return await api.call(method, path, body);
    } on LoginRequired {
      _ended();
      rethrow;
    }
  }

  void _ended() {
    if (loginEnded) return;
    loginEnded = true;
    stop();
    notifyListeners();
  }

  Future<void> load({bool refresh = false}) async {
    // Side by side: on a phone each round trip is time on an empty screen.
    final (answer, _) = await (call('GET', '/api/state'), fetchDelegations()).wait.onError<ParallelWaitError>((e, _) => throw (e.errors.$1 ?? e.errors.$2)!.error);
    final state = asJson(answer);
    me = asJson(state['me']);
    harnesses = ((state['harnesses'] as List?) ?? []).cast<String>();
    defaultHarness = (state['defaultHarness'] as String?) ?? 'claude';
    defaultModel = state['defaultModel'] as String?;
    screensAvailable = state['screensAvailable'] == true;
    enforcedActions = state['enforcedActions'] == true;
    bots = asList(state['bots']);
    sections = asList(state['sections']);
    // The other chats read so far are fetched afresh when they are opened.
    if (refresh && bot(activeId) != null && messages.containsKey(activeId)) await fetchMessages(activeId!);
    if (autoOpen) activeId ??= prefs?.getString('activeBot');
    if (activeId != null && bot(activeId) == null && !autoOpen) activeId = null;
    loaded = true;
    if (activeId == null && !autoOpen) {
      notifyListeners();
      return;
    }
    await open(activeId, refresh: refresh, justFetched: refresh);
  }

  Future<void> fetchMessages(String id) {
    final inflight = _fetching[id];
    if (inflight != null) return inflight;
    final pending = _syncing[id] = <Json>[];
    final done = () async {
      try {
        final list = asList(await call('GET', '/api/bots/${Uri.encodeComponent(id)}/messages'));
        for (final m in pending) {
          upsertMessage(list, m);
        }
        messages[id] = list;
        fetchedAt[id] = DateTime.now();
      } finally {
        if (identical(_syncing[id], pending)) _syncing.remove(id);
        _fetching.remove(id);
      }
    }();
    _fetching[id] = done;
    return done;
  }

  /// Shows the cached chat at once, then always fetches it fresh.
  Future<void> open(String? id, {bool refresh = false, bool justFetched = false}) async {
    if (bot(id) == null) id = autoOpen ? (primary?['id'] as String?) : null;
    if (id == null) {
      activeId = null;
      notifyListeners();
      return;
    }
    activeId = id;
    unawaited(loadAgents(id));
    if (autoOpen) prefs?.setString('activeBot', id);
    final cached = messages.containsKey(id);
    // Show the chat at once (it slides in while its messages load).
    markRead();
    notifyListeners();
    if (!cached) {
      try {
        await fetchMessages(id);
      } catch (e) {
        if (e is LoginRequired) return;
      }
      if (id == activeId) {
        markRead();
        notifyListeners();
      }
    } else if (!justFetched) {
      unawaited(_refreshChat(id));
    }
  }

  void setMe(Json m) {
    if (m.isEmpty) return;
    me = m;
    notifyListeners();
  }

  /// Back to the Bot list (phones): no chat is open.
  void close() {
    if (activeId == null) return;
    activeId = null;
    notifyListeners();
  }

  /// Pins or unpins one message (`POST /api/bots/{id}/messages/{message}/pin`).
  Future<void> pinMessage(String botId, Object messageId, bool pinned) async {
    final m = asJson(await call('POST', '/api/bots/${Uri.encodeComponent(botId)}/messages/$messageId/pin', {'pinned': pinned}));
    final list = messages[botId];
    if (list != null && m.isNotEmpty) upsertMessage(list, m);
    notifyListeners();
  }

  /// Puts the owner's emoji on a message, or takes it off (null).
  Future<void> reactMessage(String botId, Object messageId, String? emoji) async {
    final m = asJson(await call('POST', '/api/bots/${Uri.encodeComponent(botId)}/messages/$messageId/react', {'reaction': emoji}));
    final list = messages[botId];
    if (list != null && m.isNotEmpty) upsertMessage(list, m);
    notifyListeners();
  }

  Future<void> _refreshChat(String id) async {
    try {
      await fetchMessages(id);
    } catch (_) {
      return;
    }
    if (id == activeId) {
      markRead();
      notifyListeners();
    }
  }

  void markRead() {
    final b = active;
    if (b != null && b['unread'] == true && foreground) {
      b['unread'] = false;
      call('POST', '/api/bots/${Uri.encodeComponent(b['id'] as String)}/read').catchError((_) => null);
    }
  }

  final _readied = <String, DateTime>{};

  /// The owner began to write: the server gets this bot's model ready, so its reply comes sooner.
  void getReady() {
    final id = active?['id'] as String?;
    final now = DateTime.now();
    if (id == null || now.difference(_readied[id] ?? DateTime(2000)) < const Duration(minutes: 2)) return;
    _readied[id] = now;
    call('POST', '/api/bots/${Uri.encodeComponent(id)}/ready').catchError((_) => null);
  }

  Future<void> send(String text, {Json? answer}) async {
    final b = active;
    if (b == null || text.isEmpty) return;
    await call('POST', '/api/bots/${Uri.encodeComponent(b['id'] as String)}/messages', {'text': text, 'answer': answer});
  }

  Future<void> patchBot(String id, Json patch) async {
    upsertBot(asJson(await call('PATCH', '/api/bots/${Uri.encodeComponent(id)}', patch)));
    notifyListeners();
  }

  // --- Live updates (web/app.js connect, pollIfQuiet, returned) ---------------------------

  StreamSubscription<ServerEvent>? _sub;
  Timer? _tick, _retry;
  DateTime _lastEvent = DateTime.now();
  DateTime _lastPoll = DateTime.fromMillisecondsSinceEpoch(0);
  DateTime? _hiddenAt;
  bool _heard = false;
  int _delay = 1000;
  int _gen = 0;
  Future<void>? _resyncing;
  bool get live => _sub != null;

  void start() {
    connect();
    _tick ??= Timer.periodic(fallbackPoll, (_) {
      if (!foreground) return;
      _reconnectIfStale();
      _pollIfQuiet();
    });
  }

  void stop() {
    _gen++;
    _sub?.cancel();
    _sub = null;
    _tick?.cancel();
    _tick = null;
    _retry?.cancel();
    _draftTimer?.cancel();
    _draftTimer = null;
  }

  void connect({bool refetch = false}) {
    _retry?.cancel();
    _sub?.cancel();
    final gen = ++_gen;
    _lastEvent = DateTime.now();
    _heard = false;
    var opened = false;
    void alive() {
      if (gen != _gen) return;
      _lastEvent = DateTime.now();
      _heard = true;
    }

    _sub = api.events().listen((ev) {
      if (gen != _gen) return;
      if (!opened) {
        opened = true;
        _delay = 1000;
        if (refetch) resync();
      }
      alive();
      if (ev.name != 'message') return;
      Json event;
      try {
        event = asJson(jsonDecode(ev.data));
      } catch (_) {
        return;
      }
      try {
        handleEvent(event);
      } catch (_) {
        resync();
      }
    }, onError: (Object e) {
      if (gen != _gen) return;
      if (e is LoginRequired) return _ended();
      _scheduleRetry();
    }, onDone: () {
      if (gen != _gen) return;
      _scheduleRetry();
    }, cancelOnError: true);
  }

  void _scheduleRetry() {
    _sub = null;
    _retry?.cancel();
    final wait = _delay;
    _delay = (_delay * 2).clamp(1000, 30000);
    _retry = Timer(Duration(milliseconds: wait), () async {
      try {
        await api.call('GET', '/api/auth/status');
      } on LoginRequired {
        return _ended();
      } catch (_) {}
      if (!loginEnded) connect(refetch: true);
    });
  }

  void _reconnectIfStale() {
    final stale = DateTime.now().difference(_lastEvent) > streamStale;
    if (stale || (_sub == null && !(_retry?.isActive ?? false))) connect(refetch: true);
  }

  Future<void> _pollIfQuiet() async {
    if (_resyncing != null) return;
    final quiet = DateTime.now().difference(_lastEvent) > (_heard ? streamQuiet : streamHello);
    if (!quiet || DateTime.now().difference(_lastPoll) < fallbackPoll - const Duration(milliseconds: 380)) return;
    _lastPoll = DateTime.now();
    await resync();
  }

  Future<void> resync() => _resyncing ??= load(refresh: true).catchError((_) {}).whenComplete(() => _resyncing = null);

  void paused() {
    foreground = false;
    _hiddenAt = DateTime.now();
  }

  void resumed() {
    foreground = true;
    if (!loaded || loginEnded) return;
    // Only the focus was elsewhere, as with every click on another window of a computer: the live
    // connection went on, so there is nothing to fetch.
    if (_hiddenAt == null) return _reconnectIfStale();
    workspaceTick.value++;
    resync();
    if (_hiddenAt != null && DateTime.now().difference(_hiddenAt!) > const Duration(seconds: 5)) {
      connect();
    } else {
      _reconnectIfStale();
    }
    _hiddenAt = null;
  }

  static const _draftPace = Duration(milliseconds: 100);
  DateTime _draftShown = DateTime(2000);
  Timer? _draftTimer;
  void _showDraft() {
    _draftTimer?.cancel();
    _draftTimer = null;
    _draftShown = DateTime.now();
    notifyListeners();
  }

  void handleEvent(Json e) {
    switch (e['type']) {
      case 'resync':
        workspaceTick.value++;
        resync();
        return;
      case 'workspace':
        workspaceTick.value++;
        return;
      case 'message':
        final m = asJson(e['message']);
        if (!isChatMessage(m)) return;
        final botId = m['botId'] as String?;
        final list = messages[botId];
        if (list != null) upsertMessage(list, m);
        _syncing[botId]?.add(m);
        if (m['role'] == 'bot') drafts.remove(botId);
        if (e['bot'] != null) {
          upsertBot(asJson(e['bot']));
        } else if (bot(botId) != null && m['role'] != 'agent') {
          final t = (m['text'] as String?) ?? '';
          bot(botId)!['preview'] = t.length > 180 ? t.substring(0, 180) : t;
        }
        if (botId == activeId) markRead();
        final b = bot(botId);
        if (b != null && m['role'] != 'user' && m['role'] != 'agent') onIncoming?.call(b, m);
      case 'agents':
        agents[e['botId'] as String] = [for (final a in (e['agents'] as List? ?? const [])) asJson(a)];
      case 'delegation':
        upsertDelegation(asJson(e['delegation']));
      case 'section':
        addSection(asJson(e['section']));
      case 'library':
        onLibrary?.call(e['botId'] as String);
        return;
      case 'bot':
        upsertBot(asJson(e['bot']));
      case 'botDeleted':
        bots.removeWhere((b) => b['id'] == e['botId']);
        if (activeId == e['botId']) {
          open(autoOpen ? (primary?['id'] as String?) : null);
          return;
        }
      case 'me':
        me = asJson(e['me']);
      case 'draft':
        final id = e['botId'] as String;
        final text = (e['text'] as String?) ?? '';
        if (text.isEmpty) {
          drafts.remove(id);
        } else {
          drafts[id] = text;
        }
        if (id != activeId) return;
        // Words arrive faster than anyone reads; the screen follows ten times a second.
        final since = DateTime.now().difference(_draftShown);
        if (since < _draftPace) {
          _draftTimer ??= Timer(_draftPace - since, _showDraft);
        } else {
          _showDraft();
        }
        return;
      case 'status':
        final b = bot(e['botId'] as String?);
        final working = e['working'] == true;
        if (b != null) {
          b['working'] = working;
          b['status'] = e['status'];
          b['activity'] = working ? (e['activity'] ?? '') : '';
        }
        // Keep a streamed draft until the saved message replaces it. Clearing it here
        // made the bubble appear, vanish, then come back.
    }
    notifyListeners();
  }

  @override
  void dispose() {
    stop();
    super.dispose();
  }
}
