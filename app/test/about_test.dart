// Settings → About ZevBot, the question about a star, and Meta accounts for a brand.
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/store.dart';
import 'package:zev/ui/about.dart';
import 'package:zev/ui/dialogs.dart';

import 'screens_test.dart' show FakeBackend, frame;

class _Server extends FakeBackend {
  _Server(this.about) : super(const {}, const {}, const {});
  Json about;
  final calls = <String>[];
  @override
  Future<dynamic> call(String method, String path, [Object? body]) async {
    calls.add('$method $path ${body ?? ''}'.trim());
    return path == '/api/about/star' || path == '/api/about/update' ? <String, dynamic>{'ok': true} : Map<String, dynamic>.of(about);
  }
}

Json about({Object? update, bool star = false, String? byHand}) => {
  'version': '0.1.0', 'repository': 'https://github.com/acme/zevbot', 'update': update, 'byHand': byHand,
  'progress': {'state': '', 'text': ''}, 'askForStar': star, 'products': true,
};

void main() {
  testWidgets('About shows the version and looks for an update', (tester) async {
    final server = _Server(about());
    await tester.pumpWidget(frame(Scaffold(body: SingleChildScrollView(child: AboutPanel(store: Store(server))))));
    await tester.pumpAndSettle();
    expect(find.text('ZevBot 0.1.0'), findsOneWidget);
    expect(find.text('Update now'), findsNothing);
    await tester.tap(find.text('Check for updates'));
    await tester.pumpAndSettle();
    expect(server.calls, contains('POST /api/about/check {}'));
    expect(find.text('You have the newest version.'), findsOneWidget);
  });

  testWidgets('An update installs with one tap, and only where the server can', (tester) async {
    const update = {'version': '0.2.0', 'notes': 'Better things', 'url': 'x'};
    final server = _Server(about(update: update));
    await tester.pumpWidget(frame(Scaffold(body: SingleChildScrollView(child: AboutPanel(store: Store(server))))));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Update now'));
    await tester.pump();
    await tester.pump();
    expect(server.calls, contains('POST /api/about/update {version: 0.2.0}'));
    expect(find.text('Updating…'), findsOneWidget);
    server.about = about()..['version'] = '0.2.0';
    await tester.pump(const Duration(seconds: 3));
    await tester.pumpAndSettle();
    expect(find.text('ZevBot 0.2.0 is installed.'), findsOneWidget);

    await tester.pumpWidget(frame(Scaffold(body: SingleChildScrollView(child: AboutPanel(key: UniqueKey(), store: Store(_Server(about(update: update, byHand: 'No Git.'))))))));
    await tester.pumpAndSettle();
    expect(find.text('Update now'), findsNothing);
    expect(find.textContaining('No Git.'), findsOneWidget);
  });

  testWidgets('The star question is counted before it shows, and never comes unasked', (tester) async {
    late BuildContext context;
    await tester.pumpWidget(frame(Scaffold(body: Builder(builder: (c) { context = c; return const SizedBox(); }))));
    for (final (due, free) in [(false, true), (true, false)]) {
      final server = _Server(about(star: due));
      await askForStar(context, Store(server), () => free);
      expect(server.calls, ['GET /api/about']);
    }
    final server = _Server(about(star: true));
    final asked = askForStar(context, Store(server), () => true);
    await tester.pumpAndSettle();
    expect(server.calls.last, 'POST /api/about/star {answer: shown}');
    await tester.tap(find.text('No thanks'));
    await tester.pumpAndSettle();
    await asked;
    expect(server.calls.last, 'POST /api/about/star {answer: never}');
  });

  testWidgets('A Facebook Page or Instagram account goes to a brand', (tester) async {
    tester.view.physicalSize = const Size(804, 1700);
    tester.view.devicePixelRatio = 2;
    addTearDown(tester.view.reset);
    final server = _Meta();
    await tester.pumpWidget(frame(Scaffold(body: AppsDialog(store: Store(server)))));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Facebook & Instagram').first);
    await tester.pumpAndSettle();
    expect(find.text('@acme'), findsOneWidget);
    await tester.tap(find.text('Add to brand'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Acme').last);
    await tester.pumpAndSettle();
    expect(server.calls, contains('POST /api/connections/meta/link {account: instagram:1, brandId: b1}'));
    expect(find.textContaining('Added to the brand'), findsOneWidget);
  });
}

class _Meta extends FakeBackend {
  _Meta() : super(const {}, const {}, const {});
  final calls = <String>[];
  @override
  Future<dynamic> call(String method, String path, [Object? body]) async {
    calls.add('$method $path ${body ?? ''}'.trim());
    return switch (path) {
      '/api/connections/meta' => {
        'configured': true, 'connected': true, 'name': 'Alex',
        'accounts': [{'key': 'instagram:1', 'kind': 'instagram', 'name': 'acme', 'linked': []}],
      },
      '/api/planner' => {'brands': [{'id': 'b1', 'name': 'Acme'}]},
      '/api/connections' => {'meta': true},
      '/api/connections/catalog' => [],
      _ => <String, dynamic>{'ok': true},
    };
  }
}
