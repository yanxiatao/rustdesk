import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/mobile/pages/personal_terminal_sessions.dart';
import 'package:flutter_hbb/models/terminal_mouse_handler.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:xterm/xterm.dart';

void main() {
  testWidgets('新建和切换终端后只有当前标签收到键盘输入', (tester) async {
    final received = [StringBuffer(), StringBuffer()];
    final controllers = [TerminalController(), TerminalController()];
    for (final controller in controllers) {
      addTearDown(controller.dispose);
    }
    final terminals = [
      for (final output in received) Terminal(onOutput: output.write)
    ];
    var selected = 0;
    var count = 1;
    await tester.pumpWidget(MaterialApp(
        home: StatefulBuilder(
      builder: (context, setState) => Scaffold(
          body: Column(children: [
        InputChip(
            label: const Text('切换'),
            onPressed: () => setState(() {
                  count = 2;
                  selected = 1 - selected;
                })),
        Expanded(
            child: IndexedStack(index: selected, children: [
          for (var i = 0; i < count; i++)
            PersonalTerminalTabFocus(
              selected: selected == i,
              builder: (node) => TerminalMouseInteraction(terminals[i],
                  controller: controllers[i], focusNode: node),
            ),
        ])),
      ])),
    )));
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    for (final expected in [
      ['\r', '\r'],
      ['\r\r', '\r'],
      ['\r\r', '\r\r'],
    ]) {
      await tester.tap(find.text('切换'));
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      expect(received.map((output) => output.toString()), expected);
    }
  });
}
