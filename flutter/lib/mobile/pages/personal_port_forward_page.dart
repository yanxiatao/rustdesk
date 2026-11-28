import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../common.dart';
import '../../common/widgets/personal_device_fields.dart';
import '../../models/model.dart';
import '../../models/platform_model.dart';

typedef _Mapping = ({int localPort, String remoteHost, int remotePort});

class PersonalPortForwardPage extends StatefulWidget {
  const PersonalPortForwardPage({super.key, required this.id});

  final String id;

  @override
  State<PersonalPortForwardPage> createState() =>
      _PersonalPortForwardPageState();
}

class _PersonalPortForwardPageState extends State<PersonalPortForwardPage> {
  final _ffi = FFI(null);
  List<_Mapping> _rules = [];
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _ffi.start(widget.id, isPortForward: true);
    _loadRules();
  }

  void _loadRules() {
    final raw = bind.mainGetPeerSync(id: widget.id);
    final config = jsonDecode(raw) as Map<String, dynamic>;
    _rules = [
      for (final rule in config['port_forwards'] as List)
        (
          localPort: rule[0] as int,
          remoteHost: rule[1] as String,
          remotePort: rule[2] as int
        ),
    ];
  }

  @override
  void dispose() {
    _ffi.dialogManager.dismissAll();
    unawaited(_ffi.close().catchError((Object error) {
      debugPrint('Failed to close Android port forwarding: $error');
    }));
    super.dispose();
  }

  Future<void> _apply(Future<void> Function() change) async {
    if (_busy || _ffi.closed) return;
    setState(() => _busy = true);
    try {
      await change();
      if (mounted) setState(_loadRules);
    } catch (error) {
      debugPrint('Failed to update Android port forwarding: $error');
      if (mounted) showToast('无法保存端口映射');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _add() async {
    final values = await showPersonalDeviceFields(
      context,
      '添加端口映射',
      [
        ('手机本地端口', ''),
        ('目标主机（留空为远端本机）', ''),
        ('目标端口', ''),
      ],
      validateField: (index, value) {
        if (index == 1) {
          return _remoteHost(value) != null ? null : '请输入主机名或 IP 地址';
        }
        final port = int.tryParse(value);
        if (port == null || port < 1 || port > 65535) {
          return '请输入 1 到 65535 的端口';
        }
        if (index == 0 && _rules.any((rule) => rule.localPort == port)) {
          return '该本地端口已存在';
        }
        return null;
      },
    );
    if (values == null || !mounted) return;
    final host = _remoteHost(values[1]);
    if (host == null) return;
    await _apply(() => bind.sessionAddPortForward(
          sessionId: _ffi.sessionId,
          localPort: int.parse(values[0]),
          remoteHost: host,
          remotePort: int.parse(values[2]),
        ));
  }

  String? _remoteHost(String value) {
    if (value.isEmpty) return 'localhost';
    if (RegExp(r'^[a-zA-Z0-9_.-]+$').hasMatch(value)) return value;
    final literal = value.startsWith('[') && value.endsWith(']')
        ? value.substring(1, value.length - 1)
        : value;
    if (!literal.contains(':')) return null;
    try {
      Uri.parseIPv6Address(literal);
      return '[$literal]';
    } on FormatException {
      return null;
    }
  }

  @override
  Widget build(BuildContext context) => Scaffold(
        appBar: AppBar(title: const Text('端口映射')),
        body: ListView(
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 12),
          children: [
            const Text('在手机上访问 127.0.0.1 的映射端口。退出此页会结束映射。'),
            for (final rule in _rules)
              ListTile(
                title: Text('127.0.0.1:${rule.localPort}'),
                subtitle: Text('${rule.remoteHost}:${rule.remotePort}'),
                onTap: () async {
                  await Clipboard.setData(
                      ClipboardData(text: '127.0.0.1:${rule.localPort}'));
                  if (context.mounted) showToast('已复制本地地址');
                },
                trailing: IconButton(
                  tooltip: '移除映射',
                  icon: const Icon(Icons.close),
                  onPressed: _busy
                      ? null
                      : () => _apply(() => bind.sessionRemovePortForward(
                            sessionId: _ffi.sessionId,
                            localPort: rule.localPort,
                          )),
                ),
              ),
            const SizedBox(height: 12),
            FilledButton.icon(
              onPressed: _busy ? null : _add,
              icon: const Icon(Icons.add),
              label: const Text('添加映射'),
            ),
          ],
        ),
      );
}
