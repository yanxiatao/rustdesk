import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;
import 'package:flutter/material.dart';
import '../../models/personal_session.dart';
import '../../models/platform_model.dart';
import '../../utils/personal_remote.dart';

class PersonalInputOverlay extends StatefulWidget {
  const PersonalInputOverlay(
      {super.key,
      required this.controller,
      required this.onClose,
      required this.onLayoutEditing,
      required this.withLocalKeyboard});
  final PersonalInputController controller;
  final VoidCallback onClose;
  final ValueChanged<bool> onLayoutEditing;
  final Future<T?> Function<T>(Future<T?> Function()) withLocalKeyboard;
  @override
  State<PersonalInputOverlay> createState() => _PersonalInputOverlayState();
}

class _PersonalInputOverlayState extends State<PersonalInputOverlay> {
  List<PersonalInputProfile> _profiles = [];
  int _selected = 0;
  bool _editing = false;
  bool _hardware = false;
  String? _loadError;
  PersonalInputProfile get _profile => _profiles[_selected];
  PersonalInputController get _input => widget.controller;
  @override
  void initState() {
    super.initState();
    try {
      final saved = bind.mainGetPeerFlutterOptionSync(
          id: _input.ffi.id, k: 'personal-input-profiles-v1');
      if (saved.isEmpty) {
        _profiles = PersonalInputProfile.defaults();
      } else {
        final data = jsonDecode(saved) as Map<String, dynamic>;
        _profiles = (data['profiles'] as List)
            .map((value) =>
                PersonalInputProfile.fromJson(Map<String, dynamic>.from(value)))
            .toList();
        _selected = data['selected'] as int;
        if (_profiles.isEmpty ||
            _selected < 0 ||
            _selected >= _profiles.length) {
          throw const FormatException('没有有效的输入方案');
        }
      }
    } catch (error) {
      _loadError = '无法读取输入方案：$error';
      debugPrint(_loadError);
    }
  }

  @override
  void dispose() {
    if (_editing) widget.onLayoutEditing(false);
    unawaited(_input.releaseAll());
    if (_hardware) {
      unawaited(PersonalRemoteChannel.channel.invokeMethod<void>('gamepad', false)
          .catchError((Object failure) { debugPrint('Failed to stop controller input: $failure'); }));
    }
    super.dispose();
  }

