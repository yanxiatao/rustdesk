import 'dart:async';

import 'package:flutter/material.dart';

import '../../common.dart';
import '../../models/personal_model.dart';
import '../../models/platform_model.dart';
import 'personal_device_fields.dart';

class PersonalDevices extends StatefulWidget {
  const PersonalDevices({super.key});

  @override
  State<PersonalDevices> createState() => _PersonalDevicesState();
}

class _PersonalDevicesState extends State<PersonalDevices> {
  bool? _paired;
  bool _admin = false;
  bool _busy = false;
  String _localId = '';
  String _search = '';
  String _tag = '';
  String? _error;
  Timer? _refresh;
  List<Map<String, dynamic>> _devices = [];

  @override
  void initState() {
    super.initState();
    unawaited(_load());
    _refresh = Timer.periodic(const Duration(seconds: 12), (_) {
      unawaited(_load());
    });
  }

  @override
  void dispose() {
    _refresh?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    if (_busy) return;
    _busy = true;
    try {
      final status = await personalCommand({'op': 'status'});
      if (!mounted) return;
      setState(() {
        _paired = status['paired'] == true;
        _error = null;
      });
      if (_paired != true) return;
      final data = await personalRequest({'op': 'devices'});
      final devices =
          (data['reply']['devices'] as List).cast<Map<String, dynamic>>();
      if (!mounted) return;
      setState(() {
        _devices = devices;
        _admin = data['roles']['admin'] == true;
        _localId = data['id'] as String;
      });
    } catch (error) {
      if (mounted) setState(() => _error = personalErrorMessage(error));
    } finally {
      _busy = false;
    }
  }

