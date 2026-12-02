import 'dart:async';
import 'dart:convert';

import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart' show SessionID, globalKey, isMobile, isTest;
import 'package:flutter_hbb/common/widgets/remote_input.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/generated_bridge.dart' hide Display;
import 'package:flutter_hbb/mobile/widgets/floating_mouse_widgets.dart';
import 'package:flutter_hbb/mobile/widgets/gesture_help.dart';
import 'package:flutter_hbb/models/input_model.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

class _Binding extends Fake implements RustdeskImpl {
  final messages = <Map<String, dynamic>>[];
  final personalCommands = <Map<String, dynamic>>[];
  final localOptions = <String, String>{};
  Completer<void>? pauseMouse;
  bool personal = false;

  @override
  String mainGetCommonSync({required String key, dynamic hint}) =>
      key == 'personal-mode' && personal ? 'true' : 'false';

  @override
  bool isDisableAb({dynamic hint}) => true;

  @override
  bool isDisableGroupPanel({dynamic hint}) => true;

  @override
  String mainGetLocalOption({required String key, dynamic hint}) =>
      localOptions[key] ?? '';

  @override
  Future<void> mainSetLocalOption(
      {required String key, required String value, dynamic hint}) async {
    localOptions[key] = value;
  }

  @override
  String getLocalFlutterOption({required String k, dynamic hint}) => '';

  @override
  Future<void> setLocalFlutterOption(
      {required String k, required String v, dynamic hint}) async {}

  @override
  Future<void> sessionSendMouse({
    required UuidValue sessionId,
    required String msg,
    dynamic hint,
  }) async {
    messages.add(jsonDecode(msg) as Map<String, dynamic>);
    await pauseMouse?.future;
  }

  @override
  String mainGetInputSource({dynamic hint}) => 'Input source 2';

  @override
  Future<void> sessionReconnect(
      {required UuidValue sessionId, required bool forceRelay, dynamic hint}) async {}

  @override
  Future<void> sessionSetFlutterOption(
      {required UuidValue sessionId, required String k, required String v,
      dynamic hint}) async {
    if (k == 'personal-session-command') {
      personalCommands.add(jsonDecode(v) as Map<String, dynamic>);
    }
  }

  @override
  bool isDisableAccount({dynamic hint}) => true;

  @override
  Future<void> mainLoadRecentPeers({dynamic hint}) async {}

  @override
  bool isSupportMultiUiSession({required String version, dynamic hint}) => false;

  @override
  int peerGetSessionsCount(
      {required String id, required int connType, dynamic hint}) => 1;

  @override
  Future<String?> sessionGetKeyboardMode(
      {required UuidValue sessionId, dynamic hint}) async => kKeyLegacyMode;

  @override
  bool sessionIsKeyboardModeSupported(
      {required UuidValue sessionId, required String mode, dynamic hint}) => true;

  @override
  Future<void> sessionSetKeyboardMode(
      {required UuidValue sessionId, required String value, dynamic hint}) async {}

  @override
  bool sessionGetToggleOptionSync(
      {required UuidValue sessionId, required String arg, dynamic hint}) => false;

  @override
  String? sessionGetUseAllMyDisplaysForTheRemoteSession(
      {required UuidValue sessionId, dynamic hint}) => '';

  @override
  Future<void> sessionOnWaitingForImageDialogShow(
      {required UuidValue sessionId, dynamic hint}) async {}

  @override
  String translate(
          {required String name, required String locale, dynamic hint}) =>
      name;

  @override
  int versionToNumber({required String v, dynamic hint}) =>
      v.split('.').map(int.parse).fold(0, (value, part) => value * 100 + part);
}

class _Input extends InputModel {
  _Input(FFI ffi) : super(WeakReference(ffi));

  @override
  bool setRelativeMouseMode(bool enabled) {
    if (!enabled) return super.setRelativeMouseMode(false);
    // Test on the host VM without engaging a desktop pointer lock.
    relativeMouseMode.value = true;
    return true;
  }
}

