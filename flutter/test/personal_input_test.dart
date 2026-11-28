import 'dart:convert';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart' show SessionID;
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/mobile/widgets/personal_input_overlay.dart';
import 'package:flutter_hbb/mobile/widgets/personal_keyboard_panel.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/personal_session.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_hbb/utils/personal_remote.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:uuid/uuid.dart';

class _InputBinding extends Fake implements RustdeskImpl {
  final keys = <(String, bool)>[];
  final pads = <Map<String, dynamic>>[];
  final mouse = <Map<String, dynamic>>[];
  bool supportsMap = false;

  @override
  String mainGetPeerFlutterOptionSync(
          {required String id, required String k, dynamic hint}) =>
      '';

  @override
  bool sessionIsKeyboardModeSupported(
          {required UuidValue sessionId, required String mode, dynamic hint}) =>
      mode == 'map' && supportsMap;

  @override
  Future<void> sessionHandleFlutterKeyEvent(
      {required UuidValue sessionId,
      required String character,
      required int usbHid,
      required int lockModes,
      required bool downOrUp,
      dynamic hint}) async {
    keys.add(('hid:$usbHid', downOrUp));
  }

  @override
  Future<void> sessionSendMouse(
      {required UuidValue sessionId, required String msg, dynamic hint}) async {
    mouse.add(jsonDecode(msg) as Map<String, dynamic>);
  }

  @override
  Future<void> sessionInputKey(
      {required UuidValue sessionId,
      required String name,
      required bool down,
      required bool press,
      required bool alt,
      required bool ctrl,
      required bool shift,
      required bool command,
      dynamic hint}) async {
    keys.add((name, down));
  }

  @override
  Future<void> sessionSetFlutterOption(
      {required UuidValue sessionId,
      required String k,
      required String v,
      dynamic hint}) async {
    pads.add(jsonDecode(v) as Map<String, dynamic>);
  }
}

class _InputSession extends Fake implements FFI {
  @override
  final SessionID sessionId = UuidValue('bb71bb66-6c10-493d-80ca-5b3cf6ed1111');
  @override
  final String id = 'input-test';
  @override
  bool get closed => false;
  @override
  late final FfiModel ffiModel = FfiModel(WeakReference(this));
}

