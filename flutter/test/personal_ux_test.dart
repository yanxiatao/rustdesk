import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common/widgets/personal_devices.dart';
import 'package:flutter_hbb/common/widgets/personal_wake_wait.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/mobile/pages/scan_page.dart';
import 'package:flutter_hbb/models/personal_connection_progress.dart';
import 'package:flutter_hbb/models/personal_model.dart';
import 'package:flutter_hbb/models/personal_touch.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_test/flutter_test.dart';

class _DeviceBinding extends Fake implements RustdeskImpl {
  _DeviceBinding({required this.online});

  final bool online;
  String? devicesError;
  final wakeRequests = <String>[];
  final wakeReply = Completer<String>();

  @override
  Future<String> mainGetCommon({required String key, dynamic hint}) async {
    final command = jsonDecode(key.substring('personal-request:'.length));
    if (command['op'] == 'status') return '{"paired":true}';
    final request = command['request'];
    if (request['op'] == 'wake') {
      wakeRequests.add(request['id'] as String);
      return wakeReply.future;
    }
    expect(request['op'], 'devices');
    if (devicesError case final message?) {
      return jsonEncode({'error': message});
    }
    return jsonEncode({
      'id': 'local',
      'roles': {'control': true},
      'reply': {
        'devices': [
          for (final id in ['a', 'b'])
            {
              'id': id,
              'alias': '设备 $id',
              'tags': [],
              'note': '',
              'platform': 'Windows',
              'roles': {'host': true},
              'online': online,
              'wake_configured': true,
            },
        ],
      },
    });
  }

  @override
  Future<List<String>> mainGetFav({dynamic hint}) async => ['a'];

  @override
  int peerGetSessionsCount(
          {required String id, required int connType, dynamic hint}) =>
      id == 'a' && connType == 0 ? 1 : 0;
}

