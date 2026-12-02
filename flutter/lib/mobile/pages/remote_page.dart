import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import '../../models/personal_model.dart';
import '../../common/widgets/personal_shortcuts.dart';
import '../../common/widgets/personal_display_settings.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common/shared_state.dart';
import 'package:flutter_hbb/common/widgets/toolbar.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/mobile/widgets/floating_mouse.dart';
import 'package:flutter_hbb/mobile/widgets/floating_mouse_widgets.dart';
import 'package:flutter_hbb/mobile/widgets/gesture_help.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:flutter_keyboard_visibility/flutter_keyboard_visibility.dart';
import 'package:flutter_svg/svg.dart';
import 'package:get/get.dart';
import 'package:provider/provider.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../common.dart';
import '../../common/widgets/overlay.dart';
import '../../common/widgets/dialog.dart';
import '../../common/widgets/personal_devices.dart';
import '../../common/widgets/personal_device_fields.dart';
import '../../common/widgets/remote_input.dart';
import '../../models/input_model.dart';
import '../../models/model.dart';
import '../../models/platform_model.dart';
import '../../models/shortcut_model.dart';
import '../../models/state_model.dart' show stateGlobal;
import '../../utils/image.dart';
import '../widgets/dialog.dart';
import '../widgets/custom_scale_widget.dart';
import '../widgets/personal_monitor_overview.dart';
import '../widgets/personal_input_overlay.dart';
import '../widgets/personal_keyboard_panel.dart';
import '../../models/personal_session.dart';
import '../../models/personal_microphone.dart';
import '../../utils/personal_remote.dart';
import '../widgets/personal_remote_orientation.dart';

final initText = '1' * 1024;

// Workaround for Android (default input method, Microsoft SwiftKey keyboard) when using physical keyboard.
// When connecting a physical keyboard, `KeyEvent.physicalKey.usbHidUsage` are wrong is using Microsoft SwiftKey keyboard.
// https://github.com/flutter/flutter/issues/159384
// https://github.com/flutter/flutter/issues/159383
void _disableAndroidSoftKeyboard({bool? isKeyboardVisible}) {
  if (isAndroid) {
    if (isKeyboardVisible != true) {
      // `enable_soft_keyboard` will be set to `true` when clicking the keyboard icon, in `openKeyboard()`.
      gFFI.invokeMethod("enable_soft_keyboard", false);
    }
  }
}

bool handleMobileLocalKeyEvent(KeyEvent event,
    {required bool remoteFocused, required InputModel inputModel}) {
  if (event is KeyUpEvent && inputModel.isViewOnly) {
    // View-only skips normal modifier cleanup; stale physical keys would
    // otherwise look like touch selections in the input helper.
    inputModel.handleKeyUpEventModifiers(event);
  }
  if (!remoteFocused &&
      event is KeyUpEvent &&
      const [
        PhysicalKeyboardKey.controlLeft,
        PhysicalKeyboardKey.controlRight,
        PhysicalKeyboardKey.altLeft,
        PhysicalKeyboardKey.altRight,
        PhysicalKeyboardKey.shiftLeft,
        PhysicalKeyboardKey.shiftRight,
        PhysicalKeyboardKey.metaLeft,
        PhysicalKeyboardKey.metaRight,
      ].contains(event.physicalKey)) {
    // Local UI may consume key-ups while the remote input path still owns
    // the modifiers pressed before focus moved.
    inputModel.handleKeyEvent(event);
  }
  return false;
}

class RemotePage extends StatefulWidget {
  RemotePage(
      {Key? key,
      required this.id,
      this.loginMethod = '',
      this.password,
      this.isSharedPassword,
      this.forceRelay,
      this.personalConnectStartedUs})
      : super(key: key);

  final String id;
  final String loginMethod;
  final String? password;
  final bool? isSharedPassword;
  final bool? forceRelay;
  final int? personalConnectStartedUs;

  @override
  State<RemotePage> createState() => _RemotePageState(id);
}

class _RemotePageState extends State<RemotePage> with WidgetsBindingObserver {
  Timer? _timer;
  bool _showBar = !isWebDesktop;
  bool _showGestureHelp = false;
  List<String>? _officeShortcuts;
  bool _localDialogKeyboard = false;
  bool _editingGameLayout = false;
  bool get _usingLocalKeyboard => _localDialogKeyboard || _editingGameLayout;
  PersonalInputController? _personalInput;
  QualityMonitorModel? _personalRefreshMonitor;
  int _personalRequestedFps = 0;
  PersonalMicrophoneController? _personalMic;
  StreamSubscription<(SessionID, Map<String, dynamic>)>? _personalMicEvents;
  PersonalRemoteOrientationScope? _remoteOrientation;
  bool _personalMicSupported = false;
  bool _showGameInput = false;
  bool _showDirectKeyboard = false;
  bool _pip = false;
  bool _pipSupported = false;
  bool _automaticPip = false;
  String? _deviceToSwitchTo;
  String _value = '';
  Orientation? _currentOrientation;
  final _uniqueKey = UniqueKey();
  Timer? _iosKeyboardWorkaroundTimer;

  final _blockableOverlayState = BlockableOverlayState();

  final keyboardVisibilityController = KeyboardVisibilityController();
  late final StreamSubscription<bool> keyboardSubscription;
  final FocusNode _mobileFocusNode = FocusNode();
  final FocusNode _physicalFocusNode = FocusNode();
  var _showEdit = false; // use soft keyboard

  Worker? _waylandKeyboardGateWorker;
  bool _waylandKeyboardGateInitialized = false;

  InputModel get inputModel => gFFI.inputModel;
  SessionID get sessionId => gFFI.sessionId;

  final TextEditingController _textController =
      TextEditingController(text: initText);

  _RemotePageState(String id) {
    initSharedStates(id);
    gFFI.chatModel.voiceCallStatus.value = VoiceCallStatus.notStarted;
    gFFI.dialogManager.loadMobileActionsOverlayVisible();
  }

  @override
  void initState() {
    super.initState();
    if (isAndroid && personalMode) {
      _personalInput = PersonalInputController(gFFI);
      inputModel.addPersonalMouseModifiers = _personalInput!.addMouseModifiers;
      _physicalFocusNode.addListener(_releaseHardwareKeysOnFocusLoss);
      _textController.addListener(_handleAndroidImeCommit);
      gFFI.ffiModel.addListener(_checkDirectKeyboardAvailability);
      _personalRefreshMonitor = gFFI.qualityMonitorModel
        ..addListener(_syncPersonalRequestedFps);
      _automaticPip = bind.mainGetLocalOption(key: 'personal-auto-pip') == 'Y';
      PersonalRemoteChannel.channel.setMethodCallHandler((call) async {
        if (!mounted) return;
        switch (call.method) {
          case 'gamepad':
            _personalInput?.hardware(Map<String, dynamic>.from(call.arguments as Map));
          case 'release':
            await _personalInput?.releaseAll();
          case 'pip':
            final enabled = call.arguments == true;
            if (enabled) {
              if (inputModel.isMobileRelativeMouseActive) {
                inputModel.setRelativeMouseMode(false);
              }
              unawaited(_personalMic?.stop());
            }
            _personalInput?.active = !enabled;
            setState(() {
              _pip = enabled;
              if (enabled) _showDirectKeyboard = false;
            });
          case 'pip_closed':
            closeConnection();
          case 'error':
            _personalInput?.report(StateError(call.arguments.toString()));
        }
      });
      unawaited(_attachPersonalRemote());
    }
    gFFI.ffiModel.updateEventListener(sessionId, widget.id);
    gFFI.start(
      widget.id,
      loginMethod: widget.loginMethod,
      password: widget.password,
      isSharedPassword: widget.isSharedPassword,
      forceRelay: widget.forceRelay,
      personalConnectStartedUs: widget.personalConnectStartedUs,
    );
    if (isAndroid && personalMode) {
      _remoteOrientation = PersonalRemoteOrientationScope();
      _attachPersonalMicrophone();
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      SystemChrome.setEnabledSystemUIMode(SystemUiMode.manual, overlays: []);
      gFFI.dialogManager
          .showLoading(translate('Connecting...'), onCancel: closeConnection);
    });
    WakelockManager.enable(_uniqueKey);
    _physicalFocusNode.requestFocus();
    HardwareKeyboard.instance.addHandler(_handleLocalKeyEvent);
    gFFI.inputModel.listenToMouse(true);
    gFFI.qualityMonitorModel.checkShowQualityMonitor(sessionId);
    keyboardSubscription =
        keyboardVisibilityController.onChange.listen(onSoftKeyboardChanged);
    gFFI.chatModel
        .changeCurrentKey(MessageKey(widget.id, ChatModel.clientModeID));
    _blockableOverlayState.applyFfi(gFFI);
    gFFI.imageModel.addCallbackOnFirstImage((String peerId) {
      if (_personalInput != null) unawaited(_attachPersonalRemote());
      gFFI.recordingModel
          .updateStatus(bind.sessionGetIsRecording(sessionId: gFFI.sessionId));
      if (gFFI.recordingModel.start) {
        showToast(translate('Automatically record outgoing sessions'));
      }
      _disableAndroidSoftKeyboard(
          isKeyboardVisible: keyboardVisibilityController.isVisible);
      // Seed shortcut action callbacks once the session is ready, so that
      // global keyboard shortcuts work even if the user never opens the
      // toolbar menu. The returned list is intentionally discarded — the
      // side effect of registering callbacks (inside toolbarControls) is
      // what we want here.
      if (mounted) {
        toolbarControls(context, widget.id, gFFI);
        // Mobile has no DesktopTabController, so tab-switch shortcuts will
        // log a no-handler debug line if a user binds one.
        registerSessionShortcutActions(gFFI);
        _registerMobileChatShortcut();
        registerToolbarShortcuts(context, widget.id, gFFI);
      }
    });
    WidgetsBinding.instance.addObserver(this);

    inputModel.keyboardInputAllowed = true;

