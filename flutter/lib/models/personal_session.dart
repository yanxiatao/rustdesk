import 'dart:async';
import 'dart:convert';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import '../common.dart' show SessionID, isAndroid;
import '../consts.dart';
import 'model.dart';
import 'platform_model.dart';
import '../utils/personal_remote.dart';
import '../utils/relative_mouse_accumulator.dart';

final personalSessionEvents =
    StreamController<(SessionID, Map<String, dynamic>)>.broadcast(sync: true);

void dispatchPersonalSessionEvent(SessionID id, String raw) {
  try {
    personalSessionEvents.add((id, jsonDecode(raw) as Map<String, dynamic>));
  } catch (error) {
    debugPrint('Invalid personal session event: $error');
  }
}

const gamepadButtons = <String, int>{
  '↑': 1,
  '↓': 2,
  '←': 4,
  '→': 8,
  'Start': 16,
  'Back': 32,
  'LS': 64,
  'RS': 128,
  'LB': 256,
  'RB': 512,
  'A': 4096,
  'B': 8192,
  'X': 16384,
  'Y': 32768,
};

List<String> inputKeys(String action) {
  final keys = action.split('+').map((key) => key.trim()).toList();
  const aliases = {
    'ctrl': 'VK_CONTROL',
    'alt': 'VK_MENU',
    'shift': 'VK_SHIFT',
    'win': 'Meta',
    'enter': 'VK_RETURN',
    'return': 'VK_RETURN',
    'esc': 'VK_ESCAPE',
    'escape': 'VK_ESCAPE',
    'space': 'VK_SPACE',
    'tab': 'VK_TAB',
    'backspace': 'VK_BACK',
    'delete': 'VK_DELETE',
    'home': 'VK_HOME',
    'end': 'VK_END',
    'left': 'VK_LEFT',
    'right': 'VK_RIGHT',
    'up': 'VK_UP',
    'down': 'VK_DOWN',
    'pageup': 'VK_PRIOR',
    'pagedown': 'VK_NEXT'
  };
  final result = keys
      .map((key) => aliases[key.toLowerCase()] ?? 'VK_${key.toUpperCase()}')
      .toList();
  if (keys.any((key) => key.isEmpty) ||
      result.toSet().length != result.length) {
    throw const FormatException('请输入有效按键或组合，例如 W、Space、Ctrl+S');
  }
  for (final key in keys) {
    if (!RegExp(
            r'^[A-Za-z0-9]$|^F([1-9]|1[0-2])$|^(Ctrl|Alt|Shift|Win|Enter|Esc|Space|Tab|Return|Escape|BackSpace|Delete|Home|End|Left|Right|Up|Down|PageUp|PageDown)$',
            caseSensitive: false)
        .hasMatch(key)) {
      throw FormatException('不支持的按键：$key');
    }
  }
  return result;
}

class PersonalControl {
  PersonalControl(
      {required this.label,
      required this.kind,
      required this.action,
      this.x = .75,
      this.y = .7,
      this.size = 64,
      this.opacity = .65});
  String label;
  String kind;
  String action;
  double x, y, size, opacity;
  Map<String, dynamic> toJson() => {
        'label': label,
        'kind': kind,
        'action': action,
        'x': x,
        'y': y,
        'size': size,
        'opacity': opacity
      };
  factory PersonalControl.fromJson(Map<String, dynamic> value) {
    final control = PersonalControl(
        label: value['label'] as String,
        kind: value['kind'] as String,
        action: value['action'] as String,
        x: (value['x'] as num).toDouble(),
        y: (value['y'] as num).toDouble(),
        size: (value['size'] as num).toDouble(),
        opacity: (value['opacity'] as num).toDouble());
    if (!['key', 'mouse', 'pad', 'joystick', 'look', 'macro']
            .contains(control.kind) ||
        !control.x.isFinite ||
        !control.y.isFinite ||
        !control.size.isFinite ||
        !control.opacity.isFinite ||
        control.x < 0 ||
        control.x > 1 ||
        control.y < 0 ||
        control.y > 1 ||
        control.size < 32 ||
        control.size > 180 ||
        control.opacity < .1 ||
        control.opacity > 1) {
      throw const FormatException('触控布局数据无效');
    }
    control.validateAction();
    return control;
  }
  void validateAction() {
    if (kind == 'key') inputKeys(action);
    if (kind == 'mouse' && !['left', 'right', 'wheel'].contains(action)) {
      throw const FormatException('无效鼠标按钮');
    }
    if (kind == 'pad' &&
        !gamepadButtons.containsKey(action) &&
        !['LT', 'RT'].contains(action)) throw const FormatException('无效手柄按钮');
    if (kind == 'joystick' && !['WASD', 'left', 'right'].contains(action)) {
      throw const FormatException('无效摇杆');
    }
  }
}