void main() {
  testWidgets('退出扫码页后迟到的结果保留配对弹窗', (tester) async {
    final messenger = tester.binding.defaultBinaryMessenger;
    MethodChannel? scanner;
    messenger.setMockMethodCallHandler(SystemChannels.platform_views,
        (call) async {
      if (call.method != 'create') return null;
      scanner = MethodChannel(
          'net.touchcapture.qr.flutterqr/qrview_${call.arguments['id']}');
      messenger.setMockMethodCallHandler(scanner!, (_) async => null);
      return 1;
    });
    final navigator = GlobalKey<NavigatorState>();
    await tester.pumpWidget(MaterialApp(
        navigatorKey: navigator, home: const Scaffold()));
    unawaited(showDialog<String>(
      context: navigator.currentContext!,
      builder: (_) => const AlertDialog(content: Text('配对设置')),
    ));
    await tester.pumpAndSettle();
    unawaited(navigator.currentState!.push<String>(MaterialPageRoute(
      builder: (_) => const ScanPage(returnPersonalInvitation: true),
    )));
    await tester.pumpAndSettle();

    navigator.currentState!.pop();
    await messenger.handlePlatformMessage(
      scanner!.name,
      const StandardMethodCodec().encodeMethodCall(const MethodCall(
        'onRecognizeQR',
        {'type': 'QR_CODE', 'code': 'rustdesk-personal-invite:late'},
      )),
      null,
    );
    await tester.pumpAndSettle();
    expect(find.text('配对设置'), findsOneWidget);
  });

  test('delay is independent of video activity and expires after three ticks',
      () {
    final delay = PersonalDelaySample();
    delay.update('48', statusTick: false);
    delay.update(null, statusTick: true);
    for (var i = 0; i < 2; i++) {
      delay.update(null, statusTick: true);
      expect(delay.value, '48');
    }
    delay.update(null, statusTick: true);
    expect(delay.value, isNull);
    delay.update('71', statusTick: false);
    expect(delay.value, '71');
  });

  test('a late round cannot complete recovery or leave failure active', () {
    final progress = PersonalConnectionProgress();
    expect(progress.advance(1, 'negotiating'), isTrue);
    expect(progress.imageReady(), isFalse);
    expect(progress.advance(1, 'relay'), isTrue);
    expect(progress.advance(1, 'waiting_image'), isTrue);
    expect(progress.awaitingImageRound, 1);
    expect(progress.imageReady(), isTrue);
    expect(progress.advance(2, 'reconnecting'), isTrue);
    expect(progress.awaitingImageRound, isNull);
    expect(progress.isCurrent(1), isFalse);
    expect(progress.advance(1, 'waiting_image'), isFalse);
    expect(progress.imageReady(), isFalse);
    expect(progress.advance(2, 'failed'), isTrue);
    expect(progress.imageReady(), isFalse);
    expect(progress.advance(3, 'waiting_image'), isTrue);
    expect(progress.imageReady(), isTrue);
    expect(progress.recovering, isFalse);
    progress.reset();
    expect(progress.advance(1, 'requesting'), isTrue);
  });

  test('a second action on one device leaves other devices available', () {
    final actions = PersonalDeviceActions();
    expect(actions.begin('a'), isTrue);
    expect(actions.begin('a'), isFalse);
    expect(actions.begin('b'), isTrue);
    actions.finish('a');
    expect(actions.isActive('b'), isTrue);
    expect(actions.begin('a'), isTrue);
  });

  Future<void> showDevices(WidgetTester tester, _DeviceBinding binding) async {
    platformFFI.setBindingForTesting(binding);
    await tester.pumpWidget(
        const MaterialApp(home: Scaffold(body: PersonalDevices())));
    await tester.pump();
  }

  testWidgets('设备首次加载失败显示原因，有缓存才提示过期', (tester) async {
    final binding = _DeviceBinding(online: true)..devicesError = '服务器证书错误';
    final error = find.text('服务器证书错误');
    final stale = find.text('设备状态可能已过期，正在等待下次刷新');
    final refresh = find.byTooltip('刷新');
    await showDevices(tester, binding);
    expect(error, findsOneWidget);
    expect(stale, findsNothing);

    binding.devicesError = null;
    await tester.tap(refresh);
    await tester.pump();
    expect(error, findsNothing);
    expect(find.text('设备 a'), findsOneWidget);

    binding.devicesError = '服务器证书错误';
    await tester.tap(refresh);
    await tester.pump();
    expect(find.text('设备 a'), findsOneWidget);
    expect(stale, findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('已有桌面会话时高刷入口提示重新连接', (tester) async {
    await showDevices(tester, _DeviceBinding(online: true));
    await tester.tap(find.text('高刷连接'));
    await tester.pump();
    expect(find.text('请关闭该设备的桌面会话，再使用高刷连接'),
        findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('等待设备上线期间不会叠加第二个唤醒等待框', (tester) async {
    final binding = _DeviceBinding(online: false);
    await showDevices(tester, binding);
    await tester.tap(find.text('设备 a'));
    await tester.tap(find.text('设备 b'));
    binding.wakeReply.complete('{}');
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 250));
    expect(find.byType(PersonalWakeWait, skipOffstage: false), findsOneWidget);
    expect(binding.wakeRequests, ['a']);
    await tester.tap(find.text('取消等待'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('设备 b'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 250));
    expect(find.text('等待 设备 b 上线'), findsOneWidget);
    expect(binding.wakeRequests, ['a', 'b']);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  test('P95 uses the upper rank and bounded per-process history', () {
    final samples = PersonalLatencySamples();
    for (var i = 1; i < 20; i++) {
      samples.add(i);
    }
    expect(samples.add(100), (20, 19));
    for (var i = 0; i < 128; i++) {
      samples.add(15);
    }
    expect(samples.add(20), (128, 15));
  });

  test('two fingers stay in their first committed mode', () {
    final scroll = PersonalTwoFingerMotion(Offset.zero, 100);
    scroll.move(1, const Offset(0, 8), 84);
    expect(scroll.mode, PersonalTwoFingerMode.undecided);
    scroll.move(2, const Offset(0, 16), 100);
    expect(scroll.mode, PersonalTwoFingerMode.scroll);
    scroll.move(1, const Offset(0, 16), 158);
    expect(scroll.mode, PersonalTwoFingerMode.scroll);
    final pinch = PersonalTwoFingerMotion(Offset.zero, 100);
    pinch.move(1, const Offset(0, 1), 115);
    pinch.move(2, Offset.zero, 130);
    pinch.move(1, const Offset(0, 60), 132);
    expect(pinch.mode, PersonalTwoFingerMode.pinch);
  });

  test('invitation round trips the server and one-time code', () {
    final original = PersonalPairingInvitation(
        '2001:db8::2', 21116, 21117, 'AAEC', 'ab' * 32);
    final decoded = PersonalPairingInvitation.decode(original.encode());
    expect(decoded.encode(), original.encode());
    expect(
        () => PersonalPairingInvitation.decode(
            original.encode().replaceFirst('"v":1', '"v":2')),
        throwsFormatException);
    expect(
        () => PersonalPairingInvitation.decode(
            original.encode().replaceFirst('"control":21116', '"control":0')),
        throwsFormatException);
    expect(
        () => PersonalPairingInvitation.decode(
            original.encode().replaceFirst('AAEC', '!')),
        throwsFormatException);
  });

  Future<void> openWake(WidgetTester tester, Future<bool> Function() online,
      void Function(bool?) complete) async {
    await tester.pumpWidget(MaterialApp(
        home: Builder(
            builder: (context) => Scaffold(
                    body: TextButton(
                  onPressed: () async {
                    complete(await showDialog<bool>(
                        context: context,
                        builder: (_) =>
                            PersonalWakeWait(name: '离线设备', isOnline: online)));
                  },
                  child: const Text('唤醒'),
                )))));
    await tester.tap(find.text('唤醒'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 250));
  }

  testWidgets('cancel prevents a late online response from connecting',
      (tester) async {
    final online = Completer<bool>();
    final outcomes = <bool?>[];
    var checks = 0;
    await openWake(tester, () {
      checks++;
      return online.future;
    }, outcomes.add);
    expect(checks, 1);
    await tester.tap(find.text('取消等待'));
    await tester.pumpAndSettle();
    online.complete(true);
    await tester.pump(const Duration(seconds: 10));
    expect(outcomes, [false]);
    expect(checks, 1);
  });

  testWidgets('poll retries after eight seconds and connects once',
      (tester) async {
    final outcomes = <bool?>[];
    var checks = 0;
    await openWake(tester, () async => ++checks == 2, outcomes.add);
    expect(checks, 1);
    await tester.pump(const Duration(seconds: 8));
    await tester.pumpAndSettle();
    expect(checks, 2);
    expect(outcomes, [true]);
  });

  testWidgets('唤醒等待框被覆盖时保留上线检查', (tester) async {
    final online = Completer<bool>();
    final outcomes = <bool?>[];
    await openWake(tester, () => online.future, outcomes.add);
    final wakeContext = tester.element(find.byType(PersonalWakeWait));
    unawaited(showDialog<void>(
      context: wakeContext,
      builder: (_) => const AlertDialog(title: Text('其他操作')),
    ));
    await tester.pump();
    online.complete(true);
    await tester.pump();
    Navigator.of(tester.element(find.text('其他操作'))).pop();
    await tester.pump();
    await tester.pump(const Duration(seconds: 8));
    await tester.pumpAndSettle();
    expect(outcomes, [true]);
  });

  testWidgets('the wake deadline rejects a late successful response',
      (tester) async {
    final online = Completer<bool>();
    final outcomes = <bool?>[];
    await openWake(tester, () => online.future, outcomes.add);
    await tester.pump(const Duration(seconds: 90));
    expect(find.text('设备还未上线，请确认被控设备支持远程唤醒'), findsOneWidget);
    online.complete(true);
    await tester.pump();
    expect(outcomes, isEmpty);
    await tester.tap(find.text('关闭'));
    await tester.pumpAndSettle();
    expect(outcomes, [false]);
  });
}
