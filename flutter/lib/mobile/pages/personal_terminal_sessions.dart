import 'dart:async';
import 'package:flutter/material.dart';
import '../../desktop/pages/terminal_connection_manager.dart';
import '../../models/platform_model.dart';
import 'terminal_page.dart';

class PersonalTerminalSessions extends StatefulWidget {
  const PersonalTerminalSessions(
      {super.key,
      required this.id,
      required this.password,
      required this.isSharedPassword,
      this.forceRelay,
      this.loginMethod = ''});
  final String id, loginMethod;
  final String? password;
  final bool? isSharedPassword, forceRelay;
  @override
  State<PersonalTerminalSessions> createState() =>
      _PersonalTerminalSessionsState();
}

class _PersonalTerminalSessionsState extends State<PersonalTerminalSessions> {
  final _ids = <int>[0];
  final _closing = <int>{};
  int _selected = 0, _next = 1;
  bool _leaving = false;
  String? _error;
  void _restore(List<int> ids) {
    if (!mounted || _leaving) return;
    final missing = ids.where((id) => !_ids.contains(id)).toList()..sort();
    if (missing.isEmpty) return;
    setState(() {
      _ids.addAll(missing);
      for (final id in _ids) {
        if (id >= _next) _next = id + 1;
      }
    });
  }

  Future<void> _close(int id, {bool shellExited = false}) async {
    if (_leaving || !_ids.contains(id) || !_closing.add(id)) return;
    try {
      final ffi = TerminalConnectionManager.getExistingConnection(widget.id);
      if (!shellExited) await ffi?.terminalModels[id]?.closeTerminal();
      if (!mounted || _leaving) return;
      if (_ids.length == 1) {
        _leaving = true;
        Navigator.of(context).pop();
        return;
      }
      setState(() {
        _ids.remove(id);
        if (_selected == id) _selected = _ids.last;
      });
    } catch (error) {
      debugPrint('Failed to close terminal: $error');
      if (mounted) setState(() => _error = error.toString());
    } finally {
      _closing.remove(id);
    }
  }

  Future<void> _leave() async {
    if (_leaving) return;
    _leaving = true;
    try {
      final ffi = TerminalConnectionManager.getExistingConnection(widget.id);
      if (ffi != null &&
          !bind.sessionGetToggleOptionSync(
              sessionId: ffi.sessionId, arg: 'terminal-persistent')) {
        for (final id in _ids.toList()) {
          await ffi.terminalModels[id]?.closeTerminal();
        }
      }
      if (mounted) Navigator.of(context).pop();
    } catch (error) {
      debugPrint('Failed to leave terminals: $error');
      if (mounted) setState(() => _error = error.toString());
      _leaving = false;
    }
  }

  @override
  Widget build(BuildContext context) => WillPopScope(
      onWillPop: () async {
        await _leave();
        return false;
      },
      child: Scaffold(
        appBar: AppBar(
            title: const Text('终端'),
            leading: IconButton(
                onPressed: _leave, icon: const Icon(Icons.arrow_back)),
            actions: [
              IconButton(
                  tooltip: '新建终端',
                  onPressed: () => setState(() {
                        _selected = _next++;
                        _ids.add(_selected);
                      }),
                  icon: const Icon(Icons.add)),
              PopupMenuButton<String>(onSelected: (value) async {
                final ffi =
                    TerminalConnectionManager.getExistingConnection(widget.id);
                if (ffi == null) return;
                try {
                  await bind.sessionToggleOption(
                      sessionId: ffi.sessionId, value: 'terminal-persistent');
                  if (mounted) setState(() {});
                } catch (error) {
                  if (mounted) setState(() => _error = error.toString());
                }
              }, itemBuilder: (_) {
                final ffi =
                    TerminalConnectionManager.getExistingConnection(widget.id);
                return [
                  CheckedPopupMenuItem(
                      value: 'persistent',
                      checked: ffi != null &&
                          bind.sessionGetToggleOptionSync(
                              sessionId: ffi.sessionId,
                              arg: 'terminal-persistent'),
                      child: const Text('退出后保留终端会话'))
                ];
              }),
            ]),
        body: Column(children: [
          if (_error != null)
            MaterialBanner(content: Text(_error!), actions: [
              TextButton(
                  onPressed: () => setState(() => _error = null),
                  child: const Text('关闭'))
            ]),
          SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: Row(children: [
                for (final id in _ids)
                  Padding(
                      padding: const EdgeInsets.symmetric(horizontal: 3),
                      child: InputChip(
                          selected: _selected == id,
                          label: Text('终端 ${id + 1}'),
                          onPressed: () => setState(() => _selected = id),
                          onDeleted: () => _close(id)))
              ])),
          Expanded(
              child: IndexedStack(index: _ids.indexOf(_selected), children: [
            for (final id in _ids)
              PersonalTerminalTabFocus(
                key: ValueKey(id),
                selected: id == _selected,
                builder: (focusNode) => TerminalPage(
                  focusNode: focusNode,
                  id: widget.id,
                  terminalId: id,
                  password: widget.password,
                  isSharedPassword: widget.isSharedPassword,
                  loginMethod: widget.loginMethod,
                  forceRelay: widget.forceRelay,
                  onRequestClose: _leave,
                  onShellClosed: () => unawaited(_close(id, shellExited: true)),
                  onPersistentSessions: _restore,
                ),
              )
          ])),
        ]),
      ));
}

class PersonalTerminalTabFocus extends StatefulWidget {
  const PersonalTerminalTabFocus({
    super.key,
    required this.selected,
    required this.builder,
  });

  final bool selected;
  final Widget Function(FocusNode) builder;

  @override
  State<PersonalTerminalTabFocus> createState() => _PersonalTerminalTabFocusState();
}

class _PersonalTerminalTabFocusState extends State<PersonalTerminalTabFocus> {
  final _node = FocusNode();

  @override
  void initState() {
    super.initState();
    if (widget.selected) _node.requestFocus();
  }

  @override
  void didUpdateWidget(PersonalTerminalTabFocus oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.selected && !oldWidget.selected) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && widget.selected) _node.requestFocus();
      });
    }
  }

  @override
  Widget build(BuildContext context) =>
      ExcludeFocus(excluding: !widget.selected, child: widget.builder(_node));

  @override
  void dispose() {
    _node.dispose();
    super.dispose();
  }
}
