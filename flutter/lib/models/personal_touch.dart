import 'dart:ui';

enum PersonalTwoFingerMode { undecided, pinch, scroll }

class PersonalTwoFingerMotion {
  PersonalTwoFingerMotion(this.origin, this.span);

  final Offset origin;
  final double span;
  PersonalTwoFingerMode mode = PersonalTwoFingerMode.undecided;
  ({int pointer, Offset center, double span})? _pending;

  void move(int pointer, Offset center, double separation) {
    if (mode != PersonalTwoFingerMode.undecided) return;
    final previous = _pending;
    if (previous != null && previous.pointer != pointer) {
      _pending = null;
      _classify(center, separation);
    } else {
      // Android reports each finger separately. A repeat from the same finger
      // completes the previous sample when the other finger is stationary.
      if (previous != null) _classify(previous.center, previous.span);
      _pending = (pointer: pointer, center: center, span: separation);
    }
  }

  void finish() {
    final pending = _pending;
    if (mode == PersonalTwoFingerMode.undecided && pending != null) {
      _classify(pending.center, pending.span);
    }
    _pending = null;
  }

  void _classify(Offset center, double separation) {
    final pinch = (separation - span).abs() / 14;
    final scroll = (center.dy - origin.dy).abs() / 12;
    if (pinch < 1 && scroll < 1) return;
    mode = pinch >= scroll
        ? PersonalTwoFingerMode.pinch
        : PersonalTwoFingerMode.scroll;
  }
}