  Future<bool> _perform(Future<void> Function() action) async {
    if (_busy || !mounted) return false;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await action();
      return true;
    } catch (error) {
      if (mounted) setState(() => _error = personalErrorMessage(error));
      return false;
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _edit(Map<String, dynamic> device) async {
    final fields = await showPersonalDeviceFields(context, '编辑设备', [
      ('名称', device['alias']),
      ('标签（逗号分隔）', (device['tags'] as List).join(', ')),
      ('备注', device['note']),
      (
        '权限（control、host 或 admin，逗号分隔）',
        (device['roles'] as Map)
            .entries
            .where((entry) => entry.value == true)
            .map((entry) => entry.key)
            .join(', ')
      ),
    ]);
    if (fields == null) return;
    final roles = fields[3].split(',').map((role) => role.trim()).toSet();
    final saved = await _perform(() async {
      await personalRequest({
        'op': 'edit',
        'id': device['id'],
        'alias': fields[0],
        'tags': fields[1]
            .split(',')
            .map((s) => s.trim())
            .where((s) => s.isNotEmpty)
            .toList(),
        'note': fields[2],
        'roles': {
          for (final role in ['admin', 'control', 'host'])
            role: roles.contains(role)
        },
      });
    });
    if (saved) await _load();
  }

  Future<void> _wakeConfig(String id) async {
    final fields = await showPersonalDeviceFields(context, '设置远程唤醒', [
      ('MAC 地址（留空清除）', ''),
      ('唤醒设备 ID（留空由路由器发送）', ''),
    ]);
    if (fields == null) return;
    final saved = await _perform(() async {
      final mac = fields[0].replaceAll(RegExp('[-:]'), '');
      if (mac.isNotEmpty && !RegExp(r'^[0-9a-fA-F]{12}$').hasMatch(mac)) {
        throw StateError('请输入 6 字节 MAC 地址');
      }
      await personalRequest({
        'op': 'set_wake',
        'id': id,
        'via': fields[1].isEmpty ? null : fields[1],
        'mac': mac.isEmpty
            ? null
            : [
                for (var index = 0; index < 12; index += 2)
                  int.parse(mac.substring(index, index + 2), radix: 16),
              ],
      });
    });
    if (saved) await _load();
  }

  Future<bool> _confirm(String title, String message) async =>
      await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(title),
          content: Text(message),
          actions: [
            TextButton(
                onPressed: () => Navigator.pop(context, false),
                child: const Text('取消')),
            TextButton(
                onPressed: () => Navigator.pop(context, true),
                child: const Text('确定')),
          ],
        ),
      ) ??
      false;

  Future<void> _action(String action, Map<String, dynamic> device) async {
    final id = device['id'] as String;
    switch (action) {
      case 'edit':
        await _edit(device);
      case 'revoke':
        if (!await _confirm('撤销设备', '撤销会结束该设备的会话，并要求它重新配对。')) {
          return;
        }
        final saved = await _perform(() async {
          await personalRequest({'op': 'revoke', 'id': id});
        });
        if (saved) await _load();
      case 'wake-config':
        await _wakeConfig(id);
      case 'wake':
        await _perform(() async {
          await personalRequest({'op': 'wake', 'id': id});
          if (mounted) {
            ScaffoldMessenger.of(context)
                .showSnackBar(const SnackBar(content: Text('唤醒包已发送，等待设备上线')));
          }
        });
      case 'bitrate':
        const key = 'personal-bitrate-mbps';
        final value = bind.mainGetPeerOptionSync(id: id, key: key);
        final fields = await showPersonalDeviceFields(context, '设置下次会话的画质', [
          ('码率上限（1–500 Mb/s，留空为自动）', value),
        ]);
        if (fields == null) return;
        await _perform(() async {
          final input = fields.single;
          final limit = int.tryParse(input);
          if (input.isNotEmpty && (limit == null || limit < 1 || limit > 500)) {
            throw StateError('请输入 1 到 500 之间的整数');
          }
          if (!bind.mainSetPeerOptionSync(id: id, key: key, value: input)) {
            throw StateError('无法保存设备码率');
          }
        });
      default:
        await connect(context, id,
            isFileTransfer: action == 'files',
            isTerminal: action == 'terminal',
            isTcpTunneling: action == 'tunnel',
            loginMethod: action == 'extension' ? 'personal-extension' : '');
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_paired != true) {
      if (_paired == null && _error == null) return const SizedBox.shrink();
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: SelectableText(_error ?? '请在设置的「ID/中继服务器」配置本机。'),
        ),
      );
    }
    final tags = _devices
        .expand((device) => (device['tags'] as List).cast<String>())
        .toSet()
        .toList()
      ..sort();
    final devices = _devices.where((device) {
      final text =
          '${device['id']} ${device['alias']} ${device['note']} ${device['tags']}'
              .toLowerCase();
      return text.contains(_search) &&
          (_tag.isEmpty || (device['tags'] as List).contains(_tag));
    }).toList();
    return Padding(
      padding: const EdgeInsets.all(12),
      child: Column(
        children: [
          Row(
            children: [
              Expanded(
                  child: TextField(
                onChanged: (text) =>
                    setState(() => _search = text.toLowerCase().trim()),
                decoration: const InputDecoration(
                    prefixIcon: Icon(Icons.search), hintText: '搜索设备'),
              )),
              IconButton(
                  onPressed: _busy ? null : _load,
                  icon: const Icon(Icons.refresh),
                  tooltip: '刷新'),
              if (isWindows)
                PopupMenuButton<String>(
                  onSelected: (_) async {
                    const key = 'personal-mute-on-session';
                    final muted = bind.mainGetOptionSync(key: key) == 'Y';
                    await _perform(() async {
                      await bind.mainSetOption(
                          key: key, value: muted ? '' : 'Y');
                    });
                  },
                  itemBuilder: (_) => [
                    CheckedPopupMenuItem(
                      value: 'mute',
                      checked: bind.mainGetOptionSync(
                              key: 'personal-mute-on-session') ==
                          'Y',
                      child: const Text('本机被控时静音'),
                    ),
                  ],
                ),
            ],
          ),
          if (tags.isNotEmpty)
            DropdownButton<String>(
              value: tags.contains(_tag) ? _tag : '',
              items: [
                const DropdownMenuItem(value: '', child: Text('全部标签')),
                for (final tag in tags)
                  DropdownMenuItem(value: tag, child: Text(tag)),
              ],
              onChanged: (value) => setState(() => _tag = value ?? ''),
            ),
          if (_error != null) SelectableText(_error!),
          if (_busy) const LinearProgressIndicator(),
          Expanded(
            child: ListView.builder(
              itemCount: devices.length,
              itemBuilder: (context, index) {
                final device = devices[index];
                final id = device['id'] as String;
                final alias = device['alias'] as String;
                final online = device['online'] == true;
                final lastSeen = device['last_seen'] as int?;
                final local = id == _localId;
                final label = online
                    ? '在线'
                    : lastSeen == null
                        ? '离线'
                        : '离线 · ${DateTime.fromMillisecondsSinceEpoch(lastSeen * 1000).toLocal().toString().substring(0, 16)}';
                return ListTile(
                  leading: Icon(
                      device['platform'] == 'Android'
                          ? Icons.phone_android
                          : Icons.computer,
                      color: online
                          ? Theme.of(context).colorScheme.primary
                          : null),
                  title: Text(alias.isEmpty ? id : alias),
                  subtitle: Text('$id · $label${local ? ' · 本机' : ''}'),
                  onTap: !local && online
                      ? () => _action('desktop', device)
                      : null,
                  trailing: PopupMenuButton<String>(
                    enabled: !_busy,
                    onSelected: (value) => _action(value, device),
                    itemBuilder: (_) => [
                      if (!local)
                        const PopupMenuItem(
                            value: 'bitrate', child: Text('画质设置')),
                      if (!local && online) ...[
                        const PopupMenuItem(
                            value: 'files', child: Text('文件传输')),
                        if (device['platform'] == 'Windows')
                          const PopupMenuItem(
                              value: 'terminal', child: Text('终端')),
                        if (isAndroid && device['platform'] == 'Windows')
                          const PopupMenuItem(
                              value: 'extension', child: Text('用作无线副屏')),
                        if (isDesktop && device['platform'] == 'Windows')
                          const PopupMenuItem(
                              value: 'tunnel', child: Text('端口映射')),
                      ],
                      if (!online && device['wake_configured'] == true)
                        const PopupMenuItem(value: 'wake', child: Text('唤醒')),
                      if (_admin) ...[
                        const PopupMenuItem(value: 'edit', child: Text('编辑')),
                        const PopupMenuItem(
                            value: 'wake-config', child: Text('设置唤醒')),
                        if (!local)
                          const PopupMenuItem(
                              value: 'revoke', child: Text('撤销配对')),
                      ],
                    ],
                  ),
                );
              },
            ),
          ),
        ],
      ),
    );
  }
}