    // Wayland sessions may use clipboard-based text input on the controlled side.
    // Require explicit user confirmation before allowing soft-keyboard and
    // clipboard-assisted text input. Physical keyboard events are not gated here.
    _waylandKeyboardGateWorker = ever(gFFI.ffiModel.pi.isSet, (bool isSet) {
      if (isSet) {
        _initWaylandKeyboardGateIfNeeded();
      }
    });
    if (gFFI.ffiModel.pi.isSet.value) {
      _initWaylandKeyboardGateIfNeeded();
    }
  }

  @override
  Future<void> dispose() async {
    _personalRefreshMonitor?.removeListener(_syncPersonalRequestedFps);
    final orientationRestored =
        _remoteOrientation == null ? null : _restorePersonalOrientation();
    if (_personalMic != null) {
      PersonalMicrophoneController.channel.setMethodCallHandler(null);
      unawaited(_personalMicEvents?.cancel());
      gFFI.ffiModel.removeListener(_checkPersonalMicrophonePermission);
      _personalMic?.dispose();
    }
    if (_personalInput != null) {
      inputModel.addPersonalMouseModifiers = null;
      _physicalFocusNode.removeListener(_releaseHardwareKeysOnFocusLoss);
      _textController.removeListener(_handleAndroidImeCommit);
      gFFI.ffiModel.removeListener(_checkDirectKeyboardAvailability);
      _personalInput!.dispose();
      PersonalRemoteChannel.channel.setMethodCallHandler(null);
      unawaited(PersonalRemoteChannel.channel.invokeMethod<void>('attach', {'active': false}).catchError((Object error) { debugPrint('Failed to detach personal controls: $error'); }));
    }
    HardwareKeyboard.instance.removeHandler(_handleLocalKeyEvent);
    WidgetsBinding.instance.removeObserver(this);
    // Close the session up-front. `gFFI.close()` below only calls `sessionClose`
    // after several awaits (canvas save, image update, the `enable_soft_keyboard`
    // platform call), so if the app is backgrounded while this page is disposing,
    // dispose can be suspended before reaching it and the connection is never torn
    // down. The reconnect then re-attaches to the leaked session and is stuck on
    // "Connecting...". Dispatching it here makes teardown happen synchronously on
    // pop; the `sessionClose` in `gFFI.close()` becomes a no-op once removed.
    unawaited(bind.sessionClose(sessionId: sessionId));
    // https://github.com/flutter/flutter/issues/64935
    super.dispose();
    gFFI.dialogManager.hideMobileActionsOverlay(store: false);
    gFFI.inputModel.listenToMouse(false);
    gFFI.imageModel.disposeImage();
    gFFI.cursorModel.disposeImages();
    await gFFI.invokeMethod("enable_soft_keyboard", true);
    _mobileFocusNode.dispose();
    _physicalFocusNode.dispose();
    clearWaylandKeyboardPromptSuppressedForConnection(sessionId.toString());
    _waylandKeyboardGateWorker?.dispose();
    inputModel.keyboardInputAllowed = true;
    await gFFI.close();
    _timer?.cancel();
    _iosKeyboardWorkaroundTimer?.cancel();
    gFFI.dialogManager.dismissAll();
    await SystemChrome.setEnabledSystemUIMode(SystemUiMode.manual,
        overlays: SystemUiOverlay.values);
    WakelockManager.disable(_uniqueKey);
    await keyboardSubscription.cancel();
    removeSharedStates(widget.id);
    // `on_voice_call_closed` should be called when the connection is ended.
    // The inner logic of `on_voice_call_closed` will check if the voice call is active.
    // Only one client is considered here for now.
    gFFI.chatModel.onVoiceCallClosed("End connection");
    final next = _deviceToSwitchTo;
    if (orientationRestored != null) await orientationRestored;
    final home = globalKey.currentContext;
    if (next != null &&
        home != null &&
        stateGlobal.isInMainPage &&
        gFFI.closed &&
        gFFI.id.isEmpty) {
      try {
        await connect(home, next);
      } catch (error) {
        debugPrint('Failed to switch Android remote session: $error');
        if (home.mounted) showToast('无法连接所选设备');
      }
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) {
      if (inputModel.isMobileRelativeMouseActive) {
        inputModel.setRelativeMouseMode(false);
      }
      unawaited(_personalMic?.stop(requestingPermission: false));
    }
    if (_personalInput != null) {
      _personalInput!.active = state == AppLifecycleState.resumed && !_pip;
      _checkDirectKeyboardAvailability();
      if (state != AppLifecycleState.resumed) unawaited(_personalInput!.releaseAll());
    }
    if (state == AppLifecycleState.resumed) {
      trySyncClipboard();
    }
  }

  // For client side
  // When swithing from other app to this app, try to sync clipboard.
  void trySyncClipboard() {
    gFFI.invokeMethod("try_sync_clipboard");
  }

  Future<void> _attachPersonalRemote() async {
    try {
      final rect = gFFI.ffiModel.pi.getDisplayRect(gFFI.ffiModel.pi.currentDisplay);
      final supported = await PersonalRemoteChannel.channel.invokeMethod<bool>('attach', {
        'active': true, 'width': rect?.width.toInt() ?? 1920,
        'height': rect?.height.toInt() ?? 1080, 'automatic': _automaticPip,
        'requestedFps': _personalRequestedFps,
      });
      if (mounted) setState(() => _pipSupported = supported == true);
    } catch (error) { _personalInput?.report(error); }
  }

  void _syncPersonalRequestedFps() {
    final fps = _personalRefreshMonitor?.data.requestedFps ?? 0;
    if (fps == _personalRequestedFps) return;
    _personalRequestedFps = fps;
    unawaited(PersonalRemoteChannel.channel.invokeMethod<void>('refresh', fps)
        .catchError((Object error) {
      debugPrint('Failed to request personal display refresh: $error');
    }));
  }

  void _attachPersonalMicrophone() {
    final activeSession = sessionId;
    final microphone = PersonalMicrophoneController(
      command: (run, enabled) => bind.sessionSetFlutterOption(
        sessionId: activeSession,
        k: 'personal-session-command',
        v: jsonEncode({'op': 'microphone', 'run': run, 'enabled': enabled}),
      ),
      report: _reportPersonalMicrophone,
    );
    _personalMic = microphone;
    gFFI.ffiModel.addListener(_checkPersonalMicrophonePermission);
    _personalMicEvents = personalSessionEvents.stream.listen((event) {
      if (event.$1 == activeSession) unawaited(microphone.onPeerEvent(event.$2));
    });
    PersonalMicrophoneController.channel.setMethodCallHandler((call) async {
      if (!mounted || call.method != 'stopped') return;
      final args = call.arguments as Map;
      microphone.fail(args['run'] as int, 'error', args['message'] as String);
    });
    unawaited(PersonalMicrophoneController.channel
        .invokeMethod<bool>('supported')
        .then((supported) {
      if (mounted) setState(() => _personalMicSupported = supported == true);
    }).catchError((Object error) {
      debugPrint('Failed to check virtual microphone support: $error');
    }));
  }

  bool get _canUsePersonalMicrophone =>
      !gFFI.closed &&
      gFFI.ffiModel.keyboard &&
      !gFFI.ffiModel.viewOnly &&
      gFFI.ffiModel.permissions['audio'] != false;

  void _checkPersonalMicrophonePermission() {
    if (!_canUsePersonalMicrophone) unawaited(_personalMic?.stop());
  }

  void _togglePersonalMicrophone() {
    final microphone = _personalMic;
    if (microphone == null) return;
    if (microphone.enabled) {
      unawaited(microphone.stop());
    } else if (!_canUsePersonalMicrophone) {
      showToast('此会话没有远控和音频权限');
    } else if (gFFI.chatModel.voiceCallStatus.value != VoiceCallStatus.notStarted) {
      showToast('请先结束 RustDesk 语音通话');
    } else {
      unawaited(microphone.start());
    }
  }

  void _reportPersonalMicrophone(String state, String message) {
    if (!mounted) return;
    if (state != 'missing_driver' && state != 'settings') {
      showToast(message);
      return;
    }
    final driver = state == 'missing_driver';
    unawaited(showDialog<void>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('虚拟麦克风'),
        content: Text(message),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('关闭'),
          ),
          TextButton(
            onPressed: () async {
              Navigator.pop(context);
              try {
                if (driver) {
                  final opened = await launchUrl(
                    Uri.parse('https://vb-audio.com/Cable/'),
                    mode: LaunchMode.externalApplication,
                  );
                  if (!opened) throw StateError('无法打开 VB-CABLE 官方页面');
                } else {
                  await PersonalMicrophoneController.channel.invokeMethod<void>('settings');
                }
              } catch (error) {
                debugPrint('Failed to open microphone setup: $error');
                if (mounted) showToast(driver ? '无法打开驱动页面' : '无法打开应用设置');
              }
            },
            child: Text(driver ? '打开官网' : '打开应用设置'),
          ),
        ],
      ),
    ));
  }

  Future<void> _choosePersonalOrientation() async {
    final scope = _remoteOrientation;
    if (scope == null || !mounted) return;
    final orientation = await showDialog<PersonalRemoteOrientation>(
      context: context,
      builder: (context) => SimpleDialog(
        title: const Text('屏幕方向'),
        children: [
          for (final option in PersonalRemoteOrientation.values)
            RadioListTile<PersonalRemoteOrientation>(
              title: Text(option.label),
              value: option,
              groupValue: scope.selected,
              onChanged: (choice) => Navigator.pop(context, choice),
            ),
        ],
      ),
    );
    if (orientation == null || !mounted) return;
    try {
      await scope.select(orientation);
    } catch (error) {
      debugPrint('Failed to set remote screen orientation: $error');
      if (mounted) showToast('无法设置屏幕方向');
    }
  }

  Future<void> _restorePersonalOrientation() async {
    try {
      await _remoteOrientation?.restore();
    } catch (error) {
      debugPrint('Failed to restore screen orientation: $error');
    }
  }

  bool _shouldGateKeyboardForWayland() {
    if (!(isAndroid || isIOS)) return false;
    final pi = gFFI.ffiModel.pi;
    return pi.platform == kPeerPlatformLinux && pi.isWayland;
  }

  void _initWaylandKeyboardGateIfNeeded() {
    if (!mounted) return;
    if (_waylandKeyboardGateInitialized) return;
    if (!_shouldGateKeyboardForWayland()) return;

    _waylandKeyboardGateInitialized = true;

    final allowWaylandKeyboard =
        mainGetPeerBoolOptionSync(widget.id, kPeerOptionAllowWaylandKeyboard);
    if (!shouldShowWaylandKeyboardPrompt(
      connectionId: sessionId.toString(),
      isWaylandPeer: _shouldGateKeyboardForWayland(),
      allowWaylandKeyboardRemembered: allowWaylandKeyboard,
    )) {
      inputModel.keyboardInputAllowed = true;
      return;
    }

    inputModel.keyboardInputAllowed = false;

    // Ensure soft keyboard is not active before user confirms.
    _showEdit = false;
    gFFI.invokeMethod("enable_soft_keyboard", false);
    _mobileFocusNode.unfocus();
    _physicalFocusNode.requestFocus();
    setState(() {});
  }

  // to-do: It should be better to use transparent color instead of the bgColor.
  // But for now, the transparent color will cause the canvas to be white.
  // I'm sure that the white color is caused by the Overlay widget in BlockableOverlay.
  // But I don't know why and how to fix it.
  Widget emptyOverlay(Color bgColor) => BlockableOverlay(
        /// the Overlay key will be set with _blockableOverlayState in BlockableOverlay
        /// see override build() in [BlockableOverlay]
        state: _blockableOverlayState,
        underlying: Container(
          color: bgColor,
        ),
      );

  void onSoftKeyboardChanged(bool visible) {
    if (_usingLocalKeyboard) return;
    if (!visible) {
      SystemChrome.setEnabledSystemUIMode(SystemUiMode.manual, overlays: []);
      // [pi.version.isNotEmpty] -> check ready or not, avoid login without soft-keyboard
      if (gFFI.chatModel.chatWindowOverlayEntry == null &&
          gFFI.ffiModel.pi.version.isNotEmpty) {
        gFFI.invokeMethod("enable_soft_keyboard", false);
      }
      if (isAndroid && _mobileFocusNode.hasPrimaryFocus) {
        _timer?.cancel();
        _showEdit = false;
        _physicalFocusNode.requestFocus();
      }

      // Workaround for iOS: physical keyboard input fails after virtual keyboard is hidden
      // https://github.com/flutter/flutter/issues/39900
      // https://github.com/rustdesk/rustdesk/discussions/11843#discussioncomment-13499698 - Virtual keyboard issue
      if (isIOS) {
        _iosKeyboardWorkaroundTimer?.cancel();
        _iosKeyboardWorkaroundTimer = Timer(Duration(milliseconds: 100), () {
          if (!mounted || gFFI.chatModel.inputNode.hasFocus) return;
          _physicalFocusNode.unfocus();
          _iosKeyboardWorkaroundTimer = Timer(Duration(milliseconds: 50), () {
            if (!mounted || gFFI.chatModel.inputNode.hasFocus) return;
            _physicalFocusNode.requestFocus();
          });
        });
      }
    } else {
      _iosKeyboardWorkaroundTimer?.cancel();
      _iosKeyboardWorkaroundTimer = null;
      _timer?.cancel();
      _timer = Timer(kMobileDelaySoftKeyboardFocus, () {
        SystemChrome.setEnabledSystemUIMode(SystemUiMode.manual,
            overlays: SystemUiOverlay.values);
        _mobileFocusNode.requestFocus();
      });
    }
    // update for Scaffold
    setState(() {});
  }

  void _handleIOSSoftKeyboardInput(String newValue) {
    var oldValue = _value;
    _value = newValue;
    var i = newValue.length - 1;
    for (; i >= 0 && newValue[i] != '1'; --i) {}
    var j = oldValue.length - 1;
    for (; j >= 0 && oldValue[j] != '1'; --j) {}
    if (i < j) j = i;
    var subNewValue = newValue.substring(j + 1);
    var subOldValue = oldValue.substring(j + 1);

    // get common prefix of subNewValue and subOldValue
    var common = 0;
    for (;
        common < subOldValue.length &&
            common < subNewValue.length &&
            subNewValue[common] == subOldValue[common];
        ++common) {}

    // get newStr from subNewValue
    var newStr = "";
    if (subNewValue.length > common) {
      newStr = subNewValue.substring(common);
    }

    // Set the value to the old value and early return if is still composing. (1 && 2)
    // 1. The composing range is valid
    // 2. The new string is shorter than the composing range.
    if (_textController.value.isComposingRangeValid) {
      final composingLength = _textController.value.composing.end -
          _textController.value.composing.start;
      if (composingLength > newStr.length) {
        _value = oldValue;
        return;
      }
    }

    // Delete the different part in the old value.
    for (i = 0; i < subOldValue.length - common; ++i) {
      inputModel.inputKey('VK_BACK');
    }

    // Input the new string.
    if (newStr.length > 1) {
      bind.sessionInputString(sessionId: sessionId, value: newStr);
    } else {
      inputChar(newStr);
    }
  }

  void _handleNonIOSSoftKeyboardInput(String newValue) {
    var oldValue = _value;
    _value = newValue;
    if (oldValue.isNotEmpty &&
        newValue.isNotEmpty &&
        oldValue[0] == '1' &&
        newValue[0] != '1') {
      // clipboard
      oldValue = '';
    }
    // This length-only diff assumes the IME appends at the end. If an IME
    // leaves the caret inside paired punctuation, later insertions can replay
    // the closing symbol: "()" -> "(a)" sends ")" instead of "a". This is a
    // client text-diff issue, independent of the host keyboard layout.
    if (newValue.length == oldValue.length) {
      // ?
    } else if (newValue.length < oldValue.length) {
      final char = 'VK_BACK';
      inputModel.inputKey(char);
    } else {
      final content = newValue.substring(oldValue.length);
      if (content.length > 1) {
        if (oldValue != '' &&
            content.length == 2 &&
            (content == '""' ||
                content == '()' ||
                content == '[]' ||
                content == '<>' ||
                content == "{}" ||
                content == '”“' ||
                content == '《》' ||
                content == '（）' ||
                content == '【】')) {
          // can not only input content[0], because when input ], [ are also auo insert, which cause ] never be input
          bind.sessionInputString(sessionId: sessionId, value: content);
          _openKeyboardUnlocked();
          return;
        }
        bind.sessionInputString(sessionId: sessionId, value: content);
      } else {
        inputChar(content);
      }
    }
  }

  // handle mobile virtual keyboard
  void handleSoftKeyboardInput(String newValue) {
    if (!inputModel.keyboardInputAllowed ||
        !inputModel.keyboardPerm ||
        inputModel.isViewOnly ||
        _usingLocalKeyboard ||
        _pip) {
      return;
    }
    if (isIOS) {
      _handleIOSSoftKeyboardInput(newValue);
    } else {
      _handleNonIOSSoftKeyboardInput(newValue);
    }
  }

  void _handleAndroidImeCommit() {
    if (gFFI.ffiModel.pi.platform != kPeerPlatformWindows ||
        !_mobileFocusNode.hasPrimaryFocus) {
      return;
    }
    final value = _textController.value;
    if (value.isComposingRangeValid && !value.composing.isCollapsed) return;
    handleSoftKeyboardInput(value.text);
  }

  void inputChar(String char) {
    if (!inputModel.keyboardInputAllowed) {
      return;
    }
    if (char == '\n') {
      char = 'VK_RETURN';
    } else if (char == ' ') {
      char = 'VK_SPACE';
    }
    inputModel.inputKey(char);
  }

  void openKeyboard() {
    final allowWaylandKeyboard =
        mainGetPeerBoolOptionSync(widget.id, kPeerOptionAllowWaylandKeyboard);
    if (shouldShowWaylandKeyboardPrompt(
      connectionId: sessionId.toString(),
      isWaylandPeer: _shouldGateKeyboardForWayland(),
      allowWaylandKeyboardRemembered: allowWaylandKeyboard,
    )) {
      inputModel.keyboardInputAllowed = false;
      showWaylandKeyboardInputWarningDialog(
        id: widget.id,
        connectionId: sessionId.toString(),
        ffi: gFFI,
        onEnable: () async {
          _openKeyboardUnlocked();
        },
      );
      return;
    }
    _openKeyboardUnlocked();
  }

  void _openKeyboardUnlocked() {
    inputModel.keyboardInputAllowed = true;
    gFFI.invokeMethod("enable_soft_keyboard", true);
    // destroy first, so that our _value trick can work
    _value = initText;
    _textController.text = _value;
    setState(() {
      _showDirectKeyboard = false;
      _showEdit = false;
    });
    _timer?.cancel();
    _timer = Timer(kMobileDelaySoftKeyboard, () {
      // show now, and sleep a while to requestFocus to
      // make sure edit ready, so that keyboard won't show/hide/show/hide happen
      setState(() => _showEdit = true);
      _timer?.cancel();
      _timer = Timer(kMobileDelaySoftKeyboardFocus, () {
        SystemChrome.setEnabledSystemUIMode(SystemUiMode.manual,
            overlays: SystemUiOverlay.values);
        _mobileFocusNode.requestFocus();
      });
    });
  }

  Widget _bottomWidget() {
    if (_pip) return const Offstage();
    if (_showGestureHelp) return getGestureHelp();
    if (!_showBar || gFFI.ffiModel.pi.displays.isEmpty) return const Offstage();
    final shortcuts = _officeShortcuts;
    if (shortcuts == null ||
        !_canUseOfficeShortcuts(context.watch<FfiModel>()) ||
        keyboardVisibilityController.isVisible) {
      return getBottomAppBar();
    }
    return BottomAppBar(
      elevation: 10,
      color: Theme.of(context).colorScheme.surfaceContainer,
      child: PersonalOfficeShortcutBar(
        shortcuts: shortcuts,
        onPressed: (shortcut) async {
          try {
            await sendPersonalOfficeShortcut(widget.id, shortcut, gFFI);
          } catch (error) {
            debugPrint('Failed to send office shortcut: $error');
            if (mounted) showToast('发送快捷键失败');
          }
        },
        onEdit: () => _editOfficeShortcuts(shortcuts),
        onClose: () => setState(() => _officeShortcuts = null),
      ),
    );
  }

  bool _canUseOfficeShortcuts(FfiModel model) =>
      isAndroid &&
      personalMode &&
      model.pi.platform == kPeerPlatformWindows &&
      model.keyboard &&
      !model.viewOnly;

  Future<T?> _withLocalKeyboard<T>(Future<T?> Function() show) async {
    if (_localDialogKeyboard) return null;
    _localDialogKeyboard = true;
    if (isAndroid && personalMode) inputModel.cancelPersonalTouch();
    _timer?.cancel();
    final activeSession = sessionId;
    try {
      await _personalInput?.setLocalGamepadInput(_usingLocalKeyboard);
      await gFFI.invokeMethod('enable_soft_keyboard', true);
      if (!mounted || sessionId != activeSession) return null;
      return await show();
    } finally {
      _localDialogKeyboard = false;
      if (mounted && sessionId == activeSession) {
        unawaited(_personalInput?.setLocalGamepadInput(_usingLocalKeyboard));
        _disableAndroidSoftKeyboard();
        _physicalFocusNode.requestFocus();
      }
    }
  }

  Future<void> _editOfficeShortcuts(List<String> shortcuts) async {
    final activeSession = sessionId;
    try {
      final edited = await _withLocalKeyboard(
          () => editPersonalOfficeShortcuts(context, widget.id, shortcuts));
      if (edited != null && mounted && sessionId == activeSession) {
        setState(() => _officeShortcuts = edited);
      }
    } catch (error) {
      debugPrint('Failed to edit office shortcuts: $error');
      if (mounted) showToast('保存快捷键失败');
    }
  }

  Future<void> _editPersonalDisplay({bool extension = false}) async {
    await _withLocalKeyboard<void>(
        () => showPersonalDisplaySettings(context, gFFI, extension: extension));
  }

  @override
  Widget build(BuildContext context) {
    final keyboardIsVisible =
        keyboardVisibilityController.isVisible && _showEdit;
    final showActionButton = !_pip &&
        !_showDirectKeyboard &&
        (!_showBar || keyboardIsVisible || _showGestureHelp);

    return WillPopScope(
      onWillPop: () async {
        clientClose(sessionId, gFFI);
        return false;
      },
      child: Scaffold(
          // workaround for https://github.com/rustdesk/rustdesk/issues/3131
          floatingActionButtonLocation: keyboardIsVisible
              ? FABLocation(FloatingActionButtonLocation.endFloat, 0, -35)
              : null,
          floatingActionButton: !showActionButton
              ? null
              : FloatingActionButton(
                  mini: !keyboardIsVisible,
                  child: Icon(
                    (keyboardIsVisible || _showGestureHelp)
                        ? Icons.expand_more
                        : Icons.expand_less,
                    color: Colors.white,
                  ),
                  backgroundColor: MyTheme.accent,
                  onPressed: () {
                    setState(() {
                      if (keyboardIsVisible) {
                        _showEdit = false;
                        gFFI.invokeMethod("enable_soft_keyboard", false);
                        _mobileFocusNode.unfocus();
                        _physicalFocusNode.requestFocus();
                      } else if (_showGestureHelp) {
                        _showGestureHelp = false;
                      } else {
                        _showBar = !_showBar;
                      }
                    });
                  }),
          bottomNavigationBar: Obx(() => Stack(
                alignment: Alignment.bottomCenter,
                children: [
                  gFFI.ffiModel.pi.isSet.isTrue &&
                          gFFI.ffiModel.waitForFirstImage.isTrue
                      ? emptyOverlay(MyTheme.canvasColor)
                      : () {
                          gFFI.ffiModel.tryShowAndroidActionsOverlay();
                          return Offstage();
                        }(),
                  _bottomWidget(),
                  gFFI.ffiModel.pi.isSet.isFalse
                      ? emptyOverlay(MyTheme.canvasColor)
                      : Offstage(),
                ],
              )),
          body: _withPersonalMicrophone(_withPersonalInput(Obx(
            () => getRawPointerAndKeyBody(Overlay(
              initialEntries: [
                OverlayEntry(builder: (context) {
                  return Container(
                    color: kColorCanvas,
                    child: isWebDesktop
                        ? getBodyForDesktopWithListener()
                        : SafeArea(
                            child:
                                OrientationBuilder(builder: (ctx, orientation) {
                              if (_currentOrientation != orientation) {
                                Timer(const Duration(milliseconds: 200), () {
                                  gFFI.dialogManager
                                      .resetMobileActionsOverlay(ffi: gFFI);
                                  _currentOrientation = orientation;
                                  gFFI.canvasModel.updateViewStyle();
                                });
                              }
                              final hasPhysicalMouse =
                                  inputModel.isPhysicalMouse.value;
                              return Container(
                                color: MyTheme.canvasColor,
                                child: Obx(() {
                                  final relativeMouse =
                                      inputModel.relativeMouseMode.value;
                                  final body = getBodyForMobile();
                                  if (hasPhysicalMouse && !relativeMouse) {
                                    return body;
                                  }
                                  return RawTouchGestureDetectorRegion(
                                    child: body,
                                    ffi: gFFI,
                                  );
                                }),
                              );
                            }),
                          ),
                  );
                })
              ],
            )),
          )))),
    );
  }

  Widget _withPersonalMicrophone(Widget child) {
    final microphone = _personalMic;
    if (microphone == null || _pip) return child;
    return ListenableBuilder(
      listenable: microphone,
      child: child,
      builder: (context, child) => Stack(
        fit: StackFit.expand,
        children: [
          child!,
          if (microphone.enabled)
            Positioned(
              top: 8,
              left: 8,
              child: SafeArea(
                child: ActionChip(
                  avatar: const Icon(Icons.mic, size: 18),
                  label: Text(microphone.state == PersonalMicState.active
                      ? '麦克风传输中'
                      : '正在开启麦克风'),
                  tooltip: '关闭虚拟麦克风',
                  onPressed: () => unawaited(microphone.stop()),
                ),
              ),
            ),
        ],
      ),
    );
  }

  Widget _withPersonalInput(Widget child) {
    final input = _personalInput;
    if (input == null) return child;
    return AnimatedBuilder(animation: input, builder: (context, _) {
      return Stack(children: [
        Positioned.fill(child: child),
        if (_showGameInput && !_pip)
          Positioned.fill(child: PersonalInputOverlay(controller: input,
            onClose: () { unawaited(input.releaseAll()); setState(() => _showGameInput = false); },
            onLayoutEditing: (editing) {
              _editingGameLayout = editing;
              unawaited(input.setLocalGamepadInput(_usingLocalKeyboard));
            },
            withLocalKeyboard: _withLocalKeyboard)),
        if (_showDirectKeyboard && _canUseDirectKeyboard)
          Positioned.fill(
            child: Align(
              alignment: Alignment.bottomCenter,
              child: PersonalKeyboardPanel(
                controller: input,
                onClose: _closeDirectKeyboard,
              ),
            ),
          ),
        if (!_showGameInput && input.error != null && !_pip)
          Positioned(left: 8, right: 8, bottom: 8, child: Material(
            color: Theme.of(context).colorScheme.errorContainer,
            child: Row(children: [Expanded(child: Padding(padding: const EdgeInsets.all(8), child: Text(input.error!))),
              IconButton(tooltip: '关闭提示', onPressed: input.clearError, icon: const Icon(Icons.close))]))),
      ]);
    });
  }

  bool get _remoteKeyboardFocused => _physicalFocusNode.hasPrimaryFocus &&
      !_usingLocalKeyboard &&
      !_pip;

  bool _handleLocalKeyEvent(KeyEvent event) {
    if (_personalInput?.scanCodesAvailable == true) return false;
    return handleMobileLocalKeyEvent(event,
        remoteFocused: _remoteKeyboardFocused, inputModel: inputModel);
  }

  void _releaseHardwareKeysOnFocusLoss() {
    final input = _personalInput;
    if (_remoteKeyboardFocused || input?.scanCodesAvailable != true) return;
    unawaited(input?.releaseHardwareKeys());
    inputModel.resetModifiers();
  }

  KeyEventResult _handleRemoteKeyEvent(FocusNode _, KeyEvent event) {
    final input = _personalInput;
    if (input == null || gFFI.ffiModel.pi.platform != kPeerPlatformWindows) {
      return inputModel.handleKeyEvent(event);
    }
    if (!_remoteKeyboardFocused) return KeyEventResult.ignored;
    if (!input.scanCodesAvailable) return inputModel.handleKeyEvent(event);
    if (input.handleHardwareKey(event, remoteFocused: true)) {
      return KeyEventResult.handled;
    }
    return inputModel.isViewOnly
        ? inputModel.handleKeyEvent(event)
        : KeyEventResult.ignored;
  }

  Widget getRawPointerAndKeyBody(Widget child) {
    final ffiModel = Provider.of<FfiModel>(context);
    return RawPointerMouseRegion(
      cursor: ffiModel.keyboard ? SystemMouseCursors.none : MouseCursor.defer,
      inputModel: inputModel,
      // Disable RawKeyFocusScope before the connecting is established.
      // The "Delete" key on the soft keyboard may be grabbed when inputting the password dialog.
      child: gFFI.ffiModel.pi.isSet.isTrue
          ? RawKeyFocusScope(
              focusNode: _physicalFocusNode,
              onKeyEvent: _personalInput == null ? null : _handleRemoteKeyEvent,
              inputModel: inputModel,
              child: child)
          : child,
    );
  }

  bool get _canUseDirectKeyboard {
    final input = _personalInput;
    return input != null &&
        !_pip &&
        input.allowed &&
        gFFI.ffiModel.waitForFirstImage.isFalse &&
        input.scanCodesAvailable;
  }

  void _checkDirectKeyboardAvailability() {
    if (_showDirectKeyboard && !_canUseDirectKeyboard) _closeDirectKeyboard();
  }

  void _closeDirectKeyboard() {
    setState(() => _showDirectKeyboard = false);
  }

  void _toggleDirectKeyboard() {
    if (_showDirectKeyboard) {
      _closeDirectKeyboard();
      return;
    }
    if (!_canUseDirectKeyboard) return;
    _timer?.cancel();
    _mobileFocusNode.unfocus();
    _disableAndroidSoftKeyboard();
    _physicalFocusNode.requestFocus();
    setState(() {
      _showEdit = false;
      _showGameInput = false;
      _showDirectKeyboard = true;
    });
  }

  Widget getBottomAppBar() {
    final ffiModel = Provider.of<FfiModel>(context);
    final showDirectKeyboardButton = _canUseDirectKeyboard;
    final keyboardButton = IconButton(
      color: Colors.white,
      icon: const Icon(Icons.keyboard),
      tooltip: translate('Keyboard'),
      onPressed: openKeyboard,
    );
    final actions = Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        IconButton(
          color: Colors.white,
          icon: const Icon(Icons.clear),
          onPressed: () => clientClose(sessionId, gFFI),
        ),
        IconButton(
          color: Colors.white,
          icon: const Icon(Icons.tv),
          onPressed: () {
            setState(() => _showEdit = false);
            showOptions(context, widget.id, gFFI.dialogManager,
                onEditPersonalQuality: () => _withLocalKeyboard<void>(
                    () => personalSessionQualityDialog(context, gFFI)),
                onEditExtensionDisplay: () => _editPersonalDisplay(extension: true),
                extensionMode: widget.loginMethod == 'personal-extension');
          },
        ),
        if (!isWebDesktop && !ffiModel.viewOnly && ffiModel.keyboard) ...[
          if (!showDirectKeyboardButton) keyboardButton,
          if (ffiModel.isPeerAndroid)
            IconButton(
              color: Colors.white,
              icon: const Icon(Icons.build),
              onPressed: () => gFFI.dialogManager
                  .toggleMobileActionsOverlay(ffi: gFFI),
            )
          else
            IconButton(
              color: Colors.white,
              icon: Icon(ffiModel.touchMode ? Icons.touch_app : Icons.mouse),
              onPressed: () =>
                  setState(() => _showGestureHelp = !_showGestureHelp),
            ),
        ],
        if (!isWeb)
          futureBuilder(
            future: gFFI.invokeMethod('get_value', 'KEY_IS_SUPPORT_VOICE_CALL'),
            hasData: (isSupportVoiceCall) => IconButton(
              color: Colors.white,
              icon: isAndroid && isSupportVoiceCall
                  ? SvgPicture.asset('assets/chat.svg',
                      colorFilter: const ColorFilter.mode(
                          Colors.white, BlendMode.srcIn))
                  : const Icon(Icons.message),
              onPressed: () => isAndroid && isSupportVoiceCall
                  ? showChatOptions(widget.id)
                  : onPressedTextChat(widget.id),
            ),
          ),
        IconButton(
          color: Colors.white,
          icon: const Icon(Icons.more_vert),
          onPressed: () {
            setState(() => _showEdit = false);
            showActions(widget.id);
          },
        ),
      ],
    );
    final collapse = Obx(() => IconButton(
          color: Colors.white,
          icon: const Icon(Icons.expand_more),
          onPressed: ffiModel.waitForFirstImage.isTrue
              ? null
              : () => setState(() => _showBar = !_showBar),
        ));
    return BottomAppBar(
      elevation: 10,
      color: MyTheme.accent,
      child: showDirectKeyboardButton
          ? PersonalKeyboardToolbar(
              otherActions: actions,
              systemKeyboard: keyboardButton,
              collapse: collapse,
              open: _showDirectKeyboard,
              onToggle: _toggleDirectKeyboard,
            )
          : Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [actions, collapse],
            ),
    );
  }

  bool get showCursorPaint =>
      !gFFI.ffiModel.isPeerAndroid &&
      !gFFI.canvasModel.cursorEmbedded &&
      !gFFI.inputModel.relativeMouseMode.value;

  Widget getBodyForMobile() {
    if (_pip) {
      final image = Provider.of<ImageModel>(context);
      if (image.androidTextureId != null) return Center(child: AspectRatio(
        aspectRatio: image.androidTextureWidth / image.androidTextureHeight,
        child: Texture(textureId: image.androidTextureId!)));
      return Center(child: RawImage(image: image.image, fit: BoxFit.contain));
    }
    return Container(
        color: MyTheme.canvasColor,
        child: Stack(children: () {
          final paints = [
            ImagePaint(ffiModel: gFFI.ffiModel),
            Positioned(
              top: 10,
              right: 10,
              child: QualityMonitor(gFFI.qualityMonitorModel),
            ),
            Obx(() {
              final chatKeyboardRequested =
                  gFFI.chatModel.softKeyboardRequested.value;
              return KeyHelpTools(
                  keyboardIsVisible: keyboardVisibilityController.isVisible &&
                      (_showEdit || chatKeyboardRequested),
                  showGestureHelp: _showGestureHelp);
            }),
            SizedBox(
              width: 0,
              height: 0,
              child: !_showEdit
                  ? Container()
                  : TextFormField(
                      textInputAction: TextInputAction.newline,
                      autocorrect: false,
                      // Flutter 3.16.9 Android.
                      // `enableSuggestions` causes secure keyboard to be shown.
                      // https://github.com/flutter/flutter/issues/139143
                      // https://github.com/flutter/flutter/issues/146540
                      // enableSuggestions: false,
                      autofocus: true,
                      focusNode: _mobileFocusNode,
                      maxLines: null,
                      controller: _textController,
                      // trick way to make backspace work always
                      keyboardType: TextInputType.multiline,
                      // `onChanged` may be called depending on the input method if this widget is wrapped in
                      // `Focus(onKeyEvent: ..., child: ...)`
                      // For `Backspace` button in the soft keyboard:
                      // en/fr input method:
                      //      1. The button will not trigger `onKeyEvent` if the text field is not empty.
                      //      2. The button will trigger `onKeyEvent` if the text field is empty.
                      // ko/zh/ja input method: the button will trigger `onKeyEvent`
                      //                     and the event will not popup if `KeyEventResult.handled` is returned.
                      onChanged: _personalInput != null &&
                              gFFI.ffiModel.pi.platform == kPeerPlatformWindows
                          ? null
                          : handleSoftKeyboardInput,
                    ).workaroundFreezeLinuxMint(),
            ),
          ];
          if (showCursorPaint) {
            paints.add(CursorPaint(widget.id));
          }
          if (gFFI.ffiModel.touchMode) {
            paints.add(FloatingMouse(
              ffi: gFFI,
            ));
          } else {
            paints.add(FloatingMouseWidgets(
              ffi: gFFI,
            ));
          }
          return paints;
        }()));
  }

  Widget getBodyForDesktopWithListener() {
    final ffiModel = Provider.of<FfiModel>(context);
    var paints = <Widget>[ImagePaint(ffiModel: ffiModel)];
    if (showCursorPaint) {
      final cursor = bind.sessionGetToggleOptionSync(
          sessionId: sessionId, arg: 'show-remote-cursor');
      if (ffiModel.keyboard || cursor) {
        paints.add(CursorPaint(widget.id));
      }
    }
    return Container(
        color: MyTheme.canvasColor, child: Stack(children: paints));
  }

  List<TTextMenu> _getMobileActionMenus() {
    final actions = <TTextMenu>[
      if (_remoteOrientation != null)
        TTextMenu(child: const Text('屏幕方向'), onPressed: _choosePersonalOrientation),
      if (_personalMicSupported &&
          gFFI.ffiModel.pi.platformAdditions['personal_virtual_mic'] == true)
        TTextMenu(
          child: Text(_personalMic?.enabled == true ? '关闭虚拟麦克风' : '开启虚拟麦克风'),
          onPressed: _togglePersonalMicrophone,
        ),
      if (_personalInput != null && gFFI.ffiModel.pi.platformAdditions['personal_session'] == true && gFFI.ffiModel.keyboard && !gFFI.ffiModel.viewOnly)
        TTextMenu(child: const Text('游戏按键'), onPressed: () => setState(() {
          _showDirectKeyboard = false;
          _showGameInput = !_showGameInput;
        })),
      if (_pipSupported) ...[
        TTextMenu(child: const Text('进入画中画'), onPressed: () async { try { await _personalInput?.releaseAll(); await PersonalRemoteChannel.channel.invokeMethod<void>('pip'); } catch (error) { _personalInput?.report(error); } }),
        TTextMenu(child: Text(_automaticPip ? '关闭后台自动小窗' : '开启后台自动小窗'), onPressed: () async { try { final enabled = !_automaticPip; await PersonalRemoteChannel.channel.invokeMethod<void>('automatic', enabled); await bind.mainSetLocalOption(key: 'personal-auto-pip', value: enabled ? 'Y' : 'N'); if (mounted) setState(() => _automaticPip = enabled); } catch (error) { _personalInput?.report(error); } }),
      ],
      if (_personalInput != null)
        TTextMenu(child: const Text('视频解码方式'), onPressed: () async {
          final selected = await showDialog<String>(context: context, builder: (context) => SimpleDialog(title: const Text('视频解码方式'), children: [
            SimpleDialogOption(onPressed: () => Navigator.pop(context, ''), child: const Text('自动：优先硬解直接显示纹理')),
            SimpleDialogOption(onPressed: () => Navigator.pop(context, 'software'), child: const Text('使用原有 RAM 解码路径')),
          ]));
          if (selected != null) {
            try { await bind.mainSetLocalOption(key: 'personal-android-decoder', value: selected); showToast('解码方式将在下次连接生效'); }
            catch (error) { _personalInput?.report(error); }
          }
        }),
      if (isAndroid && personalMode)
        TTextMenu(
          child: const Text('切换设备'),
          onPressed: _switchPersonalDevice,
        ),
    ];
    if (_canUseOfficeShortcuts(gFFI.ffiModel)) {
      actions.add(
        TTextMenu(
          child: const Text('办公快捷键'),
          onPressed: () {
            if (!mounted) return;
            setState(
                () => _officeShortcuts = loadPersonalOfficeShortcuts(widget.id));
          },
        ),
      );
      return actions;
    }
    if (gFFI.ffiModel.pi.platform != kPeerPlatformAndroid ||
        !gFFI.ffiModel.keyboard) {
      return actions;
    }
    final enabled = versionCmp(gFFI.ffiModel.pi.version, '1.2.7') >= 0;
    if (!enabled) return actions;
    return [
      ...actions,
      TTextMenu(
        child: Text(translate('Back')),
        onPressed: () => gFFI.inputModel.onMobileBack(),
      ),
      TTextMenu(
        child: Text(translate('Home')),
        onPressed: () => gFFI.inputModel.onMobileHome(),
      ),
      TTextMenu(
        child: Text(translate('Apps')),
        onPressed: () => gFFI.inputModel.onMobileApps(),
      ),
      TTextMenu(
        child: Text(translate('Volume up')),
        onPressed: () => gFFI.inputModel.onMobileVolumeUp(),
      ),
      TTextMenu(
        child: Text(translate('Volume down')),
        onPressed: () => gFFI.inputModel.onMobileVolumeDown(),
      ),
      TTextMenu(
        child: Text(translate('Power')),
        onPressed: () => gFFI.inputModel.onMobilePower(),
      ),
    ];
  }

  Future<void> _switchPersonalDevice() async {
    final activeSession = sessionId;
    final String? selected;
    try {
      selected = await _withLocalKeyboard(() => showModalBottomSheet<String>(
            context: context,
            useSafeArea: true,
            isScrollControlled: true,
            builder: (context) => Padding(
              padding: EdgeInsets.only(
                  bottom: MediaQuery.viewInsetsOf(context).bottom),
              child: FractionallySizedBox(
                heightFactor: 0.8,
                child: Column(
                  children: [
                    const ListTile(
                      title: Text('切换设备'),
                      subtitle: Text('选择设备后会结束当前远控会话'),
                    ),
                    Expanded(child: PersonalDevices(switchFrom: widget.id)),
                  ],
                ),
              ),
            ),
          ));
    } catch (error) {
      debugPrint('Failed to open the personal device picker: $error');
      if (mounted) showToast('无法打开设备列表');
      return;
    }
    if (selected == null ||
        !mounted ||
        sessionId != activeSession ||
        gFFI.id != widget.id ||
        gFFI.closed) {
      return;
    }
    _deviceToSwitchTo = selected;
    closeConnection();
  }

  void showActions(String id) async {
    final mobileActionMenus = _getMobileActionMenus();
    final menus = toolbarControls(context, id, gFFI,
        onPersonalDisplaySettings: isAndroid ? _editPersonalDisplay : null);
    final index = await showMobileRemoteActionsMenu(
        context, gFFI, mobileActionMenus, menus,
        android: isAndroid);
    if (index != null) {
      if (index < mobileActionMenus.length) {
        mobileActionMenus[index].onPressed?.call();
      } else if (index < mobileActionMenus.length + menus.length) {
        menus[index - mobileActionMenus.length].onPressed?.call();
      }
    }
  }

  void _registerMobileChatShortcut() {
    if (!isMobile) return;
    gFFI.shortcutModel.register(kShortcutActionToggleChat,
        () => onPressedTextChat(widget.id, requestSoftKeyboard: false));
  }

  onPressedTextChat(String id, {bool requestSoftKeyboard = true}) {
    if (gFFI.chatModel.chatWindowOverlayEntry == null) {
      setState(() => _showEdit = false);
    }
    gFFI.chatModel.changeCurrentKey(MessageKey(id, ChatModel.clientModeID));
    gFFI.chatModel.toggleChatOverlay(requestSoftKeyboard: requestSoftKeyboard);
  }

  showChatOptions(String id) async {
    onPressVoiceCall() {
      if (_personalMic?.enabled == true) {
        showToast('请先关闭虚拟麦克风');
        return;
      }
      bind.sessionRequestVoiceCall(sessionId: sessionId);
    }
    onPressEndVoiceCall() => bind.sessionCloseVoiceCall(sessionId: sessionId);

    makeTextMenu(String label, Widget icon, VoidCallback onPressed,
            {TextStyle? labelStyle}) =>
        TTextMenu(
          child: Text(translate(label), style: labelStyle),
          trailingIcon: Transform.scale(
            scale: (isDesktop || isWebDesktop) ? 0.8 : 1,
            child: IgnorePointer(
              child: IconButton(
                onPressed: null,
                icon: icon,
              ),
            ),
          ),
          onPressed: onPressed,
        );

    final isInVoice = [
      VoiceCallStatus.waitingForResponse,
      VoiceCallStatus.connected
    ].contains(gFFI.chatModel.voiceCallStatus.value);
    final menus = [
      makeTextMenu('Text chat', Icon(Icons.message, color: MyTheme.accent),
          () => onPressedTextChat(widget.id)),
      isInVoice
          ? makeTextMenu(
              'End voice call',
              SvgPicture.asset(
                'assets/call_wait.svg',
                colorFilter:
                    ColorFilter.mode(Colors.redAccent, BlendMode.srcIn),
              ),
              onPressEndVoiceCall,
              labelStyle: TextStyle(color: Colors.redAccent))
          : makeTextMenu(
              'Voice call',
              SvgPicture.asset(
                'assets/call_wait.svg',
                colorFilter: ColorFilter.mode(MyTheme.accent, BlendMode.srcIn),
              ),
              onPressVoiceCall),
    ];

    final menuItems = menus
        .asMap()
        .entries
        .map((e) => PopupMenuItem<int>(child: e.value.getChild(), value: e.key))
        .toList();
    Future.delayed(Duration.zero, () async {
      final size = MediaQuery.of(context).size;
      final x = 120.0;
      final y = size.height;
      var index = await showMenu(
        context: context,
        position: RelativeRect.fromLTRB(x, y, x, y),
        items: menuItems,
        elevation: 8,
      );
      if (index != null && index < menus.length) {
        menus[index].onPressed?.call();
      }
    });
  }

  /// aka changeTouchMode
  BottomAppBar getGestureHelp() {
    return BottomAppBar(
        child: SingleChildScrollView(
            controller: ScrollController(),
            padding: EdgeInsets.symmetric(vertical: 10),
            child: GestureHelp(
              touchMode: gFFI.ffiModel.touchMode,
              onTouchModeChange: (t) {
                gFFI.ffiModel.toggleTouchMode();
                final v = gFFI.ffiModel.touchMode ? 'Y' : 'N';
                bind.mainSetLocalOption(key: kOptionTouchMode, value: v);
              },
              virtualMouseMode: gFFI.ffiModel.virtualMouseMode,
              inputModel: gFFI.inputModel,
            )));
  }

  // * Currently mobile does not enable map mode
  // void changePhysicalKeyboardInputMode() async {
  //   var current = await bind.sessionGetKeyboardMode(id: widget.id) ?? "legacy";
  //   gFFI.dialogManager.show((setState, close) {
  //     void setMode(String? v) async {
  //       await bind.sessionSetKeyboardMode(id: widget.id, value: v ?? "");
  //       setState(() => current = v ?? '');
  //       Future.delayed(Duration(milliseconds: 300), close);
  //     }
  //
  //     return CustomAlertDialog(
  //         title: Text(translate('Physical Keyboard Input Mode')),
  //         content: Column(mainAxisSize: MainAxisSize.min, children: [
  //           getRadio('Legacy mode', 'legacy', current, setMode),
  //           getRadio('Map mode', 'map', current, setMode),
  //         ]));
  //   }, clickMaskDismiss: true);
  // }
}

