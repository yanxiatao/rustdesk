import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../models/personal_session.dart';

class PersonalKeyboardToolbar extends StatelessWidget {
  const PersonalKeyboardToolbar({
    super.key,
    required this.otherActions,
    required this.systemKeyboard,
    required this.collapse,
    required this.open,
    required this.onToggle,
  });

  final Widget otherActions;
  final Widget systemKeyboard;
  final Widget collapse;
  final bool open;
  final VoidCallback onToggle;

  @override
  Widget build(BuildContext context) => OverflowBar(
        alignment: MainAxisAlignment.spaceBetween,
        overflowAlignment: OverflowBarAlignment.center,
        children: [
          otherActions,
          Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              systemKeyboard,
              Tooltip(
                message: open ? '收起内置键盘' : '打开内置键盘（按键直发）',
                child: TextButton(
                  onPressed: onToggle,
                  style: TextButton.styleFrom(
                    foregroundColor: Colors.white,
                    backgroundColor: open ? Colors.white24 : null,
                    minimumSize: const Size(48, 48),
                    padding: const EdgeInsets.symmetric(horizontal: 8),
                  ),
                  child: const Text('按键直发'),
                ),
              ),
              collapse,
            ],
          ),
        ],
      );
}

class PersonalKeyboardPanel extends StatelessWidget {
  const PersonalKeyboardPanel({
    super.key,
    required this.controller,
    required this.onClose,
  });

  final PersonalInputController controller;
  final VoidCallback onClose;

  static const _rows = <List<(String, PhysicalKeyboardKey)>>[
    [
      ('Esc', PhysicalKeyboardKey.escape),
      ('F1', PhysicalKeyboardKey.f1),
      ('F2', PhysicalKeyboardKey.f2),
      ('F3', PhysicalKeyboardKey.f3),
      ('F4', PhysicalKeyboardKey.f4),
      ('F5', PhysicalKeyboardKey.f5),
      ('F6', PhysicalKeyboardKey.f6),
      ('F7', PhysicalKeyboardKey.f7),
      ('F8', PhysicalKeyboardKey.f8),
      ('F9', PhysicalKeyboardKey.f9),
      ('F10', PhysicalKeyboardKey.f10),
      ('F11', PhysicalKeyboardKey.f11),
      ('F12', PhysicalKeyboardKey.f12),
    ],
    [
      ('`', PhysicalKeyboardKey.backquote),
      ('1', PhysicalKeyboardKey.digit1),
      ('2', PhysicalKeyboardKey.digit2),
      ('3', PhysicalKeyboardKey.digit3),
      ('4', PhysicalKeyboardKey.digit4),
      ('5', PhysicalKeyboardKey.digit5),
      ('6', PhysicalKeyboardKey.digit6),
      ('7', PhysicalKeyboardKey.digit7),
      ('8', PhysicalKeyboardKey.digit8),
      ('9', PhysicalKeyboardKey.digit9),
      ('0', PhysicalKeyboardKey.digit0),
      ('-', PhysicalKeyboardKey.minus),
      ('=', PhysicalKeyboardKey.equal),
      ('⌫', PhysicalKeyboardKey.backspace),
    ],
    [
      ('Tab', PhysicalKeyboardKey.tab),
      ('Q', PhysicalKeyboardKey.keyQ),
      ('W', PhysicalKeyboardKey.keyW),
      ('E', PhysicalKeyboardKey.keyE),
      ('R', PhysicalKeyboardKey.keyR),
      ('T', PhysicalKeyboardKey.keyT),
      ('Y', PhysicalKeyboardKey.keyY),
      ('U', PhysicalKeyboardKey.keyU),
      ('I', PhysicalKeyboardKey.keyI),
      ('O', PhysicalKeyboardKey.keyO),
      ('P', PhysicalKeyboardKey.keyP),
      ('[', PhysicalKeyboardKey.bracketLeft),
      (']', PhysicalKeyboardKey.bracketRight),
      ('\\', PhysicalKeyboardKey.backslash),
    ],
    [
      ('Caps', PhysicalKeyboardKey.capsLock),
      ('A', PhysicalKeyboardKey.keyA),
      ('S', PhysicalKeyboardKey.keyS),
      ('D', PhysicalKeyboardKey.keyD),
      ('F', PhysicalKeyboardKey.keyF),
      ('G', PhysicalKeyboardKey.keyG),
      ('H', PhysicalKeyboardKey.keyH),
      ('J', PhysicalKeyboardKey.keyJ),
      ('K', PhysicalKeyboardKey.keyK),
      ('L', PhysicalKeyboardKey.keyL),
      (';', PhysicalKeyboardKey.semicolon),
      ("'", PhysicalKeyboardKey.quote),
      ('Enter', PhysicalKeyboardKey.enter),
    ],
    [
      ('Shift', PhysicalKeyboardKey.shiftLeft),
      ('Z', PhysicalKeyboardKey.keyZ),
      ('X', PhysicalKeyboardKey.keyX),
      ('C', PhysicalKeyboardKey.keyC),
      ('V', PhysicalKeyboardKey.keyV),
      ('B', PhysicalKeyboardKey.keyB),
      ('N', PhysicalKeyboardKey.keyN),
      ('M', PhysicalKeyboardKey.keyM),
      (',', PhysicalKeyboardKey.comma),
      ('.', PhysicalKeyboardKey.period),
      ('/', PhysicalKeyboardKey.slash),
      ('Shift', PhysicalKeyboardKey.shiftRight),
    ],
    [
      ('Ctrl', PhysicalKeyboardKey.controlLeft),
      ('Win', PhysicalKeyboardKey.metaLeft),
      ('Alt', PhysicalKeyboardKey.altLeft),
      ('空格', PhysicalKeyboardKey.space),
      ('Alt', PhysicalKeyboardKey.altRight),
      ('Ctrl', PhysicalKeyboardKey.controlRight),
      ('←', PhysicalKeyboardKey.arrowLeft),
      ('↑', PhysicalKeyboardKey.arrowUp),
      ('↓', PhysicalKeyboardKey.arrowDown),
      ('→', PhysicalKeyboardKey.arrowRight),
    ],
    [
      ('Ins', PhysicalKeyboardKey.insert),
      ('Del', PhysicalKeyboardKey.delete),
      ('Home', PhysicalKeyboardKey.home),
      ('End', PhysicalKeyboardKey.end),
      ('PgUp', PhysicalKeyboardKey.pageUp),
      ('PgDn', PhysicalKeyboardKey.pageDown),
    ],
  ];

