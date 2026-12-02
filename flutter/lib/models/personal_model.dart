import 'dart:convert';

import 'platform_model.dart';

bool get personalMode => bind.mainGetCommonSync(key: 'personal-mode') == 'true';

class UnreadablePersonalProfile extends StateError {
  UnreadablePersonalProfile(super.message);
}

Future<Map<String, dynamic>> personalCommand(
    Map<String, dynamic> command) async {
  final response =
      await bind.mainGetCommon(key: 'personal-request:${jsonEncode(command)}');
  final result = jsonDecode(response) as Map<String, dynamic>;
  if (result['error'] != null) {
    if (result['unreadable_profile'] == true) {
      throw UnreadablePersonalProfile(result['error'].toString());
    }
    throw StateError(result['error'].toString());
  }
  return result;
}

Future<Map<String, dynamic>> personalRequest(Map<String, dynamic> request) =>
    personalCommand({'op': 'request', 'request': request});

String personalErrorMessage(Object error) =>
    error is StateError ? error.message : error.toString();


/// Transport for the existing, server-issued one-time pairing code.
class PersonalPairingInvitation {
  const PersonalPairingInvitation(
      this.host, this.controlPort, this.relayPort, this.ca, this.code);
  static const _prefix = 'rustdesk-personal-invite:';
  final String host;
  final int controlPort;
  final int relayPort;
  final String ca;
  final String code;

  String encode() => '$_prefix${jsonEncode({
        'v': 1, 'host': host, 'control': controlPort,
        'relay': relayPort, 'ca': ca, 'code': code,
      })}';

  factory PersonalPairingInvitation.decode(String text) {
    if (!text.startsWith(_prefix) || text.length > 2953) {
      throw const FormatException('Invalid personal invitation');
    }
    final value = jsonDecode(text.substring(_prefix.length));
    if (value is! Map<String, dynamic> || value['v'] != 1) {
      throw const FormatException('Unknown personal invitation version');
    }
    final host = value['host'];
    final control = value['control'];
    final relay = value['relay'];
    final ca = value['ca'];
    final code = value['code'];
    if (host is! String || host.trim().isEmpty || host.length > 253 ||
        host.contains(RegExp(r'\s|/|@')) ||
        control is! int || control < 1 || control > 65535 ||
        relay is! int || relay < 1 || relay > 65535 ||
        ca is! String || ca.isEmpty || base64Decode(ca).isEmpty ||
        code is! String || !RegExp(r'^[0-9a-fA-F]{64}$').hasMatch(code)) {
      throw const FormatException('Invalid personal invitation fields');
    }
    return PersonalPairingInvitation(host, control, relay, ca, code);
  }
}

class PersonalDeviceActions {
  final _active = <String>{};

  bool begin(String id) => _active.add(id);
  bool isActive(String id) => _active.contains(id);
  void finish(String id) => _active.remove(id);
}
