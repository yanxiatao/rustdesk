import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter/gestures.dart';

import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_hbb/models/personal_touch.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/input_model.dart';

import './gestures.dart';

class RawKeyFocusScope extends StatelessWidget {
  final FocusNode? focusNode;
  final ValueChanged<bool>? onFocusChange;
  final FocusOnKeyEventCallback? onKeyEvent;
  final InputModel inputModel;
  final Widget child;

  RawKeyFocusScope({
    this.focusNode,
    this.onFocusChange,
    this.onKeyEvent,
    required this.inputModel,
    required this.child,
  });

  @override
  Widget build(BuildContext context) {
    // https://github.com/flutter/flutter/issues/154053
    final useRawKeyEvents = isLinux && !isWeb;
    // FIXME: On Windows, `AltGr` will generate `Alt` and `Control` key events,
    // while `Alt` and `Control` are separated key events for en-US input method.
    return FocusScope(
        autofocus: true,
        child: Focus(
            autofocus: true,
            canRequestFocus: true,
            focusNode: focusNode,
            onFocusChange: onFocusChange,
            onKey: useRawKeyEvents
                ? (FocusNode data, RawKeyEvent event) =>
                    inputModel.handleRawKeyEvent(event)
                : null,
            onKeyEvent: useRawKeyEvents
                ? null
                : onKeyEvent ??
                    (FocusNode node, KeyEvent event) =>
                        inputModel.handleKeyEvent(event),
            child: child));
  }
}

// For virtual mouse when using the mouse mode on mobile.
// Special hold-drag mode: one finger holds a button (left/right button), another finger pans.
// This flag is to override the scale gesture to a pan gesture.
bool isSpecialHoldDragActive = false;
// Cache the last focal point to calculate deltas in special hold-drag mode.
Offset _lastSpecialHoldDragFocalPoint = Offset.zero;

class RawTouchGestureDetectorRegion extends StatefulWidget {
  final Widget child;
  final FFI ffi;
  final bool isCamera;
  late final InputModel inputModel = ffi.inputModel;
  late final FfiModel ffiModel = ffi.ffiModel;

  RawTouchGestureDetectorRegion({
    required this.child,
    required this.ffi,
    this.isCamera = false,
  });

  @override
  State<RawTouchGestureDetectorRegion> createState() =>
      _RawTouchGestureDetectorRegionState();
}

