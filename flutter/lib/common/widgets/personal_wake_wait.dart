import 'dart:async';

import 'package:flutter/material.dart';

class PersonalWakeWait extends StatefulWidget {
  const PersonalWakeWait({
    super.key,
    required this.name,
    required this.isOnline,
  });

  final String name;
  final Future<bool> Function() isOnline;

  @override
  State<PersonalWakeWait> createState() => _PersonalWakeWaitState();
}

class _PersonalWakeWaitState extends State<PersonalWakeWait> {
  Timer? _retry;
  late final Timer _deadline;
  String? _error;

  @override
  void initState() {
    super.initState();
    _deadline =
        Timer(const Duration(seconds: 90), () => _stop('设备还未上线，请确认被控设备支持远程唤醒'));
    scheduleMicrotask(_poll);
  }

  void _stop(String error) {
    _retry?.cancel();
    _deadline.cancel();
    if (mounted) setState(() => _error = error);
  }

  Future<void> _poll() async {
    if (!mounted || !_deadline.isActive) return;
    try {
      final online = await widget.isOnline();
      if (!mounted || !_deadline.isActive) return;
      if (online) {
        _deadline.cancel();
        if (ModalRoute.of(context)?.isCurrent == true) {
          Navigator.of(context).pop(true);
        }
        return;
      }
      _retry = Timer(const Duration(seconds: 8), _poll);
    } catch (error) {
      if (mounted && _deadline.isActive) {
        debugPrint('Failed to check for a woken device: $error');
        _stop('无法确认设备是否上线');
      }
    }
  }

  @override
  void dispose() {
    _deadline.cancel();
    _retry?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
        title: Text('等待 ${widget.name} 上线'),
        content: _error == null
            ? const Row(
                children: [
                  SizedBox.square(
                    dimension: 20,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  ),
                  SizedBox(width: 12),
                  Expanded(child: Text('唤醒包已发送，设备上线后自动连接。')),
                ],
              )
            : Text(_error!),
        actions: [
          TextButton(
            onPressed: () {
              _deadline.cancel();
              _retry?.cancel();
              Navigator.of(context).pop(false);
            },
            child: Text(_error == null ? '取消等待' : '关闭'),
          ),
        ],
      );
}
