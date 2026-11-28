import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/personal_device_fields.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('Device form validates and saves its additional permission field',
      (tester) async {
    bool? saved;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () => showPersonalDeviceFields(
              context,
              '编辑设备',
              [('名称', '工作电脑')],
              additionalField: FormField<bool>(
                initialValue: false,
                validator: (value) => value == true ? null : '请保留设备权限',
                onSaved: (value) => saved = value,
                builder: (field) => CheckboxListTile(
                  title: Text(field.errorText ?? '被控'),
                  value: field.value,
                  onChanged: field.didChange,
                ),
              ),
            ),
            child: const Text('编辑'),
          ),
        ),
      ),
    ));
    await tester.tap(find.text('编辑'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('确定'));
    await tester.pumpAndSettle();
    expect(find.text('请保留设备权限'), findsOneWidget);
    expect(saved, isNull);

    await tester.tap(find.byType(CheckboxListTile));
    await tester.tap(find.text('确定'));
    await tester.pumpAndSettle();
    expect(saved, isTrue);
    expect(find.text('编辑设备'), findsNothing);
  });

  testWidgets('Personal video settings accept 480 FPS, auto bitrate, and data saving',
      (tester) async {
    ({int? quality, int? changedFps, String bitrate, String dataSaver})? submitted;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async {
              submitted = await showPersonalVideoSettings(
                context,
                title: '自定义画质',
                quality: '50',
                fps: '60',
                bitrate: '8',
              );
            },
            child: const Text('设置'),
          ),
        ),
      ),
    ));

    await tester.tap(find.text('设置'));
    await tester.pumpAndSettle();
    final fpsField = find.widgetWithText(TextFormField, '帧率上限（FPS）');
    final bitrateField =
        find.widgetWithText(TextFormField, '码率上限（Mb/s，留空为自动）');
    await tester.enterText(fpsField, '481');
    await tester.tap(find.text('确定'));
    await tester.pumpAndSettle();
    expect(find.text('请输入 5 到 480 之间的整数'), findsOneWidget);
    expect(submitted, isNull);

    await tester.tap(find.widgetWithText(ActionChip, '480'));
    await tester.enterText(bitrateField, '');
    await tester.tap(find.byType(SwitchListTile));
    await tester.tap(find.text('确定'));
    await tester.pumpAndSettle();
    expect(submitted, (quality: 50, changedFps: 480, bitrate: '', dataSaver: 'Y'));
  });

  testWidgets('仅修改码率时保留继承的帧率和高于对端上限的已存帧率', (tester) async {
    await tester.pumpWidget(const MaterialApp(home: Scaffold()));
    for (final (fps, displayed) in [('', '30'), ('480', '144')]) {
      final settings = showPersonalVideoSettings(
        tester.element(find.byType(Scaffold)),
        title: '自定义画质',
        fps: fps,
        bitrate: '',
        maxFps: personalLegacyVideoFps,
        supportsDataSaver: false,
      );
      await tester.pumpAndSettle();
      final field = find.widgetWithText(TextFormField, '帧率上限（FPS）');
      expect(tester.widget<TextFormField>(field).controller!.text, displayed);
      await tester.enterText(find.widgetWithText(TextFormField, '码率上限（Mb/s，留空为自动）'), '12');
      await tester.tap(find.text('确定'));
      await tester.pumpAndSettle();
      expect(await settings, (quality: null, changedFps: null, bitrate: '12', dataSaver: ''));
    }
  });

  testWidgets('Mobile data saving preserves manual choices and can return to automatic',
      (tester) async {
    var saved = 'Y';
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async {
              final result = await showPersonalVideoSettings(
                context,
                title: '画质设置',
                fps: '60',
                bitrate: '8',
                dataSaver: saved,
                automaticDataSaver: true,
              );
              if (result != null) {
                expect(result.bitrate, '8');
                expect(result.changedFps, isNull);
                saved = result.dataSaver;
              }
            },
            child: const Text('设置'),
          ),
        ),
      ),
    ));
    for (final (current, next, expected) in [
      ('始终开启', '始终关闭', 'N'),
      ('始终关闭', '自动（按网络）', ''),
      ('自动（按网络）', '始终开启', 'Y'),
    ]) {
      await tester.tap(find.text('设置'));
      await tester.pumpAndSettle();
      final field = find.byType(PersonalDataSaverField);
      await tester.ensureVisible(field);
      expect(find.descendant(of: field, matching: find.text(current)), findsOneWidget);
      await tester.tap(find.byType(DropdownButton<String>));
      await tester.pumpAndSettle();
      await tester.tap(find.text(next).last);
      await tester.pumpAndSettle();
      await tester.tap(find.text('确定'));
      await tester.pumpAndSettle();
      expect(saved, expected);
    }
  });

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
