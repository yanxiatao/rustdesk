import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/personal_device_fields.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('Device fields close cleanly while the keyboard is dismissing',
      (tester) async {
    List<String>? submitted;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async {
              submitted = await showPersonalDeviceFields(
                  context, '配对到个人服务器', [('设备名称', '旧名称')]);
            },
            child: const Text('配对'),
          ),
        ),
      ),
    ));

    addTearDown(tester.view.resetViewInsets);
    await tester.tap(find.text('配对'));
    await tester.pumpAndSettle();
    tester.view.viewInsets = const FakeViewPadding(bottom: 240);
    await tester.enterText(find.byType(EditableText), ' 手机 ');
    await tester.pumpAndSettle();

    await tester.tap(find.text('确定'));
    await tester.pump();
    tester.view.resetViewInsets();
    await tester.pumpAndSettle();

    expect(tester.takeException(), isNull);
    expect(submitted, ['手机']);
    expect(find.text('配对到个人服务器'), findsNothing);
  });
}