  Future<void> _save() async {
    try {
      bind.mainSetPeerFlutterOptionSync(
          id: _input.ffi.id,
          k: 'personal-input-profiles-v1',
          v: jsonEncode({
            'selected': _selected,
            'profiles': _profiles.map((value) => value.toJson()).toList()
          }));
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(const SnackBar(content: Text('输入方案已保存')));
      }
    } catch (error) {
      _input.report(error);
    }
  }

  Future<String?> _name(String title, String initial) {
    var text = initial;
    return showDialog<String>(
        context: context,
        builder: (context) => AlertDialog(
                title: Text(title),
                content: TextFormField(
                    initialValue: text,
                    onChanged: (value) => text = value,
                    autofocus: true,
                    decoration: const InputDecoration(labelText: '名称')),
                actions: [
                  TextButton(
                      onPressed: () => Navigator.pop(context),
                      child: const Text('取消')),
                  FilledButton(
                      onPressed: () {
                        if (text.trim().isNotEmpty) {
                          Navigator.pop(context, text.trim());
                        }
                      },
                      child: const Text('确定'))
                ]));
  }

  Future<void> _profileAction(String action) async {
    await _input.releaseAll();
    if (!mounted) return;
    await widget.withLocalKeyboard<void>(() async {
      if (!mounted) return;
      if (action == 'new' || action == 'copy' || action == 'rename') {
        final name = await _name(
            action == 'rename' ? '重命名方案' : '新建方案',
            action == 'copy'
                ? '${_profile.name} 副本'
                : action == 'rename'
                    ? _profile.name
                    : '');
        if (name == null || !mounted) return;
        setState(() {
          if (action == 'rename') {
            _profile.name = name;
          } else {
            _profiles.add(action == 'copy'
                ? _profile.copy(name)
                : PersonalInputProfile(name, [], []));
            _selected = _profiles.length - 1;
          }
        });
      } else if (action == 'delete') {
        final confirmed = await showDialog<bool>(
            context: context,
            builder: (context) =>
                AlertDialog(title: Text('删除“${_profile.name}”？'), actions: [
                  TextButton(
                      onPressed: () => Navigator.pop(context, false),
                      child: const Text('取消')),
                  FilledButton(
                      onPressed: () => Navigator.pop(context, true),
                      child: const Text('删除'))
                ]));
        if (confirmed == true && mounted) {
          setState(() {
            _profiles.removeAt(_selected);
            if (_profiles.isEmpty) _profiles = PersonalInputProfile.defaults();
            _selected = 0;
          });
        }
      } else if (action == 'macro') {
        await _editMacros();
      }
    });
  }

  Future<void> _editControl([PersonalControl? existing]) async {
    final control = existing == null
        ? PersonalControl(label: '按键', kind: 'key', action: 'Space')
        : PersonalControl.fromJson(existing.toJson());
    String? error;
    final accepted = await widget.withLocalKeyboard<String>(() {
      if (!mounted) return Future.value(null);
      return showDialog<String>(
        context: context,
        builder: (context) => StatefulBuilder(
            builder: (context, update) => AlertDialog(
                  title: Text(existing == null ? '添加控件' : '编辑控件'),
                  scrollable: true,
                  content: SizedBox(
                      width: 360,
                      child: Column(mainAxisSize: MainAxisSize.min, children: [
                        TextFormField(
                            initialValue: control.label,
                            onChanged: (value) => control.label = value,
                            decoration:
                                const InputDecoration(labelText: '显示名称')),
                        DropdownButtonFormField<String>(
                            value: control.kind,
                            decoration: const InputDecoration(labelText: '类型'),
                            items: const [
                              DropdownMenuItem(
                                  value: 'key', child: Text('按键 / 组合键')),
                              DropdownMenuItem(
                                  value: 'mouse', child: Text('鼠标按钮')),
                              DropdownMenuItem(
                                  value: 'pad', child: Text('Xbox 按钮')),
                              DropdownMenuItem(
                                  value: 'joystick', child: Text('摇杆')),
                              DropdownMenuItem(
                                  value: 'look', child: Text('相对鼠标视角')),
                              DropdownMenuItem(
                                  value: 'macro', child: Text('宏')),
                            ],
                            onChanged: (value) {
                              if (value != null) {
                                update(() {
                                  control.kind = value;
                                  control.action = {
                                    'key': 'Space',
                                    'mouse': 'left',
                                    'pad': 'A',
                                    'joystick': 'WASD',
                                    'look': '',
                                    'macro': _profile.macros.isEmpty
                                        ? ''
                                        : _profile.macros.first.name
                                  }[value]!;
                                });
                              }
                            }),
                        if (control.kind == 'key')
                          TextFormField(
                              initialValue: control.action,
                              onChanged: (value) => control.action = value,
                              decoration: const InputDecoration(
                                  labelText: '按键', hintText: 'W、Space、Ctrl+S')),
                        if (control.kind != 'key' && control.kind != 'look')
                          DropdownButtonFormField<String>(
                              value: control.action.isEmpty ? null : control.action,
                              decoration:
                                  const InputDecoration(labelText: '动作'),
                              items: (control.kind == 'mouse'
                                      ? ['left', 'right', 'wheel']
                                      : control.kind == 'pad'
                                          ? [...gamepadButtons.keys, 'LT', 'RT']
                                          : control.kind == 'joystick'
                                              ? ['WASD', 'left', 'right']
                                              : _profile.macros
                                                  .map((macro) => macro.name)
                                                  .toList())
                                  .map((value) => DropdownMenuItem(
                                      value: value, child: Text(value)))
                                  .toList(),
                              onChanged: (value) {
                                if (value != null) control.action = value;
                              }),
                        const SizedBox(height: 12),
                        Text('大小 ${control.size.round()}'),
                        Slider(
                            value: control.size,
                            min: 32,
                            max: 180,
                            onChanged: (value) =>
                                update(() => control.size = value)),
                        Text('不透明度 ${(control.opacity * 100).round()}%'),
                        Slider(
                            value: control.opacity,
                            min: .1,
                            max: 1,
                            onChanged: (value) =>
                                update(() => control.opacity = value)),
                        if (error != null)
                          Text(error!,
                              style: TextStyle(
                                  color: Theme.of(context).colorScheme.error)),
                      ])),
                  actions: [
                    if (existing != null)
                      TextButton(
                          onPressed: () => Navigator.pop(context, 'delete'),
                          child: const Text('删除')),
                    TextButton(
                        onPressed: () => Navigator.pop(context),
                        child: const Text('取消')),
                    FilledButton(
                        onPressed: () {
                          try {
                            control.label = control.label.trim();
                            control.action = control.action.trim();
                            if (control.label.isEmpty) {
                              throw const FormatException('请输入显示名称');
                            }
                            control.validateAction();
                            if (control.kind == 'macro' &&
                                !_profile.macros.any(
                                    (macro) => macro.name == control.action)) {
                              throw const FormatException('请先创建宏');
                            }
                            Navigator.pop(context, 'save');
                          } catch (failure) {
                            update(() => error = failure.toString());
                          }
                        },
                        child: const Text('确定'))
                  ],
                )));
    });
    if (!mounted) return;
    setState(() {
      if (accepted == 'delete') _profile.controls.remove(existing);
      if (accepted == 'save') {
        if (existing != null) {
          _profile.controls[_profile.controls.indexOf(existing)] = control;
        } else {
          _profile.controls.add(control);
        }
      }
    });
  }

  Future<void> _editMacros() async {
    await showDialog<void>(
        context: context,
        builder: (context) => StatefulBuilder(
            builder: (context, update) => AlertDialog(
                  title: const Text('宏'),
                  scrollable: true,
                  content: SizedBox(
                      width: 400,
                      child: Column(mainAxisSize: MainAxisSize.min, children: [
                        for (final macro in _profile.macros)
                          ListTile(
                              title: Text(macro.name),
                              subtitle: Text(
                                  '${macro.steps.length} 个动作，重复 ${macro.repeat} 次'),
                              onTap: () async {
                                final result = await showPersonalMacroEditor(
                                    context, macro,
                                    reservedNames: _profile.macros
                                        .where((item) => item != macro)
                                        .map((item) => item.name)
                                        .toSet());
                                if (result != null) {
                                  update(() {
                                    for (final control in _profile.controls) {
                                      if (control.kind == 'macro' &&
                                          control.action == macro.name)
                                        control.action = result.name;
                                    }
                                    _profile.macros[_profile.macros
                                        .indexOf(macro)] = result;
                                  });
                                }
                              },
                              trailing: IconButton(
                                  tooltip: '删除宏',
                                  icon: const Icon(Icons.delete_outline),
                                  onPressed: () => update(() {
                                        _profile.macros.remove(macro);
                                        _profile.controls.removeWhere(
                                            (control) =>
                                                control.kind == 'macro' &&
                                                control.action == macro.name);
                                      }))),
                        TextButton.icon(
                            onPressed: () async {
                              final result = await showPersonalMacroEditor(
                                  context, null,
                                  reservedNames: _profile.macros
                                      .map((item) => item.name)
                                      .toSet());
                              if (result != null) {
                                update(() => _profile.macros.add(result));
                              }
                            },
                            icon: const Icon(Icons.add),
                            label: const Text('新建宏')),
                      ])),
                  actions: [
                    TextButton(
                        onPressed: () => Navigator.pop(context),
                        child: const Text('完成'))
                  ],
                )));
    if (mounted) setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    if (_loadError != null) {
      return Align(
          alignment: Alignment.topCenter,
          child: Material(
              child: Row(children: [
            Expanded(child: Text(_loadError!)),
            IconButton(onPressed: widget.onClose, icon: const Icon(Icons.close))
          ])));
    }
    return AnimatedBuilder(
        animation: _input,
        builder: (context, _) => LayoutBuilder(builder: (context, constraints) {
              final size = constraints.biggest;
              return Stack(children: [
                for (final control in _profile.controls)
                  Positioned(
                    left: (control.x * size.width - control.size / 2)
                        .clamp(0, math.max(0, size.width - control.size)),
                    top: (control.y * size.height - control.size / 2)
                        .clamp(0, math.max(0, size.height - control.size)),
                    width: control.size,
                    height: control.size,
                    child: _editing
                        ? GestureDetector(
                            onTap: () => _editControl(control),
                            onPanUpdate: (event) => setState(() {
                                  control.x =
                                      (control.x + event.delta.dx / size.width)
                                          .clamp(0, 1);
                                  control.y =
                                      (control.y + event.delta.dy / size.height)
                                          .clamp(0, 1);
                                }),
                            child: _face(control, true))
                        : _PersonalInputControl(
                            control: control,
                            controller: _input,
                            onMacro: () {
                              final macro = _profile.macros
                                  .where(
                                      (macro) => macro.name == control.action)
                                  .firstOrNull;
                              if (macro != null) {
                                unawaited(_input.runMacro(macro));
                              }
                            }),
                  ),
                Align(
                    alignment: Alignment.topCenter,
                    child: SafeArea(
                        child: Material(
                            color: Theme.of(context)
                                .colorScheme
                                .surface
                                .withOpacity(.94),
                            borderRadius: BorderRadius.circular(8),
                            child: Wrap(
                                crossAxisAlignment: WrapCrossAlignment.center,
                                children: [
                                  DropdownButton<int>(
                                      value: _selected,
                                      items: _profiles
                                          .asMap()
                                          .entries
                                          .map((entry) => DropdownMenuItem(
                                              value: entry.key,
                                              child: Text(entry.value.name)))
                                          .toList(),
                                      onChanged: (value) async {
                                        await _input.releaseAll();
                                        if (value != null && mounted) {
                                          setState(() => _selected = value);
                                        }
                                      }),
                                  IconButton(
                                      tooltip: _editing ? '结束编辑' : '编辑布局',
                                      isSelected: _editing,
                                      onPressed: () async {
                                        await _input.releaseAll();
                                        if (mounted) {
                                          setState(() => _editing = !_editing);
                                          widget.onLayoutEditing(_editing);
                                        }
                                      },
                                      icon: const Icon(Icons.edit_outlined)),
                                  if (_editing)
                                    IconButton(
                                        tooltip: '添加控件',
                                        onPressed: () => _editControl(),
                                        icon: const Icon(Icons.add)),
                                  IconButton(
                                      tooltip: '外接手柄',
                                      isSelected:
                                          _hardware && _input.nativeEnabled,
                                      onPressed: () async {
                                        try {
                                          final next = !(_hardware &&
                                              _input.nativeEnabled);
                                          await PersonalRemoteChannel.channel
                                              .invokeMethod<void>(
                                                  'gamepad', next);
                                          _input.nativeEnabled = true;
                                          await _input.releaseAll();
                                          if (mounted) {
                                            setState(() => _hardware = next);
                                          }
                                        } catch (error) {
                                          _input.report(error);
                                        }
                                      },
                                      icon: const Icon(Icons.sports_esports)),
                                  IconButton(
                                      tooltip: '保存方案',
                                      onPressed: _save,
                                      icon: const Icon(Icons.save_outlined)),
                                  PopupMenuButton<String>(
                                      onSelected: _profileAction,
                                      itemBuilder: (_) => const [
                                            PopupMenuItem(
                                                value: 'new',
                                                child: Text('新建方案')),
                                            PopupMenuItem(
                                                value: 'copy',
                                                child: Text('复制方案')),
                                            PopupMenuItem(
                                                value: 'rename',
                                                child: Text('重命名')),
                                            PopupMenuItem(
                                                value: 'delete',
                                                child: Text('删除方案')),
                                            PopupMenuItem(
                                                value: 'macro',
                                                child: Text('编辑宏'))
                                          ]),
                                  if (_input.macroRunning)
                                    IconButton(
                                        tooltip: '停止宏',
                                        onPressed: () => _input.releaseAll(),
                                        icon: const Icon(Icons.stop)),
                                  IconButton(
                                      tooltip: '收起游戏按键',
                                      onPressed: widget.onClose,
                                      icon: const Icon(Icons.close)),
                                ])))),
                if (_input.error != null)
                  Align(
                      alignment: Alignment.bottomCenter,
                      child: Material(
                          color: Theme.of(context).colorScheme.errorContainer,
                          child: Padding(
                              padding: const EdgeInsets.all(8),
                              child: Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    Flexible(child: Text(_input.error!)),
                                    if (_input.error!.contains('ViGEm'))
                                      TextButton(
                                          onPressed: () => PersonalRemoteChannel
                                              .openDriver(),
                                          child: const Text('驱动下载'))
                                  ])))),
              ]);
            }));
  }

  Widget _face(PersonalControl control, bool editing) => Opacity(
      opacity: control.opacity,
      child: Container(
          alignment: Alignment.center,
          decoration: BoxDecoration(
              color: Colors.black54,
              border: Border.all(
                  color: editing ? Colors.orange : Colors.white70, width: 2),
              borderRadius: BorderRadius.circular(
                  control.kind == 'look' ? 12 : control.size / 2)),
          child: Text(control.label,
              style: const TextStyle(color: Colors.white),
              textAlign: TextAlign.center)));
}

