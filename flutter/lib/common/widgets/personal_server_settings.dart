import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:qr_flutter/qr_flutter.dart';

import '../../common.dart';
import '../../models/personal_model.dart';
import '../../mobile/pages/scan_page.dart';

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
  final _controlPort = TextEditingController();
  final _relayPort = TextEditingController();
  late final _ca = TextEditingController(text: widget.initial.key);
  final _code = TextEditingController();
  final _alias = TextEditingController();
  final _fixedCode = TextEditingController();
  String _role = _roles.first;
  bool? _paired;
  bool _unreadableProfile = false;
  bool _admin = false;
  bool _busy = false;
  bool _scanned = false;
  String? _publicCa;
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
    for (final controller in [
      _host,
      _controlPort,
      _relayPort,
      _ca,
      _code,
      _alias,
      _fixedCode
    ]) {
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
      if (mounted) {
        setState(() {
          _error = personalErrorMessage(error);
          if (error is UnreadablePersonalProfile) _unreadableProfile = true;
        });
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _load() => _run(() async {
        final status = await personalCommand({'op': 'status'});
        if (!mounted) return;
        final paired = status['paired'] == true;
        _publicCa = status['ca_public_der'] as String?;
        if (paired && status['host'] is String) {
          _host.text = status['host'] as String;
        }
        _controlPort.text = (status['control_port'] as int).toString();
        _relayPort.text = (status['relay_port'] as int).toString();
        setState(() => _paired = paired);
        if (paired) {
          final devices = await personalRequest({'op': 'devices'});
          if (mounted) {
            setState(() => _admin = devices['roles']['admin'] == true);
          }
        }
      });

  int? _port(String label, String text) {
    final value = text.trim();
    if (value.isEmpty) return null;
    final port = int.tryParse(value, radix: 10);
    if (port == null || port < 1 || port > 65535) {
      throw StateError('$label须为 1 到 65535 的整数');
    }
    return port;
  }

  Future<void> _scanInvite() async {
    final text = await Navigator.of(context).push<String>(MaterialPageRoute(
      builder: (_) => const ScanPage(returnPersonalInvitation: true),
    ));
    if (!mounted || text == null) return;
    try {
      final invite = PersonalPairingInvitation.decode(text);
      setState(() {
        _host.text = invite.host;
        _controlPort.text = invite.controlPort.toString();
        _relayPort.text = invite.relayPort.toString();
        _ca.text = invite.ca;
        _code.text = invite.code;
        _scanned = true;
        _error = null;
      });
    } on FormatException {
      setState(() => _error = '无法读取个人版配对邀请');
    }
  }

  Future<void> _enroll() => _run(() async {
        if (_scanned) {
          final result = await personalCommand({
            'op': 'invitation_fingerprint',
            'ca_der': _ca.text.trim(),
          });
          if (!mounted) return;
          final name = _alias.text.trim();
          final confirmed = await _confirm(
            '确认配对',
            '服务器：${_host.text.trim()}:${_controlPort.text.trim()}\n'
            'CA SHA-256 指纹：${result['fingerprint']}\n'
            '本机名称：${name.isEmpty ? '使用设备默认名称' : name}\n'
            '请向邀请者核对服务器和指纹。',
            confirmLabel: '确认并配对',
          );
          if (!mounted) return;
          if (!confirmed) {
            _code.clear();
            return;
          }
        }
        await personalCommand({
          'op': 'enroll',
          'input': {
            'host': _host.text.trim(),
            'control_port': _port('控制端口', _controlPort.text),
            'relay_port': _port('中继端口', _relayPort.text),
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
        final ca = _publicCa;
        final controlPort = _port('控制端口', _controlPort.text);
        final relayPort = _port('中继端口', _relayPort.text);
        final invitation = ca == null || controlPort == null || relayPort == null
            ? null
            : PersonalPairingInvitation(
                _host.text.trim(), controlPort, relayPort, ca, code).encode();
        await showDialog<void>(
            context: context,
            builder: (context) => AlertDialog(
                  title: const Text('一次性邀请，10 分钟内有效'),
                  content: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      if (invitation != null)
                        QrImageView(data: invitation, size: 256,
                            backgroundColor: Colors.white),
                      SelectableText(code),
                    ],
                  ),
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

  Future<bool> _confirm(String title, String message,
          {String? confirmLabel}) async =>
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
                      child: Text(confirmLabel ?? translate('OK'))),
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
    if (!await _confirm(
        _unreadableProfile ? '清除本机配对' : '取消配对',
        _unreadableProfile
            ? '清除凭据后可以重新配对。原服务器仍可能保留本机登记，需由管理员另行撤销。'
            : '服务端将移除本机并断开本机的远程会话。',
        confirmLabel: _unreadableProfile ? '仅清除本机配对' : null)) {
      return;
    }
    await _run(() async {
      final result = await personalCommand({
        'op': _unreadableProfile ? 'forget_local' : 'forget',
      });
      final reason = result['unconfirmed'];
      if (reason != null) {
        if (!mounted) return;
        if (!await _confirm('无法确认服务器已撤销配对',
            '连接原服务器失败（$reason）。清除本机凭据后可以重新配对。原服务器可能仍保留本机登记，可由管理员另行撤销。取消可保留凭据，稍后重试。',
            confirmLabel: '仅清除本机配对')) {
          return;
        }
        await personalCommand({'op': 'forget_local'});
      }
      if (mounted) Navigator.pop(context, true);
    });
  }

  Widget _field(String label, TextEditingController controller,
          {bool readOnly = false,
          bool obscure = false,
          TextInputType? keyboardType}) =>
      Padding(
        padding: const EdgeInsets.only(bottom: 8),
        child: TextField(
          controller: controller,
          readOnly: readOnly,
          enabled: !_busy,
          obscureText: obscure,
          keyboardType: keyboardType,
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
              if (_paired != null) ...[
                _field(translate('ID Server'), _host,
                    readOnly: _paired == true),
                Row(children: [
                  Expanded(
                      child: _field('控制端口', _controlPort,
                          readOnly: _paired == true,
                          keyboardType: TextInputType.number)),
                  const SizedBox(width: 12),
                  Expanded(
                      child: _field('中继端口', _relayPort,
                          readOnly: _paired == true,
                          keyboardType: TextInputType.number)),
                ]),
              ],
              if (_paired == false) ...[
                if (isAndroid)
                  TextButton.icon(
                    onPressed: _busy ? null : _scanInvite,
                    icon: const Icon(Icons.qr_code_scanner),
                    label: const Text('扫描配对邀请'),
                  ),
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
          if (_paired == true || _unreadableProfile)
            TextButton(
                onPressed: _busy ? null : _forget,
                child: Text(_unreadableProfile ? '仅清除本机配对' : '取消配对')),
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
