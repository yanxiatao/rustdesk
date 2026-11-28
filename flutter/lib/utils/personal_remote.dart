import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

class PersonalRemoteChannel {
  static const channel = MethodChannel('rustdesk/personal_remote');
  static Future<void> openDriver() async {
    final uri =
        Uri.parse('https://github.com/nefarius/ViGEmBus/releases/tag/v1.22.0');
    if (!await launchUrl(uri, mode: LaunchMode.externalApplication))
      throw StateError('无法打开驱动下载页');
  }
}
