import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/dialog.dart';
import 'package:flutter_hbb/common/widgets/overlay.dart';
import 'package:flutter_hbb/common/widgets/toolbar.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/generated_bridge.dart' show RustdeskImpl;
import 'package:flutter_hbb/mobile/pages/remote_page.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

final _sessionId = UuidValue('00000000-0000-0000-0000-000000000000');

class _FakeFFI implements FFI {
  _FakeFFI({this.viewOnly = false});

  final bool viewOnly;

  @override
  var connType = ConnType.defaultConn;

  @override
  bool get closed => false;

  @override
  UuidValue get sessionId => _sessionId;

  @override
  late final FfiModel ffiModel = _SessionModel(WeakReference(this), viewOnly);

  @override
  late final qualityMonitorModel = QualityMonitorModel(WeakReference(this));

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _SessionModel extends FfiModel {
  _SessionModel(WeakReference<FFI> parent, this.viewOnly) : super(parent);

  @override
  final bool viewOnly;
}

class _MonitorBinding extends Fake implements RustdeskImpl {
  bool personal = true;
  bool show = false;

  @override
  String mainGetCommonSync({required String key, dynamic hint}) {
    expect(key, 'personal-mode');
    return personal.toString();
  }

  @override
  bool sessionGetToggleOptionSync(
      {required UuidValue sessionId, required String arg, dynamic hint}) {
    expect(sessionId, _sessionId);
    expect(arg, 'show-quality-monitor');
    return show;
  }

  @override
  Future<bool?> sessionGetToggleOption(
          {required UuidValue sessionId,
          required String arg,
          dynamic hint}) async =>
      sessionGetToggleOptionSync(sessionId: sessionId, arg: arg);

  @override
  Future<void> sessionToggleOption(
      {required UuidValue sessionId,
      required String value,
      dynamic hint}) async {
    show = !sessionGetToggleOptionSync(sessionId: sessionId, arg: value);
  }
}

class _QualityBinding extends Fake implements RustdeskImpl {
  String quality = kRemoteImageQualityBalanced;
  final dataSaver = Completer<String>();

  @override
  Future<Int32List?> sessionGetCustomImageQuality(
          {required UuidValue sessionId, dynamic hint}) async =>
      Int32List.fromList([50]);

  @override
  Future<String?> sessionGetOption(
          {required UuidValue sessionId, required String arg, dynamic hint}) async =>
      '60';

  @override
  Future<String> sessionGetPeerOption(
          {required UuidValue sessionId, required String name, dynamic hint}) async =>
      name == 'personal-data-saver' ? await dataSaver.future : '';

