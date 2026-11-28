import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/desktop/widgets/personal_service_autostart.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_test/flutter_test.dart';

class _ServiceBinding extends Fake implements RustdeskImpl {
  final requests = <String>[];
  bool enabled = true;
  bool denyChange = false;

  @override
  Future<String> mainGetCommon({required String key, dynamic hint}) async {
    requests.add(key);
    if (key == 'personal-service-autostart') {
      return jsonEncode({'enabled': enabled});
    }
    if (denyChange) return jsonEncode({'error': 'Access denied'});
    enabled = key == 'personal-service-autostart:enable';
    return jsonEncode({'enabled': enabled});
  }
}

void main() {
  testWidgets('Opening service settings only reads and either choice can save',
      (tester) async {
    final binding = _ServiceBinding();
    platformFFI.setBindingForTesting(binding);
    await tester.pumpWidget(const MaterialApp(
      home: Scaffold(body: PersonalServiceAutostart()),
    ));
    await tester.pumpAndSettle();

    final tile = find.byType(SwitchListTile);
    expect(binding.requests, ['personal-service-autostart']);
    expect(tester.widget<SwitchListTile>(tile).value, isTrue);

    await tester.tap(tile);
    await tester.pumpAndSettle();
    expect(binding.requests.last, 'personal-service-autostart:disable');
    expect(tester.widget<SwitchListTile>(tile).value, isFalse);

    await tester.tap(tile);
    await tester.pumpAndSettle();
    expect(binding.requests.last, 'personal-service-autostart:enable');
    expect(tester.widget<SwitchListTile>(tile).value, isTrue);
    expect(tester.widget<SwitchListTile>(tile).subtitle, isNull);
  });

  testWidgets('A rejected change keeps the real service start mode',
      (tester) async {
    final binding = _ServiceBinding()..denyChange = true;
    platformFFI.setBindingForTesting(binding);
    await tester.pumpWidget(const MaterialApp(
      home: Scaffold(body: PersonalServiceAutostart()),
    ));
    await tester.pumpAndSettle();

    final tile = find.byType(SwitchListTile);
    await tester.tap(tile);
    await tester.pumpAndSettle();
    expect(binding.requests.last, 'personal-service-autostart:disable');
    expect(tester.widget<SwitchListTile>(tile).value, isTrue);
    expect(find.text('无法保存。请确认已允许 Windows 管理员权限。'), findsOneWidget);
  });
}
