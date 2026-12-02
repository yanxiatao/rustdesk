/// State for Flutter events belonging to a single native connection round.
class PersonalConnectionProgress {
  int _round = 0;
  String? stage;
  bool recovering = false;

  void reset() {
    _round = 0;
    stage = null;
    recovering = false;
  }

  void attach(int round) {
    if (_round == 0 && round > 0) _round = round;
  }

  bool advance(int round, String next) {
    if (round < 1 || round < _round) return false;
    if (round == _round && next == stage) return false;
    if (round > _round) _round = round;
    stage = next;
    if (next == 'reconnecting') recovering = true;
    return true;
  }

  bool isCurrent(int round) => round > 0 && round == _round;

  bool get awaitingImage => stage == 'waiting_image';
  int? get awaitingImageRound => awaitingImage ? _round : null;

  bool imageReady() {
    if (!awaitingImage) return false;
    stage = 'ready';
    recovering = false;
    return true;
  }
}

/// Status ticks and delay probes arrive as separate events.
class PersonalDelaySample {
  String? value;
  int _silentTicks = 0;
  bool _sampled = false;

  void update(String? sample, {required bool statusTick}) {
    if (sample != null && sample.isNotEmpty) {
      value = sample;
      _silentTicks = 0;
      _sampled = true;
    }
    if (!statusTick) return;
    if (!_sampled && value != null && ++_silentTicks >= 3) value = null;
    _sampled = false;
  }

  void clear() {
    value = null;
    _silentTicks = 0;
    _sampled = false;
  }
}

class PersonalLatencySamples {
  final _samples = <int>[];

  (int, int) add(int milliseconds) {
    if (_samples.length == 128) _samples.removeAt(0);
    _samples.add(milliseconds);
    final sorted = _samples.toList()..sort();
    final rank = (95 * sorted.length + 99) ~/ 100;
    return (sorted.length, sorted[rank - 1]);
  }
}