  @override
  Widget build(BuildContext context) {
    return Material(
      elevation: 8,
      color: Theme.of(context).colorScheme.surface,
      child: SafeArea(
        top: false,
        child: LayoutBuilder(builder: (context, constraints) {
          final height = math.min(
              constraints.maxHeight, MediaQuery.sizeOf(context).height * .7);
          final headerHeight = math.min(48.0, height / 2);
          final remaining = height - headerHeight;
          final bottomPadding = math.min(3.0, remaining);
          final rowHeight =
              math.min(36.0, (remaining - bottomPadding) / _rows.length);
          return Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              SizedBox(
                height: headerHeight,
                child: Row(
                  children: [
                    const Expanded(
                      child: Padding(
                        padding: EdgeInsets.only(left: 12),
                        child: Text('按住按键可持续或组合输入'),
                      ),
                    ),
                    IconButton(
                      icon: const Icon(Icons.keyboard_hide),
                      tooltip: '收起按键直发',
                      onPressed: onClose,
                    ),
                  ],
                ),
              ),
              Padding(
                padding: EdgeInsets.fromLTRB(3, 0, 3, bottomPadding),
                child: Column(
                  children: [
                    for (final row in _rows)
                      SizedBox(
                        height: rowHeight,
                        child: Row(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            for (final (label, keyboardKey) in row)
                              Expanded(
                                flex: keyboardKey == PhysicalKeyboardKey.space
                                    ? 4
                                    : 1,
                                child: _TouchKey(
                                  label: label,
                                  keyboardKey: keyboardKey,
                                  controller: controller,
                                ),
                              ),
                          ],
                        ),
                      )
                  ],
                ),
              ),
            ],
          );
        }),
      ),
    );
  }
}

class _TouchKey extends StatefulWidget {
  const _TouchKey({
    required this.label,
    required this.keyboardKey,
    required this.controller,
  });

  final String label;
  final PhysicalKeyboardKey keyboardKey;
  final PersonalInputController controller;

  @override
  State<_TouchKey> createState() => _TouchKeyState();
}

class _TouchKeyState extends State<_TouchKey> {
  final _pointers = <int>{};

  void _send(int pointer, bool down) {
    final source = 'screen-key:${identityHashCode(this)}:$pointer';
    unawaited(widget.controller.setScanKey(source, widget.keyboardKey, down));
  }

  void _release(int pointer) {
    if (_pointers.remove(pointer)) {
      _send(pointer, false);
      setState(() {});
    }
  }

  @override
  void dispose() {
    for (final pointer in _pointers) {
      _send(pointer, false);
    }
    _pointers.clear();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final locked = widget.keyboardKey == PhysicalKeyboardKey.capsLock &&
        widget.controller.screenCapsLock;
    final pressed = _pointers.isNotEmpty || locked;
    return Semantics(
      button: true,
      toggled: widget.keyboardKey == PhysicalKeyboardKey.capsLock ? locked : null,
      onTap: () {
        _send(-1, true);
        _send(-1, false);
      },
      child: Padding(
        padding: const EdgeInsets.all(1),
        child: Listener(
          behavior: HitTestBehavior.opaque,
          onPointerDown: (event) {
            _pointers.add(event.pointer);
            _send(event.pointer, true);
            setState(() {});
          },
          onPointerUp: (event) => _release(event.pointer),
          onPointerCancel: (event) => _release(event.pointer),
          child: Container(
            alignment: Alignment.center,
            decoration: BoxDecoration(
              color:
                  pressed ? colors.primaryContainer : colors.surfaceContainer,
              borderRadius: BorderRadius.circular(4),
            ),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 1),
              child: FittedBox(
                fit: BoxFit.scaleDown,
                child: Text(widget.label, style: const TextStyle(fontSize: 12)),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
