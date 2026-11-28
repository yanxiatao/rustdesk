import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/personal_display_settings.dart';
import 'package:flutter_hbb/generated_bridge.dart' show RustdeskImpl;
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/personal_session.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

class _DisplaySession extends Fake implements FFI {
  @override
  var id = 'peer';
  @override
  final cursorModel = _Cursor();
  @override
  final canvasModel = _Canvas();
  @override
  final sessionId = UuidValue('fd0547d7-68d1-4edb-bdbd-40c2db5c43c2');
  @override
  bool get closed => false;
  @override
  late final ffiModel = FfiModel(WeakReference(this));
  @override
  late final qualityMonitorModel = QualityMonitorModel(WeakReference(this));
}

class _Cursor extends Fake implements CursorModel {
  @override
  void updateDisplayOrigin(double x, double y, {updateCursorPos = true}) {}
}

class _Canvas extends Fake implements CanvasModel {
  @override
  Future<void> updateViewStyle({refreshMousePos = true, notify = true}) async {}
  @override
  Future<void> updateScrollStyle() async {}
  @override
  Future<void> initializeEdgeScrollEdgeThickness() async {}
}

class _DisplayBinding extends Fake implements RustdeskImpl {
  late Map<String, dynamic> request;

  @override
  Future<void> sessionSetFlutterOption({
    required UuidValue sessionId,
    required String k,
    required String v,
    dynamic hint,
  }) async {
    expect(k, 'personal-session-command');
    request = jsonDecode(v) as Map<String, dynamic>;
  }
}

void main() {
  test('硬解屏切到软件解码屏后显示 RGB 帧，迟到的纹理释放只影响原屏', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final session = _DisplaySession();
    final pi = session.ffiModel.pi;
    pi.displays.addAll(List.generate(
        2,
        (_) => Display()
          ..width = 1
          ..height = 1));
    final model = ImageModel(WeakReference(session));
    addTearDown(model.disposeImage);
    Future<void> texture(int display, int id) => model.setAndroidTexture(
        {'display': display, 'texture': id, 'width': 1, 'height': 1});

    await texture(0, 12);
    expect(model.androidTextureId, 12);
    pi.currentDisplay = 1;
    await model.decodeAndUpdate(1, Uint8List.fromList([1, 2, 3, 255]));
    expect(model.image?.width, 1);
    expect(model.androidTextureId, isNull);
    pi.currentDisplay = 0;
    expect(model.androidTextureId, 12);
    pi.currentDisplay = 1;
    await texture(1, 23);
    await texture(0, -1);
    expect(model.androidTextureId, 23);
    pi.currentDisplay = 0;
    expect(model.androidTextureId, isNull);
  });

  test('虚拟屏支持 8K 横竖屏和 480 Hz 的自定义模式', () {
    expect(personalDisplayPresets, contains((7680, 4320)));
    expect(personalDisplayPresets, contains((5120, 1440)));
    expect(personalDisplayModeError(7680, 4320, 480), isNull);
    expect(personalDisplayModeError(4320, 7680, 480), isNull);
    expect(personalDisplayModeError(8192, 2160, 165), isNull);
    expect(personalDisplayModeError(1440, 5120, 240), isNull);
  });

  test('超出单边、总面积或刷新率的虚拟屏输入会被拒绝', () {
    for (final (width, height, hz) in [
      (8194, 2160, 60),
      (8192, 4320, 60),
      (5121, 2880, 60),
      (240, 240, 60),
      (7680, 4320, 481),
      (1920, 1080, 0),
    ]) {
      expect(personalDisplayModeError(width, height, hz), isNotNull);
    }
  });

  testWidgets('新建超级屏使用 1080p60，已有虚拟屏时读取实际模式', (tester) async {
    final binding = _DisplayBinding();
    platformFFI.setBindingForTesting(binding);
    final session = _DisplaySession();
    session.ffiModel.pi.displays.add(Display());
    session.ffiModel.pi.platformAdditions['personal_display_modes'] = true;
    session.qualityMonitorModel.updatePersonalVideoSize({
      'display': 0,
      'width': 2560,
      'height': 1440,
      'display_width': 2560,
      'display_height': 1440,
      'display_hz': 280,
    }, encoded: true);
    var extension = false;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: Builder(builder: (context) {
        return TextButton(
          onPressed: () => showPersonalDisplaySettings(context, session,
              extension: extension),
          child: const Text('打开显示设置'),
        );
      })),
    ));

    final opener = find.text('打开显示设置');
    Future<void> applyMode() async {
      await tester.tap(find.text('应用'));
      await tester.runAsync(() async {
        dispatchPersonalSessionEvent(session.sessionId,
            jsonEncode({...binding.request, 'type': 'display'}));
      });
      await tester.pumpAndSettle();
    }

    await tester.tap(opener);
    await tester.pumpAndSettle();
    await applyMode();
    expect(binding.request, containsPair('width', 1920));
    expect(binding.request, containsPair('height', 1080));
    expect(binding.request, containsPair('hz', 60));
    expect(find.text('已验证解码 1920 × 1080，60 Hz'), findsOneWidget);
    expect(find.byType(LinearProgressIndicator), findsNothing);
    await tester.tap(find.text('返回'));
    await tester.pumpAndSettle();

    extension = true;
    session.ffiModel.pi.displays.add(Display());
    session.qualityMonitorModel.updatePersonalDisplayMode({
      'enabled': true,
      'display': 1,
      'width': 2560,
      'height': 1440,
      'hz': 144,
    });
    await tester.tap(opener);
    await tester.pumpAndSettle();
    expect(find.text('副屏分辨率'), findsOneWidget);
    await applyMode();
    expect(binding.request, containsPair('width', 2560));
    expect(binding.request, containsPair('height', 1440));
    expect(binding.request, containsPair('hz', 144));
  });

  testWidgets('超级屏说明驱动限制和 Windows 读回，并保留模式错误详情', (tester) async {
    final binding = _DisplayBinding();
    platformFFI.setBindingForTesting(binding);
    final session = _DisplaySession();
    session.ffiModel.pi.platformAdditions['personal_display_modes'] = true;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: Builder(builder: (context) {
        return TextButton(
          onPressed: () => showPersonalDisplaySettings(context, session),
          child: const Text('打开显示设置'),
        );
      })),
    ));

    await tester.tap(find.text('打开显示设置'));
    await tester.pumpAndSettle();
    expect(find.textContaining('取决于被控端的虚拟显示驱动'), findsOneWidget);
    expect(find.textContaining('核对 Windows 读回的模式'), findsOneWidget);
    await tester.tap(find.text('应用'));
    const message = 'Windows 实际应用 1280×720 @ 60 Hz';
    await tester.runAsync(() async {
      dispatchPersonalSessionEvent(
          session.sessionId,
          jsonEncode({
            'type': 'error',
            'op': 'display',
            'request_id': binding.request['request_id'],
            'message': message,
          }));
    });
    await tester.pumpAndSettle();
    expect(find.text('设置失败\n$message'), findsOneWidget);
    expect(find.textContaining('已验证解码'), findsNothing);
    expect(find.byType(LinearProgressIndicator), findsNothing);
  });
}