class PersonalMacroStep {
  PersonalMacroStep(this.kind, this.action, this.duration);
  final String kind, action;
  final int duration;
  Map<String, dynamic> toJson() =>
      {'kind': kind, 'action': action, 'duration': duration};
  factory PersonalMacroStep.fromJson(Map<String, dynamic> value) {
    final step = PersonalMacroStep(value['kind'] as String,
        value['action'] as String, value['duration'] as int);
    if (!['key', 'mouse', 'pad', 'wait'].contains(step.kind) ||
        step.duration < 0 ||
        step.duration > 60000) throw const FormatException('宏动作或时长无效');
    if (step.kind != 'wait') {
      PersonalControl(label: '', kind: step.kind, action: step.action)
          .validateAction();
    }
    return step;
  }
}

class PersonalMacro {
  PersonalMacro(this.name, this.steps, {this.repeat = 1});
  String name;
  List<PersonalMacroStep> steps;
  int repeat;
  Map<String, dynamic> toJson() => {
        'name': name,
        'repeat': repeat,
        'steps': steps.map((step) => step.toJson()).toList()
      };
  factory PersonalMacro.fromJson(Map<String, dynamic> value) {
    final repeat = value['repeat'] as int;
    if (repeat < 1 || repeat > 100) throw const FormatException('重复次数须为 1–100');
    return PersonalMacro(
        value['name'] as String,
        (value['steps'] as List)
            .map((step) =>
                PersonalMacroStep.fromJson(Map<String, dynamic>.from(step)))
            .toList(),
        repeat: repeat);
  }
}

class PersonalInputProfile {
  PersonalInputProfile(this.name, this.controls, this.macros);
  String name;
  List<PersonalControl> controls;
  List<PersonalMacro> macros;
  Map<String, dynamic> toJson() => {
        'name': name,
        'controls': controls.map((control) => control.toJson()).toList(),
        'macros': macros.map((macro) => macro.toJson()).toList()
      };
  factory PersonalInputProfile.fromJson(Map<String, dynamic> value) =>
      PersonalInputProfile(
          value['name'] as String,
          (value['controls'] as List)
              .map((control) =>
                  PersonalControl.fromJson(Map<String, dynamic>.from(control)))
              .toList(),
          (value['macros'] as List)
              .map((macro) =>
                  PersonalMacro.fromJson(Map<String, dynamic>.from(macro)))
              .toList());
  PersonalInputProfile copy(String newName) =>
      PersonalInputProfile.fromJson(toJson())..name = newName;
  static List<PersonalInputProfile> defaults() => [
        PersonalInputProfile('键鼠游戏', [
          PersonalControl(
              label: '移动',
              kind: 'joystick',
              action: 'WASD',
              x: .12,
              y: .72,
              size: 120),
          PersonalControl(
              label: '视角',
              kind: 'look',
              action: '',
              x: .72,
              y: .38,
              size: 150,
              opacity: .2),
          PersonalControl(
              label: '跳跃', kind: 'key', action: 'Space', x: .84, y: .78),
          PersonalControl(
              label: '交互', kind: 'key', action: 'E', x: .72, y: .74),
          PersonalControl(
              label: '射击', kind: 'mouse', action: 'left', x: .85, y: .55),
          PersonalControl(
              label: '瞄准', kind: 'mouse', action: 'right', x: .9, y: .35),
        ], []),
        PersonalInputProfile('Xbox 手柄', [
          PersonalControl(
              label: '左摇杆',
              kind: 'joystick',
              action: 'left',
              x: .12,
              y: .72,
              size: 120),
          PersonalControl(
              label: '右摇杆',
              kind: 'joystick',
              action: 'right',
              x: .68,
              y: .7,
              size: 110),
          for (final entry in [
            ('A', .85, .78),
            ('B', .93, .62),
            ('X', .77, .62),
            ('Y', .85, .46),
            ('LB', .12, .2),
            ('RB', .85, .2),
            ('Start', .55, .15),
            ('Back', .45, .15)
          ])
            PersonalControl(
                label: entry.$1,
                kind: 'pad',
                action: entry.$1,
                x: entry.$2,
                y: entry.$3),
        ], []),
      ];
}

