import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

const personalMaxVideoFps = 480;
const personalLegacyVideoFps = 144;
const personalDefaultVideoFpsOption = 'personal-default-fps';
const personalDataSaverOption = 'personal-data-saver';

int _initialFps(String fps, int maxFps) => (int.tryParse(fps) ?? 30).clamp(5, maxFps);

class PersonalDataSaverField extends StatelessWidget {
  const PersonalDataSaverField({
    super.key,
    required this.value,
    required this.onChanged,
    this.activePolicy,
  });

  final String value;
  final ValueChanged<String> onChanged;
  final String? activePolicy;

  @override
  Widget build(BuildContext context) => DropdownButtonFormField<String>(
        value: value == 'Y' || value == 'N' ? value : '',
        isExpanded: true,
        decoration: InputDecoration(
          labelText: '节省流量',
          helperText: [
            if (activePolicy != null) '当前生效：$activePolicy',
            '自动模式在局域网优先保证画质和帧率，在远程网络优先省流。手动码率上限始终有效。',
          ].join('\n'),
          helperMaxLines: 5,
        ),
        items: const [
          DropdownMenuItem(value: '', child: Text('自动（按网络）')),
          DropdownMenuItem(value: 'Y', child: Text('始终开启')),
          DropdownMenuItem(value: 'N', child: Text('始终关闭')),
        ],
        onChanged: (value) {
          if (value != null) onChanged(value);
        },
      );
}

class PersonalVideoFpsField extends StatefulWidget {
  const PersonalVideoFpsField({
    super.key,
    required this.fps,
    required this.maxFps,
    this.enabled = true,
    this.onChanged,
    this.onSaved,
  });

  final String fps;
  final int maxFps;
  final bool enabled;
  final ValueChanged<int>? onChanged;
  final ValueChanged<int>? onSaved;

  @override
  State<PersonalVideoFpsField> createState() => _PersonalVideoFpsFieldState();
}

class _PersonalVideoFpsFieldState extends State<PersonalVideoFpsField> {
  late final TextEditingController _controller;

  @override
  void initState() {
    super.initState();
    final fps = _initialFps(widget.fps, widget.maxFps);
    _controller = TextEditingController(text: fps.toString());
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  int? _validFps(String? value) {
    final fps = int.tryParse(value?.trim() ?? '');
    return fps != null && fps >= 5 && fps <= widget.maxFps ? fps : null;
  }

  void _onChanged(String value) {
    final fps = _validFps(value);
    if (fps != null) widget.onChanged?.call(fps);
  }

  @override
  Widget build(BuildContext context) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          TextFormField(
            controller: _controller,
            enabled: widget.enabled,
            decoration: const InputDecoration(labelText: '帧率上限（FPS）'),
            autocorrect: false,
            keyboardType: TextInputType.number,
            inputFormatters: [FilteringTextInputFormatter.digitsOnly],
            autovalidateMode: AutovalidateMode.onUserInteraction,
            validator: (value) => _validFps(value) == null
                ? '请输入 5 到 ${widget.maxFps} 之间的整数'
                : null,
            onChanged: _onChanged,
            onSaved: (value) => widget.onSaved?.call(_validFps(value)!),
          ),
          const SizedBox(height: 8),
          Wrap(
            spacing: 6,
            runSpacing: 4,
            children: [
              for (final fps in [30, 60, 120, 144, 165, 240, 360, 480])
                if (fps <= widget.maxFps)
                  ActionChip(
                    label: Text('$fps'),
                    onPressed: widget.enabled
                        ? () {
                            _controller.text = fps.toString();
                            _onChanged(_controller.text);
                          }
                        : null,
                  ),
            ],
          ),
        ],
      );
}

Future<List<String>?> showPersonalDeviceFields(
    BuildContext context, String title, List<(String, String)> fields,
    {TextInputType? keyboardType,
    String? Function(int index, String value)? validateField,
    Widget? additionalField}) {
  final values = fields.map((field) => field.$2).toList();
  final form = GlobalKey<FormState>();
  return showDialog<List<String>>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text(title),
      content: SizedBox(
        width: 460,
        child: SingleChildScrollView(
          child: Form(
            key: form,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (var i = 0; i < fields.length; i++)
                  TextFormField(
                    initialValue: fields[i].$2,
                    decoration: InputDecoration(labelText: fields[i].$1),
                    autocorrect: false,
                    keyboardType: keyboardType,
                    validator: (value) =>
                        validateField?.call(i, (value ?? '').trim()),
                    onChanged: (value) => values[i] = value,
                  ),
                if (additionalField != null) additionalField,
              ],
            ),
          ),
        ),
      ),
      actions: [
        TextButton(
            onPressed: () => Navigator.pop(context), child: const Text('取消')),
        FilledButton(
            onPressed: () {
              final state = form.currentState;
              if (state == null || !state.validate()) return;
              state.save();
              Navigator.pop(
                  context, values.map((value) => value.trim()).toList());
            },
            child: const Text('确定')),
      ],
    ),
  );
}

Future<({int? quality, int? changedFps, String bitrate, String dataSaver})?>
    showPersonalVideoSettings(
  BuildContext context, {
  required String title,
  required String fps,
  required String bitrate,
  String? quality,
  int maxFps = personalMaxVideoFps,
  String dataSaver = '',
  bool automaticDataSaver = false,
  bool supportsDataSaver = true,
}) async {
  final fields = [
    if (quality != null) ('画质（%）', quality, 10, 2000, false),
    ('码率上限（Mb/s，留空为自动）', bitrate, 1, 500, true),
  ];
  var selectedFps = 30;
  var selectedDataSaver = dataSaver;
  final values = await showPersonalDeviceFields(
    context,
    title,
    [for (final field in fields) (field.$1, field.$2)],
    keyboardType: TextInputType.number,
    validateField: (index, value) {
      final (_, _, min, max, allowEmpty) = fields[index];
      if (value.isEmpty && allowEmpty) return null;
      final number = int.tryParse(value);
      if (number != null && number >= min && number <= max) return null;
      return '请输入 $min 到 $max 之间的整数';
    },
    additionalField: Column(
      children: [
        PersonalVideoFpsField(
          fps: fps,
          maxFps: maxFps,
          onSaved: (value) => selectedFps = value,
        ),
        if (supportsDataSaver && automaticDataSaver)
          PersonalDataSaverField(
            value: dataSaver,
            onChanged: (value) => selectedDataSaver = value,
          )
        else if (supportsDataSaver)
          FormField<bool>(
            initialValue: dataSaver == 'Y',
            onSaved: (value) => selectedDataSaver = value == true ? 'Y' : '',
            builder: (field) => SwitchListTile(
              contentPadding: EdgeInsets.zero,
              title: const Text('节省流量'),
              subtitle: const Text('H.264 可无损压缩填充数据。限速时，支持的 H.265 会话会降低单帧画质以保持帧率。均衡画质还可减少静止补帧。'),
              value: field.value ?? false,
              onChanged: field.didChange,
            ),
          ),
      ],
    ),
  );
  if (values == null) return null;
  return (
    quality: quality == null ? null : int.parse(values.first),
    changedFps: selectedFps == _initialFps(fps, maxFps) ? null : selectedFps,
    bitrate: values.last.isEmpty ? '' : int.parse(values.last).toString(),
    dataSaver: selectedDataSaver,
  );
}