void main() {
  late _InputBinding binding;
  late PersonalInputController input;
  setUp(() {
    binding = _InputBinding();
    platformFFI.setBindingForTesting(binding);
    input = PersonalInputController(_InputSession());
  });
  tearDown(() async {
    await input.releaseAll();
    input.dispose();
  });

  testWidgets('编辑游戏控件时使用本地输入法并在关闭对话框后归还', (tester) async {
    var localKeyboard = false;
    await tester.pumpWidget(MaterialApp(home: Scaffold(
      body: PersonalInputOverlay(
        controller: input,
        onClose: () {},
        onLayoutEditing: (_) {},
        withLocalKeyboard: <T>(Future<T?> Function() show) async {
          localKeyboard = true;
          try {
            return await show();
          } finally {
            localKeyboard = false;
          }
        },
      ),
    )));
    await tester.tap(find.byTooltip('编辑布局'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('添加控件'));
    await tester.pumpAndSettle();
    expect(localKeyboard, isTrue);
    await tester.enterText(find.byType(TextField).first, '闪避');
    await tester.tap(find.text('确定'));
    await tester.pumpAndSettle();
    expect(find.text('闪避'), findsOneWidget);
    expect(localKeyboard, isFalse);
  });

  test('slow look accumulates movement within each gesture', () async {
    input.look(0.75, -0.75);
    input.endLook();
    for (var i = 0; i < 7; i++) {
      input.look(0.25, -0.25);
    }
    await Future<void>.delayed(Duration.zero);
    expect(binding.mouse, [
      {'type': 'move_relative', 'x': '1', 'y': '-1'},
    ]);
  });

  testWidgets('面板 Caps 保留两个边沿，屏上字母与游戏按键跟随锁定状态', (tester) async {
    final panelInput = PersonalInputController(_InputSession());
    addTearDown(panelInput.dispose);
    panelInput.ffi.ffiModel.pi.platform = 'Windows';
    binding.supportsMap = true;
    await tester.pumpWidget(MaterialApp(home: Scaffold(
      body: PersonalKeyboardPanel(controller: panelInput, onClose: () {}),
    )));
    for (final locked in [true, false]) {
      await tester.tap(find.text('Caps'));
      await tester.pump();
      expect(panelInput.screenCapsLock, locked);
      await tester.tap(find.text('A').first);
      final gameKey = PersonalControl(label: '移动', kind: 'key', action: 'W');
      await panelInput.press('stick', gameKey, true);
      await panelInput.press('stick', gameKey, false);
    }
    expect(binding.keys, [
      ('hid:57', true), ('hid:57:caps', false),
      ('hid:4:caps', true), ('hid:4:caps', false),
      ('hid:26:caps', true), ('hid:26:caps', false),
      ('hid:57:caps', true), ('hid:57', false),
      ('hid:4', true), ('hid:4', false),
      ('hid:26', true), ('hid:26', false),
    ]);
  });

  test('编辑时归还本地手柄并忽略在途输入，关闭编辑后恢复转发', () async {
    final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final focus = <bool>[];
    messenger.setMockMethodCallHandler(PersonalRemoteChannel.channel, (call) async {
      if (call.method == 'local_input') focus.add(call.arguments as bool);
      return null;
    });
    addTearDown(() =>
        messenger.setMockMethodCallHandler(PersonalRemoteChannel.channel, null));
    final tap = {'device': 9, 'buttons': 4096, 'lx': 0, 'ly': 0,
      'rx': 0, 'ry': 0, 'lt': 0, 'rt': 0};
    await input.setLocalGamepadInput(true);
    input.hardware(tap);
    await Future<void>.delayed(Duration.zero);
    expect(binding.pads, isEmpty);
    await input.setLocalGamepadInput(false);
    input.hardware(tap);
    await Future<void>.delayed(Duration.zero);
    expect(binding.pads.single['buttons'], 4096);
    expect(focus, [true, false]);
  });

  test('Overlapping controls release a key only after its final owner',
      () async {
    final control = PersonalControl(label: '保存', kind: 'key', action: 'Ctrl+S');
    await input.press('finger-1', control, true);
    await input.press('finger-2', control, true);
    await input.press('finger-1', control, false);
    expect(binding.keys, [('VK_CONTROL', true), ('VK_S', true)]);
    await input.press('finger-2', control, false);
    expect(binding.keys, [
      ('VK_CONTROL', true),
      ('VK_S', true),
      ('VK_S', false),
      ('VK_CONTROL', false)
    ]);
  });

  test('Cancelling a macro releases its keys and prevents later actions',
      () async {
    final run = input.runMacro(PersonalMacro('测试', [
      PersonalMacroStep('key', 'W', 100),
      PersonalMacroStep('key', 'E', 50)
    ]));
    await Future<void>.delayed(Duration.zero);
    expect(binding.keys, [('VK_W', true)]);
    await input.releaseAll();
    expect(binding.keys.last, ('VK_W', false));
    await run;
    expect(binding.keys.where((event) => event.$1 == 'VK_E'), isEmpty);
    expect(binding.pads, isEmpty);
  });

  test('外接手柄占用首个槽位时键盘宏仍可正常完成', () async {
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(
        PersonalRemoteChannel.channel, (_) async => null);
    addTearDown(() =>
        messenger.setMockMethodCallHandler(PersonalRemoteChannel.channel, null));
    input.hardware({
      'device': 7,
      'buttons': 4096,
      'lx': 0,
      'ly': 0,
      'rx': 0,
      'ry': 0,
      'lt': 0,
      'rt': 0,
    });
    await input.runMacro(
        PersonalMacro('按键', [PersonalMacroStep('key', 'W', 0)]));
    expect(binding.keys, [('VK_W', true), ('VK_W', false)]);
    expect(binding.pads.single['buttons'], 4096);
    expect(input.error, isNull);
  });

  test('Physical keys go only to the focused session and share touch holds',
      () async {
    input.ffi.ffiModel.pi.platform = 'Windows';
    binding.supportsMap = true;
    const w = KeyDownEvent(
      physicalKey: PhysicalKeyboardKey.keyW,
      logicalKey: LogicalKeyboardKey.keyW,
      timeStamp: Duration.zero,
    );
    const shift = KeyDownEvent(
      physicalKey: PhysicalKeyboardKey.shiftLeft,
      logicalKey: LogicalKeyboardKey.shiftLeft,
      timeStamp: Duration.zero,
    );

    expect(input.handleHardwareKey(w, remoteFocused: false), isFalse);
    expect(binding.keys, isEmpty);
    expect(input.handleHardwareKey(w, remoteFocused: true), isTrue);
    await input.setScanKey('touch-w', PhysicalKeyboardKey.keyW, true);
    expect(input.handleHardwareKey(shift, remoteFocused: true), isTrue);
    await input.press(
      'fire',
      PersonalControl(label: '射击', kind: 'mouse', action: 'left'),
      true,
    );
    final canvasClick = <String, dynamic>{'type': 'down'};
    input.addMouseModifiers(canvasClick);
    expect(canvasClick['shift'], 'true');
    expect(binding.mouse.single['shift'], 'true');
    expect(binding.keys, [('hid:26', true), ('hid:225', true)]);

    await input.releaseHardwareKeys();
    expect(binding.keys, [
      ('hid:26', true),
      ('hid:225', true),
      ('hid:225', false),
    ]);
    await input.setScanKey('touch-w', PhysicalKeyboardKey.keyW, false);
    expect(binding.keys.last, ('hid:26', false));
    input.active = false;
    expect(input.handleHardwareKey(w, remoteFocused: true), isFalse);
  });

  testWidgets('Screen keys stay down together until release or panel removal',
      (tester) async {
    final panelInput = PersonalInputController(_InputSession());
    addTearDown(panelInput.dispose);
    panelInput.ffi.ffiModel.pi.platform = 'Windows';
    binding.supportsMap = true;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: PersonalKeyboardPanel(controller: panelInput, onClose: () {}),
      ),
    ));
    final w =
        await tester.startGesture(tester.getCenter(find.text('W')), pointer: 1);
    final shift = await tester
        .startGesture(tester.getCenter(find.text('Shift').first), pointer: 2);
    await tester.pump(const Duration(milliseconds: 500));
    expect(binding.keys, [('hid:26', true), ('hid:225', true)]);
    await w.up();
    await tester.pump();
    expect(binding.keys.last, ('hid:26', false));
    await tester.pumpWidget(const SizedBox.shrink());
    expect(binding.keys.last, ('hid:225', false));
    await shift.cancel();
  });

  testWidgets('Dedicated keyboard action opens the panel on a compact screen',
      (tester) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(320, 640);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    final panelInput = PersonalInputController(_InputSession());
    addTearDown(panelInput.dispose);
    panelInput.ffi.ffiModel.pi.platform = 'Windows';
    binding.supportsMap = true;
    var open = false;
    var systemKeyboardOpens = 0;

    await tester.pumpWidget(MaterialApp(
      theme: ThemeData(useMaterial3: false),
      home: StatefulBuilder(builder: (context, setState) {
        return Scaffold(
          body: open
              ? Align(
                  alignment: Alignment.bottomCenter,
                  child: PersonalKeyboardPanel(
                    controller: panelInput,
                    onClose: () => setState(() => open = false),
                  ),
                )
              : const SizedBox.expand(),
          bottomNavigationBar: BottomAppBar(
            color: Colors.blue,
            child: PersonalKeyboardToolbar(
              otherActions: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  for (final icon in const [
                    Icons.clear,
                    Icons.tv,
                    Icons.touch_app,
                    Icons.message,
                    Icons.more_vert,
                  ])
                    IconButton(icon: Icon(icon), onPressed: () {}),
                ],
              ),
              systemKeyboard: IconButton(
                icon: const Icon(Icons.keyboard),
                onPressed: () => setState(() {
                  open = false;
                  systemKeyboardOpens++;
                }),
              ),
              collapse: IconButton(
                icon: const Icon(Icons.expand_more),
                onPressed: () {},
              ),
              open: open,
              onToggle: () => setState(() => open = !open),
            ),
          ),
        );
      }),
    ));

    final directKeyboard = find.text('按键直发');
    expect(directKeyboard.hitTestable(), findsOneWidget);
    expect(find.byIcon(Icons.more_vert).hitTestable(), findsOneWidget);
    await tester.tap(directKeyboard);
    await tester.pump();
    expect(find.byType(PersonalKeyboardPanel), findsOneWidget);
    expect(systemKeyboardOpens, 0);

    tester.view.physicalSize = const Size(500, 190);
    await tester.pump();
    await tester.tap(find.text('Esc').hitTestable());
    await tester.tap(find.text('PgDn').hitTestable());
    await tester.pump();
    expect(binding.keys, [
      ('hid:41', true),
      ('hid:41', false),
      ('hid:78', true),
      ('hid:78', false),
    ]);
    await tester.tap(find.byTooltip('收起按键直发').hitTestable());
    await tester.pump();
    expect(find.byType(PersonalKeyboardPanel), findsNothing);

    await tester.tap(directKeyboard);
    await tester.pump();
    await tester.tap(find.byIcon(Icons.keyboard).hitTestable());
    await tester.pump();
    expect(systemKeyboardOpens, 1);
    expect(find.byType(PersonalKeyboardPanel), findsNothing);
    expect(tester.takeException(), isNull);
  });

  test('A short gamepad tap reaches the remote as both press and release',
      () async {
    final control = PersonalControl(label: 'A', kind: 'pad', action: 'A');
    await input.press('finger', control, true);
    await input.press('finger', control, false);
    await input.releaseAll();
    expect(binding.pads.map((state) => state['buttons']).take(2), [4096, 0]);
    expect(binding.pads.last['connected'], isFalse);
    final saved = PersonalInputProfile.defaults().last.copy('副本');
    saved.controls.first.x = .4;
    expect(PersonalInputProfile.fromJson(saved.toJson()).controls.first.x, .4);
    expect(PersonalInputProfile.defaults().last.controls.first.x, isNot(.4));
  });
}
