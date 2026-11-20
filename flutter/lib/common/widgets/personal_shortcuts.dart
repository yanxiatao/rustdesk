import 'package:flutter/material.dart';

import '../../models/model.dart';
import '../../models/platform_model.dart';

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

Future<void> showPersonalOfficeShortcuts(
    BuildContext context, String id, FFI ffi) async {
  final saved = bind.mainGetPeerFlutterOptionSync(id: id, k: _option);
  final shortcuts = saved.isEmpty ? _defaults : saved.split(',');
  final picked = await showDialog<String>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('办公快捷键'),
      content: Wrap(
        spacing: 6,
        runSpacing: 4,
        children: [
          for (final shortcut in shortcuts)
            ActionChip(
                label: Text(shortcut),
                onPressed: () => Navigator.pop(context, shortcut)),
        ],
      ),
      actions: [
        TextButton(
            onPressed: () => Navigator.pop(context, 'edit'),
            child: const Text('编辑快捷键')),
      ],
    ),
  );
  if (!context.mounted || picked == null) return;
  if (picked == 'edit') {
    final editor = TextEditingController(text: shortcuts.join(', '));
    try {
      final accepted = await showDialog<bool>(
        context: context,
        builder: (context) => StatefulBuilder(
          builder: (context, setState) => AlertDialog(
            title: const Text('编辑此设备的快捷键'),
            content: TextField(
              controller: editor,
              onChanged: (_) => setState(() {}),
              decoration: const InputDecoration(hintText: 'Ctrl+S, Alt+Tab'),
            ),
            actions: [
              TextButton(
                onPressed: editor.text.trim().isEmpty ||
                        editor.text.split(',').length <= 16 &&
                            editor.text
                                .split(',')
                                .every((value) => _parse(value) != null)
                    ? () => Navigator.pop(context, true)
                    : null,
                child: const Text('保存'),
              ),
            ],
          ),
        ),
      );
      if (accepted == true) {
        bind.mainSetPeerFlutterOptionSync(
            id: id, k: _option, v: editor.text.trim());
      }
    } finally {
      editor.dispose();
    }
    return;
  }
  final pieces = _parse(picked);
  if (pieces == null || !ffi.ffiModel.keyboard || ffi.ffiModel.viewOnly) return;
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
