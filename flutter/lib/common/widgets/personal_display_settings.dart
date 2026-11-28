import 'dart:async';
import 'dart:convert';
import 'package:flutter/material.dart';
import '../../common.dart';
import '../../models/model.dart';
import '../../models/personal_session.dart';
import '../../models/platform_model.dart';

const personalDisplayPresets = <(int, int)>[
  (1280, 720),
  (1600, 900),
  (1920, 1080),
  (2560, 1440),
  (3440, 1440),
  (3840, 2160),
  (5120, 1440),
  (5120, 2880),
  (7680, 4320),
];

String? personalDisplayModeError(int? width, int? height, int? hz) {
  if (width == null ||
      height == null ||
      width < 240 ||
      height < 240 ||
      (width < 320 && height < 320) ||
      width > 8192 ||
      height > 8192 ||
      width.isOdd ||
      height.isOdd ||
      width * height > 7680 * 4320) {
    return '宽高需为偶数，短边至少 240、长边至少 320，单边最多 8192，总像素最多 7680×4320';
  }
  if (hz == null || hz < 1 || hz > 480) return '刷新率必须在 1–480 Hz 之间';
  return null;
}

Future<void> showPersonalDisplaySettings(BuildContext context, FFI ffi,
        {bool extension = false}) =>
    showDialog<void>(
        context: context,
        builder: (_) =>
            _PersonalDisplaySettings(ffi: ffi, extension: extension));

class _PersonalDisplaySettings extends StatefulWidget {
  const _PersonalDisplaySettings({required this.ffi, required this.extension});
  final FFI ffi;
  final bool extension;
  @override
  State<_PersonalDisplaySettings> createState() =>
      _PersonalDisplaySettingsState();
}