class PersonalInputController extends ChangeNotifier {
  PersonalInputController(this.ffi) {
    ffi.ffiModel.addListener(_permissionChanged);
    _events = personalSessionEvents.stream.listen((event) {
      if (event.$1 != ffi.sessionId) return;
      final data = event.$2;
      if (data['type'] == 'error') {
        error = data['message'].toString();
        if (data.containsKey('index')) {
          nativeEnabled = false;
          unawaited(releaseAll());
        }
        notifyListeners();
      } else if (data['type'] == 'rumble') {
        unawaited(PersonalRemoteChannel.channel
            .invokeMethod<void>('rumble', data)
            .catchError((Object error) {
          report(error);
        }));
      }
    });
  }
  final FFI ffi;
  late final StreamSubscription<(SessionID, Map<String, dynamic>)> _events;
  final _lookDelta = RelativeMouseAccumulator();
  final _held = <String, Set<String>>{};
  final _hardwareKeys = <PhysicalKeyboardKey, String>{};
  final _hardwareScanKeys = <String>{};
  final _physicalSlots = <int, int>{};
  final _padStates = <int, Map<String, dynamic>>{};
  final _dirtyPads = <int>{};
  final _padButtons = <String, Set<int>>{};
  final _padAxes = <String, (String, double, double)>{};
  Future<void> _pending = Future.value();
  Timer? _padTimer;
  int _macroGeneration = 0;
  bool _disposed = false;
  bool nativeEnabled = true;
  bool _localGamepadInput = false;
  bool active = true;
  bool macroRunning = false;
  bool _screenCapsLock = false;
  bool get screenCapsLock => _screenCapsLock;
  String? error;
  void clearError() {
    error = null;
    notifyListeners();
  }

  void _permissionChanged() {
    if (!allowed && (_held.isNotEmpty || _padStates.isNotEmpty || macroRunning))
      unawaited(releaseAll());
  }

  bool get allowed =>
      active && !ffi.closed && ffi.ffiModel.keyboard && !ffi.ffiModel.viewOnly;

  bool get scanCodesAvailable =>
      ffi.ffiModel.pi.platform == kPeerPlatformWindows &&
      bind.sessionIsKeyboardModeSupported(sessionId: ffi.sessionId, mode: kKeyMapMode);

  void report(Object failure) {
    debugPrint('Personal input: $failure');
    if (!_disposed) {
      error = failure.toString();
      notifyListeners();
    }
  }

  Future<void> _enqueue(Future<void> Function() send) {
    _pending = _pending.then((_) => send()).catchError((Object failure) {
      report(failure);
    });
    return _pending;
  }

  Future<void> command(Map<String, dynamic> value) =>
      _enqueue(() => bind.sessionSetFlutterOption(
          sessionId: ffi.sessionId,
          k: 'personal-session-command',
          v: jsonEncode(value)));
  Future<void> _key(String name, bool down) => bind.sessionInputKey(
      sessionId: ffi.sessionId,
      name: name,
      down: down,
      press: false,
      alt: false,
      ctrl: false,
      shift: false,
      command: false);

