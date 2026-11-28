import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';

import '../../models/platform_model.dart';

enum _DriverStatus {
  installed,
  notInstalled,
  restartRequired,
  unavailable,
}

class PersonalVirtualDisplayDriver extends StatefulWidget {
  const PersonalVirtualDisplayDriver({super.key});

  @override
  State<PersonalVirtualDisplayDriver> createState() =>
      _PersonalVirtualDisplayDriverState();
}

class _PersonalVirtualDisplayDriverState
    extends State<PersonalVirtualDisplayDriver> {
  static const _driverKey = 'personal-virtual-display-driver';
  _DriverStatus? _status;
  String? _progress;
  String? _error;

  @override
  void initState() {
    super.initState();
    unawaited(_run());
  }

  Future<void> _run({bool install = false}) async {
    if (_progress != null) return;
    setState(() {
      _progress = install
          ? '正在安装 Virtual Display Driver，请确认 Windows 管理员及发布者提示'
          : '正在检查驱动状态';
      _error = null;
    });

    _DriverStatus? status;
    String? message;
    try {
      final response = await bind.mainGetCommon(
          key: install ? '$_driverKey:install' : _driverKey);
      final result = jsonDecode(response) as Map<String, dynamic>;
      message = result['error'] as String?;
      status = switch (result['status']) {
        'installed' => _DriverStatus.installed,
        'not-installed' => _DriverStatus.notInstalled,
        'restart-required' => _DriverStatus.restartRequired,
        'unavailable' => _DriverStatus.unavailable,
        null when message != null => null,
        _ => throw const FormatException('无效的虚拟显示驱动状态'),
      };
      if (message != null) {
        debugPrint('Windows virtual display driver: $message');
      }
    } catch (error) {
      debugPrint('Windows virtual display driver: $error');
      message = install ? '无法确认安装结果，请重新检查驱动状态。' : '无法检查驱动状态。';
    }
    if (!mounted) return;
    setState(() {
      _status = status;
      _progress = null;
      _error = message;
    });
  }

  @override
  Widget build(BuildContext context) {
    final statusLabel = switch (_status) {
      _DriverStatus.installed => '已安装',
      _DriverStatus.notInstalled => '未安装',
      _DriverStatus.restartRequired => '请重启 Windows 以完成驱动安装。',
      _DriverStatus.unavailable => '当前无法安装虚拟显示驱动。',
      null => '驱动状态未知',
    };
    final waiting = _progress != null;
    final error = _error;
    return Padding(
      padding: const EdgeInsets.only(left: 15),
      child: Align(
        alignment: AlignmentDirectional.centerStart,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(_progress ?? statusLabel),
            if (error != null)
              Text(error,
                  style: TextStyle(color: Theme.of(context).colorScheme.error)),
            if (_status == _DriverStatus.notInstalled)
              ElevatedButton(
                onPressed: waiting ? null : () => _run(install: true),
                child: const Text('安装高刷驱动'),
              ),
            if (!waiting &&
                (_status == null || _status == _DriverStatus.unavailable))
              TextButton(onPressed: _run, child: const Text('重新检查')),
          ],
        ),
      ),
    );
  }
}
