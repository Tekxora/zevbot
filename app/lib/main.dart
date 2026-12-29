import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'api.dart';
import 'glass.dart';
import 'markdown.dart';
import 'notify.dart';
import 'store.dart';
import 'theme.dart';
import 'updater.dart';
import 'ui/about.dart';
import 'desktop/desktop_controller.dart';
import 'ui/chat.dart';
import 'ui/desktop_sidebar.dart';
import 'ui/floating_avatar.dart';
import 'ui/common.dart';
import 'ui/details.dart';
import 'ui/dialogs.dart';
import 'ui/entry.dart';
import 'ui/list.dart';
import 'ui/settings.dart';
import 'ui/workspace.dart';

/// Optional build-time server address: `--dart-define=ZEV_URL=https://your-zev-host`.
/// Left empty, the app asks for the address once and remembers it.
const String buildUrl = String.fromEnvironment('ZEV_URL');

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);
  SystemChrome.setSystemUIOverlayStyle(
    const SystemUiOverlayStyle(
      statusBarColor: Colors.transparent,
      statusBarIconBrightness: Brightness.light,
      systemNavigationBarColor: Colors.transparent,
      systemNavigationBarIconBrightness: Brightness.light,
      systemNavigationBarContrastEnforced: false,
    ),
  );
  runApp(const ZevApp());
}

class ZevApp extends StatelessWidget {
  const ZevApp({super.key});

  @override
  Widget build(BuildContext context) {
    MediaQuery.platformBrightnessOf(context);
    return ValueListenableBuilder<String>(
      valueListenable: Z.mode,
      builder: (context, mode, _) {
        final dark = Z.isDark;
        SystemChrome.setSystemUIOverlayStyle(
          SystemUiOverlayStyle(
            statusBarColor: Colors.transparent,
            statusBarIconBrightness: dark ? Brightness.light : Brightness.dark,
            systemNavigationBarColor: Colors.transparent,
            systemNavigationBarIconBrightness: dark ? Brightness.light : Brightness.dark,
            systemNavigationBarContrastEnforced: false,
          ),
        );
        final base = ThemeData(
          brightness: dark ? Brightness.dark : Brightness.light,
          useMaterial3: true,
          fontFamily: Z.font,
        );
        return MaterialApp(
          title: 'ZevBot',
          debugShowCheckedModeBanner: false,
          theme: base.copyWith(
            scaffoldBackgroundColor: Z.bgMain,
            canvasColor: Z.bgMain,
            colorScheme: base.colorScheme.copyWith(
              primary: Z.blue,
              surface: Z.surface,
              onPrimary: Z.ink,
              onSurface: Z.text,
            ),
            textSelectionTheme: TextSelectionThemeData(
              cursorColor: Z.blue,
              selectionColor: Z.accent.withValues(alpha: .36),
              selectionHandleColor: Z.blue,
            ),
            splashFactory: NoSplash.splashFactory,
            highlightColor: Colors.transparent,
          ),
          home: Root(),
          themeAnimationDuration: const Duration(milliseconds: 160),
        );
      },
    );
  }
}

enum _Phase { loading, server, entry, home }

/// Picks the first screen: server address, the hidden login, or ZevBot itself.
class Root extends StatefulWidget {
  const Root({super.key});
  @override
  State<Root> createState() => _RootState();
}

class _RootState extends State<Root> {
  // The data protection keychain needs an Apple team id, which a self-built Mac app does not have.
  final storage = const FlutterSecureStorage(mOptions: MacOsOptions(usesDataProtectionKeychain: false));
  ZevApi? api;
  SharedPreferences? prefs;
  _Phase phase = _Phase.loading;
  bool restricted = false;
  int _session = 0;
  String? _initial;

  @override
  void initState() {
    super.initState();
    _start();
  }