class KeyHelpTools extends StatefulWidget {
  final bool keyboardIsVisible;
  final bool showGestureHelp;

  /// need to show by external request, etc [keyboardIsVisible] or [changeTouchMode]
  bool get requestShow => keyboardIsVisible || showGestureHelp;

  KeyHelpTools(
      {required this.keyboardIsVisible, required this.showGestureHelp});

  @override
  State<KeyHelpTools> createState() => _KeyHelpToolsState();
}

class _KeyHelpToolsState extends State<KeyHelpTools> {
  var _more = true;
  var _fn = false;
  var _pin = false;
  final _keyboardVisibilityController = KeyboardVisibilityController();
  final _key = GlobalKey();

  InputModel get inputModel => gFFI.inputModel;

  Widget wrap(String text, void Function() onPressed,
      {bool? active, IconData? icon}) {
    return TextButton(
        style: TextButton.styleFrom(
          minimumSize: Size(0, 0),
          padding: EdgeInsets.symmetric(vertical: 10, horizontal: 9.75),
          //adds padding inside the button
          tapTargetSize: MaterialTapTargetSize.shrinkWrap,
          //limits the touch area to the button area
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(5.0),
          ),
          backgroundColor: active == true ? MyTheme.accent80 : null,
        ),
        child: icon != null
            ? Icon(icon, size: 14, color: Colors.white)
            : Text(translate(text),
                style: TextStyle(color: Colors.white, fontSize: 11)),
        onPressed: onPressed);
  }

  _updateRect() {
    RenderObject? renderObject = _key.currentContext?.findRenderObject();
    if (renderObject == null) {
      return;
    }
    if (renderObject is RenderBox) {
      final size = renderObject.size;
      Offset pos = renderObject.localToGlobal(Offset.zero);
      gFFI.cursorModel.keyHelpToolsVisibilityChanged(
          Rect.fromLTWH(pos.dx, pos.dy, size.width, size.height),
          widget.keyboardIsVisible);
    }
  }

  @override
  Widget build(BuildContext context) {
    final keyboard = HardwareKeyboard.instance;
    // Keep touch selections visible without physical modifiers opening the bar.
    final hasTouchModifier = (inputModel.ctrl && !keyboard.isControlPressed) ||
        (inputModel.alt && !keyboard.isAltPressed) ||
        (inputModel.shift && !keyboard.isShiftPressed) ||
        (inputModel.command && !keyboard.isMetaPressed);
    if (!_pin && !hasTouchModifier && !widget.requestShow) {
      gFFI.cursorModel
          .keyHelpToolsVisibilityChanged(null, widget.keyboardIsVisible);
      return Offstage();
    }
    final size = MediaQuery.of(context).size;

    final pi = gFFI.ffiModel.pi;
    final isMac = pi.platform == kPeerPlatformMacOS;
    final isWin = pi.platform == kPeerPlatformWindows;
    final isLinux = pi.platform == kPeerPlatformLinux;
    final modifiers = <Widget>[
      wrap('Ctrl ', () {
        setState(() => inputModel.ctrl = !inputModel.ctrl);
      }, active: inputModel.ctrl),
      wrap(' Alt ', () {
        setState(() => inputModel.alt = !inputModel.alt);
      }, active: inputModel.alt),
      wrap('Shift', () {
        setState(() => inputModel.shift = !inputModel.shift);
      }, active: inputModel.shift),
      wrap(isMac ? ' Cmd ' : ' Win ', () {
        setState(() => inputModel.command = !inputModel.command);
      }, active: inputModel.command),
    ];
    final keys = <Widget>[
      wrap(
          ' Fn ',
          () => setState(
                () {
                  _fn = !_fn;
                  if (_fn) {
                    _more = false;
                  }
                },
              ),
          active: _fn),
      wrap(
          '',
          () => setState(
                () => _pin = !_pin,
              ),
          active: _pin,
          icon: Icons.push_pin),
      wrap(
          ' ... ',
          () => setState(
                () {
                  _more = !_more;
                  if (_more) {
                    _fn = false;
                  }
                },
              ),
          active: _more),
    ];
    final fn = <Widget>[
      SizedBox(width: 9999),
    ];
    for (var i = 1; i <= 12; ++i) {
      final name = 'F$i';
      fn.add(wrap(name, () {
        inputModel.inputKey('VK_$name');
      }));
    }
    final more = <Widget>[
      SizedBox(width: 9999),
      wrap('Esc', () {
        inputModel.inputKey('VK_ESCAPE');
      }),
      wrap('Tab', () {
        inputModel.inputKey('VK_TAB');
      }),
      wrap('Home', () {
        inputModel.inputKey('VK_HOME');
      }),
      wrap('End', () {
        inputModel.inputKey('VK_END');
      }),
      wrap('Ins', () {
        inputModel.inputKey('VK_INSERT');
      }),
      wrap('Del', () {
        inputModel.inputKey('VK_DELETE');
      }),
      wrap('PgUp', () {
        inputModel.inputKey('VK_PRIOR');
      }),
      wrap('PgDn', () {
        inputModel.inputKey('VK_NEXT');
      }),
      // to-do: support PrtScr on Mac
      if (isWin || isLinux)
        wrap('PrtScr', () {
          inputModel.inputKey('VK_SNAPSHOT');
        }),
      if (isWin || isLinux)
        wrap('ScrollLock', () {
          inputModel.inputKey('VK_SCROLL');
        }),
      if (isWin || isLinux)
        wrap('Pause', () {
          inputModel.inputKey('VK_PAUSE');
        }),
      if (isWin || isLinux)
        // Maybe it's better to call it "Menu"
        // https://en.wikipedia.org/wiki/Menu_key
        wrap('Menu', () {
          inputModel.inputKey('Apps');
        }),
      wrap('Enter', () {
        inputModel.inputKey('VK_ENTER');
      }),
      SizedBox(width: 9999),
      wrap('', () {
        inputModel.inputKey('VK_LEFT');
      }, icon: Icons.keyboard_arrow_left),
      wrap('', () {
        inputModel.inputKey('VK_UP');
      }, icon: Icons.keyboard_arrow_up),
      wrap('', () {
        inputModel.inputKey('VK_DOWN');
      }, icon: Icons.keyboard_arrow_down),
      wrap('', () {
        inputModel.inputKey('VK_RIGHT');
      }, icon: Icons.keyboard_arrow_right),
      wrap(isMac ? 'Cmd+C' : 'Ctrl+C', () {
        sendPrompt(isMac, 'VK_C');
      }),
      wrap(isMac ? 'Cmd+V' : 'Ctrl+V', () {
        sendPrompt(isMac, 'VK_V');
      }),
      wrap(isMac ? 'Cmd+S' : 'Ctrl+S', () {
        sendPrompt(isMac, 'VK_S');
      }),
    ];
    final space = size.width > 320 ? 4.0 : 2.0;
    // 500 ms is long enough for this widget to be built!
    Future.delayed(Duration(milliseconds: 500), () {
      _updateRect();
    });
    return Container(
        key: _key,
        color: Color(0xAA000000),
        padding: EdgeInsets.only(
            top: _keyboardVisibilityController.isVisible ? 24 : 4, bottom: 8),
        child: Wrap(
          spacing: space,
          runSpacing: space,
          children: <Widget>[SizedBox(width: 9999)] +
              modifiers +
              keys +
              (_fn ? fn : []) +
              (_more ? more : []),
        ));
  }
}

