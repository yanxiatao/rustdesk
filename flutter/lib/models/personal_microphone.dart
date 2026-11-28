import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

enum PersonalMicState { off, permission, waiting, recording, active }

class PersonalMicrophoneController extends ChangeNotifier {
  PersonalMicrophoneController({required this.command, required this.report});

  static const channel = MethodChannel('rustdesk/personal_microphone');

  final Future<void> Function(int run, bool enabled) command;
  final void Function(String state, String message) report;
  PersonalMicState state = PersonalMicState.off;
  int? _run;
  Timer? _timeout;
  bool _disposed = false;

  bool get enabled => state != PersonalMicState.off;

  void _update(PersonalMicState next) {
    state = next;
    if (!_disposed) notifyListeners();
  }

  Future<void> start() async {
    if (_disposed || enabled) return;
    final run = DateTime.now().microsecondsSinceEpoch;
    _run = run;
    _update(PersonalMicState.permission);
    try {
      final permission = await channel.invokeMethod<String>('permission');
      if (_run != run) return;
      if (permission != 'granted') {
        _run = null;
        _update(PersonalMicState.off);
        report(permission == 'settings' ? 'settings' : 'error',
            '请允许 RustDesk 使用手机麦克风');
        return;
      }
      _update(PersonalMicState.waiting);
      _timeout = Timer(const Duration(seconds: 10), () {
        if (_run == run && state != PersonalMicState.active) {
          fail(run, 'error', '等待被控端确认麦克风音频超时');
        }
      });
      await command(run, true);
    } catch (error) {
      fail(run, 'error', _message(error));
    }
  }

  Future<void> onPeerEvent(Map<String, dynamic> event) async {
    final run = _run;
    if (run == null || event['run'] != run || event['type'] != 'microphone') {
      return;
    }
    switch (event['state']) {
      case 'ready' when state == PersonalMicState.waiting:
        _update(PersonalMicState.recording);
        try {
          await channel.invokeMethod<void>('start', run);
        } catch (error) {
          fail(run, 'error', _message(error));
        }
      case 'active' when state == PersonalMicState.recording:
        _timeout?.cancel();
        _update(PersonalMicState.active);
      case 'missing_driver':
      case 'error':
        fail(run, event['state'] as String, event['message'].toString());
    }
  }

  void fail(int run, String reason, String message) {
    if (_run != run || _disposed) return;
    debugPrint('Virtual microphone stopped: $message');
    unawaited(stop());
    report(reason, message);
  }

  Future<void> stop({bool requestingPermission = true}) async {
    final run = _run;
    if (run == null) return;
    final previous = state;
    if (!requestingPermission && previous == PersonalMicState.permission) {
      return;
    }
    _run = null;
    _timeout?.cancel();
    _update(PersonalMicState.off);
    if (previous == PersonalMicState.permission) return;
    try {
      await Future.wait([
        channel.invokeMethod<void>('stop', run),
        command(run, false),
      ]);
    } catch (error) {
      debugPrint('Failed to stop virtual microphone: $error');
    }
  }

  String _message(Object error) =>
      error is PlatformException ? (error.message ?? error.code) : '$error';

  @override
  void dispose() {
    _disposed = true;
    unawaited(stop());
    super.dispose();
  }
}
