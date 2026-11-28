import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_hbb/mobile/widgets/personal_remote_orientation.dart';
import 'package:flutter_hbb/models/personal_microphone.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  final messenger =
      TestWidgetsFlutterBinding.ensureInitialized().defaultBinaryMessenger;

  test('选择方向并在离开远控时恢复系统方向', () async {
    final calls = <MethodCall>[];
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      calls.add(call);
      return null;
    });
    addTearDown(() =>
        messenger.setMockMethodCallHandler(SystemChannels.platform, null));

    final scope = PersonalRemoteOrientationScope();
    await scope.restore();
    expect(calls, isEmpty);
    await scope.select(PersonalRemoteOrientation.landscape);
    await scope.select(PersonalRemoteOrientation.portrait);
    await scope.restore();
    expect(calls.map((call) => call.method),
        everyElement('SystemChrome.setPreferredOrientations'));
    expect(calls.map((call) => call.arguments), [
      ['DeviceOrientation.landscapeLeft', 'DeviceOrientation.landscapeRight'],
      ['DeviceOrientation.portraitUp'],
      [],
    ]);
  });

  test('麦克风权限拒绝时不启动 Windows 音频端点', () async {
    messenger.setMockMethodCallHandler(
      PersonalMicrophoneController.channel,
      (call) async => call.method == 'permission' ? 'denied' : null,
    );
    addTearDown(() => messenger.setMockMethodCallHandler(
        PersonalMicrophoneController.channel, null));
    final commands = <(int, bool)>[];
    final reports = <String>[];
    final mic = PersonalMicrophoneController(
      command: (run, enabled) async => commands.add((run, enabled)),
      report: (state, message) => reports.add(state),
    );
    addTearDown(mic.dispose);
    await mic.start();
    expect(commands, isEmpty);
    expect(reports, ['error']);
    expect(mic.state, PersonalMicState.off);
  });

  test('权限弹窗暂时遮挡远控，授权后可继续启动，离开前台后停止', () async {
    final permission = Completer<String>();
    final calls = <MethodCall>[];
    messenger.setMockMethodCallHandler(PersonalMicrophoneController.channel,
        (call) async {
      calls.add(call);
      return call.method == 'permission' ? permission.future : null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(
        PersonalMicrophoneController.channel, null));
    final commands = <(int, bool)>[];
    final microphone = PersonalMicrophoneController(
      command: (run, enabled) async => commands.add((run, enabled)),
      report: (_, message) => fail(message),
    );
    final start = microphone.start();
    expect(microphone.state, PersonalMicState.permission);
    await microphone.stop(requestingPermission: false);
    permission.complete('granted');
    await start;
    final run = commands.single.$1;
    expect(microphone.state, PersonalMicState.waiting);
    await microphone.stop(requestingPermission: false);
    expect(microphone.state, PersonalMicState.off);
    microphone.dispose();
    await microphone.onPeerEvent({
      'type': 'microphone',
      'run': run,
      'state': 'ready',
    });
    expect(commands, [(run, true), (run, false)]);
    expect(calls.map((call) => call.method), ['permission', 'stop']);
  });

  test('收到当前会话的播放确认后才显示传输中，停止后忽略迟到确认', () async {
    final calls = <MethodCall>[];
    messenger.setMockMethodCallHandler(PersonalMicrophoneController.channel,
        (call) async {
      calls.add(call);
      return call.method == 'permission' ? 'granted' : null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(
        PersonalMicrophoneController.channel, null));
    final commands = <(int, bool)>[];
    final mic = PersonalMicrophoneController(
      command: (run, enabled) async => commands.add((run, enabled)),
      report: (_, message) => fail(message),
    );
    addTearDown(mic.dispose);
    await mic.start();
    final run = commands.single.$1;
    Future<void> status(String state, [int? request]) => mic.onPeerEvent({
          'type': 'microphone',
          'run': request ?? run,
          'state': state,
        });
    await status('active');
    expect(mic.state, PersonalMicState.waiting);
    await status('ready');
    expect(mic.state, PersonalMicState.recording);
    await status('active', run + 1);
    expect(mic.state, PersonalMicState.recording);
    await status('active');
    expect(mic.state, PersonalMicState.active);
    await mic.stop();
    await status('active');
    expect(mic.state, PersonalMicState.off);
    expect(commands, [(run, true), (run, false)]);
    expect(calls.map((call) => call.method), ['permission', 'start', 'stop']);
  });
}