  Future<void> _emit(String action, bool down, bool hardware,
      {Set<String> held = const {}}) async {
    if (action.startsWith('mouse:')) {
      final message = <String, dynamic>{
        'type': down ? 'down' : 'up',
        'buttons': action.substring(6),
        'x': '0',
        'y': '0',
      };
      if (down) _addMouseModifiers(message, held);
      await bind.sessionSendMouse(
          sessionId: ffi.sessionId, msg: jsonEncode(message));
    } else if (hardware) {
      final locks = HardwareKeyboard.instance.lockModesEnabled;
      await bind.sessionHandleFlutterKeyEvent(
        sessionId: ffi.sessionId,
        character: '',
        usbHid: int.parse(action.substring(4)),
        lockModes: (locks.contains(KeyboardLockMode.capsLock) ? 1 << 1 : 0) |
            (locks.contains(KeyboardLockMode.numLock) ? 1 << 2 : 0),
        downOrUp: down,
      );
    } else if (action.startsWith('hid:')) {
      final name = _screenCapsLock ? '$action:caps' : action;
      if (down && action == _scanKey(PhysicalKeyboardKey.capsLock.usbHidUsage)) {
        _screenCapsLock = !_screenCapsLock;
        if (!_disposed) notifyListeners();
      }
      await _key(name, down);
    } else {
      await _key(action, down);
    }
  }

  static String _scanKey(int hid) => 'hid:${hid & 0xFFFF}';

  static final _namedScanKeys = <String, String>{
    for (final entry in physicalKeyMap.entries)
      if (entry.key >> 16 == 0x07) entry.value: _scanKey(entry.key),
    'VK_ENTER': _scanKey(PhysicalKeyboardKey.enter.usbHidUsage),
    'VK_RETURN': _scanKey(PhysicalKeyboardKey.enter.usbHidUsage),
  };

  void addMouseModifiers(Map<String, dynamic> message) =>
      _addMouseModifiers(message, _held.values.expand((keys) => keys).toSet());

  void _addMouseModifiers(Map<String, dynamic> message, Set<String> held) {
    bool modifier(PhysicalKeyboardKey left, PhysicalKeyboardKey right) =>
        held.contains(physicalKeyMap[left.usbHidUsage]) ||
        held.contains(physicalKeyMap[right.usbHidUsage]) ||
        held.contains(_scanKey(left.usbHidUsage)) ||
        held.contains(_scanKey(right.usbHidUsage));
    if (modifier(PhysicalKeyboardKey.controlLeft, PhysicalKeyboardKey.controlRight)) {
      message['ctrl'] = 'true';
    }
    if (modifier(PhysicalKeyboardKey.shiftLeft, PhysicalKeyboardKey.shiftRight)) {
      message['shift'] = 'true';
    }
    if (modifier(PhysicalKeyboardKey.altLeft, PhysicalKeyboardKey.altRight)) {
      message['alt'] = 'true';
    }
    if (modifier(PhysicalKeyboardKey.metaLeft, PhysicalKeyboardKey.metaRight)) {
      message['command'] = 'true';
    }
  }

  String _gameKey(String name) =>
      _namedScanKeys[name] ?? (throw FormatException('无法映射游戏按键：$name'));

  Future<void> setScanKey(String source, PhysicalKeyboardKey key, bool down) =>
      setKeys(source, down ? {_scanKey(key.usbHidUsage)} : {});

  bool handleHardwareKey(KeyEvent event, {required bool remoteFocused}) {
    if (!remoteFocused || !allowed || !scanCodesAvailable) return false;
    final physical = event.physicalKey;
    final source = 'keyboard:${physical.usbHidUsage}';
    if (event is KeyUpEvent) {
      if (_hardwareKeys.remove(physical) == null) return false;
      unawaited(setKeys(source, {}));
      return true;
    }
    if (event is KeyRepeatEvent) {
      final key = _hardwareKeys[physical];
      if (key == null) return false;
      if (_hardwareScanKeys.contains(key)) {
        unawaited(_enqueue(() async {
          if (allowed) await _emit(key, true, true);
        }));
      }
      return true;
    }
    if (event is! KeyDownEvent || event.synthesized) return true;
    final usage = physical.usbHidUsage;
    final key = (usage >> 16) == 0x07
        ? _scanKey(usage)
        : _namedScanKeys[logicalKeyMap[event.logicalKey.keyId]];
    if (key == null) return false;
    _hardwareKeys[physical] = key;
    unawaited(setKeys(source, {key}, hardware: true));
    return true;
  }

  Future<void> releaseHardwareKeys() {
    final sources = _hardwareKeys.keys.map((key) => 'keyboard:${key.usbHidUsage}').toList();
    _hardwareKeys.clear();
    return Future.wait([for (final source in sources) setKeys(source, {})]);
  }