  @override
  Future<void> sessionSetImageQuality(
      {required UuidValue sessionId, required String value, dynamic hint}) async {
    quality = value;
  }
}

void main() {
  testWidgets('退出会话页面后迟到的省流设置不会打开画质窗口', (tester) async {
    final binding = _QualityBinding();
    platformFFI.setBindingForTesting(binding);
    await tester.pumpWidget(const MaterialApp(home: Scaffold()));
    final dialog = personalSessionQualityDialog(
        tester.element(find.byType(Scaffold)), _FakeFFI());
    await tester.pump();
    await tester.pumpWidget(const SizedBox.shrink());
    binding.dataSaver.complete('Y');
    await dialog;
    expect(tester.takeException(), isNull);
  });

  testWidgets('取消个人版自定义画质保留均衡档位', (tester) async {
    final binding = _QualityBinding()..dataSaver.complete('');
    platformFFI.setBindingForTesting(binding);
    await tester.pumpWidget(const MaterialApp(home: Scaffold()));
    final dialog = personalSessionQualityDialog(
        tester.element(find.byType(Scaffold)), _FakeFFI());
    await tester.pumpAndSettle();
    await tester.tap(find.text('取消'));
    await tester.pumpAndSettle();
    await dialog;
    expect(binding.quality, kRemoteImageQualityBalanced);
  });

  for (final viewOnly in [false, true]) {
    testWidgets('Android 三点菜单可${viewOnly ? '在仅观看时' : ''}开关连接详情',
        (tester) async {
      final binding = _MonitorBinding();
      platformFFI.setBindingForTesting(binding);
      final ffi = _FakeFFI(viewOnly: viewOnly);
      final overlay = find.text('实测视频码率');
      final menuItem = find.widgetWithText(CheckedPopupMenuItem<int>, '显示连接详情');
      const more = Icons.more_vert;

      await tester.pumpWidget(MaterialApp(
        home: Scaffold(
          body: QualityMonitor(ffi.qualityMonitorModel),
          bottomNavigationBar: Builder(
            builder: (context) => IconButton(
              icon: const Icon(more),
              onPressed: () => showMobileRemoteActionsMenu(context, ffi, [], [],
                  android: true),
            ),
          ),
        ),
      ));

      for (final enabled in [false, true]) {
        expect(overlay, enabled ? findsOneWidget : findsNothing);
        await tester.tap(find.byIcon(more));
        await tester.pumpAndSettle();
        expect(tester.widget<CheckedPopupMenuItem<int>>(menuItem).checked,
            enabled);
        await tester.tap(menuItem);
        await tester.pumpAndSettle();
        expect(binding.show, !enabled);
        final restored = QualityMonitorModel(WeakReference(ffi));
        await restored.checkShowQualityMonitor(ffi.sessionId);
        expect(restored.show, !enabled);
        restored.dispose();
      }
      expect(overlay, findsNothing);
    });
  }

  testWidgets('连接详情入口限于个人版 Android 远控会话', (tester) async {
    final binding = _MonitorBinding();
    platformFFI.setBindingForTesting(binding);
    final ffi = _FakeFFI();
    for (final (android, personal, connType) in [
      (false, true, ConnType.defaultConn),
      (true, false, ConnType.defaultConn),
      (true, true, ConnType.viewCamera),
    ]) {
      binding.personal = personal;
      ffi.connType = connType;
      await tester.pumpWidget(MaterialApp(
        home: Scaffold(body: Builder(builder: (context) {
          return TextButton(
            onPressed: () => showMobileRemoteActionsMenu(
                context,
                ffi,
                [],
                [
                  TTextMenu(child: const Text('原有操作'), onPressed: null),
                ],
                android: android),
            child: const Text('更多'),
          );
        })),
      ));
      await tester.tap(find.text('更多'));
      await tester.pumpAndSettle();
      expect(find.text('原有操作'), findsOneWidget);
      expect(find.text('显示连接详情'), findsNothing);
      await tester.tap(find.text('原有操作'));
      await tester.pumpAndSettle();
    }
  });

  testWidgets('普通版保留延迟采样，个人版静止时显示实际延迟', (tester) async {
    for (final personal in [false, true]) {
      final binding = _MonitorBinding()
        ..personal = personal
        ..show = true;
      platformFFI.setBindingForTesting(binding);
      final ffi = _FakeFFI();
      final model = ffi.qualityMonitorModel;
      ffi.ffiModel.pi.currentDisplay = 0;
      await model.checkShowQualityMonitor(ffi.sessionId);
      await tester.pumpWidget(MaterialApp(
        home: Scaffold(body: QualityMonitor(model)),
      ));

      model.updateQualityStatus({'fps': '{"0":0}', 'delay': '17'});
      await tester.pump();
      expect(find.text(personal ? '17 ms' : '0ms'), findsOneWidget);

      for (var i = 0; i < 4; i++) {
        model.updateQualityStatus({'speed': '0kB/s'});
      }
      await tester.pump();
      expect(model.data.delay, personal ? isNull : '17');
      expect(find.text(personal ? '17 ms' : '0ms'),
          personal ? findsNothing : findsOneWidget);
    }
  });

  test('video receive bitrate is independent from the target bitrate', () {
    final ffi = _FakeFFI();
    final model = QualityMonitorModel(WeakReference(ffi));
    model.updateQualityStatus({'video_bitrate_kbps': '6150'});
    model.updateQualityStatus({'target_bitrate': '8000', 'delay': '17'});
    expect(model.data.videoBitrateKbps, 6150);
    expect(model.data.targetBitrate, '8000');
    model.updateQualityStatus({'video_bitrate_kbps': '0'});
    expect(model.data.videoBitrateKbps, 0);
  });

  testWidgets('连接详情在桌面和 RAM 解码显示解码帧率，在 Surface 显示输出帧率', (tester) async {
    platformFFI.setBindingForTesting(_MonitorBinding()..show = true);
    final ffi = _FakeFFI();
    final model = ffi.qualityMonitorModel;
    ffi.ffiModel.pi.currentDisplay = 0;
    await model.checkShowQualityMonitor(ffi.sessionId);
    model.updateQualityStatus({'fps': '{"0":48}', 'received_fps': '{"0":60}'});
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: QualityMonitor(model))));
    for (final path in [null, 'RAM 解码 → RGB → Flutter', 'MediaCodec → Surface → Texture']) {
      final surface = path == 'MediaCodec → Surface → Texture';
      if (path != null) model.updatePersonalVideo({'path': path, if (surface) 'fps': 42.5});
      await tester.pump();
      expect(find.text('60'), findsOneWidget);
      expect(find.text(surface ? '输出帧率' : '解码帧率'), findsOneWidget);
      expect(find.text(surface ? '42.5' : '48'), findsOneWidget);
    }
  });

  test('延迟更新保留接收帧率，静止时当前屏的接收和输出均可降到零', () {
    final ffi = _FakeFFI();
    ffi.ffiModel.pi.currentDisplay = 0;
    final model = ffi.qualityMonitorModel;
    model.updateQualityStatus({'received_fps': '{"0":60}'});
    model.updateQualityStatus({'delay': '12', 'received_fps': ''});
    expect(model.personalReceivedFps, '60');

    model.updatePersonalVideo({'display': 0, 'fps': 59.5});
    model.updatePersonalVideo({'display': 1, 'fps': 0});
    expect(model.personalOutputFps, '59.5');
    model.updateQualityStatus({'received_fps': '{"0":0}'});
    model.updatePersonalVideo({'display': 0, 'fps': 0, 'decode_ms': null});
    expect(model.personalReceivedFps, '0');
    expect(model.personalOutputFps, '0.0');
    expect(model.personalDecodeMs, isNull);
  });

  test('连接策略跟随当前会话回报并保留到下一次档位变化', () {
    final ffi = _FakeFFI();
    final model = QualityMonitorModel(WeakReference(ffi));
    expect(model.personalStreamPolicy, isNull);
    model.updateQualityStatus({'personal_stream_policy': 'lan'});
    model.updateQualityStatus({'delay': '17'});
    expect(model.personalStreamPolicy, '局域网直连');
    ffi.ffiModel.pi.platformAdditions['personal_lan_high_bitrate'] = true;
    expect(model.personalStreamPolicy, '局域网高码率');
    model.updateQualityStatus({'personal_stream_policy': 'saver'});
    expect(model.personalStreamPolicy, '省流');
    model.updateQualityStatus({'personal_stream_policy': 'normal'});
    expect(model.personalStreamPolicy, '常规');
  });

  test('重连后清空上次会话的超级屏模式、逐屏尺寸及解码统计', () async {
    final ffi = _FakeFFI();
    ffi.ffiModel.pi.displays.addAll([Display(), Display()]);
    final model = ffi.qualityMonitorModel;
    final size = {'display': 1, 'width': 3440, 'height': 1440};
    model.updatePersonalDisplayMode({...size, 'enabled': true, 'hz': 240});
    model.updatePersonalVideoSize({
      ...size, 'display_width': 3440, 'display_height': 1440, 'display_hz': 240,
    }, encoded: true);
    model.updatePersonalVideoSize(size, encoded: false);
    model.updatePersonalVideo({'decoder': 'HEVC', 'fps': 120});
    model.updateQualityStatus({
      'personal_stream_policy': 'lan', 'requested_fps': '240',
      'received_fps': '{"1":120}', 'video_bitrate_kbps': '6000',
    });

    final onEvent = ffi.ffiModel.startEventListener(_sessionId, 'peer');
    await onEvent({'name': 'connection_ready', 'secure': 'true', 'direct': 'true'});
    ffi.ffiModel.pi.currentDisplay = 1;
    expect(model.personalDisplayMode, isNull);
    expect(model.personalActiveMode, isNull);
    expect(model.personalEncodedSize, isNull);
    expect(model.personalDecodedSize, isNull);
    expect(model.personalDecoder, isNull);
    expect(model.personalReceivedFps, isNull);
    expect(model.data.requestedFps, isNull);
    expect(model.personalStreamPolicy, isNull);
  });

  test('the quality monitor names the WebRTC transport only on web', () {
    final ffi = _FakeFFI();
    ffi.ffiModel.cachedPeerData.streamType = 'WebRTC';
    final model = QualityMonitorModel(WeakReference(ffi));
    // Off the web the session tab's tooltip already names the transport.
    expect(isWeb, isFalse);
    expect(model.webrtcTransport, isNull);
  });

  test('连接详情显示 Windows 物理屏实际刷新率及两端画面尺寸', () {
    final ffi = _FakeFFI();
    ffi.ffiModel.pi.displays.add(Display());
    final model = QualityMonitorModel(WeakReference(ffi));
    model.updatePersonalVideoSize({
      'display': 0,
      'width': 5120,
      'height': 1440,
      'display_width': 5120,
      'display_height': 1440,
      'display_hz': 240,
    }, encoded: true);
    model.updatePersonalVideoSize({
      'display': 0,
      'width': 5120,
      'height': 1440,
    }, encoded: false);
    expect(model.personalActiveMode, '5120×1440 @ 240 Hz');
    expect(model.personalEncodedSize, '5120×1440');
    expect(model.personalDecodedSize, '5120×1440');
    expect(model.personalDisplayMode, isNull);
  });
}
