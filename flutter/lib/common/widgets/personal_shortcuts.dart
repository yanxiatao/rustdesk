import 'package:flutter/material.dart';

import '../../models/model.dart';
import '../../models/platform_model.dart';
import 'personal_device_fields.dart';

const _option = 'personal-office-shortcuts';
const _defaults = [
  'Ctrl+C',
  'Ctrl+V',
  'Ctrl+X',
  'Ctrl+A',
  'Ctrl+S',
  'Ctrl+Z',
  'Ctrl+F',
  'Alt+Tab',
  'Win+D'
];
const _keys = [
  'tab',
  'return',
  'escape',
  'backspace',
  'delete',
  'home',
  'end',
  'left',
  'right',
  'up',
  'down',
  'space'
];

List<String>? _parse(String value) {
  final pieces = value.toLowerCase().split('+').map((s) => s.trim()).toList();
  if (pieces.isEmpty || pieces.toSet().length != pieces.length) return null;
  final key = pieces.last;
  if (!RegExp(r'^[a-z0-9]$|^f([1-9]|1[0-2])$').hasMatch(key) &&
      !_keys.contains(key)) return null;
  if (pieces
      .take(pieces.length - 1)
      .any((value) => !const ['ctrl', 'alt', 'shift', 'win'].contains(value))) {
    return null;
  }
  return pieces;
}

List<String> loadPersonalOfficeShortcuts(String id) {
  final saved = bind.mainGetPeerFlutterOptionSync(id: id, k: _option);
  return saved.isEmpty
      ? _defaults
      : saved.split(',').map((s) => s.trim()).toList();
}

Future<List<String>?> editPersonalOfficeShortcuts(
    BuildContext context, String id, List<String> shortcuts) async {
  final values = await showPersonalDeviceFields(
    context,
    '编辑此设备的快捷键',
    [('按键组合，用逗号分隔', shortcuts.join(', '))],
    validateField: (_, value) {
      if (value.isEmpty) return null;
      final items = value.split(',');
      if (items.length > 16) return '最多设置 16 个快捷键';
      if (items.any((item) => _parse(item) == null)) {
        return '请输入有效组合，例如 Ctrl+S 或 Alt+Tab';
      }
      return null;
    },
  );
  if (values == null || !context.mounted) return null;
  final value = values.single;
  bind.mainSetPeerFlutterOptionSync(id: id, k: _option, v: value);
  return loadPersonalOfficeShortcuts(id);
}

Future<void> sendPersonalOfficeShortcut(
    String id, String shortcut, FFI ffi) async {
  if (ffi.closed ||
      ffi.id != id ||
      !ffi.ffiModel.keyboard ||
      ffi.ffiModel.viewOnly) return;
  final pieces = _parse(shortcut);
  if (pieces == null) {
    debugPrint('Invalid stored office shortcut: $shortcut');
    return;
  }
  final key = pieces.last;
  final name = {
        'tab': 'Tab',
        'return': 'Return',
        'escape': 'Escape',
        'backspace': 'BackSpace',
        'delete': 'Delete',
        'home': 'Home',
        'end': 'End',
        'left': 'Left',
        'right': 'Right',
        'up': 'Up',
        'down': 'Down',
        'space': 'space',
      }[key] ??
      (key.length > 1 ? key.toUpperCase() : key);
  await bind.sessionInputKey(
    sessionId: ffi.sessionId,
    name: name,
    down: false,
    press: true,
    ctrl: pieces.contains('ctrl'),
    alt: pieces.contains('alt'),
    shift: pieces.contains('shift'),
    command: pieces.contains('win'),
  );
}

class PersonalOfficeShortcutBar extends StatelessWidget {
  const PersonalOfficeShortcutBar({
    super.key,
    required this.shortcuts,
    required this.onPressed,
    required this.onEdit,
    required this.onClose,
  });

  final List<String> shortcuts;
  final ValueChanged<String> onPressed;
  final VoidCallback onEdit;
  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) => Material(
        color: Theme.of(context).colorScheme.surfaceContainer,
        child: Row(
          children: [
            Expanded(
              child: SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                padding: const EdgeInsets.symmetric(horizontal: 8),
                child: Row(
                  children: [
                    for (final shortcut in shortcuts)
                      Padding(
                        padding: const EdgeInsets.only(right: 6),
                        child: ActionChip(
                          label: Text(shortcut),
                          onPressed: () => onPressed(shortcut),
                        ),
                      ),
                  ],
                ),
              ),
            ),
            IconButton(
              tooltip: '编辑办公快捷键',
              icon: const Icon(Icons.edit_outlined),
              onPressed: onEdit,
            ),
            IconButton(
              tooltip: '收起办公快捷键',
              icon: const Icon(Icons.close),
              onPressed: onClose,
            ),
          ],
        ),
      );
}
