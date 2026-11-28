import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/personal_server_settings.dart';
import 'package:flutter_hbb/common/widgets/personal_shortcuts.dart';
import 'package:flutter_hbb/common/widgets/personal_wake_settings.dart';
import 'package:flutter_hbb/common/widgets/personal_wake_wait.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/mobile/widgets/personal_monitor_overview.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_hbb/models/server_model.dart';
import 'package:flutter_test/flutter_test.dart';

class _BootBinding extends Fake implements RustdeskImpl {
  @override
  String translate(
          {required String name, required String locale, dynamic hint}) =>
      name;
}

class _BootSession extends Fake implements FFI {}

class _PairingBinding extends _BootBinding {
  final operations = <String>[];
  String status =
      '{"paired":true,"host":"old.example","control_port":21116,"relay_port":21117}';
  Map<String, dynamic>? enrollment;

  @override
  Future<String> mainGetCommon({required String key, dynamic hint}) async {
    final request = jsonDecode(key.substring('personal-request:'.length));
    final op = request['op'] as String;
    operations.add(op);
    if (op == 'enroll') enrollment = request['input'];
    return switch (op) {
      'status' => status,
      'enroll' => '{"paired":true}',
      'request' => '{"error":"offline"}',
      'forget' => '{"paired":true,"unconfirmed":"offline"}',
      'forget_local' => '{"paired":false}',
      _ => throw StateError(op),
    };
  }
}