/// touchMode only:
///   LongPress -> right click
///   OneFingerPan -> start/end -> left down start/end
///   onDoubleTapDown -> move to
///   onLongPressDown => move to
///
/// mouseMode only:
///   DoubleFiner -> right click
///   HoldDrag -> left drag
class _RawTouchGestureDetectorRegionState
    extends State<RawTouchGestureDetectorRegion> with WidgetsBindingObserver {
  Offset _cacheLongPressPosition = Offset(0, 0);
  // Timestamp of the last long press event.
  int _cacheLongPressPositionTs = 0;
  double _mouseScrollIntegral = 0; // mouse scroll speed controller
  double _scale = 1;

  // Workaround tap down event when two fingers are used to scale(mobile)
  TapDownDetails? _lastTapDownDetails;

  PointerDeviceKind? lastDeviceKind;

  // For touch mode, onDoubleTap
  // `onDoubleTap()` does not provide the position of the tap event.
  Offset _lastPosOfDoubleTapDown = Offset.zero;
  bool _touchModePanStarted = false;
  bool _relativeHoldDragStarted = false;
  Offset? _relativePanOrigin;
  static const _personalTapSlop = 6.0;
  final _touchPoints = <int, Offset>{};
  final _personalDragging = ValueNotifier(false);
  Duration _touchStarted = Duration.zero;
  Offset _touchOrigin = Offset.zero;
  PersonalTwoFingerMotion? _twoFingerMotion;
  bool _touchMoved = false;
  bool _touchSuppressed = false;
  Offset _twoFingerCenter = Offset.zero;
  double _twoFingerSpan = 0;
  double _wheelRemainder = 0;

  bool get _personalPrecision =>
      _useRelativePan && inputModel.supportsPersonalRelativeTouch;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    inputModel.personalTouchEpoch.addListener(_cancelPersonalTouch);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) _cancelPersonalTouch();
  }

  void _cancelPersonalTouch() {
    _touchPoints.clear();
    _twoFingerMotion = null;
    _touchSuppressed = false;
    _releasePersonalDrag();
  }

  void _releasePersonalDrag() {
    if (!_personalDragging.value) return;
    _personalDragging.value = false;
    unawaited(inputModel.releasePersonalTouchButton());
    inputModel.setPersonalCursorTracking(false);
  }

  void _personalPointerDown(PointerDownEvent event) {
    if (!kTouchBasedDeviceKinds.contains(event.kind) ||
        !inputModel.keyboardPerm ||
        ffiModel.viewOnly ||
        ffi.cursorModel
            .shouldBlock(event.localPosition.dx, event.localPosition.dy)) {
      return;
    }
    if (_touchPoints.isEmpty) {
      _touchOrigin = event.localPosition;
      _touchStarted = event.timeStamp;
      _touchMoved = false;
    }
    _touchPoints[event.pointer] = event.localPosition;
    if (_touchPoints.length == 2) {
      _releasePersonalDrag();
      final positions = _touchPoints.values.toList();
      _twoFingerCenter = (positions.first + positions.last) / 2;
      _twoFingerSpan = (positions.first - positions.last).distance;
      _wheelRemainder = 0;
      _twoFingerMotion = PersonalTwoFingerMotion(_twoFingerCenter, _twoFingerSpan);
    } else if (_touchPoints.length > 2) {
      _touchSuppressed = true;
    }
  }

  void _personalPointerMove(PointerMoveEvent event) {
    if (!_touchPoints.containsKey(event.pointer) || _touchSuppressed) return;
    _touchPoints[event.pointer] = event.localPosition;
    final motion = _twoFingerMotion;
    if (motion != null) {
      if (_touchPoints.length != 2) return;
      final positions = _touchPoints.values.toList();
      final center = (positions.first + positions.last) / 2;
      final span = (positions.first - positions.last).distance;
      if ((center - motion.origin).distance >= _personalTapSlop ||
          (span - motion.span).abs() >= 2 * _personalTapSlop) {
        _touchMoved = true;
      }
      motion.move(event.pointer, center, span);
      _applyTwoFingerMotion(motion.mode, center, span);
      return;
    }
    var delta = event.localDelta;
    if (!_touchMoved) {
      delta = event.localPosition - _touchOrigin;
      if (delta.distance < _personalTapSlop) return;
      _touchMoved = true;
      if (event.timeStamp - _touchStarted >= const Duration(milliseconds: 450)) {
        _personalDragging.value = true;
        inputModel.setPersonalCursorTracking(true);
        unawaited(HapticFeedback.selectionClick());
        unawaited(inputModel.tapDown(MouseButtons.left));
      }
    }
    unawaited(_sendRelativePan(delta));
  }

  void _applyTwoFingerMotion(
      PersonalTwoFingerMode mode, Offset center, double span) {
    if (mode == PersonalTwoFingerMode.pinch) {
      if (!canvasLocked && _twoFingerSpan > 1 && span > 1) {
        ffi.canvasModel.updateScale(span / _twoFingerSpan, center);
      }
      _twoFingerSpan = span;
    } else if (mode == PersonalTwoFingerMode.scroll) {
      _wheelRemainder += (center.dy - _twoFingerCenter.dy) / 16;
      final steps = _wheelRemainder.truncate();
      if (steps != 0) {
        _wheelRemainder -= steps;
        unawaited(inputModel.scrollPersonalRelativeMouse(steps));
      }
      _twoFingerCenter = center;
    }
  }

  void _personalPointerUp(PointerUpEvent event) {
    final position = _touchPoints.remove(event.pointer);
    if (position == null) return;
    final motion = _twoFingerMotion;
    if (_touchPoints.isNotEmpty) {
      if (!_touchSuppressed &&
          _touchPoints.length == 1 &&
          motion != null &&
          motion.mode == PersonalTwoFingerMode.undecided) {
        final remaining = _touchPoints.values.single;
        motion.finish();
        _applyTwoFingerMotion(motion.mode, (position + remaining) / 2,
            (position - remaining).distance);
      }
      return;
    }
    final held = event.timeStamp - _touchStarted;
    if (!_touchSuppressed && !_personalDragging.value &&
        held < const Duration(milliseconds: 450)) {
      if (motion?.mode == PersonalTwoFingerMode.undecided && !_touchMoved) {
        unawaited(inputModel.tapPersonalRelativeMouse(MouseButtons.right));
      } else if (motion == null && !_touchMoved) {
        unawaited(inputModel.tapPersonalRelativeMouse(MouseButtons.left));
      }
    }
    _cancelPersonalTouch();
  }

  Widget _personalLoupe() {
    final model = ffi.imageModel;
    final canvas = ffi.canvasModel;
    final cursor = inputModel.personalCursorPosition;
    return Positioned(top: 12, right: 12, child: IgnorePointer(
      child: AnimatedBuilder(
        animation: Listenable.merge([model, canvas, cursor]),
        builder: (_, __) {
          final position = cursor.value;
          final display = ffiModel.displaysRect();
          if (position == null || display == null) return const SizedBox.shrink();
          final localPosition = position - display.topLeft;
          final image = model.image;
          final texture = model.androidTextureId;
          final width = texture == null
              ? image?.width.toDouble() ?? 0 : model.androidTextureWidth.toDouble();
          final height = texture == null
              ? image?.height.toDouble() ?? 0 : model.androidTextureHeight.toDouble();
          if (width <= 0 || height <= 0) return const SizedBox.shrink();
          const inset = 48.0;
          final zoom = (canvas.scale * 2).clamp(1.0, 8.0).toDouble();
          return DecoratedBox(
            decoration: BoxDecoration(border: Border.all(color: Colors.white)),
            child: SizedBox.square(dimension: 96, child: ClipRect(
              child: Stack(children: [
                Positioned(
                  left: inset - localPosition.dx.clamp(0, width) * zoom,
                  top: inset - localPosition.dy.clamp(0, height) * zoom,
                  width: width * zoom,
                  height: height * zoom,
                  child: texture == null
                      ? RawImage(image: image, fit: BoxFit.fill)
                      : Texture(textureId: texture),
                ),
                const Center(child: Icon(Icons.add, color: Colors.white, size: 14)),
              ]),
            )),
          );
        },
      ),
    ));
  }
  Offset _doubleFinerTapPosition = Offset.zero;

  // For mouse mode, we need to block the events when the cursor is in a blocked area.
  // So we need to cache the last tap down position.
  Offset? _lastTapDownPositionForMouseMode;
  // Cache global position for onTap (which lacks position info).
  Offset? _lastTapDownGlobalPosition;

  FFI get ffi => widget.ffi;
  FfiModel get ffiModel => widget.ffiModel;
  InputModel get inputModel => widget.inputModel;
  bool get handleTouch =>
      ffiModel.touchMode || (!isMobile && (isDesktop || isWebDesktop));
  bool get _useRelativePan =>
      !handleTouch && inputModel.isMobileRelativeMouseActive;
  SessionID get sessionId => ffi.sessionId;
  bool get canvasLocked => isMobile && ffi.canvasModel.locked;

  @override
  Widget build(BuildContext context) {
    if (_personalPrecision) {
      return Listener(
        behavior: HitTestBehavior.opaque,
        onPointerDown: _personalPointerDown,
        onPointerMove: _personalPointerMove,
        onPointerUp: _personalPointerUp,
        onPointerCancel: (_) => _cancelPersonalTouch(),
        child: Stack(fit: StackFit.passthrough, children: [
          widget.child,
          ValueListenableBuilder(
            valueListenable: _personalDragging,
            builder: (_, dragging, __) =>
                dragging ? _personalLoupe() : const SizedBox.shrink(),
          ),
        ]),
      );
    }
    return Listener(
      onPointerDown: _useRelativePan
          ? (event) {
              if (kTouchBasedDeviceKinds.contains(event.kind)) {
                lastDeviceKind = event.kind;
                _relativePanOrigin = event.localPosition;
              }
            }
          : null,
      onPointerUp: _useRelativePan ? (_) => _relativePanOrigin = null : null,
      onPointerCancel: _useRelativePan ? (_) => _relativePanOrigin = null : null,
      child: RawGestureDetector(
        child: widget.child,
        gestures: makeGestures(context),
      ),
    );
  }

  bool isNotTouchBasedDevice() {
    return !kTouchBasedDeviceKinds.contains(lastDeviceKind);
  }

  // Mobile, mouse mode.
  // Check if should block the mouse tap event (`_lastTapDownPositionForMouseMode`).
  bool shouldBlockMouseModeEvent() {
    return _lastTapDownPositionForMouseMode != null &&
        ffi.cursorModel.shouldBlock(_lastTapDownPositionForMouseMode!.dx,
            _lastTapDownPositionForMouseMode!.dy);
  }

  onTapDown(TapDownDetails d) async {
    lastDeviceKind = d.kind;
    _lastTapDownGlobalPosition = d.globalPosition;
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (handleTouch) {
      _lastPosOfDoubleTapDown = d.localPosition;
      // Desktop or mobile "Touch mode"
      _lastTapDownDetails = d;
    } else {
      _lastTapDownPositionForMouseMode = d.localPosition;
    }
  }

  onTapUp(TapUpDetails d) async {
    final TapDownDetails? lastTapDownDetails = _lastTapDownDetails;
    _lastTapDownDetails = null;
    if (isNotTouchBasedDevice()) {
      return;
    }
    // Filter duplicate touch tap events on iOS (Magic Mouse issue).
    if (inputModel.shouldIgnoreTouchTap(d.globalPosition)) {
      return;
    }
    if (handleTouch) {
      final isMoved =
          await ffi.cursorModel.move(d.localPosition.dx, d.localPosition.dy);
      if (isMoved) {
        // If pan already handled 'down', don't send it again.
        if (lastTapDownDetails != null && !_touchModePanStarted) {
          await inputModel.tapDown(MouseButtons.left);
        }
        await inputModel.tapUp(MouseButtons.left);
      }
    }
  }

  onTap() async {
    if (isNotTouchBasedDevice()) {
      return;
    }
    // Filter duplicate touch tap events on iOS (Magic Mouse issue).
    final lastPos = _lastTapDownGlobalPosition;
    if (lastPos != null && inputModel.shouldIgnoreTouchTap(lastPos)) {
      return;
    }
    if (!handleTouch) {
      // Cannot use `_lastTapDownDetails` because Flutter calls `onTapUp` before `onTap`, clearing the cached details.
      // Using `_lastTapDownPositionForMouseMode` instead.
      if (shouldBlockMouseModeEvent()) {
        return;
      }
      // Mobile, "Mouse mode"
      await inputModel.tap(MouseButtons.left);
    }
  }

  onDoubleTapDown(TapDownDetails d) async {
    lastDeviceKind = d.kind;
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (handleTouch) {
      _lastPosOfDoubleTapDown = d.localPosition;
      await ffi.cursorModel.move(d.localPosition.dx, d.localPosition.dy);
    } else {
      _lastTapDownPositionForMouseMode = d.localPosition;
    }
  }

  onDoubleTap() async {
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (ffiModel.touchMode && ffi.cursorModel.lastIsBlocked) {
      return;
    }
    if (handleTouch &&
        !ffi.cursorModel.isInRemoteRect(_lastPosOfDoubleTapDown)) {
      return;
    }
    // Check if the position is in a blocked area when using the mouse mode.
    if (!handleTouch) {
      if (shouldBlockMouseModeEvent()) {
        return;
      }
    }
    await inputModel.tap(MouseButtons.left);
    await inputModel.tap(MouseButtons.left);
  }

  onLongPressDown(LongPressDownDetails d) async {
    lastDeviceKind = d.kind;
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (handleTouch) {
      _lastPosOfDoubleTapDown = d.localPosition;
      _cacheLongPressPosition = d.localPosition;
      if (!ffi.cursorModel.isInRemoteRect(d.localPosition)) {
        return;
      }
      _cacheLongPressPositionTs = DateTime.now().millisecondsSinceEpoch;
      if (ffiModel.isPeerMobile) {
        await ffi.cursorModel
            .move(_cacheLongPressPosition.dx, _cacheLongPressPosition.dy);
        await inputModel.tapDown(MouseButtons.left);
      }
    } else {
      _lastTapDownPositionForMouseMode = d.localPosition;
    }
  }

  onLongPressUp() async {
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (handleTouch) {
      await inputModel.tapUp(MouseButtons.left);
    }
  }

  // for mobiles
  onLongPress() async {
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (!ffi.ffiModel.isPeerMobile) {
      if (handleTouch) {
        final isMoved = await ffi.cursorModel
            .move(_cacheLongPressPosition.dx, _cacheLongPressPosition.dy);
        if (!isMoved) {
          return;
        }
      } else {
        if (shouldBlockMouseModeEvent()) {
          return;
        }
      }
      await inputModel.tap(MouseButtons.right);
    } else {
      // It's better to send a message to tell the controlled device that the long press event is triggered.
      // We're now using a `TimerTask` in `InputService.kt` to decide whether to trigger the long press event.
      // It's not accurate and it's better to use the same detection logic in the controlling side.
    }
  }

  onLongPressMoveUpdate(LongPressMoveUpdateDetails d) async {
    if (!ffiModel.isPeerMobile || isNotTouchBasedDevice()) {
      return;
    }
    if (handleTouch) {
      if (!ffi.cursorModel.isInRemoteRect(d.localPosition)) {
        return;
      }
      await ffi.cursorModel.move(d.localPosition.dx, d.localPosition.dy);
    }
  }

  onDoubleFinerTapDown(TapDownDetails d) async {
    lastDeviceKind = d.kind;
    if (isNotTouchBasedDevice()) {
      return;
    }
    _doubleFinerTapPosition = d.localPosition;
    // ignore for desktop and mobile
  }

  onDoubleFinerTap(TapDownDetails d) async {
    lastDeviceKind = d.kind;
    if (isNotTouchBasedDevice()) {
      return;
    }

    // mobile mouse mode or desktop touch screen
    final isMobileMouseMode = isMobile && !ffiModel.touchMode;
    // We can't use `d.localPosition` here because it's always (0, 0) on desktop.
    final isDesktopInRemoteRect = (isDesktop || isWebDesktop) &&
        ffi.cursorModel.isInRemoteRect(_doubleFinerTapPosition);
    if (isMobileMouseMode || isDesktopInRemoteRect) {
      await inputModel.tap(MouseButtons.right);
    }
  }

  onHoldDragStart(DragStartDetails d) async {
    lastDeviceKind = d.kind;
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (!handleTouch) {
      if (isSpecialHoldDragActive) return;
      _relativeHoldDragStarted = _useRelativePan;
      await inputModel.sendMouse('down', MouseButtons.left);
    }
  }

  onHoldDragUpdate(DragUpdateDetails d) async {
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (!handleTouch) {
      if (isSpecialHoldDragActive) return;
      if (_useRelativePan) {
        if (_relativeHoldDragStarted) await _sendRelativePan(d.delta);
      } else {
        await ffi.cursorModel.updatePan(d.delta, d.localPosition, handleTouch);
      }
    }
  }

  onHoldDragEnd(DragEndDetails d) async {
    if (_relativeHoldDragStarted || _useRelativePan) {
      await _endRelativeHoldDrag();
      return;
    }
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (!handleTouch) {
      await inputModel.sendMouse('up', MouseButtons.left);
    }
  }

  Future<void> _sendRelativePan(Offset delta) =>
      inputModel.sendMobileRelativeMouseMove(delta.dx, delta.dy);

  Future<void> _endRelativeHoldDrag() async {
    if (!_relativeHoldDragStarted) return;
    _relativeHoldDragStarted = false;
    if (_useRelativePan) await inputModel.sendMouse('up', MouseButtons.left);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    inputModel.personalTouchEpoch.removeListener(_cancelPersonalTouch);
    _cancelPersonalTouch();
    _personalDragging.dispose();
    _endRelativeHoldDrag();
    super.dispose();
  }

  onOneFingerPanStart(BuildContext context, DragStartDetails d) async {
    final TapDownDetails? lastTapDownDetails = _lastTapDownDetails;
    _lastTapDownDetails = null;
    lastDeviceKind = d.kind ?? lastDeviceKind;
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (_useRelativePan) return;
    if (handleTouch) {
      if (lastTapDownDetails != null) {
        await ffi.cursorModel.move(lastTapDownDetails.localPosition.dx,
            lastTapDownDetails.localPosition.dy);
      }
      if (ffi.cursorModel.shouldBlock(d.localPosition.dx, d.localPosition.dy)) {
        return;
      }
      if (!ffi.cursorModel.isInRemoteRect(d.localPosition)) {
        return;
      }

      _touchModePanStarted = true;
      if (isDesktop || isWebDesktop) {
        ffi.cursorModel.trySetRemoteWindowCoords();
      }

      // Workaround for the issue that the first pan event is sent a long time after the start event.
      // If the time interval between the start event and the first pan event is less than 500ms,
      // we consider to use the long press position as the start position.
      //
      // TODO: We should find a better way to send the first pan event as soon as possible.
      if (DateTime.now().millisecondsSinceEpoch - _cacheLongPressPositionTs <
          500) {
        await ffi.cursorModel
            .move(_cacheLongPressPosition.dx, _cacheLongPressPosition.dy);
      }
      if (!inputModel.relativeMouseMode.value) {
        await inputModel.sendMouse('down', MouseButtons.left);
      }
      await ffi.cursorModel.move(d.localPosition.dx, d.localPosition.dy);
    } else {
      final offset = ffi.cursorModel.offset;
      final cursorX = offset.dx;
      final cursorY = offset.dy;
      final visible =
          ffi.cursorModel.getVisibleRect().inflate(1); // extend edges
      final size = MediaQueryData.fromView(View.of(context)).size;
      if (!visible.contains(Offset(cursorX, cursorY))) {
        await ffi.cursorModel.move(size.width / 2, size.height / 2);
      }
    }
  }

  onOneFingerPanUpdate(DragUpdateDetails d) async {
    if (isNotTouchBasedDevice()) {
      return;
    }
    final origin = _relativePanOrigin;
    _relativePanOrigin = null;
    if (ffi.cursorModel.shouldBlock(d.localPosition.dx, d.localPosition.dy)) {
      return;
    }
    if (handleTouch && !_touchModePanStarted) {
      return;
    }
    if (_useRelativePan) {
      // Include motion before the recognizer accepted the swipe.
      if (origin != null && ffi.cursorModel.shouldBlock(origin.dx, origin.dy)) {
        return;
      }
      await _sendRelativePan(
          origin == null ? d.delta : d.localPosition - origin);
    } else if (inputModel.relativeMouseMode.value) {
      await _sendRelativePan(d.delta);
    } else {
      await ffi.cursorModel.updatePan(d.delta, d.localPosition, handleTouch);
    }
  }

  onOneFingerPanEnd(DragEndDetails d) async {
    _touchModePanStarted = false;
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (isDesktop || isWebDesktop) {
      ffi.cursorModel.clearRemoteWindowCoords();
    }
    if (handleTouch) {
      // In relative mouse mode, skip mouse up - matches the skipped mouse down in onOneFingerPanStart
      if (!inputModel.relativeMouseMode.value) {
        await inputModel.sendMouse('up', MouseButtons.left);
      }
    }
  }

  // Reset `_touchModePanStarted` if the one-finger pan gesture is cancelled
  // or rejected by the gesture arena. Without this, the flag can remain
  // stuck in the "started" state and cause issues such as the Magic Mouse
  // double-click problem on iPad with magic mouse.
  onOneFingerPanCancel() {
    _touchModePanStarted = false;
  }

  // scale + pan event
  onTwoFingerScaleStart(ScaleStartDetails d) {
    _lastTapDownDetails = null;
    _relativePanOrigin = null;
    if (isNotTouchBasedDevice()) {
      return;
    }
    if (isSpecialHoldDragActive) {
      // Initialize the last focal point to calculate deltas manually.
      _lastSpecialHoldDragFocalPoint = d.focalPoint;
    }
  }

  onTwoFingerScaleUpdate(ScaleUpdateDetails d) async {
    if (isNotTouchBasedDevice()) {
      return;
    }

    // If in special drag mode, perform a pan instead of a scale.
    if (isSpecialHoldDragActive) {
      // Calculate delta manually to avoid the jumpy behavior.
      final delta = d.focalPoint - _lastSpecialHoldDragFocalPoint;
      _lastSpecialHoldDragFocalPoint = d.focalPoint;
      if (_useRelativePan) {
        await _sendRelativePan(delta * 2.0);
      } else {
        await ffi.cursorModel.updatePan(delta * 2.0, d.focalPoint, handleTouch);
      }
      return;
    }

    if (canvasLocked) return;

    if ((isDesktop || isWebDesktop)) {
      final scale = ((d.scale - _scale) * 1000).toInt();
      _scale = d.scale;

      if (scale != 0) {
        if (widget.isCamera) return;
        await bind.sessionSendPointer(
            sessionId: sessionId,
            msg: json.encode(
                PointerEventToRust(kPointerEventKindTouch, 'scale', scale)
                    .toJson()));
      }
    } else {
      // mobile
      ffi.canvasModel.updateScale(d.scale / _scale, d.focalPoint);
      _scale = d.scale;
      ffi.canvasModel.panX(d.focalPointDelta.dx);
      ffi.canvasModel.panY(d.focalPointDelta.dy);
    }
  }

  onTwoFingerScaleEnd(ScaleEndDetails d) async {
    if (isNotTouchBasedDevice()) {
      return;
    }
    if ((isDesktop || isWebDesktop)) {
      if (widget.isCamera) return;
      await bind.sessionSendPointer(
          sessionId: sessionId,
          msg: json.encode(
              PointerEventToRust(kPointerEventKindTouch, 'scale', 0).toJson()));
    } else {
      // mobile
      _scale = 1;
      // No idea why we need to set the view style to "" here.
      // bind.sessionSetViewStyle(sessionId: sessionId, value: "");
    }
    if (!_useRelativePan && !isSpecialHoldDragActive) {
      await inputModel.sendMouse('up', MouseButtons.left);
    }
  }

  get onThreeFingerVerticalDragUpdate => ffi.ffiModel.isPeerAndroid
      ? null
      : (d) {
          _mouseScrollIntegral += d.delta.dy / 4;
          if (_mouseScrollIntegral > 1) {
            inputModel.scroll(1);
            _mouseScrollIntegral = 0;
          } else if (_mouseScrollIntegral < -1) {
            inputModel.scroll(-1);
            _mouseScrollIntegral = 0;
          }
        };

  makeGestures(BuildContext context) {
    final supportedDevices = _useRelativePan ? kTouchBasedDeviceKinds : null;
    return <Type, GestureRecognizerFactory>{
      // Official
      TapGestureRecognizer:
          GestureRecognizerFactoryWithHandlers<TapGestureRecognizer>(
              () => TapGestureRecognizer(), (instance) {
        instance
          ..supportedDevices = supportedDevices
          ..onTapDown = onTapDown
          ..onTapUp = onTapUp
          ..onTap = onTap;
      }),
      DoubleTapGestureRecognizer:
          GestureRecognizerFactoryWithHandlers<DoubleTapGestureRecognizer>(
              () => DoubleTapGestureRecognizer(), (instance) {
        instance
          ..supportedDevices = supportedDevices
          ..onDoubleTapDown = onDoubleTapDown
          ..onDoubleTap = onDoubleTap;
      }),
      LongPressGestureRecognizer:
          GestureRecognizerFactoryWithHandlers<LongPressGestureRecognizer>(
              () => LongPressGestureRecognizer(), (instance) {
        instance
          ..supportedDevices = supportedDevices
          ..onLongPressDown = onLongPressDown
          ..onLongPressUp = onLongPressUp
          ..onLongPress = onLongPress
          ..onLongPressMoveUpdate = onLongPressMoveUpdate;
      }),
      // Customized
      HoldTapMoveGestureRecognizer:
          GestureRecognizerFactoryWithHandlers<HoldTapMoveGestureRecognizer>(
              () => HoldTapMoveGestureRecognizer(),
              (instance) => instance
                ..supportedDevices = supportedDevices
                ..onHoldDragStart = onHoldDragStart
                ..onHoldDragUpdate = onHoldDragUpdate
                ..onHoldDragCancel = _useRelativePan ? _endRelativeHoldDrag : null
                ..onHoldDragEnd = onHoldDragEnd),
      DoubleFinerTapGestureRecognizer:
          GestureRecognizerFactoryWithHandlers<DoubleFinerTapGestureRecognizer>(
              () => DoubleFinerTapGestureRecognizer(), (instance) {
        instance
          ..supportedDevices = supportedDevices
          ..onDoubleFinerTap = onDoubleFinerTap
          ..onDoubleFinerTapDown = onDoubleFinerTapDown;
      }),
      CustomTouchGestureRecognizer:
          GestureRecognizerFactoryWithHandlers<CustomTouchGestureRecognizer>(
              () => CustomTouchGestureRecognizer(), (instance) {
        instance.onOneFingerPanStart =
            (DragStartDetails d) => onOneFingerPanStart(context, d);
        instance
          ..supportedDevices = supportedDevices
          ..gestureSettings = _useRelativePan
              ? const DeviceGestureSettings(touchSlop: kTouchSlop / 2)
              : null
          ..onOneFingerPanUpdate = onOneFingerPanUpdate
          ..onOneFingerPanEnd = onOneFingerPanEnd
          ..onOneFingerPanCancel = onOneFingerPanCancel
          ..onTwoFingerScaleStart = onTwoFingerScaleStart
          ..onTwoFingerScaleUpdate = onTwoFingerScaleUpdate
          ..onTwoFingerScaleEnd = onTwoFingerScaleEnd
          ..onThreeFingerVerticalDragUpdate = onThreeFingerVerticalDragUpdate;
      }),
    };
  }
}

