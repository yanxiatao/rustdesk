import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../common.dart';
import '../../models/personal_model.dart';

Future<bool> showPersonalServerSettings(
    BuildContext context, ServerConfig initial) async {
  return await showDialog<bool>(
        context: context,
        builder: (_) => _PersonalServerSettings(initial: initial),
      ) ??
      false;
}

class _PersonalServerSettings extends StatefulWidget {
  const _PersonalServerSettings({required this.initial});

  final ServerConfig initial;

  @override
  State<_PersonalServerSettings> createState() =>
      _PersonalServerSettingsState();
}

class _PersonalServerSettingsState extends State<_PersonalServerSettings> {
  static const _roles = ['主控和被控', '仅主控', '仅被控', '管理员'];

  late final _host = TextEditingController(text: widget.initial.idServer);
  late final _ca = TextEditingController(text: widget.initial.key);
  final _code = TextEditingController();
  final _alias = TextEditingController();
  final _fixedCode = TextEditingController();
  String _role = _roles.first;
  bool? _paired;
  bool _admin = false;
  bool _busy = false;
  String? _error;
  String? _notice;

  Map<String, bool> get _grant => {
        'admin': _role == '管理员',
        'control': _role != '仅被控',
        'host': _role != '仅主控',
      };

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    for (final controller in [_host, _ca, _code, _alias, _fixedCode]) {
      controller.dispose();
    }
    super.dispose();
  }

  Future<void> _run(Future<void> Function() action) async {
    if (_busy || !mounted) return;
    setState(() {
      _busy = true;
      _error = null;
      _notice = null;
    });
    try {
      await action();
    } catch (error) {
      if (mounted) setState(() => _error = personalErrorMessage(error));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _load() => _run(() async {
        final status = await personalCommand({'op': 'status'});
        if (!mounted) return;
        final paired = status['paired'] == true;
        if (paired && status['host'] is String) {
          _host.text = status['host'] as String;
        }
        setState(() => _paired = paired);
        if (paired) {
          final devices = await personalRequest({'op': 'devices'});
          if (mounted) {
            setState(() => _admin = devices['roles']['admin'] == true);
          }
        }
      });

  Future<void> _enroll() => _run(() async {
        await personalCommand({
          'op': 'enroll',
          'input': {
            'host': _host.text.trim(),
            'ca_der': _ca.text.trim(),
            'code': _code.text.trim(),
            'alias': _alias.text.trim(),
          },
        });
        if (mounted) Navigator.pop(context, true);
      });

  Future<void> _saveFixedCode() => _run(() async {
        await personalRequest({
          'op': 'set_fixed_code',
          'roles': _grant,
          'code': _fixedCode.text.trim(),
        });
        if (!mounted) return;
        _fixedCode.clear();
        setState(() => _notice = '固定配对码已保存，可重复使用。');
      });

  Future<void> _temporaryCode() => _run(() async {
        final result =
            await personalRequest({'op': 'create_code', 'roles': _grant});
        if (!mounted) return;
        final code = (result['reply']['code'] as List)
            .map((value) => (value as int).toRadixString(16).padLeft(2, '0'))
            .join();
        await showDialog<void>(
            context: context,
            builder: (context) => AlertDialog(
                  title: const Text('临时配对码，10 分钟内有效'),
                  content: SelectableText(code),
                  actions: [
                    TextButton(
                      onPressed: () async {
                        await Clipboard.setData(ClipboardData(text: code));
                        if (context.mounted) Navigator.pop(context);
                      },
                      child: const Text('复制'),
                    ),
                  ],
                ));
      });

  Future<bool> _confirm(String title, String message) async =>
      await showDialog<bool>(
          context: context,
          builder: (context) => AlertDialog(
                title: Text(title),
                content: Text(message),
                actions: [
                  TextButton(
                      onPressed: () => Navigator.pop(context, false),
                      child: Text(translate('Cancel'))),
                  TextButton(
                      onPressed: () => Navigator.pop(context, true),
                      child: Text(translate('OK'))),
                ],
              )) ??
      false;

  Future<void> _clearFixedCode() async {
    if (!await _confirm('停用固定配对码', '停用后，此码不能再用于添加设备。')) return;
    await _run(() async {
      await personalRequest({'op': 'clear_fixed_code'});
      if (mounted) setState(() => _notice = '固定配对码已停用。');
    });
  }

  Future<void> _forget() async {
    if (!await _confirm('清除本机配对', '重新配对前，管理员需要撤销服务端的原设备记录。')) {
      return;
    }
    await _run(() async {
      await personalCommand({'op': 'forget'});
      if (mounted) Navigator.pop(context, true);
    });
  }

  Widget _field(String label, TextEditingController controller,
          {bool readOnly = false, bool obscure = false}) =>
      Padding(
        padding: const EdgeInsets.only(bottom: 8),
        child: TextField(
          controller: controller,
          readOnly: readOnly,
          enabled: !_busy,
          obscureText: obscure,
          autocorrect: false,
          enableSuggestions: false,
          decoration: InputDecoration(labelText: label),
        ),
      );

  @override
  Widget build(BuildContext context) => CustomAlertDialog(
        title: Text(translate('ID/Relay Server')),
        onCancel: _busy ? null : () => Navigator.pop(context, false),
        onSubmit: _paired == false && !_busy ? _enroll : null,
        content: SizedBox(
          width: 460,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (_paired != null)
                _field(translate('ID Server'), _host,
                    readOnly: _paired == true),
              if (_paired == false) ...[
                _field('Key（服务器 CA）', _ca),
                _field('配对码', _code, obscure: true),
                _field('设备名称', _alias),
              ],
              if (_paired == true) const Text('本机已配对'),
              if (_admin) ...[
                const SizedBox(height: 12),
                _field('固定配对码（12–64 个字符）', _fixedCode, obscure: true),
                DropdownButtonFormField<String>(
                  value: _role,
                  decoration: const InputDecoration(labelText: '新设备权限'),
                  items: [
                    for (final role in _roles)
                      DropdownMenuItem(value: role, child: Text(role)),
                  ],
                  onChanged: _busy
                      ? null
                      : (role) {
                          if (role != null) setState(() => _role = role);
                        },
                ),
                Wrap(
                  spacing: 8,
                  children: [
                    TextButton(
                        onPressed: _busy ? null : _saveFixedCode,
                        child: const Text('保存固定配对码')),
                    TextButton(
                        onPressed: _busy ? null : _temporaryCode,
                        child: const Text('生成临时配对码')),
                    TextButton(
                        onPressed: _busy ? null : _clearFixedCode,
                        child: const Text('停用固定配对码')),
                  ],
                ),
              ],
              if (_notice != null) Text(_notice!),
              if (_error != null)
                Text(_error!,
                    style:
                        TextStyle(color: Theme.of(context).colorScheme.error)),
              if (_busy) const LinearProgressIndicator(),
            ],
          ),
        ),
        actions: [
          if (_paired == true)
            TextButton(
                onPressed: _busy ? null : _forget, child: const Text('清除本机配对')),
          TextButton(
              onPressed: _busy ? null : () => Navigator.pop(context, false),
              child: Text(translate(_paired == false ? 'Cancel' : 'Close'))),
          if (_paired == false)
            FilledButton(
                onPressed: _busy ? null : _enroll,
                child: Text(translate('OK'))),
        ],
      );
}
