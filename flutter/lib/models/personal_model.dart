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