class ImagePaint extends StatelessWidget {
  final FfiModel ffiModel;
  ImagePaint({Key? key, required this.ffiModel}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    final m = Provider.of<ImageModel>(context);
    final c = Provider.of<CanvasModel>(context);
    var s = c.scale;
    if (ffiModel.isPeerLinux) {
      final displays = ffiModel.pi.getCurDisplays();
      if (displays.isNotEmpty) {
        s = s / displays[0].scale;
      }
    }
    final adjust = c.getAdjustY();
    if (m.androidTextureId != null) {
      return ClipRect(child: Stack(children: [Positioned(
        left: (c.x / s).truncateToDouble() * s,
        top: ((c.y + adjust) / s).truncateToDouble() * s,
        width: m.androidTextureWidth * s, height: m.androidTextureHeight * s,
        child: Texture(textureId: m.androidTextureId!, filterQuality: FilterQuality.medium),
      )]));
    }
    return CustomPaint(
      painter: ImagePainter(
          image: m.image, x: c.x / s, y: (c.y + adjust) / s, scale: s),
    );
  }
}

class CursorPaint extends StatelessWidget {
  late final String id;
  CursorPaint(this.id);

  @override
  Widget build(BuildContext context) {
    final m = Provider.of<CursorModel>(context);
    final c = Provider.of<CanvasModel>(context);
    final ffiModel = Provider.of<FfiModel>(context);
    final s = c.scale;
    double hotx = m.hotx;
    double hoty = m.hoty;
    var image = m.image;
    if (image == null) {
      if (preDefaultCursor.image != null) {
        image = preDefaultCursor.image;
        hotx = preDefaultCursor.image!.width / 2;
        hoty = preDefaultCursor.image!.height / 2;
      }
    }
    if (preForbiddenCursor.image != null &&
        !ffiModel.viewOnly &&
        !ffiModel.keyboard &&
        !ShowRemoteCursorState.find(id).value) {
      image = preForbiddenCursor.image;
      hotx = preForbiddenCursor.image!.width / 2;
      hoty = preForbiddenCursor.image!.height / 2;
    }
    if (image == null) {
      return Offstage();
    }

    final minSize = 12.0;
    double mins =
        minSize / (image.width > image.height ? image.width : image.height);
    double factor = 1.0;
    if (s < mins) {
      factor = s / mins;
    }
    final s2 = s < mins ? mins : s;
    final adjust = c.getAdjustY();
    return CustomPaint(
      painter: ImagePainter(
          image: image,
          x: (m.x - hotx) * factor + c.x / s2,
          y: (m.y - hoty) * factor + (c.y + adjust) / s2,
          scale: s2),
    );
  }
}