Future<void> _openPairingSettings(
    WidgetTester tester, _PairingBinding binding) async {
  isTest = true;
  addTearDown(() => isTest = false);
  platformFFI.setBindingForTesting(binding);
  await tester.pumpWidget(MaterialApp(
    home: Builder(
      builder: (context) => TextButton(
        onPressed: () => showPersonalServerSettings(context, ServerConfig()),
        child: const Text('设置'),
      ),
    ),
  ));
  await tester.tap(find.text('设置'));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('离线取消配对仅在用户再次确认后清除本机凭据', (tester) async {
    final binding = _PairingBinding();
    await _openPairingSettings(tester, binding);
    for (final confirm in [false, true]) {
      await tester.tap(find.widgetWithText(TextButton, '取消配对'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('OK'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 300));
      expect(binding.operations, isNot(contains('forget_local')));
      await tester.tap(find.text(confirm ? '仅清除本机配对' : 'Cancel'));
      await tester.pumpAndSettle();
    }
    expect(binding.operations,
        ['status', 'request', 'forget', 'forget', 'forget_local']);
  });

  testWidgets('配对使用表单中的控制和中继端口', (tester) async {
    final binding = _PairingBinding()
      ..status = '{"paired":false,"control_port":21116,"relay_port":21117}';
    await _openPairingSettings(tester, binding);
    final control = find.widgetWithText(TextField, '控制端口');
    final relay = find.widgetWithText(TextField, '中继端口');
    expect(tester.widget<TextField>(control).controller!.text, '21116');
    expect(tester.widget<TextField>(relay).controller!.text, '21117');
    await tester.enterText(control, '443');
    await tester.enterText(relay, '65536');
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(find.text('中继端口须为 1 到 65535 的整数'), findsOneWidget);
    expect(binding.enrollment, isNull);
    await tester.enterText(relay, '32117');
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(binding.enrollment?['control_port'], 443);
    expect(binding.enrollment?['relay_port'], 32117);
  });

  testWidgets('凭据无法解密时仅在确认后清除本机配对', (tester) async {
    final binding = _PairingBinding()
      ..status = '{"error":"无法解密凭据","unreadable_profile":true}';
    await _openPairingSettings(tester, binding);
    expect(find.text('无法解密凭据'), findsOneWidget);
    for (final confirm in [false, true]) {
      await tester.tap(find.text('仅清除本机配对'));
      await tester.pumpAndSettle();
      expect(binding.operations, ['status']);
      await tester.tap(find.text(confirm ? '仅清除本机配对' : 'Cancel').last);
      await tester.pumpAndSettle();
    }
    expect(binding.operations, ['status', 'forget_local']);
  });

  testWidgets('配对命令暂不可用时仍保留本机凭据', (tester) async {
    final binding = _PairingBinding()..status = '{"error":"命令队列忙"}';
    await _openPairingSettings(tester, binding);
    expect(find.text('命令队列忙'), findsOneWidget);
    expect(find.text('仅清除本机配对'), findsNothing);
  });

  test('Declining screen capture leaves the boot-started host running',
      () async {
    isTest = true;
    addTearDown(() => isTest = false);
    platformFFI.setBindingForTesting(_BootBinding());
    final session = _BootSession();
    final model = ServerModel(WeakReference(session));
    addTearDown(model.dispose);

    expect(model.isStart, isFalse);
    model.changeStatue('boot_host', true);
    expect(model.isStart, isTrue);
    expect(model.bootHostWaitingForCapture, isTrue);

    await model.cancelScreenCapture();
    expect(model.isStart, isTrue);
    expect(model.mediaOk, isFalse);

    model.changeStatue('boot_host', false);
    expect(model.isStart, isFalse);
  });

  testWidgets('Wake settings show the saved MAC and let the user pick a sender',
      (tester) async {
    const savedMac = [2, 10, 11, 12, 13, 14];
    PersonalWakeSettings? result;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async => result = await showPersonalWakeSettings(
              context,
              current: (mac: savedMac, via: 'helper'),
              routerAvailable: true,
              senders: const [(id: 'helper', name: '办公室电脑', online: false)],
            ),
            child: const Text('设置唤醒'),
          ),
        ),
      ),
    ));
    await tester.tap(find.text('设置唤醒'));
    await tester.pumpAndSettle();
    expect(find.text('02:0A:0B:0C:0D:0E'), findsOneWidget);
    expect(find.text('办公室电脑 · 离线'), findsOneWidget);

    await tester.tap(find.byType(DropdownButtonFormField<String>));
    await tester.pumpAndSettle();
    await tester.tap(find.text('路由器').last);
    await tester.pumpAndSettle();
    await tester.tap(find.text('确定'));
    await tester.pumpAndSettle();
    expect(result?.mac, savedMac);
    expect(result?.via, isNull);
  });

  testWidgets('An unavailable wake sender requires a choice or explicit clear',
      (tester) async {
    tester.view.physicalSize = const Size(360, 640);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    PersonalWakeSettings? result;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async => result = await showPersonalWakeSettings(
              context,
              current: (mac: const [2, 10, 11, 12, 13, 14], via: 'old-helper'),
              routerAvailable: false,
              senders: const [],
            ),
            child: const Text('设置唤醒'),
          ),
        ),
      ),
    ));
    await tester.tap(find.text('设置唤醒'));
    await tester.pumpAndSettle();
    expect(find.text('old-helper · 不可用'), findsOneWidget);
    await tester.tap(find.text('确定'));
    await tester.pumpAndSettle();
    expect(find.text('请选择可用的发送设备'), findsOneWidget);
    expect(result, isNull);

    await tester.tap(find.text('清除唤醒设置'));
    await tester.pumpAndSettle();
    expect(result, (mac: null, via: null));
  });

  testWidgets('Wake waits for the device to come online', (tester) async {
    var online = false;
    bool? result;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async {
              result = await showDialog<bool>(
                context: context,
                builder: (context) => PersonalWakeWait(
                  name: '工作电脑',
                  isOnline: () async => online,
                ),
              );
            },
            child: const Text('唤醒'),
          ),
        ),
      ),
    ));
    await tester.tap(find.text('唤醒'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
    expect(find.text('等待 工作电脑 上线'), findsOneWidget);
    expect(result, isNull);

    online = true;
    await tester.pump(const Duration(seconds: 8));
    await tester.pumpAndSettle();
    expect(result, isTrue);
    expect(find.text('等待 工作电脑 上线'), findsNothing);
  });

  testWidgets('Cancel stops a pending wake from connecting', (tester) async {
    final reply = Completer<bool>();
    bool? result;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async {
              result = await showDialog<bool>(
                context: context,
                builder: (context) => PersonalWakeWait(
                  name: '工作电脑',
                  isOnline: () => reply.future,
                ),
              );
            },
            child: const Text('唤醒'),
          ),
        ),
      ),
    ));
    await tester.tap(find.text('唤醒'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(find.text('取消等待'));
    reply.complete(true);
    await tester.pumpAndSettle();
    expect(result, isFalse);
    expect(find.text('唤醒'), findsOneWidget);
  });

  testWidgets('Screen overview follows the remote left and upper positions',
      (tester) async {
    tester.view.physicalSize = const Size(360, 640);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    int? selected;
    await tester.pumpWidget(MaterialApp(
      home: AlertDialog(
        scrollable: true,
        content: PersonalMonitorOverview(
          displays: const [
            Rect.fromLTWH(0, 0, 1920, 1080),
            Rect.fromLTWH(-1080, 0, 1080, 1920),
            Rect.fromLTWH(0, -1080, 1920, 1080),
          ],
          currentDisplay: 0,
          onSelected: (index) => selected = index,
        ),
      ),
    ));

    final main = find.byKey(const ValueKey('screen-map-0'));
    final left = find.byKey(const ValueKey('screen-map-1'));
    final above = find.byKey(const ValueKey('screen-map-2'));
    expect(tester.getTopLeft(left).dx, lessThan(tester.getTopLeft(main).dx));
    expect(tester.getTopLeft(above).dy, lessThan(tester.getTopLeft(main).dy));
    expect(
        tester.getSize(left).height, greaterThan(tester.getSize(left).width));
    await tester.tap(left);
    expect(selected, 1);
    expect(tester.takeException(), isNull);
  });

  testWidgets('Screen buttons select displays that share the same position',
      (tester) async {
    int? selected;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: PersonalMonitorOverview(
          displays: List.filled(6, const Rect.fromLTWH(0, 0, 1920, 1080)),
          currentDisplay: 0,
          onSelected: (index) => selected = index,
        ),
      ),
    ));

    final first = find.widgetWithText(ChoiceChip, '屏幕 1 · 1920×1080');
    expect(tester.widget<ChoiceChip>(first).selected, isTrue);
    await tester.tap(find.text('屏幕 6 · 1920×1080'));
    expect(selected, 5);
  });

  testWidgets('Office shortcuts can be sent repeatedly and the bar folds away',
      (tester) async {
    final sent = <String>[];
    var editCount = 0;
    var visible = true;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        bottomNavigationBar: StatefulBuilder(
          builder: (context, setState) => visible
              ? PersonalOfficeShortcutBar(
                  shortcuts: const ['Ctrl+C', 'Ctrl+V', 'Win+D'],
                  onPressed: sent.add,
                  onEdit: () => editCount++,
                  onClose: () => setState(() => visible = false),
                )
              : const SizedBox.shrink(),
        ),
      ),
    ));

    await tester.tap(find.text('Ctrl+C'));
    await tester.tap(find.text('Ctrl+V'));
    await tester.tap(find.text('Ctrl+C'));
    expect(sent, ['Ctrl+C', 'Ctrl+V', 'Ctrl+C']);
    await tester.tap(find.byTooltip('编辑办公快捷键'));
    expect(editCount, 1);
    await tester.tap(find.byTooltip('收起办公快捷键'));
    await tester.pump();
    expect(find.text('Ctrl+C'), findsNothing);
  });
}