class _Cursor extends Fake implements CursorModel {
  _Cursor(this.input);

  final InputModel input;
  final _blockedRects = <Rect>[];
  var _blockEvents = false;

  @override
  set blockEvents(bool value) => _blockEvents = value;

  @override
  void addBlockedRect(Rect rect) => _blockedRects.add(rect);

  @override
  void removeBlockedRect(Rect rect) => _blockedRects.remove(rect);

  @override
  Offset offset = const Offset(-1000, -1000);

  @override
  Rect getVisibleRect() => const Rect.fromLTWH(0, 0, 800, 600);

  @override
  bool shouldBlock(double x, double y) =>
      _blockEvents || _blockedRects.any((rect) => rect.contains(Offset(x, y)));

  @override
  bool isInRemoteRect(Offset position) => getVisibleRect().contains(position);

  @override
  Future<bool> move(double x, double y) async {
    offset = Offset(x, y);
    await input.moveMouse(x, y);
    return true;
  }

  @override
  Future<void> updatePan(
      Offset delta, Offset localPosition, bool touchMode) async {
    final point = touchMode ? localPosition : offset + delta;
    await move(point.dx, point.dy);
  }

  @override
  void trySetRemoteWindowCoords() {}

  @override
  void clearRemoteWindowCoords() {}
}

class _Session extends Fake implements FFI {
  @override
  bool closed = false;
  @override
  final SessionID sessionId = UuidValue('bb71bb66-6c10-493d-80ca-5b3cf6ed1111');
  @override
  final id = '';
  @override
  ConnType connType = ConnType.defaultConn;
  @override
  late final ffiModel = FfiModel(WeakReference(this));
  @override
  late final inputModel = _Input(this);
  @override
  late final _Cursor cursorModel = _Cursor(inputModel);
}