Future<int?> showMobileRemoteActionsMenu(BuildContext context, FFI ffi,
    List<TTextMenu> mobileActionMenus, List<TTextMenu> menus,
    {required bool android}) {
  final y = MediaQuery.of(context).size.height;
  const x = 120.0;
  final connectionDetails =
      android && personalMode && ffi.connType == ConnType.defaultConn
          ? toolbarQualityMonitorToggle(ffi, const Text('显示连接详情'))
          : null;

  return showMenu<int>(
    context: context,
    position: RelativeRect.fromLTRB(x, y, x, y),
    items: [
      if (connectionDetails != null)
        CheckedPopupMenuItem<int>(
          checked: connectionDetails.value,
          onTap: () {
            if (ffi.closed) return;
            connectionDetails.onChanged?.call(!connectionDetails.value);
          },
          child: connectionDetails.child,
        ),
      for (final e in mobileActionMenus.asMap().entries)
        PopupMenuItem<int>(child: e.value.getChild(), value: e.key),
      if (mobileActionMenus.isNotEmpty) const PopupMenuDivider(),
      for (final e in menus.asMap().entries)
        PopupMenuItem<int>(
            child: e.value.getChild(),
            value: e.key + mobileActionMenus.length),
    ],
    elevation: 8,
  );
}

