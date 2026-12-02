import 'dart:async';

import 'package:flutter/material.dart';

import '../../common.dart';
import '../../mobile/pages/personal_port_forward_page.dart';
import '../../models/model.dart' show ConnType;
import '../../models/personal_model.dart';
import '../../models/platform_model.dart';
import 'personal_device_fields.dart';
import 'personal_wake_settings.dart';
import 'personal_wake_wait.dart';

class PersonalDevices extends StatefulWidget {
  const PersonalDevices({super.key, this.switchFrom});

  final String? switchFrom;

  @override
  State<PersonalDevices> createState() => _PersonalDevicesState();
}

class _PersonalDevicesState extends State<PersonalDevices> {
  bool? _paired;
  bool _admin = false;
  bool _canControl = false;
  bool _refreshing = false;
  bool _waitingForWake = false;
  final _actions = PersonalDeviceActions();
  Future<void> _favoriteWrites = Future.value();
  String _localId = '';
  String _search = '';
  String _tag = '';
  bool _favoritesOnly = false;
  Set<String> _favorites = {};
  String? _error;
  String? _loadError;
  Timer? _refresh;
  List<Map<String, dynamic>>? _devices;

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
    if (!mounted || _refreshing) return;
    setState(() => _refreshing = true);
    try {
      final status = await personalCommand({'op': 'status'});
      if (!mounted) return;
      setState(() {
        _paired = status['paired'] == true;
        if (_paired != true) {
          _devices = null;
          _loadError = null;
        }
      });
      if (_paired != true) return;
      final data = await personalRequest({'op': 'devices'});
      final devices =
          (data['reply']['devices'] as List).cast<Map<String, dynamic>>();
      await _favoriteWrites;
      final favorites = await bind.mainGetFav();
      if (!mounted) return;
      setState(() {
        _loadError = null;
        _devices = devices;
        _favorites = favorites.toSet();
        _admin = data['roles']['admin'] == true;
        _canControl = data['roles']['control'] == true;
        _localId = data['id'] as String;
      });
    } catch (error) {
      final message = personalErrorMessage(error);
      debugPrint('Personal device list load failed: $message');
      if (mounted) {
        setState(() => _loadError = message);
      }
    } finally {
      if (mounted) setState(() => _refreshing = false);
    }
  }

  bool _canConnect(Map<String, dynamic> device) =>
      _canControl &&
      device['id'] != _localId &&
      (device['roles'] as Map)['host'] == true;

  Future<void> _wakeAndConnect(Map<String, dynamic> device) async {
    if (_waitingForWake) {
      ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('正在等待另一台设备上线')));
      return;
    }
    _waitingForWake = true;
    try {
      await _runDevice(device['id'] as String, () => _waitForWake(device));
    } finally {
      _waitingForWake = false;
    }
  }

  Future<void> _waitForWake(Map<String, dynamic> device) async {
    final id = device['id'] as String;
    final alias = device['alias'] as String;
    var ready = false;
    Stopwatch? onlineAt;
    await _perform(() async {
      await personalRequest({'op': 'wake', 'id': id});
      if (!mounted) return;
      ready = await showDialog<bool>(
            context: context,
            barrierDismissible: false,
            builder: (context) => PersonalWakeWait(
              name: alias.isEmpty ? id : alias,
              isOnline: () async {
                final data = await personalRequest({'op': 'devices'});
                final online = data['roles']['control'] == true &&
                    (data['reply']['devices'] as List).any((entry) =>
                        entry['id'] == id &&
                        entry['roles']['host'] == true &&
                        entry['online'] == true);
                if (online) onlineAt ??= Stopwatch()..start();
                return online;
              },
            ),
          ) ==
          true;
    });
    if (ready && mounted && ModalRoute.of(context)?.isCurrent == true) {
      ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('设备已上线，正在连接')));
      debugPrint('Personal wake online-to-connect: ${onlineAt?.elapsedMilliseconds} ms');
      await connect(context, id);
    } else if (mounted) {
      await _load();
    }
  }

  Future<void> _runDevice(String id, Future<void> Function() action) async {
    if (!mounted || !_actions.begin(id)) return;
    setState(() {});
    try {
      await _perform(action);
    } finally {
      _actions.finish(id);
      if (mounted) setState(() {});
    }
  }

  Future<bool> _perform(Future<void> Function() action) async {
    if (!mounted) return false;
    setState(() => _error = null);
    try {
      await action();
      return true;
    } catch (error) {
      if (mounted) setState(() => _error = personalErrorMessage(error));
      return false;
    }
  }

  Future<void> _edit(Map<String, dynamic> device) async {
    final roles = (device['roles'] as Map).cast<String, bool>();
    var updatedRoles = roles;
    final fields = await showPersonalDeviceFields(context, '编辑设备', [
      ('名称', device['alias']),
      ('标签（逗号分隔）', (device['tags'] as List).join(', ')),
      ('备注', device['note']),
    ],
        additionalField: FormField<Map<String, bool>>(
          initialValue: roles,
          onSaved: (value) => updatedRoles = value!,
          validator: (value) {
            if (value?['control'] != true && value?['host'] != true) {
              return '至少保留主控或被控权限';
            }
            if (value?['admin'] == true && value?['control'] != true) {
              return '管理员需要主控权限';
            }
            return null;
          },
          builder: (field) {
            final value = field.value!;
            return Column(
              children: [
                for (final (key, name) in [
                  ('control', '主控'),
                  ('host', '被控'),
                  ('admin', '管理员'),
                ])
                  CheckboxListTile(
                    dense: true,
                    contentPadding: EdgeInsets.zero,
                    title: Text(name),
                    value: value[key] == true,
                    onChanged: (checked) =>
                        field.didChange({...value, key: checked == true}),
                  ),
                if (field.hasError)
                  Text(field.errorText!,
                      style: TextStyle(
                          color: Theme.of(field.context).colorScheme.error)),
              ],
            );
          },
        ));
    if (fields == null || !mounted) return;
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
        'roles': updatedRoles,
      });
    });
    if (saved) await _load();
  }

  Future<void> _wakeConfig(String id) async {
    late final PersonalWakeSettings current;
    late final bool routerAvailable;
    final loaded = await _perform(() async {
      final result = await personalRequest({'op': 'get_wake', 'id': id});
      final reply = result['reply'] as Map<String, dynamic>;
      if (reply['op'] != 'wake_configuration') {
        throw StateError('服务端未返回唤醒设置');
      }
      current = (
        mac: (reply['mac'] as List?)?.cast<int>(),
        via: reply['via'] as String?,
      );
      routerAvailable = reply['router_available'] == true;
    });
    if (!loaded || !mounted) return;
    final senders = <PersonalWakeSender>[
      for (final device in _devices ?? const <Map<String, dynamic>>[])
        if (device['id'] != id &&
            device['platform'] == 'Windows' &&
            (device['roles'] as Map)['host'] == true)
          (
            id: device['id'] as String,
            name: (device['alias'] as String).isEmpty
                ? device['id'] as String
                : device['alias'] as String,
            online: device['online'] == true,
          ),
    ];
    final settings = await showPersonalWakeSettings(
      context,
      current: current,
      routerAvailable: routerAvailable,
      senders: senders,
    );
    if (settings == null || !mounted) return;
    final saved = await _perform(() async {
      await personalRequest({
        'op': 'set_wake',
        'id': id,
        'via': settings.via,
        'mac': settings.mac,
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

  Future<void> _action(String action, Map<String, dynamic> device) =>
      _runDevice(device['id'] as String, () => _performAction(action, device));

  Future<void> _performAction(String action, Map<String, dynamic> device) async {
    final id = device['id'] as String;
    switch (action) {
      case 'favorite':
        final write = _favoriteWrites.then((_) async {
          final favorites = (await bind.mainGetFav()).toSet();
          if (!favorites.remove(id)) favorites.add(id);
          await bind.mainStoreFav(favs: favorites.toList());
          if (mounted) setState(() => _favorites = favorites);
        });
        _favoriteWrites = write.then<void>((_) {}, onError: (Object error) {
          debugPrint('Personal favorite write failed: $error');
        });
        await write;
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
                .showSnackBar(const SnackBar(content: Text('唤醒包已发送')));
          }
        });
      case 'tunnel' when isAndroid:
        await Navigator.of(context).push<void>(MaterialPageRoute(
          builder: (context) => PersonalPortForwardPage(id: id),
        ));
      case 'bitrate':
        const bitrateKey = 'personal-bitrate-mbps';
        const fpsKey = 'custom-fps';
        final fps = bind.mainGetPeerOptionSync(id: id, key: fpsKey);
        final settings = await showPersonalVideoSettings(
          context,
          title: '设置下次会话的画质',
          fps: fps,
          bitrate: bind.mainGetPeerOptionSync(id: id, key: bitrateKey),
          dataSaver: bind.mainGetPeerOptionSync(id: id, key: personalDataSaverOption),
          automaticDataSaver: isAndroid,
        );
        if (settings == null) return;
        await _perform(() async {
          final changedFps = settings.changedFps;
          if (changedFps != null && !bind.mainSetPeerOptionSync(
              id: id, key: fpsKey, value: changedFps.toString())) {
            throw StateError('无法保存设备帧率');
          }
          if (!bind.mainSetPeerOptionSync(
              id: id, key: bitrateKey, value: settings.bitrate)) {
            throw StateError('无法保存设备码率');
          }
          if (!bind.mainSetPeerOptionSync(
              id: id,
              key: personalDataSaverOption,
              value: settings.dataSaver)) {
            throw StateError('无法保存设备省流设置');
          }
        });
      default:
        if (!mounted || !_canConnect(device)) return;
        if (action == 'high-refresh' &&
            isDesktop &&
            bind.peerGetSessionsCount(
                id: id, connType: ConnType.defaultConn.index) > 0) {
          ScaffoldMessenger.of(context).showSnackBar(const SnackBar(
            content: Text('请关闭该设备的桌面会话，再使用高刷连接'),
          ));
          return;
        }
        await connect(context, id,
            isFileTransfer: action == 'files',
            isTerminal: action == 'terminal',
            isTcpTunneling: action == 'tunnel',
            loginMethod: switch (action) {
              'extension' => 'personal-extension',
              'high-refresh' => 'personal-high-refresh',
              _ => '',
            });
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_paired != true) {
      if (_paired == null && _loadError == null) return const SizedBox.shrink();
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: SelectableText(_loadError ?? '请在设置的「ID/中继服务器」配置本机。'),
        ),
      );
    }
    final picker = widget.switchFrom != null;
    final snapshot = _devices ?? const <Map<String, dynamic>>[];
    final candidates = picker
        ? snapshot
            .where((device) =>
                _canConnect(device) &&
                device['id'] != widget.switchFrom &&
                device['online'] == true)
            .toList()
        : snapshot;
    final tags = candidates
        .expand((device) => (device['tags'] as List).cast<String>())
        .toSet()
        .toList()
      ..sort();
    final matching = candidates.where((device) {
      final text =
          '${device['id']} ${device['alias']} ${device['note']} ${device['tags']}'
              .toLowerCase();
      return text.contains(_search) &&
          (_tag.isEmpty || (device['tags'] as List).contains(_tag));
    }).toList();
    final devices = [
      ...matching.where((device) => _favorites.contains(device['id'])),
      if (!_favoritesOnly)
        ...matching.where((device) => !_favorites.contains(device['id'])),
    ];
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
                isSelected: _favoritesOnly,
                onPressed: () => setState(() => _favoritesOnly = !_favoritesOnly),
                icon: const Icon(Icons.star_outline),
                selectedIcon: const Icon(Icons.star),
                tooltip: _favoritesOnly ? '查看全部设备' : '只看收藏设备',
              ),
              IconButton(
                  onPressed: _refreshing ? null : _load,
                  icon: const Icon(Icons.refresh),
                  tooltip: '刷新'),
              if (!picker && isWindows)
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
          if (_refreshing) const LinearProgressIndicator(),
          if (_loadError != null)
            if (_devices == null)
              SelectableText(_loadError!)
            else
              const Text('设备状态可能已过期，正在等待下次刷新'),
          if ((_favoritesOnly || picker) && devices.isEmpty && !_refreshing)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 16),
              child: Text(_favoritesOnly
                  ? '没有符合筛选条件的收藏设备'
                  : '没有可切换的在线设备'),
            ),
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
                final busy = _actions.isActive(id);
                final favorite = _favorites.contains(id);
                final canConnect = _canConnect(device);
                final canWake =
                    canConnect && !online && device['wake_configured'] == true;
                final details = [
                  (device['tags'] as List).join('、'),
                  device['note'] as String,
                ].where((value) => value.isNotEmpty).join(' · ');
                final label = online
                    ? '在线'
                    : lastSeen == null
                        ? '离线'
                        : '离线 · ${DateTime.fromMillisecondsSinceEpoch(lastSeen * 1000).toLocal().toString().substring(0, 16)}';
                return ListTile(
                  key: ValueKey(id),
                  leading: Icon(
                      device['platform'] == 'Android'
                          ? Icons.phone_android
                          : Icons.computer,
                      color: online
                          ? Theme.of(context).colorScheme.primary
                          : null),
                  title: Row(children: [
                    Flexible(child: Text(alias.isEmpty ? id : alias)),
                    if (favorite)
                      const Padding(
                        padding: EdgeInsetsDirectional.only(start: 5),
                        child: Icon(Icons.star, size: 16, semanticLabel: '已收藏'),
                      ),
                  ]),
                  subtitle: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [Text(
                    [
                      '$id · $label${local ? ' · 本机' : ''}${canWake ? ' · 点按唤醒并连接' : ''}',
                      if (!picker && details.isNotEmpty) details,
                    ].join('\n'),
                    maxLines: 3,
                    overflow: TextOverflow.ellipsis,
                  ),
                    if (!picker && favorite && online && canConnect)
                      Wrap(spacing: 8, children: [
                        for (final (action, label) in [
                          ('desktop', '打开桌面'),
                          ('files', '传文件'),
                          ('high-refresh', '高刷连接'),
                        ])
                          TextButton(
                            onPressed: busy ? null : () => _action(action, device),
                            child: Text(label),
                          ),
                      ]),
                  ]),
                  onTap: busy || !canConnect
                      ? null
                      : online
                          ? () {
                              if (picker) {
                                Navigator.of(context).pop(id);
                              } else {
                                _action('desktop', device);
                              }
                            }
                          : canWake
                              ? () => _wakeAndConnect(device)
                              : null,
                  trailing: picker ? null : PopupMenuButton<String>(
                    enabled: !busy,
                    onSelected: (value) => _action(value, device),
                    itemBuilder: (_) => [
                      if (!local)
                        PopupMenuItem(
                            value: 'favorite',
                            child: Text(favorite ? '取消收藏' : '收藏设备')),
                      if (!local)
                        const PopupMenuItem(
                            value: 'bitrate', child: Text('画质设置')),
                      if (canConnect && online) ...[
                        const PopupMenuItem(
                            value: 'high-refresh', child: Text('高刷连接')),
                        const PopupMenuItem(
                            value: 'files', child: Text('文件传输')),
                        if (device['platform'] == 'Windows')
                          const PopupMenuItem(
                              value: 'terminal', child: Text('终端')),
                        if (isAndroid && device['platform'] == 'Windows')
                          const PopupMenuItem(
                              value: 'extension', child: Text('用作无线副屏')),
                        if ((isDesktop || isAndroid) &&
                            device['platform'] == 'Windows')
                          const PopupMenuItem(
                              value: 'tunnel', child: Text('端口映射')),
                      ],
                      if (canWake)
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
