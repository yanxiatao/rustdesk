import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/desktop/widgets/personal_virtual_display_driver.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_test/flutter_test.dart';

const _driverKey = 'personal-virtual-display-driver';

class _DriverBinding extends Fake implements RustdeskImpl {
  final requests = <String>[];
  Map<String, String> status = {'status': 'not-installed'};
  late Future<String> installResult;

  @override
  Future<String> mainGetCommon({required String key, dynamic hint}) async {
    requests.add(key);
    switch (key) {
      case _driverKey:
        return jsonEncode(status);
      case '$_driverKey:install':
        return installResult;
      default:
        throw UnsupportedError(key);
    }
  }
}

void main() {
  late _DriverBinding binding;
  setUp(() {
    binding = _DriverBinding();
    platformFFI.setBindingForTesting(binding);
  });

  Future<void> showSettings(WidgetTester tester) async {
    await tester.pumpWidget(const MaterialApp(
      home: Scaffold(body: PersonalVirtualDisplayDriver()),
    ));
    await tester.pumpAndSettle();
  }

  testWidgets('打开设置只查询，点击安装后显示 Windows 返回的状态', (tester) async {
    final install = Completer<String>();
    binding.installResult = install.future;
    await showSettings(tester);
    expect(binding.requests, [_driverKey]);
    expect(find.text('未安装'), findsOneWidget);

    final button = find.widgetWithText(ElevatedButton, '安装高刷驱动');
    await tester.tap(button);
    await tester.pump();
    expect(tester.widget<ElevatedButton>(button).onPressed, isNull);
    expect(
        find.text('正在安装 Virtual Display Driver，请确认 Windows 管理员及发布者提示'),
        findsOneWidget);

    install.complete(jsonEncode({'status': 'installed'}));
    await tester.pumpAndSettle();
    expect(binding.requests, [_driverKey, '$_driverKey:install']);
    expect(find.text('已安装'), findsOneWidget);
    expect(button, findsNothing);
  });

  testWidgets('补装失败会显示原因，需重新启动时显示重启提示', (tester) async {
    binding.installResult = Future.value(jsonEncode({
      'status': 'not-installed',
      'error': '已取消 Windows 管理员授权。',
    }));
    await showSettings(tester);
    await tester.tap(find.text('安装高刷驱动'));
    await tester.pumpAndSettle();
    expect(find.text('已取消 Windows 管理员授权。'), findsOneWidget);
    expect(find.text('未安装'), findsOneWidget);

    binding.installResult = Future.value(jsonEncode({
      'status': 'restart-required',
    }));
    await tester.tap(find.text('安装高刷驱动'));
    await tester.pumpAndSettle();
    expect(find.text('请重启 Windows 以完成驱动安装。'), findsOneWidget);
    expect(find.text('安装高刷驱动'), findsNothing);
    expect(find.text('已取消 Windows 管理员授权。'), findsNothing);
  });

  testWidgets('查询失败时可以重新检查驱动状态', (tester) async {
    binding.status = {'error': '无法读取 Windows 驱动状态。'};
    await showSettings(tester);
    expect(find.text('驱动状态未知'), findsOneWidget);
    expect(find.text('无法读取 Windows 驱动状态。'), findsOneWidget);
    expect(find.text('安装高刷驱动'), findsNothing);

    binding.status = {
      'status': 'unavailable',
      'error': '安装目录缺少虚拟显示驱动文件。',
    };
    await tester.tap(find.text('重新检查'));
    await tester.pumpAndSettle();
    expect(binding.requests, [_driverKey, _driverKey]);
    expect(find.text('当前无法安装虚拟显示驱动。'), findsOneWidget);
    expect(find.text('安装目录缺少虚拟显示驱动文件。'), findsOneWidget);
    expect(find.text('安装高刷驱动'), findsNothing);
  });
}
