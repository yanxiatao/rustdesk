import 'package:flutter/services.dart';

enum PersonalRemoteOrientation {
  system('跟随系统', []),
  landscape('横屏', [
    DeviceOrientation.landscapeLeft,
    DeviceOrientation.landscapeRight,
  ]),
  portrait('竖屏', [DeviceOrientation.portraitUp]);

  const PersonalRemoteOrientation(this.label, this.orientations);

  final String label;
  final List<DeviceOrientation> orientations;
}

class PersonalRemoteOrientationScope {
  PersonalRemoteOrientation selected = PersonalRemoteOrientation.system;

  Future<void> select(PersonalRemoteOrientation orientation) async {
    final previous = selected;
    selected = orientation;
    try {
      await SystemChrome.setPreferredOrientations(orientation.orientations);
    } catch (_) {
      if (selected == orientation) selected = previous;
      rethrow;
    }
  }

  Future<void> restore() async {
    if (selected != PersonalRemoteOrientation.system) {
      await select(PersonalRemoteOrientation.system);
    }
  }
}