  Future<void> _start() async {
    try {
      prefs = await SharedPreferences.getInstance();
      Z.loadTheme(prefs);
    } catch (_) {}
    await Notifier.instance.init(prefs);
    final server = normalizeServer(await ZevApi.savedServer(storage) ?? buildUrl);
    if (server == null) return setState(() => phase = _Phase.server);
    api = await ZevApi.open(server, storage);
    await _checkSession();
  }

  /// A saved session goes straight in; one that still needs 2FA set up opens Security.
  Future<void> _checkSession() async {
    if (!api!.signedIn) return setState(() => phase = _Phase.entry);
    try {
      final status = asJson(await api!.call('GET', '/api/auth/status'));
      _enter(setupRequired: status['setupRequired'] == true);
    } on LoginRequired {
      setState(() => phase = _Phase.entry);
    } catch (_) {
      // Offline: open with what we have; the store keeps retrying.
      _enter(setupRequired: false);
    }
  }

  void _enter({required bool setupRequired}) => setState(() {
    restricted = setupRequired;
    phase = _Phase.home;
    _session++;
  });

  Future<void> _useServer(String server) async {
    api = await ZevApi.open(server, storage);
    await _checkSession();
  }

  Future<void> _changeServer() async {
    final current = api?.server;
    await Notifier.instance.clearSession(prefs);
    await api?.forgetServer();
    setState(() {
      api = null;
      _initial = current;
      phase = _Phase.server;
    });
  }

  void _signedOut() => setState(() {
    restricted = false;
    phase = _Phase.entry;
  });

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    final child = switch (phase) {
      _Phase.loading => ColoredBox(key: ValueKey('loading'), color: Z.bgMain, child: SizedBox.expand()),
      _Phase.server => ServerSetup(key: const ValueKey('server'), initial: _initial, onSaved: _useServer),
      _Phase.entry => EntryScreen(key: const ValueKey('entry'), api: api!, onSignedIn: _enter, onChangeServer: _changeServer),
      _Phase.home => Home(key: ValueKey('home$_session'), api: api!, prefs: prefs, restricted: restricted, onSetupDone: () => setState(() => restricted = false), onSignedOut: _signedOut),
    };
    return AnimatedSwitcher(
      duration: const Duration(milliseconds: 150),
      switchInCurve: Z.ease,
      switchOutCurve: Z.ease,
      transitionBuilder: (child, a) => FadeTransition(
        opacity: a,
        child: ScaleTransition(scale: Tween(begin: .98, end: 1.0).animate(a), child: child),
      ),
      child: child,
    );
  }
}

/// ZevBot itself: the chat, the Bot list sliding over it, and the details panels.
class Home extends StatefulWidget {
  const Home({super.key, required this.api, required this.prefs, required this.restricted, required this.onSetupDone, required this.onSignedOut});
  final ZevApi api;
  final SharedPreferences? prefs;
  final bool restricted;
  final VoidCallback onSetupDone, onSignedOut;

  @override
  State<Home> createState() => _HomeState();
}

enum _Panel { none, details, screen }

class _HomeState extends State<Home> with WidgetsBindingObserver, TickerProviderStateMixin {
  late final Store store = Store(widget.api, prefs: widget.prefs);
  // Phones: 0 shows the Bot list, 1 shows the open chat pushed over it.
  late final AnimationController _chat = AnimationController(vsync: this, duration: const Duration(milliseconds: 150), reverseDuration: const Duration(milliseconds: 150));
  _Panel _panel = _Panel.none;

  /// Where the bot's computer was opened from: closing it goes back there.
  _Panel _screenFrom = _Panel.none;
  int _previews = 0;
  void _openScreen(_Panel from) => setState(() {
    _screenFrom = from;
    _panel = _Panel.screen;
  });
  // 0 is Chats; 1 to 5 are Content, Planner, Ads, Websites and Routines (ADR 0031).
  int _tab = 0;
  String _loadError = '';
  bool _settingsOpen = false, _setupDone = false, _ending = false;
  bool _floatingMode = false;
  bool _sidebarCollapsed = false;
  final Set<String> _notified = {};