  Future<void> setKeys(String source, Set<String> keys, {bool hardware = false}) {
    if (!allowed && keys.isNotEmpty) return Future.value();
    final previous = _held[source] ?? <String>{};
    final before = _held.values.expand((keys) => keys).toSet();
    if (keys.isEmpty) {
      _held.remove(source);
    } else {
      _held[source] = keys;
    }
    final after = _held.values.expand((keys) => keys).toSet();
    final released = [
      for (final key in previous.difference(after).toList().reversed)
        (key, _hardwareScanKeys.remove(key)),
    ];
    final pressed = keys.difference(before);
    if (hardware) _hardwareScanKeys.addAll(pressed);
    return _enqueue(() async {
      for (final key in released) {
        await _emit(key.$1, false, key.$2, held: after);
      }
      for (final key in pressed) {
        if (!allowed) return;
        await _emit(key, true, hardware, held: after);
      }
    });
  }

  Future<void> press(String source, PersonalControl control, bool down) async {
    if (down && !allowed) return;
    if (control.kind == 'key') {
      final keys = down ? inputKeys(control.action) : const <String>[];
      await setKeys(source,
          scanCodesAvailable ? keys.map(_gameKey).toSet() : keys.toSet());
    }
    if (control.kind == 'mouse') {
      await setKeys(source, down ? {'mouse:${control.action}'} : {});
    }
    if (control.kind == 'pad') {
      if (down) {
        _padButtons[source] = {
          if (gamepadButtons.containsKey(control.action))
            gamepadButtons[control.action]!,
          if (control.action == 'LT') 65536,
          if (control.action == 'RT') 131072
        };
      } else {
        _padButtons.remove(source);
      }
      _updateTouchPad();
    }
  }

  Future<void> stick(String source, String action, double x, double y) async {
    if (!allowed && (x != 0 || y != 0)) return;
    if (action == 'WASD') {
      final keys = {
        if (x < -.25) 'VK_A',
        if (x > .25) 'VK_D',
        if (y < -.25) 'VK_W',
        if (y > .25) 'VK_S'
      };
      await setKeys(source,
          scanCodesAvailable ? keys.map(_gameKey).toSet() : keys);
    } else {
      if (x == 0 && y == 0) {
        _padAxes.remove(source);
      } else {
        _padAxes[source] = (action, x, y);
      }
      _updateTouchPad();
    }
  }

  void endLook() => _lookDelta.reset();

  void look(double dx, double dy) {
    if (!allowed) return;
    final delta = _lookDelta.add(dx, dy, maxDelta: 0);
    if (delta == null) return;
    unawaited(_enqueue(() => bind.sessionSendMouse(
        sessionId: ffi.sessionId,
        msg: jsonEncode({
          'type': 'move_relative',
          'x': delta.x.toString(),
          'y': delta.y.toString()
        }))));
  }

  Map<String, dynamic> _neutral(int slot) => {
        'op': 'gamepad',
        'index': slot,
        'connected': true,
        'buttons': 0,
        'lx': 0,
        'ly': 0,
        'rx': 0,
        'ry': 0,
        'lt': 0,
        'rt': 0
      };
  void _updateTouchPad() {
    if (_padButtons.isEmpty && _padAxes.isEmpty && !_padStates.containsKey(0)) {
      return;
    }
    if (_physicalSlots.containsValue(0)) {
      report(StateError('请先断开占用第一个槽位的外接手柄'));
      return;
    }
    final state = _neutral(0);
    final buttons = _padButtons.values
        .expand((buttons) => buttons)
        .fold(0, (int value, int button) => value | button);
    state['buttons'] = buttons & 65535;
    state['lt'] = buttons & 65536 == 0 ? 0 : 255;
    state['rt'] = buttons & 131072 == 0 ? 0 : 255;
    for (final axis in _padAxes.values) {
      final side = axis.$1 == 'left' ? 'l' : 'r';
      state['${side}x'] = (axis.$2 * 32767).round();
      state['${side}y'] = (-axis.$3 * 32767).round();
    }
    _queuePad(0, state);
  }