void main() {
  late bool originalIsMobile;
  late _Session session;
  late _Binding binding;

  setUp(() {
    originalIsMobile = isMobile;
    isMobile = true;
    binding = _Binding();
    platformFFI.setBindingForTesting(binding);
    session = _Session();
    session.ffiModel.pi
      ..platform = kPeerPlatformWindows
      ..version = kMinVersionForRelativeMouseMode;
  });

  tearDown(() {
    session.inputModel.disposeRelativeMouseMode();
    isMobile = originalIsMobile;
  });

  Future<void> showCanvas(WidgetTester tester) async {
    await tester.pumpWidget(MaterialApp(
      home: RawTouchGestureDetectorRegion(
        ffi: session,
        child: const ColoredBox(color: Colors.black),
      ),
    ));
  }

  Future<void> swipe(WidgetTester tester) async {
    final touch = await tester.startGesture(const Offset(716, 270));
    await touch.moveBy(const Offset(29, 0));
    await touch.moveBy(const Offset(32, -6));
    await touch.moveBy(const Offset(22, 8));
    await touch.up();
    await tester.pump(const Duration(milliseconds: 350));
  }

  testWidgets('Use relative input at the edge without a joystick',
      (tester) async {
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: GestureHelp(
          touchMode: false,
          onTouchModeChange: (_) => session.ffiModel.toggleTouchMode(),
          virtualMouseMode: session.ffiModel.virtualMouseMode,
          inputModel: session.inputModel,
        ),
      ),
    ));
    await tester.tap(find.text('Relative mouse mode'));
    expect(session.inputModel.relativeMouseMode.value, isTrue);
    expect(session.ffiModel.virtualMouseMode.showVirtualMouse, isFalse);
    expect(session.ffiModel.virtualMouseMode.showVirtualJoystick, isFalse);

    await showCanvas(tester);
    final edgeTouch = await tester.startGesture(const Offset(765, 270));
    await edgeTouch.moveBy(const Offset(34, -3));
    await edgeTouch.up();
    await tester.pump(const Duration(milliseconds: 350));
    expect(binding.messages, [
      {'type': 'move_relative', 'x': '34', 'y': '-3'},
    ]);

    binding.messages.clear();
    session.inputModel.setRelativeMouseMode(false);
    await tester.pump();
    binding.messages.clear();
    session.cursorModel.offset = const Offset(50, 50);
    await showCanvas(tester);
    await swipe(tester);
    expect(binding.messages, isNotEmpty);
    expect(
        binding.messages.every((event) => !event.containsKey('type')), isTrue);

    binding.messages.clear();
    session.ffiModel.toggleTouchMode();
    await showCanvas(tester);
    final touch = await tester.startGesture(const Offset(400, 300));
    await tester.pump(const Duration(milliseconds: 110));
    await touch.up();
    await tester.pump(const Duration(milliseconds: 350));
    expect(binding.messages, [
      {'x': '400', 'y': '300'},
      {'type': 'down', 'buttons': 'left'},
      {'type': 'up', 'buttons': 'left'},
    ]);
  });

  testWidgets(
      'Hide each virtual mouse control and restore choices on reconnect',
      (tester) async {
    final joystick = find.byType(VirtualJoystick);
    final wheel = find.byType(FloatingWheel);
    final buttons = find.byType(FloatingLeftRightButton);
    final wheelOption = find.widgetWithText(CheckboxListTile, 'Mouse Wheel');
    final joystickOption =
        find.widgetWithText(CheckboxListTile, 'Show virtual joystick');
    binding.localOptions.addAll({
      kOptionShowVirtualMouse: 'Y',
      kOptionShowVirtualJoystick: 'Y',
    });

    Future<void> showControls(_Session remote) async {
      remote.ffiModel.virtualMouseMode.loadOptions();
      await tester.pumpWidget(MaterialApp(
        key: ObjectKey(remote),
        home: Scaffold(
          body: Stack(
            fit: StackFit.expand,
            children: [
              RawTouchGestureDetectorRegion(
                ffi: remote,
                child: Stack(children: [
                  const Positioned.fill(child: ColoredBox(color: Colors.black)),
                  FloatingMouseWidgets(ffi: remote),
                ]),
              ),
              Positioned(
                left: 215,
                width: 370,
                top: 0,
                bottom: 0,
                child: GestureHelp(
                  touchMode: false,
                  onTouchModeChange: (_) => remote.ffiModel.toggleTouchMode(),
                  virtualMouseMode: remote.ffiModel.virtualMouseMode,
                  inputModel: remote.inputModel,
                ),
              ),
            ],
          ),
        ),
      ));
      await tester.pump();
    }

    session.inputModel.setRelativeMouseMode(true);
    await showControls(session);
    expect(joystick, findsOneWidget);
    expect(wheel, findsOneWidget);
    expect(buttons, findsNWidgets(2));

    final wheelCenter = tester.getCenter(wheel);
    final heldMiddle = await tester.startGesture(wheelCenter);
    await tester.pump();
    expect(binding.messages, [
      {'type': 'down', 'buttons': 'wheel'}
    ]);
    await tester.tap(wheelOption);
    await tester.pump();
    expect(wheel, findsNothing);
    expect(joystick, findsOneWidget);
    expect(buttons, findsNWidgets(2));
    await heldMiddle.up();
    await tester.pump();
    expect(binding.messages.last, {'type': 'up', 'buttons': 'wheel'});
    expect(binding.messages, hasLength(2));

    await tester.tap(joystickOption);
    await tester.pump(const Duration(milliseconds: 350));
    expect(joystick, findsNothing);
    expect(session.inputModel.relativeMouseMode.value, isTrue);
    expect(binding.messages, hasLength(2));
    final touch = await tester.startGesture(wheelCenter);
    await touch.moveBy(const Offset(32, -4));
    await tester.pump();
    await touch.up();
    await tester.pump(const Duration(milliseconds: 350));
    expect(
        binding.messages.last, {'type': 'move_relative', 'x': '32', 'y': '-4'});

    final reconnected = _Session();
    addTearDown(reconnected.inputModel.disposeRelativeMouseMode);
    await showControls(reconnected);
    expect(wheel, findsNothing);
    expect(joystick, findsNothing);
    expect(buttons, findsNWidgets(2));
    await tester.tap(wheelOption);
    await tester.pump();
    await tester.tap(joystickOption);
    await tester.pump();
    expect(wheel, findsOneWidget);
    expect(joystick, findsOneWidget);

    await tester.tap(find.text('Show virtual mouse'));
    await tester.pump();
    expect(wheel, findsNothing);
    expect(joystick, findsNothing);
    expect(buttons, findsNothing);
    expect(wheelOption, findsOneWidget);
    expect(joystickOption, findsOneWidget);
  });

  testWidgets('个人版相对手势跳过悬浮控件并接收触控笔', (tester) async {
    binding.personal = true;
    session.inputModel.setRelativeMouseMode(true);
    session.cursorModel.addBlockedRect(const Rect.fromLTWH(40, 40, 40, 40));
    await showCanvas(tester);

    await tester.tapAt(const Offset(60, 60));
    await tester.pump();
    expect(binding.messages, isEmpty);

    for (final kind in [
      PointerDeviceKind.stylus,
      PointerDeviceKind.invertedStylus,
    ]) {
      final pen = await tester.startGesture(const Offset(200, 200), kind: kind);
      await pen.moveBy(const Offset(7, -1));
      await pen.up();
      await tester.pump();
      expect(binding.messages, [
        {'type': 'move_relative', 'x': '7', 'y': '-1'},
      ]);
      binding.messages.clear();
    }
  });

  testWidgets('个人版快速点按在发送阻塞时仍产生两次单击', (tester) async {
    binding.personal = true;
    session.inputModel.setRelativeMouseMode(true);
    await showCanvas(tester);

    final inFlight = binding.pauseMouse = Completer<void>();
    await tester.tapAt(const Offset(200, 200));
    await tester.pump();
    await tester.tapAt(const Offset(200, 200));
    binding.pauseMouse = null;
    inFlight.complete();
    await tester.pump();

    expect(binding.messages, [
      {'type': 'down', 'buttons': 'left'},
      {'type': 'up', 'buttons': 'left'},
      {'type': 'down', 'buttons': 'left'},
      {'type': 'up', 'buttons': 'left'},
    ]);
  });

  testWidgets('个人版双指横滑不触发右键，双指轻点仍触发', (tester) async {
    binding.personal = true;
    session.inputModel.setRelativeMouseMode(true);
    await showCanvas(tester);

    final first = await tester.startGesture(const Offset(200, 200));
    final second = await tester.startGesture(const Offset(260, 200));
    for (var i = 0; i < 4; i++) {
      await first.moveBy(const Offset(4, 0));
      await second.moveBy(const Offset(4, 0));
    }
    await first.up();
    await second.up();
    await tester.pump();
    expect(binding.messages, isEmpty);

    final left = await tester.startGesture(const Offset(200, 200));
    final right = await tester.startGesture(const Offset(260, 200));
    await left.up();
    await right.up();
    await tester.pump();
    expect(binding.messages, [
      {'type': 'down', 'buttons': 'right'},
      {'type': 'up', 'buttons': 'right'},
    ]);
  });

  testWidgets('上下排列的双指一起纵滑会发送滚轮', (tester) async {
    binding.personal = true;
    session.inputModel.setRelativeMouseMode(true);
    await showCanvas(tester);
    final top = await tester.startGesture(const Offset(200, 200));
    final bottom = await tester.startGesture(const Offset(200, 300));
    await top.moveBy(const Offset(0, 16));
    await tester.pump();
    await bottom.moveBy(const Offset(0, 16));
    await tester.pump();
    expect(binding.messages.single['type'], 'wheel');
    expect(binding.messages.single['y'], '1');
    await top.up();
    await bottom.up();
  });

  testWidgets('帮助随个人版相对鼠标开关切换手势', (tester) async {
    binding.personal = true;
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: GestureHelp(
      touchMode: false,
      onTouchModeChange: (_) {},
      virtualMouseMode: session.ffiModel.virtualMouseMode,
      inputModel: session.inputModel,
    ))));
    expect(find.text('Three-Finger vertically'), findsOneWidget);
    await tester.tap(find.text('Relative mouse mode'));
    await tester.pump();
    expect(find.text('双指上下滑动'), findsOneWidget);
    expect(find.text('Two-Finger Tap'), findsOneWidget);
    expect(find.text('Three-Finger vertically'), findsNothing);
    await tester.tap(find.text('Relative mouse mode'));
    await tester.pump();
    expect(find.text('Three-Finger vertically'), findsOneWidget);
  });

  testWidgets('个人版保留拖拽起始位移并在松手后切开移动批次', (tester) async {
    binding.personal = true;
    session.inputModel.setRelativeMouseMode(true);
    await showCanvas(tester);

    final inFlight = binding.pauseMouse = Completer<void>();
    final drag = await tester.startGesture(const Offset(200, 200));
    for (var i = 0; i < 3; i++) {
      await drag.moveBy(const Offset(2, 0),
          timeStamp: Duration(milliseconds: 500 + i));
    }
    await tester.idle();
    expect(binding.messages, [{'type': 'down', 'buttons': 'left'}]);
    await drag.up();
    final pan = await tester.startGesture(const Offset(220, 200));
    await pan.moveBy(const Offset(9, 0));
    await pan.up();
    binding.pauseMouse = null;
    inFlight.complete();
    await tester.pump();

    expect(binding.messages, [
      {'type': 'down', 'buttons': 'left'},
      {'type': 'move_relative', 'x': '6', 'y': '0'},
      {'type': 'up', 'buttons': 'left'},
      {'type': 'move_relative', 'x': '9', 'y': '0'},
    ]);
  });

  testWidgets('个人版双指滚动在拖拽释放后发送', (tester) async {
    binding.personal = true;
    session.inputModel.setRelativeMouseMode(true);
    await showCanvas(tester);

    final inFlight = binding.pauseMouse = Completer<void>();
    final drag = await tester.startGesture(const Offset(200, 200));
    await drag.moveBy(const Offset(10, 0),
        timeStamp: const Duration(milliseconds: 500));
    await tester.idle();
    final second = await tester.startGesture(const Offset(300, 200));
    await second.moveBy(const Offset(0, 40));
    await tester.idle();
    await second.up();
    await drag.up();
    binding.pauseMouse = null;
    inFlight.complete();
    await tester.pump();

    expect(binding.messages.map((message) => message['type']),
        ['down', 'move_relative', 'up', 'wheel']);
  });

  testWidgets('个人版放大镜使用被控端回传的位置', (tester) async {
    binding.personal = true;
    final originalIsTest = isTest;
    isTest = true;
    addTearDown(() => isTest = originalIsTest);
    final ffi = FFI(null);
    addTearDown(() => ffi.inputModel.disposeRelativeMouseMode());
    final pi = ffi.ffiModel.pi;
    pi
      ..platform = kPeerPlatformWindows
      ..version = kMinVersionForRelativeMouseMode
      ..currentDisplay = 1
      ..platformAdditions = {'personal_cursor_tracking': true};
    pi.displays.value = [Display()..width = 800..height = 600];
    await ffi.imageModel.setAndroidTexture({
      'display': 0, 'texture': 42, 'width': 800, 'height': 600,
    });
    pi.currentDisplay = 0;
    ffi.inputModel.relativeMouseMode.value = true;
    await tester.pumpWidget(MaterialApp(
      home: RawTouchGestureDetectorRegion(
        ffi: ffi, child: const ColoredBox(color: Colors.black),
      ),
    ));

    final touch = await tester.startGesture(const Offset(200, 200));
    await touch.moveBy(const Offset(10, 0),
        timeStamp: const Duration(milliseconds: 500));
    await tester.pump();
    expect(binding.personalCommands, [{'op': 'cursor_tracking', 'enabled': true}]);
    expect(find.byType(Texture), findsNothing);

    final event = ffi.ffiModel.startEventListener(ffi.sessionId, ffi.id);
    Future<void> reportPosition(int x, int y) async {
      await event({
        'name': 'personal_session',
        'json': jsonEncode({'type': 'cursor_tracking', 'x': x, 'y': y}),
      });
      await tester.pump();
    }

    await reportPosition(100, 200);
    final texture = find.byType(Texture);
    final first = tester.getTopLeft(texture);
    await reportPosition(120, 210);
    final zoom = (ffi.canvasModel.scale * 2).clamp(1.0, 8.0);
    expect(tester.getTopLeft(texture) - first, Offset(-20 * zoom, -10 * zoom));

    await touch.up();
    await tester.pump();
    expect(texture, findsNothing);
    expect(binding.personalCommands.last, {'op': 'cursor_tracking', 'enabled': false});
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('Cancelling a touch drag releases its relative left button',
      (tester) async {
    session.inputModel.setRelativeMouseMode(true);
    await showCanvas(tester);
    await tester.tapAt(const Offset(400, 300));
    await tester.pump(const Duration(milliseconds: 70));
    final touch = await tester.startGesture(const Offset(402, 300));
    await touch.moveBy(const Offset(30, -10));
    await touch.moveBy(const Offset(15, 0));
    await touch.cancel();
    await tester.pump(const Duration(milliseconds: 350));
    expect(binding.messages, [
      {'type': 'down', 'buttons': 'left'},
      {'type': 'move_relative', 'x': '30', 'y': '-10'},
      {'type': 'move_relative', 'x': '15', 'y': '0'},
      {'type': 'up', 'buttons': 'left'},
    ]);
  });

  test('Relative mouse holds release on exit and queued input is dropped',
      () async {
    final input = session.inputModel..setRelativeMouseMode(true);
    input.onPointHoverImage(const PointerHoverEvent(
      kind: PointerDeviceKind.mouse,
      delta: Offset(4, -2),
    ));
    input.onPointDownImage(const PointerDownEvent(
      kind: PointerDeviceKind.mouse,
      buttons: kPrimaryMouseButton,
    ));
    await input.sendMobileRelativeMouseMove(0, 0);
    await Future<void>.delayed(Duration.zero);
    expect(binding.messages, [
      {'type': 'move_relative', 'x': '4', 'y': '-2'},
      {'type': 'down', 'buttons': 'left'},
    ]);

    final inFlight = binding.pauseMouse = Completer<void>();
    input.onPointMoveImage(const PointerMoveEvent(
      kind: PointerDeviceKind.mouse,
      buttons: kPrimaryMouseButton,
      delta: Offset(3, 1),
    ));
    await Future<void>.delayed(Duration.zero);
    input.onPointMoveImage(const PointerMoveEvent(
      kind: PointerDeviceKind.mouse,
      buttons: kPrimaryMouseButton | kSecondaryMouseButton,
      delta: Offset(5, 7),
    ));
    session.ffiModel.setPermissions({'keyboard': false});
    input.setRelativeMouseMode(false);
    binding.pauseMouse = null;
    inFlight.complete();
    await Future<void>.delayed(Duration.zero);
    expect(binding.messages.skip(2), [
      {'type': 'move_relative', 'x': '3', 'y': '1'},
      {'relative_mouse_mode': '0'},
      {'type': 'up', 'buttons': 'left'},
    ]);
  });

  testWidgets('个人版重绑后接收当前轮次的硬解纹理', (tester) async {
    binding.personal = true;
    final originalIsTest = isTest;
    isTest = true;
    addTearDown(() => isTest = originalIsTest);
    final ffi = FFI(null);
    addTearDown(() => ffi.inputModel.disposeRelativeMouseMode());
    ffi.ffiModel.waitForFirstImage.value = false;
    ffi.ffiModel.waitForImageDialogShow.value = false;
    ffi.ffiModel.pi.currentDisplay = 0;
    final event = ffi.ffiModel.startEventListener(ffi.sessionId, ffi.id);
    Future<void> texture(int round, int id) => event({
      'name': 'personal_session',
      'json': jsonEncode({
        'type': 'video_texture',
        'display': 0,
        'texture': id,
        'width': 800,
        'height': 600,
        'round': round,
      }),
    });

    await event({
      'name': 'personal_connection_stage', 'round': '2', 'stage': 'attached',
    });
    await texture(2, 42);
    expect(ffi.imageModel.androidTextureId, 42);
    await texture(1, -1);
    expect(ffi.imageModel.androidTextureId, 42);
  });

  testWidgets('个人版保留当前重连进度和首帧等待提示', (tester) async {
    binding.personal = true;
    final originalIsTest = isTest;
    isTest = true;
    addTearDown(() => isTest = originalIsTest);
    final ffi = FFI(null);
    addTearDown(() => ffi.inputModel.disposeRelativeMouseMode());
    addTearDown(ffi.ffiModel.clear);
    await tester.pumpWidget(MaterialApp(
      navigatorKey: globalKey,
      home: const Scaffold(),
    ));
    ffi.ffiModel.pi.currentDisplay = 0;
    await ffi.imageModel.setAndroidTexture({
      'display': 1, 'texture': 42, 'width': 800, 'height': 600,
    });
    ffi.ffiModel.pi.currentDisplay = 1;
    expect(ffi.imageModel.androidTextureId, 42);

    final event = ffi.ffiModel.startEventListener(ffi.sessionId, ffi.id);
    Future<void> stage(String value) => event({
      'name': 'personal_connection_stage', 'round': '2', 'stage': value,
    });
    await stage('reconnecting');
    expect(ffi.imageModel.androidTextureId, isNull);
    await stage('login');
    ffi.ffiModel.reconnect(ffi.dialogManager, ffi.sessionId, false);
    await tester.pump();
    expect(find.text('正在恢复连接 · 正在登录被控设备'), findsOneWidget);

    await stage('waiting_image');
    await ffi.ffiModel.handlePeerInfo({
      'version': kMinVersionForRelativeMouseMode,
      'username': '', 'hostname': '', 'platform': kPeerPlatformAndroid,
      'current_display': '0', 'displays': '[]', 'features': '{}',
      'resolutions': '[]',
    }, ffi.id, false);
    await event({
      'name': 'msgbox', 'type': 'success', 'title': 'Successful',
      'text': kMsgboxTextWaitingForImage, 'link': '',
    });
    await tester.pump();
    expect(find.text('正在恢复连接 · 已连接，等待画面'), findsOneWidget);
    ffi.dialogManager.dismissAll();
    ffi.ffiModel.clear();
    await tester.pump(const Duration(milliseconds: 300));
  });

  test('Reusing a mobile session releases held buttons on the next exit',
      () async {
    final originalIsTest = isTest;
    isTest = true;
    addTearDown(() => isTest = originalIsTest);
    final ffi = FFI(null);
    final input = ffi.inputModel;
    await ffi.close(closeSession: false);
    await Future<void>.delayed(Duration.zero);
    ffi.mobileReset();
    binding.messages.clear();
    input.relativeMouseMode.value = true;
    await input.sendMouse('down', MouseButtons.left);
    input.setRelativeMouseMode(false);
    await Future<void>.delayed(Duration.zero);
    input.relativeMouseMode.value = true;
    await input.sendMouse('down', MouseButtons.left);
    expect(binding.messages, [
      {'type': 'down', 'buttons': 'left'},
      {'relative_mouse_mode': '0'},
      {'type': 'up', 'buttons': 'left'},
      {'type': 'down', 'buttons': 'left'},
    ]);
    input.disposeRelativeMouseMode();
  });
}