class RawPointerMouseRegion extends StatelessWidget {
  final InputModel inputModel;
  final Widget child;
  final MouseCursor? cursor;
  final PointerEnterEventListener? onEnter;
  final PointerExitEventListener? onExit;
  final PointerDownEventListener? onPointerDown;
  final PointerUpEventListener? onPointerUp;

  RawPointerMouseRegion({
    this.onEnter,
    this.onExit,
    this.cursor,
    this.onPointerDown,
    this.onPointerUp,
    required this.inputModel,
    required this.child,
  });

  @override
  Widget build(BuildContext context) {
    return Listener(
      onPointerHover: inputModel.onPointHoverImage,
      onPointerDown: (evt) {
        onPointerDown?.call(evt);
        inputModel.onPointDownImage(evt);
      },
      onPointerUp: (evt) {
        onPointerUp?.call(evt);
        inputModel.onPointUpImage(evt);
      },
      onPointerMove: inputModel.onPointMoveImage,
      onPointerCancel: isMobile ? inputModel.onPointCancelImage : null,
      onPointerSignal: inputModel.onPointerSignalImage,
      onPointerPanZoomStart: inputModel.onPointerPanZoomStart,
      onPointerPanZoomUpdate: inputModel.onPointerPanZoomUpdate,
      onPointerPanZoomEnd: inputModel.onPointerPanZoomEnd,
      child: MouseRegion(
        cursor: inputModel.isViewOnly
            ? MouseCursor.defer
            : (cursor ?? MouseCursor.defer),
        onEnter: onEnter,
        onExit: onExit,
        child: child,
      ),
    );
  }
}

class CameraRawPointerMouseRegion extends StatelessWidget {
  final InputModel inputModel;
  final Widget child;
  final PointerEnterEventListener? onEnter;
  final PointerExitEventListener? onExit;
  final PointerDownEventListener? onPointerDown;
  final PointerUpEventListener? onPointerUp;

  CameraRawPointerMouseRegion({
    this.onEnter,
    this.onExit,
    this.onPointerDown,
    this.onPointerUp,
    required this.inputModel,
    required this.child,
  });

  @override
  Widget build(BuildContext context) {
    return Listener(
      onPointerHover: (evt) {
        final offset = evt.position;
        double x = offset.dx;
        double y = max(0.0, offset.dy);
        inputModel.handlePointerDevicePos(
            kPointerEventKindMouse, x, y, true, kMouseEventTypeDefault);
      },
      onPointerDown: (evt) {
        onPointerDown?.call(evt);
      },
      onPointerUp: (evt) {
        onPointerUp?.call(evt);
      },
      child: MouseRegion(
        cursor: MouseCursor.defer,
        onEnter: onEnter,
        onExit: onExit,
        child: child,
      ),
    );
  }
}