  void _queuePad(int slot, Map<String, dynamic> state) {
    if (!nativeEnabled || !active) return;
    final previous = _padStates[slot];
    if (mapEquals(previous, state)) return;
    final edge = ['buttons', 'lt', 'rt']
        .any((key) => (previous?[key] ?? 0) != state[key]);
    if (edge) {
      if (_dirtyPads.remove(slot) && previous != null) {
        unawaited(command(previous));
      }
      _padStates[slot] = state;
      unawaited(command(state));
      return;
    }
    _padStates[slot] = state;
    _dirtyPads.add(slot);
    _padTimer ??= Timer(const Duration(milliseconds: 8), () {
      _padTimer = null;
      for (final index in _dirtyPads.toList()) {
        unawaited(command(_padStates[index]!));
      }
      _dirtyPads.clear();
    });
  }

  Future<void> setLocalGamepadInput(bool editing) async {
    if (_localGamepadInput == editing) return;
    _localGamepadInput = editing;
    try {
      await PersonalRemoteChannel.channel.invokeMethod<void>('local_input', editing);
    } catch (error) {
      report(error);
    }
  }

  void hardware(Map<String, dynamic> data) {
    if (!allowed || !nativeEnabled || _localGamepadInput) return;
    final device = data['device'] as int;
    if (data['removed'] == true) {
      final slot = _physicalSlots.remove(device);
      if (slot != null) {
        _padStates.remove(slot);
        _dirtyPads.remove(slot);
        unawaited(command(_neutral(slot)..['connected'] = false));
      }
      return;
    }
    var slot = _physicalSlots[device];
    if (slot == null) {
      final slots = [0, 1, 2, 3].where((index) =>
          !_physicalSlots.containsValue(index) &&
          !_padStates.containsKey(index));
      if (slots.isEmpty) {
        report(StateError('四个手柄槽位已用完'));
        return;
      }
      slot = slots.first;
      _physicalSlots[device] = slot;
      unawaited(PersonalRemoteChannel.channel.invokeMethod<void>(
          'slot', {'device': device, 'index': slot}).catchError((Object error) {
        report(error);
      }));
    }
    _queuePad(slot, {
      ..._neutral(slot),
      for (final key in ['buttons', 'lx', 'ly', 'rx', 'ry', 'lt', 'rt'])
        key: data[key] as int
    });
  }

  Future<void> runMacro(PersonalMacro macro) async {
    if (!allowed || macroRunning) return;
    final generation = ++_macroGeneration;
    final source = 'macro-$generation';
    macroRunning = true;
    notifyListeners();
    try {
      for (var repeat = 0; repeat < macro.repeat; repeat++) {
        for (final step in macro.steps) {
          if (generation != _macroGeneration || !allowed) return;
          final control =
              PersonalControl(label: '', kind: step.kind, action: step.action);
          if (step.kind != 'wait') await press(source, control, true);
          await Future<void>.delayed(Duration(milliseconds: step.duration));
          if (step.kind != 'wait') await press(source, control, false);
        }
      }
    } catch (failure) {
      report(failure);
    } finally {
      await setKeys(source, {});
      if (_padButtons.remove(source) != null) {
        _updateTouchPad();
      }
      if (generation == _macroGeneration && !_disposed) {
        macroRunning = false;
        notifyListeners();
      }
    }
  }

  Future<void> releaseAll() async {
    endLook();
    ++_macroGeneration;
    macroRunning = false;
    if (!_disposed) notifyListeners();
    _padTimer?.cancel();
    _padTimer = null;
    _dirtyPads.clear();
    final slots = _padStates.keys.toList();
    _padStates.clear();
    _physicalSlots.clear();
    _padButtons.clear();
    _padAxes.clear();
    _hardwareKeys.clear();
    await Future.wait([
      for (final source in _held.keys.toList()) setKeys(source, {}),
    ]);
    for (final slot in slots) {
      await command(_neutral(slot)..['connected'] = false);
    }
    if (isAndroid) {
      try { await PersonalRemoteChannel.channel.invokeMethod<void>('reset'); }
      catch (failure) { report(failure); }
    }
  }

  @override
  void dispose() {
    ffi.ffiModel.removeListener(_permissionChanged);
    _disposed = true;
    active = false;
    unawaited(releaseAll());
    unawaited(_events.cancel());
    super.dispose();
  }
}
