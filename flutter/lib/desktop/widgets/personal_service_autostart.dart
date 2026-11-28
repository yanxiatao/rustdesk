import 'dart:convert';

import 'package:flutter/material.dart';

import '../../models/platform_model.dart';

class PersonalServiceAutostart extends StatefulWidget {
  const PersonalServiceAutostart({super.key});

  @override
  State<PersonalServiceAutostart> createState() =>
      _PersonalServiceAutostartState();
}

class _PersonalServiceAutostartState extends State<PersonalServiceAutostart> {
  static const _key = 'personal-service-autostart';
  late Future<bool?> _mode = _request(_key);
  bool _saving = false;
  bool _saveFailed = false;

  Future<bool?> _request(String key) async {
    final response = await bind.mainGetCommon(key: key);
    final result = jsonDecode(response) as Map<String, dynamic>;
    if (result['error'] != null) {
      throw StateError(result['error'].toString());
    }
    return result['enabled'] as bool?;
  }

  Future<void> _save(bool enabled) async {
    setState(() {
      _saving = true;
      _saveFailed = false;
    });
    try {
      final saved = await _request('$_key:${enabled ? 'enable' : 'disable'}');
      if (mounted) {
        setState(() {
          _mode = Future.value(saved);
        });
      }
    } catch (error) {
      debugPrint('Windows service autostart: $error');
      if (mounted) setState(() => _saveFailed = true);
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<bool?>(
        future: _mode,
        builder: (context, snapshot) {
          const title = Text('开机自动启动被控服务');
          if (snapshot.hasError) {
            return ListTile(
              title: title,
              subtitle: const Text('无法读取 Windows 服务的启动设置'),
              trailing: TextButton(
                onPressed: () => setState(() {
                  _mode = _request(_key);
                }),
                child: const Text('重试'),
              ),
            );
          }
          final enabled = snapshot.data;
          final loading = snapshot.connectionState != ConnectionState.done;
          return SwitchListTile(
            title: title,
            subtitle: _saveFailed
                ? const Text('无法保存。请确认已允许 Windows 管理员权限。')
                : enabled == null && !loading
                    ? const Text('请先安装 Windows 被控服务。')
                    : null,
            value: enabled ?? false,
            onChanged: _saving || loading || enabled == null ? null : _save,
          );
        },
      );
}
