import 'package:flutter/material.dart';

typedef PersonalWakeSettings = ({List<int>? mac, String? via});
typedef PersonalWakeSender = ({String id, String name, bool online});

Future<PersonalWakeSettings?> showPersonalWakeSettings(
  BuildContext context, {
  required PersonalWakeSettings current,
  required bool routerAvailable,
  required List<PersonalWakeSender> senders,
}) {
  final form = GlobalKey<FormState>();
  final savedVia = current.via;
  final selectedSenderExists = senders.any((sender) => sender.id == savedVia);
  var via = savedVia ?? (current.mac != null || routerAvailable ? '' : null);
  List<int>? mac;
  return showDialog<PersonalWakeSettings>(
    context: context,
    builder: (context) => AlertDialog(
      title: const Text('设置远程唤醒'),
      content: SizedBox(
        width: 460,
        child: SingleChildScrollView(
          child: Form(
            key: form,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                TextFormField(
                  initialValue: current.mac
                      ?.map((byte) =>
                          byte.toRadixString(16).padLeft(2, '0').toUpperCase())
                      .join(':'),
                  decoration: const InputDecoration(labelText: '目标设备的 MAC 地址'),
                  autocorrect: false,
                  validator: (value) => _parseMac(value ?? '') == null
                      ? '请输入有效的 6 字节 MAC 地址'
                      : null,
                  onSaved: (value) => mac = _parseMac(value ?? ''),
                ),
                const SizedBox(height: 12),
                DropdownButtonFormField<String>(
                  value: via,
                  isExpanded: true,
                  decoration: const InputDecoration(labelText: '唤醒包由谁发送'),
                  items: [
                    DropdownMenuItem(
                      value: '',
                      enabled: routerAvailable,
                      child: Text(routerAvailable ? '路由器' : '路由器未配置唤醒'),
                    ),
                    for (final sender in senders)
                      DropdownMenuItem(
                        value: sender.id,
                        child: Text(
                          '${sender.name} · ${sender.online ? '在线' : '离线'}',
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    if (savedVia != null && !selectedSenderExists)
                      DropdownMenuItem(
                        value: savedVia,
                        enabled: false,
                        child: Text('$savedVia · 不可用'),
                      ),
                  ],
                  onChanged: (value) => via = value,
                  validator: (value) {
                    if ((value == '' && routerAvailable) ||
                        senders.any((sender) => sender.id == value)) {
                      return null;
                    }
                    return '请选择可用的发送设备';
                  },
                ),
              ],
            ),
          ),
        ),
      ),
      actions: [
        if (current.mac != null)
          TextButton(
            onPressed: () => Navigator.pop<PersonalWakeSettings>(
                context, (mac: null, via: null)),
            child: const Text('清除唤醒设置'),
          ),
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('取消'),
        ),
        FilledButton(
          onPressed: () {
            final state = form.currentState;
            if (state == null || !state.validate()) return;
            state.save();
            Navigator.pop<PersonalWakeSettings>(
                context, (mac: mac, via: via == '' ? null : via));
          },
          child: const Text('确定'),
        ),
      ],
    ),
  );
}

List<int>? _parseMac(String text) {
  final hex = text.trim().replaceAll(RegExp('[-:]'), '');
  if (!RegExp(r'^[0-9a-fA-F]{12}$').hasMatch(hex)) return null;
  final bytes = [
    for (var i = 0; i < hex.length; i += 2)
      int.parse(hex.substring(i, i + 2), radix: 16),
  ];
  return bytes.every((byte) => byte == 0) || (bytes.first & 1) != 0
      ? null
      : bytes;
}