void showOptions(
    BuildContext context, String id, OverlayDialogManager dialogManager,
    {required VoidCallback onEditExtensionDisplay,
    required VoidCallback onEditPersonalQuality,
    bool extensionMode = false}) async {
  var displays = <Widget>[];
  final pi = gFFI.ffiModel.pi;
  final sessionId = gFFI.sessionId;
  final image = gFFI.ffiModel.getConnectionImageText();
  if (image != null) {
    displays.add(Padding(padding: const EdgeInsets.only(top: 8), child: image));
  }
  final privacyModeState = PrivacyModeState.find(id);
  final canSwitchDisplays = pi.displays.length > 1 &&
      pi.currentDisplay != kAllDisplayValue &&
      (privacyModeState.isEmpty ||
          allowDisplaySwitchInPrivacyMode(pi, privacyModeState.value));
  if (canSwitchDisplays && isAndroid && personalMode) {
    final activeSession = gFFI.sessionId;
    displays.add(Padding(
      padding: const EdgeInsets.only(top: 8),
      child: PersonalMonitorOverview(
        displays: [
          for (final display in pi.displays)
            Rect.fromLTWH(
              display.x,
              display.y,
              display.width.toDouble(),
              display.height.toDouble(),
            ),
        ],
        currentDisplay: pi.currentDisplay,
        onSelected: (index) {
          if (gFFI.closed ||
              gFFI.sessionId != activeSession ||
              index == pi.currentDisplay ||
              index >= pi.displays.length ||
              (privacyModeState.isNotEmpty &&
                  !allowDisplaySwitchInPrivacyMode(pi, privacyModeState.value))) {
            return;
          }
          openMonitorInTheSameTab(index, gFFI, pi);
          dialogManager.dismissAll();
        },
      ),
    ));
  } else if (canSwitchDisplays) {
    final cur = pi.currentDisplay;
    final children = <Widget>[];
    final isDarkTheme = MyTheme.currentThemeMode() == ThemeMode.dark;
    final numColorSelected = Colors.white;
    final numColorUnselected = isDarkTheme ? Colors.grey : Colors.black87;
    // We can't use `Theme.of(context).primaryColor` here, the color is:
    // - light theme: 0xff2196f3 (Colors.blue)
    // - dark theme: 0xff212121 (the canvas color?)
    final numBgSelected =
        Theme.of(context).colorScheme.primary.withOpacity(0.6);
    for (var i = 0; i < pi.displays.length; ++i) {
      children.add(InkWell(
          onTap: () {
            if (i == cur) return;
            openMonitorInTheSameTab(i, gFFI, pi);
            gFFI.dialogManager.dismissAll();
          },
          child: Ink(
              width: 40,
              height: 40,
              decoration: BoxDecoration(
                  border: Border.all(color: Theme.of(context).hintColor),
                  borderRadius: BorderRadius.circular(2),
                  color: i == cur ? numBgSelected : null),
              child: Center(
                  child: Text((i + 1).toString(),
                      style: TextStyle(
                          color:
                              i == cur ? numColorSelected : numColorUnselected,
                          fontWeight: FontWeight.bold))))));
    }
    displays.add(Padding(
        padding: const EdgeInsets.only(top: 8),
        child: Wrap(
          alignment: WrapAlignment.center,
          spacing: 8,
          children: children,
        )));
  }
  if (displays.isNotEmpty) {
    displays.add(const Divider(color: MyTheme.border));
  }

  List<TRadioMenu<String>> viewStyleRadios =
      await toolbarViewStyle(context, id, gFFI);
  List<TRadioMenu<String>> imageQualityRadios =
      await toolbarImageQuality(context, id, gFFI);
  List<TRadioMenu<String>> codecRadios = await toolbarCodec(context, id, gFFI);
  List<TToggleMenu> cursorToggles = await toolbarCursor(context, id, gFFI);
  List<TToggleMenu> displayToggles =
      await toolbarDisplayToggle(context, id, gFFI);
  final dataSaver = personalMode &&
          isAndroid &&
          gFFI.connType == ConnType.defaultConn &&
          (pi.platformAdditions['personal_lan_high_bitrate'] == true ||
              pi.platformAdditions['personal_max_fps'] is int)
      ? await bind.sessionGetPeerOption(
          sessionId: sessionId, name: personalDataSaverOption)
      : null;
  if (isMobile) {
    displayToggles.insert(
        0,
        TToggleMenu(
            child: Text(translate('Lock canvas')),
            value: gFFI.canvasModel.locked,
            onChanged: (value) => gFFI.canvasModel.setLocked(value == true)));
  }

  List<TToggleMenu> privacyModeList = [];
  if ((gFFI.ffiModel.pi.features.privacyMode && gFFI.ffiModel.keyboard) ||
      privacyModeState.isNotEmpty) {
    privacyModeList = toolbarPrivacyMode(privacyModeState, context, id, gFFI);
    if (privacyModeList.length == 1) {
      displayToggles.add(privacyModeList[0]);
    }
  }

  dialogManager.show<VoidCallback>((setState, close, context) {
    var viewStyle =
        (viewStyleRadios.isNotEmpty ? viewStyleRadios[0].groupValue : '').obs;
    var imageQuality =
        (imageQualityRadios.isNotEmpty ? imageQualityRadios[0].groupValue : '')
            .obs;
    var codec = (codecRadios.isNotEmpty ? codecRadios[0].groupValue : '').obs;
    final radios = [
      for (var e in viewStyleRadios)
        Obx(() => getRadio<String>(
            e.child,
            e.value,
            viewStyle.value,
            e.onChanged != null
                ? (v) {
                    e.onChanged?.call(v);
                    if (v != null) viewStyle.value = v;
                  }
                : null)),
      // Show custom scale controls when custom view style is selected
      Obx(() => viewStyle.value == kRemoteViewStyleCustom
          ? MobileCustomScaleControls(ffi: gFFI)
          : const SizedBox.shrink()),
      const Divider(color: MyTheme.border),
      for (var e in imageQualityRadios)
        Obx(() => getRadio<String>(
            e.child,
            e.value,
            imageQuality.value,
            e.onChanged != null
                ? (v) {
                    if (v == kRemoteImageQualityCustom && isAndroid && personalMode) {
                      close(onEditPersonalQuality);
                      return;
                    }
                    e.onChanged?.call(v);
                    if (v != null) imageQuality.value = v;
                  }
                : null)),
      const Divider(color: MyTheme.border),
      if (dataSaver != null)
        ListenableBuilder(
          listenable: gFFI.qualityMonitorModel,
          builder: (_, __) => PersonalDataSaverField(
            value: dataSaver,
            activePolicy: gFFI.qualityMonitorModel.personalStreamPolicy,
            onChanged: (value) {
              if (gFFI.closed || gFFI.sessionId != sessionId) return;
              bind.sessionPeerOption(
                  sessionId: sessionId, name: personalDataSaverOption, value: value);
            },
          ),
        ),
      for (var e in codecRadios)
        Obx(() => getRadio<String>(
            e.child,
            e.value,
            codec.value,
            e.onChanged != null
                ? (v) {
                    e.onChanged?.call(v);
                    if (v != null) codec.value = v;
                  }
                : null)),
      if (codecRadios.isNotEmpty) const Divider(color: MyTheme.border),
    ];
    final rxCursorToggleValues = cursorToggles.map((e) => e.value.obs).toList();
    final cursorTogglesList = cursorToggles
        .asMap()
        .entries
        .map((e) => Obx(() => CheckboxListTile(
            contentPadding: EdgeInsets.zero,
            visualDensity: VisualDensity.compact,
            value: rxCursorToggleValues[e.key].value,
            onChanged: e.value.onChanged != null
                ? (v) {
                    e.value.onChanged?.call(v);
                    if (v != null) rxCursorToggleValues[e.key].value = v;
                  }
                : null,
            title: e.value.child)))
        .toList();

    final rxToggleValues = displayToggles.map((e) => e.value.obs).toList();
    final displayTogglesList = displayToggles
        .asMap()
        .entries
        .map((e) => Obx(() => CheckboxListTile(
            contentPadding: EdgeInsets.zero,
            visualDensity: VisualDensity.compact,
            value: rxToggleValues[e.key].value,
            onChanged: e.value.onChanged != null
                ? (v) {
                    e.value.onChanged?.call(v);
                    if (v != null) rxToggleValues[e.key].value = v;
                  }
                : null,
            title: e.value.child)))
        .toList();
    final toggles = [
      ...cursorTogglesList,
      if (cursorToggles.isNotEmpty) const Divider(color: MyTheme.border),
      ...displayTogglesList,
    ];

    Widget privacyModeWidget = Offstage();
    if (privacyModeList.length > 1) {
      privacyModeWidget = ListTile(
        contentPadding: EdgeInsets.zero,
        visualDensity: VisualDensity.compact,
        title: Text(translate('Privacy mode')),
        onTap: () => setPrivacyModeDialog(
            dialogManager, privacyModeList, privacyModeState),
      );
    }

    var popupDialogMenus = List<Widget>.empty(growable: true);
    final resolution = getResolutionMenu(context, gFFI, id,
        onEditExtensionDisplay: onEditExtensionDisplay, extensionMode: extensionMode);
    if (resolution != null) {
      popupDialogMenus.add(ListTile(
        contentPadding: EdgeInsets.zero,
        visualDensity: VisualDensity.compact,
        title: resolution.child,
        onTap: () => close(resolution.onPressed),
      ));
    }
    final virtualDisplayMenu = getVirtualDisplayMenu(gFFI, id);
    if (virtualDisplayMenu != null) {
      popupDialogMenus.add(ListTile(
        contentPadding: EdgeInsets.zero,
        visualDensity: VisualDensity.compact,
        title: virtualDisplayMenu.child,
        onTap: () {
          close();
          virtualDisplayMenu.onPressed?.call();
        },
      ));
    }
    if (popupDialogMenus.isNotEmpty) {
      popupDialogMenus.add(const Divider(color: MyTheme.border));
    }

    return CustomAlertDialog(
      content: Column(
          mainAxisSize: MainAxisSize.min,
          children: displays +
              radios +
              popupDialogMenus +
              toggles +
              [privacyModeWidget]),
    );
  }, clickMaskDismiss: true, backDismiss: true).then((openDialog) {
    _disableAndroidSoftKeyboard();
    openDialog?.call();
  });
}