class _PersonalDisplaySettingsState extends State<_PersonalDisplaySettings> {
  static const _refreshRates = [30, 60, 90, 120, 144, 165, 240, 360, 480];
  static const _legacyPresets = [
    (1280, 720),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160)
  ];
  (int, int)? _preset = (1920, 1080);
  int? _hz = 60;
  bool _portrait = false, _busy = false;
  String? _status;
  final _width = TextEditingController(text: '1920');
  final _height = TextEditingController(text: '1080');
  final _customHz = TextEditingController(text: '60');
  bool get _extended =>
      widget.ffi.ffiModel.pi.platformAdditions['personal_display_modes'] ==
      true;

  @override
  void initState() {
    super.initState();
    final mode = widget.ffi.qualityMonitorModel.personalDisplayMode;
    if (mode == null) return;
    final (width, height, hz) = mode;
    _width.text = '$width';
    _height.text = '$height';
    _customHz.text = '$hz';
    _portrait = height > width;
    final size = _portrait ? (height, width) : (width, height);
    _preset = personalDisplayPresets.contains(size) ? size : null;
    _hz = _refreshRates.contains(hz) ? hz : null;
  }

  @override
  void dispose() {
    _width.dispose();
    _height.dispose();
    _customHz.dispose();
    super.dispose();
  }

  void _updateCustomOrientation(String _) {
    final width = int.tryParse(_width.text);
    final height = int.tryParse(_height.text);
    if (width == null || height == null || width == height) return;
    final portrait = height > width;
    if (portrait != _portrait) setState(() => _portrait = portrait);
  }

  Future<void> _apply(bool enabled) async {
    final ffi = widget.ffi;
    if (ffi.closed || !ffi.ffiModel.keyboard || ffi.ffiModel.viewOnly) {
      setState(() => _status = '当前会话没有控制权限');
      return;
    }
    final size = _preset;
    final width = size == null
        ? int.tryParse(_width.text.trim())
        : (_portrait ? size.$2 : size.$1);
    final height = size == null
        ? int.tryParse(_height.text.trim())
        : (_portrait ? size.$1 : size.$2);
    final hz = _hz ?? int.tryParse(_customHz.text.trim());
    if (enabled) {
      final invalid = personalDisplayModeError(width, height, hz);
      if (invalid != null) {
        setState(() => _status = invalid);
        return;
      }
    }
    setState(() {
      _busy = true;
      _status = null;
    });
    final requestId = _extended ? DateTime.now().microsecondsSinceEpoch : null;
    final result = Completer<Map<String, dynamic>>();
    final events = personalSessionEvents.stream.listen((event) {
      if (event.$1 != ffi.sessionId ||
          ffi.closed ||
          result.isCompleted ||
          (requestId != null && event.$2['request_id'] != requestId)) return;
      final type = event.$2['type'];
      if (type == 'display_target') {
        final pi = ffi.ffiModel.pi;
        final target = event.$2['display'];
        if (target is int &&
            target >= 0 &&
            target < pi.displays.length &&
            target != pi.currentDisplay) {
          openMonitorInTheSameTab(target, ffi, pi, recordSelection: false);
        }
      } else if (type == 'display' ||
          (type == 'error' && event.$2['op'] == 'display')) {
        result.complete(event.$2);
      }
    });
    try {
      await bind.sessionSetFlutterOption(
          sessionId: ffi.sessionId,
          k: 'personal-session-command',
          v: jsonEncode({
            'op': 'display',
            'enabled': enabled,
            'width': enabled ? width : 0,
            'height': enabled ? height : 0,
            'hz': enabled ? hz : 0,
            if (requestId != null) 'request_id': requestId,
          }));
      final response = await result.future.timeout(const Duration(seconds: 20));
      if (response['type'] == 'error') {
        final message = response['message'] as String;
        debugPrint('Super screen failed: $message');
        if (mounted) setState(() => _status = '设置失败\n$message');
        return;
      }
      if (mounted) {
        setState(() => _status = response['enabled'] == true
            ? '${requestId == null ? 'Windows 已应用' : '已验证解码'} '
                '${response['width']} × ${response['height']}，${response['hz']} Hz'
            : '已关闭超级屏');
      }
    } catch (error) {
      debugPrint('Super screen failed: $error');
      if (mounted) setState(() => _status = '设置失败\n$error');
    } finally {
      await events.cancel();
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
          title: Text(widget.extension ? '副屏分辨率' : '超级屏'),
          scrollable: true,
          content: SizedBox(
              width: 340,
              child: Column(mainAxisSize: MainAxisSize.min, children: [
                DropdownButtonFormField<(int, int)>(
                    value: _preset,
                    decoration: const InputDecoration(labelText: '分辨率'),
                    hint: const Text('自定义'),
                    items: [
                      ...(_extended ? personalDisplayPresets : _legacyPresets)
                          .map((size) => DropdownMenuItem(
                              value: size,
                              child: Text('${size.$1} × ${size.$2}'))),
                      if (_extended) const DropdownMenuItem(child: Text('自定义')),
                    ],
                    onChanged: _busy
                        ? null
                        : (value) => setState(() {
                              final previous = _preset;
                              if (value == null && previous != null) {
                                _width.text =
                                    '${_portrait ? previous.$2 : previous.$1}';
                                _height.text =
                                    '${_portrait ? previous.$1 : previous.$2}';
                              }
                              _preset = value;
                            })),
                if (_preset == null) ...[
                  TextField(
                    controller: _width,
                    enabled: !_busy,
                    keyboardType: TextInputType.number,
                    onChanged: _updateCustomOrientation,
                    decoration: const InputDecoration(labelText: '宽度'),
                  ),
                  TextField(
                    controller: _height,
                    enabled: !_busy,
                    keyboardType: TextInputType.number,
                    onChanged: _updateCustomOrientation,
                    decoration: const InputDecoration(labelText: '高度'),
                  ),
                ],
                SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('竖屏'),
                    value: _portrait,
                    onChanged: _busy
                        ? null
                        : (value) => setState(() {
                              _portrait = value;
                              if (_preset == null) {
                                final width = _width.text;
                                _width.text = _height.text;
                                _height.text = width;
                              }
                            })),
                DropdownButtonFormField<int>(
                    value: _hz,
                    decoration: const InputDecoration(labelText: '刷新率'),
                    hint: const Text('自定义'),
                    items: [
                      ..._refreshRates
                          .where((rate) => _extended || rate <= 144)
                          .map((value) => DropdownMenuItem(
                              value: value, child: Text('$value Hz'))),
                      if (_extended) const DropdownMenuItem(child: Text('自定义')),
                    ],
                    onChanged:
                        _busy ? null : (value) => setState(() => _hz = value)),
                if (_hz == null)
                  TextField(
                    controller: _customHz,
                    enabled: !_busy,
                    keyboardType: TextInputType.number,
                    decoration: const InputDecoration(labelText: '刷新率（Hz）'),
                  ),
                if (_busy) const LinearProgressIndicator(),
                if (_status != null) SelectableText(_status!),
                const SizedBox(height: 8),
                const Text(
                    '可用分辨率和刷新率取决于被控端的虚拟显示驱动。'
                    '应用后会核对 Windows 读回的模式。视频帧率单独设置。'),
              ])),
          actions: [
            if (!widget.extension)
              TextButton(
                  onPressed: _busy ? null : () => _apply(false),
                  child: const Text('关闭超级屏')),
            TextButton(
                onPressed: _busy ? null : () => Navigator.pop(context),
                child: const Text('返回')),
            FilledButton(
                onPressed: _busy ? null : () => _apply(true),
                child: const Text('应用'))
          ]);
}