  bool get _restricted => widget.restricted && !_setupDone;
  Timer? _starTimer;

  /// Nothing is open over the first page, so a question may come up.
  bool get _idle => store.foreground && !_settingsOpen && _panel == _Panel.none && _chat.value == 0 && ModalRoute.of(context)?.isCurrent == true;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    store.addListener(_changed);
    store.onIncoming = _incoming;
    openPreviewLink = (url) {
      store.pendingPreview = url;
      _previews++;
      _openScreen(_Panel.none);
    };
    store.autoOpen = _isWide();
    AppIcon.backend = widget.api;
    Notifier.instance.onOpen = _open;
    DesktopController.instance.init();
    DesktopController.instance.onWindowModeChanged = (floating) {
      if (mounted) setState(() => _floatingMode = floating);
    };
    DesktopController.instance.onQuickSummon = () {
      if (mounted && _floatingMode) {
        DesktopController.instance.restoreMainWindow();
        setState(() => _floatingMode = false);
      }
    };
    if (widget.restricted) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _openSettings('security'));
    } else {
      _load();
    }
  }

  bool _isWide() {
    final views = WidgetsBinding.instance.platformDispatcher.views;
    if (views.isEmpty) return false;
    final v = views.first;
    return _wideSize(v.physicalSize / v.devicePixelRatio);
  }

  /// Side by side on tablets only. A phone on its side is as wide as a tablet, but changing the
  /// layout there closed the bot's computer the moment it went full screen.
  static bool _wideSize(Size s) => s.width >= 900 && s.shortestSide >= 600;

  Future<void> _load() async {
    try {
      await store.load();
      for (final list in store.messages.values) {
        for (final m in list) {
          _notified.add('${m['id']}');
        }
      }
      store.start();
      await Notifier.instance.ensureAutoEnabled(widget.prefs);
      await Notifier.instance.askBatteryOnce(widget.prefs);
      await _syncPushService();
      final pendingBot = await Notifier.instance.consumeInitialBotId();
      if (pendingBot != null && store.bot(pendingBot) != null) {
        _open(pendingBot);
      }
      // Otherwise a phone starts on the list of Bots: a chat opens only on a tap.
      Notifier.instance.setForegroundState(foreground: store.foreground, activeBotId: store.activeId);
      if (mounted) setState(() => _loadError = '');
      _starTimer ??= Timer(const Duration(seconds: 6), () {
        if (mounted && _idle) askForStar(context, store, () => mounted && _idle);
      });
      unawaited(AppUpdater.instance.maybeAutoCheck(widget.api, prefs: widget.prefs));
    } on LoginRequired {
      return;
    } catch (e) {
      if (mounted) setState(() => _loadError = errorText(e));
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _starTimer?.cancel();
    store.removeListener(_changed);
    store.stop();
    store.dispose();
    _chat.dispose();
    Notifier.instance.onOpen = null;
    super.dispose();
  }

  Future<void> _syncPushService() async {
    await Notifier.instance.syncConfig(
      baseUrl: widget.api.server,
      sessionCookie: widget.api.session,
      prefs: widget.prefs,
      botNames: {for (final b in store.bots) '${b['id']}': '${b['name'] ?? 'ZevBot'}'},
    );
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) {
      store.resumed();
      Notifier.instance.setForegroundState(foreground: true, activeBotId: store.activeId);
      _syncPushService();
      unawaited(AppUpdater.instance.maybeAutoCheck(widget.api, prefs: widget.prefs));
    } else if (state == AppLifecycleState.paused || state == AppLifecycleState.hidden) {
      store.paused();
      Notifier.instance.setForegroundState(foreground: false, activeBotId: null);
    }
  }

  void _changed() {
    if (store.loginEnded && !_ending) {
      _ending = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        Navigator.of(context).popUntil((r) => r.isFirst);
        widget.onSignedOut();
      });
    }
  }

  /// Whether the owner is looking at this chat now. Only then may its notification be dropped:
  /// marking it from the background once silenced the phone's own notification.
  bool _seen(Json bot, String key) {
    final seen = store.foreground && store.activeId == bot['id'];
    if (seen) Notifier.instance.markNotified(key);
    return seen;
  }

  /// A reply or a permission request while ZevBot is in the background.
  void _incoming(Json bot, Json m) {
    if (m['role'] == 'task') {
      // A hand-off card notifies once, when the teammate's work is back, not when it starts.
      final status = '${asJson(m['question'])['status'] ?? ''}';
      if (status != 'done' && status != 'failed' && status != 'stopped' || asJson(m['question'])['quiet'] == true) return;
      final key = '${m['id']}:$status';
      if (!_notified.add(key)) return;
      if (_seen(bot, key)) return;
      final t = '${m['text'] ?? ''}'.trim();
      Notifier.instance.show('${bot['id']}', '${bot['name'] ?? 'ZevBot'}', t.isEmpty ? 'Task $status' : t);
      return;
    }
    // Talk between Bots is only a tag in their chats; the Bot the owner asked tells him.
    if (const {'peer', 'peer_reply', 'reply'}.contains(m['role'])) return;
    final id = '${m['id']}';
    if (!_notified.add(id)) return;
    if (_seen(bot, id)) return;
    final question = asJson(m['question']);
    final text = question.isNotEmpty ? '${question['title'] ?? question['text'] ?? 'Needs your answer'}' : '${m['text'] ?? ''}'.trim();
    Notifier.instance.show('${bot['id']}', '${bot['name'] ?? 'ZevBot'}', text.isEmpty ? 'New message' : text);
  }

  void _open(String id) {
    FocusManager.instance.primaryFocus?.unfocus();
    store.open(id);
    Notifier.instance.setForegroundState(foreground: store.foreground, activeBotId: id);
    if (mounted) {
      setState(() {
        _panel = _Panel.none;
        _tab = 0;
      });
    }
    _chat.forward();
  }

  /// Opens ZevBot's chat with [text] in the composer: "New chat" and every page's "Ask ZevBot".
  void _ask([String text = '']) {
    final lead = store.primary?['id'] as String?;
    if (lead == null) return;
    _open(lead);
    WidgetsBinding.instance.addPostFrameCallback((_) => store.prefill.value = text);
  }

  /// Back from a chat to the Bot list; the chat closes once it has slid away.
  void _closeChat() {
    FocusManager.instance.primaryFocus?.unfocus();
    _chat.reverse().whenCompleteOrCancel(() {
      if (mounted && _chat.value == 0) {
        store.close();
        Notifier.instance.setForegroundState(foreground: store.foreground, activeBotId: null);
      }
    });
  }

  Future<String> _usageLabel() async {
    if (store.enforcedActions || !store.harnesses.contains('codex')) return 'Usage';
    try {
      for (final w in asList(await store.call('GET', '/api/harnesses/codex/usage'))) {
        if (w['windowDurationMins'] == 10080) return 'Weekly usage · ${w['usedPercent']}% used';
      }
    } catch (_) {}
    return 'Usage';
  }

  Future<void> _openSettings(String tab) async {
    if (_settingsOpen || !mounted) return;
    _settingsOpen = true;
    void handleReload() {
      if (_restricted) {
        _setupDone = true;
        Navigator.of(context).pop();
        widget.onSetupDone();
        _load();
      } else {
        store.resync();
      }
    }

    final desktopModal = MediaQuery.of(context).size.width >= 760;
    if (desktopModal) {
      await showSettingsModal(
        context,
        store: store,
        tab: _restricted ? 'security' : tab,
        restricted: _restricted,
        onReload: handleReload,
        onLoggedOut: _logout,
      );
    } else {
      await Navigator.of(context).push(
        PageRouteBuilder(
          transitionDuration: const Duration(milliseconds: 150),
          reverseTransitionDuration: const Duration(milliseconds: 150),
          pageBuilder: (context, a, b) => PopScope(
            // Security setup can only be left by finishing it (or logging out).
            canPop: !_restricted,
            child: SettingsScreen(
              store: store,
              tab: _restricted ? 'security' : tab,
              restricted: _restricted,
              onClose: () {
                if (!_restricted) Navigator.of(context).maybePop();
              },
              onReload: handleReload,
              onLoggedOut: _logout,
            ),
          ),
          transitionsBuilder: (context, a, b, child) {
            final s = CurvedAnimation(parent: a, curve: Z.spring, reverseCurve: Z.ease);
            return FadeTransition(
              opacity: CurvedAnimation(parent: a, curve: Z.ease),
              child: SlideTransition(
                position: Tween(begin: const Offset(0, .04), end: Offset.zero).animate(s),
                child: child,
              ),
            );
          },
        ),
      );
    }
    _settingsOpen = false;
  }

  Future<void> _logout() async {
    _ending = true;
    store.stop();
    await Notifier.instance.clearSession(widget.prefs);
    forgetPages();
    await widget.api.logout();
    if (!mounted) return;
    Navigator.of(context).popUntil((r) => r.isFirst);
    widget.onSignedOut();
  }

  void _newBot() => showZDialog(context, (_) => NewBotDialog(store: store, onCreated: _open));
  void _newSection([String? botId]) => showZDialog(context, (_) => SectionDialog(store: store, botId: botId));
  void _apps() => showZDialog(context, (_) => AppsDialog(store: store));
  void _notifications() => showZDialog(context, (_) => NotificationsDialog(store: store));

  void _back() {
    if (_panel == _Panel.screen) {
      setState(() => _panel = _screenFrom);
    } else if (_panel != _Panel.none) {
      setState(() => _panel = _Panel.none);
    } else if (_chat.value > 0) {
      _closeChat();
    } else if (moreTabs.contains(_tab)) {
      setState(() => _tab = 9);
    } else if (_tab != 0) {
      setState(() => _tab = 0);
    }
  }

  void _setTab(int i) {
    FocusManager.instance.primaryFocus?.unfocus();
    setState(() {
      _tab = i;
      if (i != 0) _panel = _Panel.none;
    });
  }

  @override
  Widget build(BuildContext context) {
    Theme.of(context);
    // Store changes rebuild the screens; the list's slide only moves layers (see _phone).
    return ListenableBuilder(
      listenable: store,
      builder: (context, _) {
        if (!store.loaded) return _loading();
        if (_floatingMode) {
          return FloatingAvatarShell(
            store: store,
            onRestoreMain: () {
              DesktopController.instance.restoreMainWindow();
              setState(() => _floatingMode = false);
            },
          );
        }
        final wide = _wideSize(MediaQuery.of(context).size);
        if (store.autoOpen != wide) {
          store.autoOpen = wide;
          if (wide && store.activeId == null) WidgetsBinding.instance.addPostFrameCallback((_) => store.open(null));
          if (!wide) _chat.value = store.activeId == null ? 0 : 1;
        }
        final list = ChatList(
          store: store,
          onOpen: _open,
          onNewBot: _newBot,
          onNewSection: _newSection,
          onSettings: _openSettings,
          onApps: _apps,
          onNotifications: _notifications,
          onLogout: _logout,
          usageLabel: _usageLabel,
          onNewChat: _ask,
          onTab: _setTab,
        );
        final chat = ChatScreen(
          store: store,
          onBack: wide ? null : _closeChat,
          onDetails: () => setState(() => _panel = _panel == _Panel.details ? _Panel.none : _Panel.details),
          onOpenScreen: () => _openScreen(_Panel.none),
        );
        final panel = AnimatedSwitcher(
          duration: const Duration(milliseconds: 150),
          switchInCurve: Z.spring,
          switchOutCurve: Z.ease,
          transitionBuilder: (child, a) => SlideTransition(
            position: Tween(begin: const Offset(1, 0), end: Offset.zero).animate(a),
            child: FadeTransition(opacity: a, child: child),
          ),
          child: switch (_panel) {
            _Panel.none => const SizedBox.shrink(key: ValueKey('none')),
            _Panel.details => DetailsPanel(
              key: ValueKey('details${store.activeId}'),
              store: store,
              onClose: () => setState(() => _panel = _Panel.none),
              onOpenScreen: () => _openScreen(_Panel.details),
            ),
            _Panel.screen => ScreenPanel(key: ValueKey('screen$_previews'), store: store, onClose: () => setState(() => _panel = _screenFrom)),
          },
        );
        final chatLayer = RepaintBoundary(child: chat);
        // Switching pages fades the new one in with a small rise, instead of a hard cut.
        final listLayer = RepaintBoundary(
          child: AnimatedSwitcher(
            duration: const Duration(milliseconds: 140),
            switchInCurve: Z.ease,
            switchOutCurve: Curves.easeIn,
            transitionBuilder: (child, a) => FadeTransition(
              opacity: a,
              child: SlideTransition(
                position: Tween(begin: const Offset(0, .025), end: Offset.zero).animate(a),
                child: child,
              ),
            ),
            layoutBuilder: (current, previous) => Stack(fit: StackFit.expand, children: [...previous, ?current]),
            child: _tab == 0
                ? KeyedSubtree(key: const ValueKey('tab0'), child: list)
                : _tab == 9
                ? MorePage(
                    key: const ValueKey('more'),
                    store: store,
                    onTab: _setTab,
                    onSettings: _openSettings,
                    onApps: _apps,
                    onNotifications: _notifications,
                    onLogout: _logout,
                    usageLabel: _usageLabel,
                  )
                : WorkspaceScreen(key: ValueKey('ws$_tab'), store: store, tab: _tab, onOpenBot: _open, onAsk: _ask, onBack: !wide && (moreTabs.contains(_tab)) ? () => _setTab(9) : null),
          ),
        );
        final panelLayer = RepaintBoundary(child: panel);
        return AnimatedBuilder(
          animation: _chat,
          builder: (context, _) => PopScope(
            canPop: _panel == _Panel.none && _tab == 0 && (wide || _chat.value == 0),
            onPopInvokedWithResult: (didPop, _) {
              if (!didPop) _back();
            },
            child: Scaffold(backgroundColor: Z.bgMain, resizeToAvoidBottomInset: false, body: wide ? _wide(listLayer, chatLayer, panelLayer) : _phone(context, listLayer, chatLayer, panelLayer)),
          ),
        );
      },
    );
  }

  Widget _wide(Widget list, Widget chat, Widget panel) => Row(
    children: [
      AnimatedSize(
        duration: const Duration(milliseconds: 170),
        curve: Z.ease,
        alignment: Alignment.centerLeft,
        child: _sidebarCollapsed
            ? const SizedBox(width: 0)
            : DesktopSidebar(
                store: store,
                tab: _tab,
                onTab: _setTab,
                onOpenBot: _open,
                onNewBot: _newBot,
                onApps: _apps,
                onSettings: _openSettings,
                onNotifications: _notifications,
                onLogout: _logout,
                usageLabel: _usageLabel,
                onCollapse: () => setState(() => _sidebarCollapsed = true),
              ),
      ),
      Expanded(
        child: Stack(
          children: [
            Positioned.fill(
              child: _tab != 0 ? list : chat,
            ),
            if (_sidebarCollapsed)
              Positioned(
                top: 16,
                left: 14,
                child: Tooltip(
                  message: 'Show sidebar',
                  waitDuration: const Duration(milliseconds: 350),
                  child: GlassIconButton(
                    icon: ZIcons.sidebar,
                    label: 'Show sidebar',
                    size: 38,
                    iconSize: 18,
                    onTap: () => setState(() => _sidebarCollapsed = false),
                  ),
                ),
              ),
          ],
        ),
      ),
      if (_tab == 0)
        AnimatedSize(
          duration: const Duration(milliseconds: 150),
          curve: Z.ease,
          child: _panel == _Panel.none ? const SizedBox(width: 0) : SizedBox(width: 400, child: panel),
        ),
    ],
  );

  Widget _phone(BuildContext context, Widget list, Widget chat, Widget panel) {
    final width = MediaQuery.of(context).size.width;
    final v = _chat.value;
    final t = _chat.status == AnimationStatus.reverse ? v : Z.ease.transform(v);
    final open = v > 0 && store.activeId != null;
    return Stack(
      children: [
        // The Bot list is home. A chat is pushed over it from the right; the list eases back
        // a little behind it. Swiping on the list only scrolls it.
        IgnorePointer(
          ignoring: v > 0,
          child: Transform.translate(
            offset: Offset(-width * .22 * t, 0),
            // The navigation floats over the page (nothing painted behind it); the page gets
            // its height as bottom padding so the last row can scroll clear of it.
            child: MediaQuery.viewInsetsOf(context).bottom > 0
                ? list
                : Builder(
                    builder: (context) {
                      final mq = MediaQuery.of(context);
                      final nav = 64 + 12 + mq.padding.bottom;
                      return Stack(
                        children: [
                          Positioned.fill(
                            child: MediaQuery(data: mq.copyWith(padding: mq.padding.copyWith(bottom: nav)), child: list),
                          ),
                          Positioned(left: 0, right: 0, bottom: 0, child: WorkspaceTabs(tab: _tab, onTab: _setTab, unread: store.bots.any((b) => b['unread'] == true))),
                        ],
                      );
                    },
                  ),
          ),
        ),
        if (open)
          Positioned.fill(
            child: IgnorePointer(child: ColoredBox(color: Color.fromRGBO(0, 0, 0, .35 * t))),
          ),
        // Kept alive while hidden, so going back and forth is only a slide, never a rebuild.
        Positioned.fill(
          child: Offstage(
          offstage: !open,
          child: TickerMode(
            enabled: open,
            child: Transform.translate(
              offset: Offset(width * (1 - t), 0),
              child: DecoratedBox(
                decoration: const BoxDecoration(boxShadow: [BoxShadow(color: Color(0x66000000), blurRadius: 24)]),
                child: Stack(
                  children: [
                    Positioned.fill(child: chat),
                    // A drag from the chat's left edge takes it back to the list (like iOS);
                    // taps still reach the buttons under the strip.
                    Positioned(
                      left: 0,
                      top: 0,
                      bottom: 0,
                      width: 22,
                      child: GestureDetector(
                        behavior: HitTestBehavior.translucent,
                        onHorizontalDragUpdate: (d) => _chat.value = (_chat.value - d.primaryDelta! / width).clamp(0, 1),
                        onHorizontalDragEnd: (d) => (d.primaryVelocity ?? 0) > 300 || _chat.value < .6 ? _closeChat() : _chat.forward(),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
          ),
        ),
        if (_panel != _Panel.none)
          Positioned.fill(
            child: GestureDetector(
              onTap: () => setState(() => _panel = _Panel.none),
              child: const ColoredBox(color: Color(0x73000000)),
            ),
          ),
        Positioned.fill(child: panel),
      ],
    );
  }

  Widget _loading() => Scaffold(
    backgroundColor: Z.bgMain,
    body: Center(
      child: _loadError.isEmpty
          ? SizedBox(width: 26, height: 26, child: CircularProgressIndicator(strokeWidth: 2.4, color: Z.textDim))
          : Padding(
              padding: const EdgeInsets.all(24),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(
                    _loadError,
                    textAlign: TextAlign.center,
                    style: Z.t(16, color: Z.textDim, height: 1.5),
                  ),
                  const SizedBox(height: 16),
                  GestureDetector(
                    onTap: () {
                      setState(() => _loadError = '');
                      _load();
                    },
                    child: Text('Try again', style: Z.t(16, color: Z.blueDot)),
                  ),
                ],
              ),
            ),
    ),
  );
}
