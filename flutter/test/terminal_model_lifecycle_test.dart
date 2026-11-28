import 'dart:async';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:uuid/uuid.dart';
import 'package:flutter_hbb/models/terminal_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:xterm/xterm.dart';

class _FakeFFI implements FFI {
  @override
  String id = 'test-peer';

  @override
  final sessionId = UuidValue('bb71bb66-6c10-493d-80ca-5b3cf6ed1111');

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _TerminalBinding extends Fake implements RustdeskImpl {
  final dispatch = Completer<void>();
  final actions = <String>[];

  @override
  Future<void> sessionOpenTerminal({required UuidValue sessionId, required int terminalId,
      required int rows, required int cols, dynamic hint}) async {
    await dispatch.future;
    actions.add('open $terminalId');
  }

  @override
  Future<void> sessionCloseTerminal({required UuidValue sessionId,
      required int terminalId, dynamic hint}) async {
    actions.add('close $terminalId');
  }
}

void main() {
  test('closing a tab queues close after open without waiting for the peer', () async {
    final binding = _TerminalBinding();
    platformFFI.setBindingForTesting(binding);
    final model = TerminalModel(_FakeFFI(), 2);
    addTearDown(model.dispose);
    final opened = model.openTerminal();
    final reconnect = model.openTerminal(force: true);
    final closed = model.closeTerminal();
    binding.dispatch.complete();
    await Future.wait([opened, reconnect, closed]);
    expect(binding.actions, ['open 2', 'open 2', 'close 2']);
  });

  test('builds its terminal with the wheel button fix', () {
    final model = TerminalModel(_FakeFFI());
    addTearDown(model.dispose);

    final captured = <String>[];
    model.terminal.onOutput = captured.add;
    model.terminal.write('\x1b[?1000h\x1b[?1006h');
    model.terminal.mouseInput(
      TerminalMouseButton.wheelUp,
      TerminalMouseButtonState.down,
      const CellOffset(10, 5),
    );

    expect(captured.single, '\x1b[<64;11;6M');
  });
}