class _PersonalInputControl extends StatefulWidget {
  const _PersonalInputControl(
      {required this.control, required this.controller, required this.onMacro});
  final PersonalControl control;
  final PersonalInputController controller;
  final VoidCallback onMacro;
  @override
  State<_PersonalInputControl> createState() => _PersonalInputControlState();
}

class _PersonalInputControlState extends State<_PersonalInputControl> {
  final _pointers = <int>{};
  String _source(int pointer) => 'touch-${identityHashCode(this)}-$pointer';
  void _end(int pointer) {
    _pointers.remove(pointer);
    final control = widget.control;
    if (control.kind == 'look') {
      if (_pointers.isEmpty) widget.controller.endLook();
    } else if (control.kind == 'joystick') {
      unawaited(
          widget.controller.stick(_source(pointer), control.action, 0, 0));
    } else {
      unawaited(widget.controller.press(_source(pointer), control, false));
    }
  }

  @override
  void dispose() {
    for (final pointer in _pointers.toList()) {
      _end(pointer);
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final control = widget.control;
    return Listener(
        behavior: HitTestBehavior.opaque,
        onPointerDown: (event) {
          _pointers.add(event.pointer);
          if (control.kind == 'macro') {
            widget.onMacro();
          } else if (control.kind != 'look' && control.kind != 'joystick')
            unawaited(
                widget.controller.press(_source(event.pointer), control, true));
        },
        onPointerMove: (event) {
          if (control.kind == 'look') {
            widget.controller.look(event.delta.dx, event.delta.dy);
          }
          if (control.kind == 'joystick') {
            final offset = (event.localPosition -
                    Offset(control.size / 2, control.size / 2)) /
                (control.size / 2);
            final normalized =
                offset.distance > 1 ? offset / offset.distance : offset;
            unawaited(widget.controller.stick(_source(event.pointer),
                control.action, normalized.dx, normalized.dy));
          }
        },
        onPointerUp: (event) => _end(event.pointer),
        onPointerCancel: (event) => _end(event.pointer),
        child: Opacity(
            opacity: control.opacity,
            child: Container(
                alignment: Alignment.center,
                decoration: BoxDecoration(
                    color: Colors.black54,
                    border: Border.all(color: Colors.white70, width: 2),
                    borderRadius: BorderRadius.circular(
                        control.kind == 'look' ? 12 : control.size / 2)),
                child: Text(control.label,
                    style: const TextStyle(color: Colors.white),
                    textAlign: TextAlign.center))));
  }
}

Future<PersonalMacro?> showPersonalMacroEditor(
    BuildContext context, PersonalMacro? original,
    {Set<String> reservedNames = const {}}) {
  var name = original?.name ?? '新宏';
  var repeat = (original?.repeat ?? 1).toString();
  final steps =
      original?.steps.toList() ?? [PersonalMacroStep('key', 'Ctrl+S', 50)];
  String? error;
  return showDialog<PersonalMacro>(
      context: context,
      builder: (context) => StatefulBuilder(
          builder: (context, update) => AlertDialog(
                title: const Text('编辑宏'),
                scrollable: true,
                content: SizedBox(
                    width: 450,
                    child: Column(mainAxisSize: MainAxisSize.min, children: [
                      TextFormField(
                          initialValue: name,
                          onChanged: (value) => name = value,
                          decoration: const InputDecoration(labelText: '宏名称')),
                      TextFormField(
                          initialValue: repeat,
                          onChanged: (value) => repeat = value,
                          keyboardType: TextInputType.number,
                          decoration:
                              const InputDecoration(labelText: '重复次数（1–100）')),
                      for (var index = 0; index < steps.length; index++)
                        Row(children: [
                          Expanded(
                              child: ListTile(
                                  contentPadding: EdgeInsets.zero,
                                  title: Text(steps[index].kind == 'wait'
                                      ? '等待'
                                      : steps[index].action),
                                  subtitle: Text('${steps[index].duration} 毫秒'),
                                  onTap: () async {
                                    final step = await _editMacroStep(
                                        context, steps[index]);
                                    if (step != null) {
                                      update(() => steps[index] = step);
                                    }
                                  })),
                          IconButton(
                              tooltip: '上移',
                              onPressed: index == 0
                                  ? null
                                  : () => update(() {
                                        final step = steps.removeAt(index);
                                        steps.insert(index - 1, step);
                                      }),
                              icon: const Icon(Icons.arrow_upward)),
                          IconButton(
                              tooltip: '删除动作',
                              onPressed: () =>
                                  update(() => steps.removeAt(index)),
                              icon: const Icon(Icons.remove_circle_outline))
                        ]),
                      TextButton.icon(
                          onPressed: () async {
                            final step = await _editMacroStep(context, null);
                            if (step != null) update(() => steps.add(step));
                          },
                          icon: const Icon(Icons.add),
                          label: const Text('添加动作')),
                      if (error != null)
                        Text(error!,
                            style: TextStyle(
                                color: Theme.of(context).colorScheme.error)),
                    ])),
                actions: [
                  TextButton(
                      onPressed: () => Navigator.pop(context),
                      child: const Text('取消')),
                  FilledButton(
                      onPressed: () {
                        final count = int.tryParse(repeat);
                        if (name.trim().isEmpty ||
                            reservedNames.contains(name.trim()) ||
                            steps.isEmpty ||
                            count == null ||
                            count < 1 ||
                            count > 100) {
                          update(() => error = '请输入名称、动作和有效重复次数');
                          return;
                        }
                        Navigator.pop(
                            context,
                            PersonalMacro(name.trim(), steps,
                                repeat: count));
                      },
                      child: const Text('保存'))
                ],
              )));
}

Future<PersonalMacroStep?> _editMacroStep(
    BuildContext context, PersonalMacroStep? existing) {
  var kind = existing?.kind ?? 'key';
  var action = existing?.action ?? 'Space';
  var duration = (existing?.duration ?? 50).toString();
  String? error;
  return showDialog<PersonalMacroStep>(
      context: context,
      builder: (context) => StatefulBuilder(
          builder: (context, update) => AlertDialog(
                  title: const Text('宏动作'),
                  scrollable: true,
                  content: Column(mainAxisSize: MainAxisSize.min, children: [
                    DropdownButtonFormField<String>(
                        value: kind,
                        items: const [
                          DropdownMenuItem(
                              value: 'key', child: Text('按键 / 组合键')),
                          DropdownMenuItem(value: 'mouse', child: Text('鼠标按钮')),
                          DropdownMenuItem(
                              value: 'pad', child: Text('Xbox 按钮')),
                          DropdownMenuItem(value: 'wait', child: Text('等待'))
                        ],
                        onChanged: (value) {
                          if (value != null) {
                            update(() {
                              kind = value;
                              action = {
                                'key': 'Space',
                                'mouse': 'left',
                                'pad': 'A',
                                'wait': ''
                              }[value]!;
                            });
                          }
                        }),
                    if (kind != 'wait')
                      TextFormField(
                          key: ValueKey(kind),
                          initialValue: action,
                          onChanged: (value) => action = value,
                          decoration: InputDecoration(
                              labelText: kind == 'mouse'
                                  ? 'left / right / wheel'
                                  : kind == 'pad'
                                      ? 'A / B / X / Y / LB / RB / LT / RT'
                                      : '按键或组合')),
                    TextFormField(
                        initialValue: duration,
                        onChanged: (value) => duration = value,
                        keyboardType: TextInputType.number,
                        decoration: InputDecoration(
                            labelText:
                                kind == 'wait' ? '等待时长（毫秒）' : '按住时长（毫秒）')),
                    if (error != null)
                      Text(error!,
                          style: TextStyle(
                              color: Theme.of(context).colorScheme.error)),
                  ]),
                  actions: [
                    TextButton(
                        onPressed: () => Navigator.pop(context),
                        child: const Text('取消')),
                    FilledButton(
                        onPressed: () {
                          try {
                            final step = PersonalMacroStep.fromJson({
                              'kind': kind,
                              'action': action.trim(),
                              'duration': int.parse(duration)
                            });
                            Navigator.pop(context, step);
                          } catch (failure) {
                            update(() => error = failure.toString());
                          }
                        },
                        child: const Text('确定'))
                  ])));
}