TTextMenu? getVirtualDisplayMenu(FFI ffi, String id) {
  if (!showVirtualDisplayMenu(ffi)) {
    return null;
  }
  return TTextMenu(
    child: Text(translate("Virtual display")),
    onPressed: () {
      ffi.dialogManager.show((setState, close, context) {
        final children = getVirtualDisplayMenuChildren(ffi, id, close);
        return CustomAlertDialog(
          title: Text(translate('Virtual display')),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            children: children,
          ),
        );
      }, clickMaskDismiss: true, backDismiss: true).then((value) {
        _disableAndroidSoftKeyboard();
      });
    },
  );
}

TTextMenu? getResolutionMenu(BuildContext context, FFI ffi, String id,
    {required VoidCallback onEditExtensionDisplay, bool extensionMode = false}) {
  final ffiModel = ffi.ffiModel;
  final pi = ffiModel.pi;
  final displayIndex = pi.currentDisplay;
  final display = pi.tryGetDisplayIfNotAllDisplay(display: displayIndex);
  if (extensionMode && isAndroid && personalMode && ffiModel.keyboard &&
      !ffiModel.viewOnly && pi.platformAdditions['personal_display_modes'] == true) {
    return TTextMenu(
      child: const Text('副屏分辨率'),
      onPressed: onEditExtensionDisplay,
    );
  }
  final extensionDisplay = extensionMode &&
      isAndroid &&
      personalMode &&
      displayIndex == pi.primaryDisplay &&
      display?.isVirtualDisplayResolution == true;
  final resolutions = extensionDisplay
      ? [
          Resolution(1920, 1080),
          Resolution(1600, 900),
          Resolution(1280, 720),
          Resolution(1080, 1920),
          Resolution(720, 1280),
        ]
      : pi.resolutions;

  final visible =
      ffiModel.keyboard && (resolutions.length > 1) && display != null;
  if (!visible) return null;

  final activeSession = ffi.sessionId;
  final title = extensionDisplay ? '副屏分辨率' : translate('Resolution');
  return TTextMenu(
    child: Text(title),
    onPressed: () {
      ffi.dialogManager.show((setState, close, context) {
        final children = resolutions
            .map((e) => getRadio<String>(
                  Text(extensionDisplay
                      ? '${e.width}×${e.height} · ${e.width > e.height ? '横屏' : '竖屏'}'
                      : '${e.width}x${e.height}'),
                  '${e.width}x${e.height}',
                  '${display.width}x${display.height}',
                  (value) {
                    close();
                    if (extensionDisplay &&
                        (ffi.closed ||
                            ffi.sessionId != activeSession ||
                            pi.currentDisplay != displayIndex ||
                            pi.tryGetDisplayIfNotAllDisplay(display: displayIndex)
                                    ?.isVirtualDisplayResolution !=
                                true)) {
                      return;
                    }
                    bind.sessionChangeResolution(
                      sessionId: ffi.sessionId,
                      display: pi.currentDisplay,
                      width: e.width,
                      height: e.height,
                    );
                  },
                ))
            .toList();
        return CustomAlertDialog(
          title: Text(title),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            children: children,
          ),
        );
      }, clickMaskDismiss: true, backDismiss: true).then((value) {
        _disableAndroidSoftKeyboard();
      });
    },
  );
}

void sendPrompt(bool isMac, String key) {
  final old = isMac ? gFFI.inputModel.command : gFFI.inputModel.ctrl;
  if (isMac) {
    gFFI.inputModel.command = true;
  } else {
    gFFI.inputModel.ctrl = true;
  }
  gFFI.inputModel.inputKey(key);
  if (isMac) {
    gFFI.inputModel.command = old;
  } else {
    gFFI.inputModel.ctrl = old;
  }
}

class FABLocation extends FloatingActionButtonLocation {
  FloatingActionButtonLocation location;
  double offsetX;
  double offsetY;
  FABLocation(this.location, this.offsetX, this.offsetY);

  @override
  Offset getOffset(ScaffoldPrelayoutGeometry scaffoldGeometry) {
    final offset = location.getOffset(scaffoldGeometry);
    return Offset(offset.dx + offsetX, offset.dy + offsetY);
  }
}
