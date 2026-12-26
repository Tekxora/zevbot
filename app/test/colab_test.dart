// Apps → Google Colab GPU: connect, the plan and use, the switch and the choice of GPU.
// Screenshots: flutter test --run-skipped -t screens test/colab_test.dart
@Tags(['screens'])
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zev/store.dart';
import 'package:zev/theme.dart';
import 'package:zev/ui/common.dart';
import 'package:zev/ui/dialogs.dart';

import 'screens_test.dart' show FakeBackend, capture, frame, loadFonts;

class _Colab extends FakeBackend {
  _Colab(this.colab) : super(const {}, const {}, const {});
  final Json colab;
  final calls = <String>[];
  @override
  Future<dynamic> call(String method, String path, [Object? body]) async {
    calls.add('$method $path ${body ?? ''}'.trim());
    if (path == '/api/connections/colab' && method == 'GET') return Map<String, dynamic>.of(colab);
    if (path == '/api/connections/colab' && method == 'PUT') colab.addAll(asJson(body));
    return <String, dynamic>{'ok': true};
  }
}

const gpus = [
  {'id': 'L4', 'unitsPerHour': 1.71},
  {'id': 'T4', 'unitsPerHour': 1.19},
];

void main() {
  setUpAll(loadFonts);

  for (final on in [false, true]) {
    testWidgets('Google Colab ${on ? 'connected' : 'not connected'}', (tester) async {
      Z.mode.value = on ? 'dark' : 'light';
      tester.view.physicalSize = const Size(804, 1400);
      tester.view.devicePixelRatio = 2;
      addTearDown(tester.view.reset);
      final backend = _Colab({
        'configured': true, 'connected': on, 'enabled': true, 'gpu': 'L4', 'gpus': gpus, 'plan': on ? 'Pro' : null,
        'error': null, 'machineOn': on, 'usedUnits': 3.4, 'monthlyUnits': 180.0,
      });
      final s = Store(backend);
      await tester.pumpWidget(frame(Scaffold(body: Padding(padding: const EdgeInsets.all(20), child: SingleChildScrollView(child: ColabDetail(store: s, onBack: () {}, onChanged: () {}))))));
      await tester.pumpAndSettle();
      expect(find.text('Connect Google Colab'), on ? findsNothing : findsOneWidget);
      expect(find.text('Disconnect'), on ? findsOneWidget : findsNothing);
      await capture(tester, 'app-colab-${on ? 'on' : 'off'}');
      if (on) {
        await tester.tap(find.byType(ZSwitch));
        await tester.pumpAndSettle();
        await tester.tap(find.textContaining('T4'));
        await tester.pumpAndSettle();
        expect(backend.calls, containsAll(['PUT /api/connections/colab {enabled: false}', 'PUT /api/connections/colab {gpu: T4}']));
      }
    });
  }
}
