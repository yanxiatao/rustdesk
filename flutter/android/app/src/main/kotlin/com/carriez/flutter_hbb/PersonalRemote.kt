package com.carriez.flutter_hbb

import android.app.PictureInPictureParams
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationEffect
import android.util.Log
import android.util.Rational
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import androidx.lifecycle.Lifecycle
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import kotlin.math.abs
import kotlin.math.roundToInt

class PersonalRemote(private val activity: MainActivity, messenger: BinaryMessenger) : android.hardware.input.InputManager.InputDeviceListener {
    private val channel = MethodChannel(messenger, "rustdesk/personal_remote")
    private var active = false
    private var gamepad = false
    private var localInput = false
    private var automaticPip = false
    private var wasPip = false
    private var width = 1920
    private var height = 1080
    private val states = mutableMapOf<Int, MutableMap<String, Int>>()
    private val slots = mutableMapOf<Int, Int>()
    private val input = activity.getSystemService(android.content.Context.INPUT_SERVICE) as android.hardware.input.InputManager
    private val main = Handler(Looper.getMainLooper())
    private val supported get() = Build.VERSION.SDK_INT >= 26 && activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)

    init {
        input.registerInputDeviceListener(this, main)
        channel.setMethodCallHandler { call, result ->
            try {
                when (call.method) {
                    "attach" -> {
                        active = call.argument<Boolean>("active") == true
                        activity.setPersonalDisplaySession(active, call.argument<Int>("requestedFps") ?: 0)
                        width = call.argument<Int>("width") ?: 1920
                        height = call.argument<Int>("height") ?: 1080
                        automaticPip = call.argument<Boolean>("automatic") == true
                        if (!active) {
                            localInput = false
                            suspendInput()
                        }
                        result.success(supported)
                    }
                    "refresh" -> {
                        activity.setPersonalRequestedFps(call.arguments as Int)
                        result.success(null)
                    }
                    "pip" -> { enterPip(); result.success(true) }
                    "automatic" -> { automaticPip = call.arguments == true; result.success(true) }
                    "gamepad" -> { gamepad = call.arguments == true; if (!gamepad) suspendInput(); result.success(true) }
                    "local_input" -> {
                        val editing = call.arguments == true
                        if (editing && !localInput) suspendInput()
                        localInput = editing
                        result.success(null)
                    }
                    "reset" -> { suspendInput(false); result.success(true) }
                    "slot" -> { slots[call.argument<Int>("index")!!] = call.argument<Int>("device")!!; result.success(true) }
                    "rumble" -> {
                        val device = slots[call.argument<Int>("index")!!]?.let { InputDevice.getDevice(it) }
                        val amplitude = maxOf(call.argument<Int>("large")!!, call.argument<Int>("small")!!)
                        if (device != null) {
                            val vibrator = if (Build.VERSION.SDK_INT >= 31) device.vibratorManager.defaultVibrator else device.vibrator
                            if (vibrator.hasVibrator()) {
                                if (amplitude == 0) vibrator.cancel()
                                else if (Build.VERSION.SDK_INT >= 26) vibrator.vibrate(VibrationEffect.createWaveform(longArrayOf(0, 1000), intArrayOf(0, amplitude), 0))
                                else vibrator.vibrate(longArrayOf(0, 1000), 0)
                            }
                        }
                        result.success(true)
                    }
                    else -> result.notImplemented()
                }
            } catch (error: Exception) {
                Log.e("PersonalRemote", "${call.method} failed", error)
                result.error("personal_remote", error.message, null)
            }
        }
    }

    fun enterPip() {
        check(active && supported) { "当前会话或系统不支持画中画" }
        if (Build.VERSION.SDK_INT >= 26) {
            suspendInput()
            val ratio = Rational(width, height.coerceAtLeast(1))
                .coerceIn(Rational(100, 239), Rational(239, 100))
            val params = PictureInPictureParams.Builder().setAspectRatio(ratio).build()
            check(activity.enterPictureInPictureMode(params)) { "系统拒绝进入画中画" }
        }
    }

    fun userLeave() {
        if (active && automaticPip && supported) {
            try { enterPip() } catch (error: Exception) {
                Log.e("PersonalRemote", "Automatic PiP failed", error)
                channel.invokeMethod("error", error.message)
            }
        }
    }

    fun pipChanged(enabled: Boolean) {
        if (enabled) wasPip = true
        if (enabled) suspendInput()
        channel.invokeMethod("pip", enabled)
        if (!enabled) {
            if (activity.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) wasPip = false
            closeDismissedPip()
        }
    }

    fun stopped() {
        suspendInput()
        closeDismissedPip()
    }

    private fun closeDismissedPip() {
        // Android can stop the activity before reporting the PiP mode change.
        if (active && wasPip && !activity.isChangingConfigurations &&
            !activity.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED) &&
            Build.VERSION.SDK_INT >= 26 && !activity.isInPictureInPictureMode) {
            wasPip = false
            channel.invokeMethod("pip_closed", null)
        }
    }

    fun resumed() { if (Build.VERSION.SDK_INT < 26 || !activity.isInPictureInPictureMode) wasPip = false }

    fun suspendInput(notify: Boolean = true) {
        states.clear()
        for (id in slots.values) InputDevice.getDevice(id)?.vibrator?.cancel()
        slots.clear()
        if (notify) channel.invokeMethod("release", null)
    }

    private fun state(id: Int) = states.getOrPut(id) { mutableMapOf("device" to id,"buttons" to 0,"lx" to 0,"ly" to 0,"rx" to 0,"ry" to 0,"lt" to 0,"rt" to 0) }
    private fun available() = active && gamepad && !localInput &&
        !(Build.VERSION.SDK_INT >= 26 && activity.isInPictureInPictureMode) && activity.hasWindowFocus()
    fun key(event: KeyEvent): Boolean {
        val controller = event.device
        val fromController = event.isFromSource(InputDevice.SOURCE_GAMEPAD) ||
            (event.isFromSource(InputDevice.SOURCE_DPAD) && controller != null &&
                (controller.supportsSource(InputDevice.SOURCE_GAMEPAD) || controller.supportsSource(InputDevice.SOURCE_JOYSTICK)))
        if (!available() || !fromController) return false
        val bit = when (event.keyCode) {
            KeyEvent.KEYCODE_BUTTON_A -> 4096; KeyEvent.KEYCODE_BUTTON_B -> 8192
            KeyEvent.KEYCODE_BUTTON_X -> 16384; KeyEvent.KEYCODE_BUTTON_Y -> 32768
            KeyEvent.KEYCODE_BUTTON_L1 -> 256; KeyEvent.KEYCODE_BUTTON_R1 -> 512
            KeyEvent.KEYCODE_BUTTON_THUMBL -> 64; KeyEvent.KEYCODE_BUTTON_THUMBR -> 128
            KeyEvent.KEYCODE_BUTTON_START -> 16; KeyEvent.KEYCODE_BUTTON_SELECT -> 32
            KeyEvent.KEYCODE_DPAD_UP -> 1; KeyEvent.KEYCODE_DPAD_DOWN -> 2
            KeyEvent.KEYCODE_DPAD_LEFT -> 4; KeyEvent.KEYCODE_DPAD_RIGHT -> 8
            KeyEvent.KEYCODE_BUTTON_L2 -> 65536; KeyEvent.KEYCODE_BUTTON_R2 -> 131072
            else -> return false
        }
        if (event.repeatCount != 0) return true
        val state = state(event.deviceId)
        val down = event.action == KeyEvent.ACTION_DOWN
        if (bit >= 65536) state[if (bit == 65536) "lt" else "rt"] = if (down) 255 else 0
        else state["buttons"] = if (down) state.getValue("buttons") or bit else state.getValue("buttons") and bit.inv()
        channel.invokeMethod("gamepad", state.toMap())
        return true
    }

    private fun axis(event: MotionEvent, axis: Int): Float {
        val value = event.getAxisValue(axis)
        val flat = event.device?.getMotionRange(axis, event.source)?.flat ?: 0.1f
        return if (abs(value) <= flat) 0f else value.coerceIn(-1f, 1f)
    }

    fun motion(event: MotionEvent): Boolean {
        if (!available() || !event.isFromSource(InputDevice.SOURCE_JOYSTICK)) return false
        val device = event.device ?: return false
        val state = state(event.deviceId)
        state["lx"] = (axis(event, MotionEvent.AXIS_X) * 32767).roundToInt()
        state["ly"] = (-axis(event, MotionEvent.AXIS_Y) * 32767).roundToInt()
        state["rx"] = (axis(event, MotionEvent.AXIS_Z) * 32767).roundToInt()
        state["ry"] = (-axis(event, MotionEvent.AXIS_RZ) * 32767).roundToInt()
        if (device.getMotionRange(MotionEvent.AXIS_LTRIGGER) != null || device.getMotionRange(MotionEvent.AXIS_BRAKE) != null) {
            state["lt"] = (maxOf(event.getAxisValue(MotionEvent.AXIS_LTRIGGER),event.getAxisValue(MotionEvent.AXIS_BRAKE)).coerceIn(0f,1f)*255).roundToInt()
        }
        if (device.getMotionRange(MotionEvent.AXIS_RTRIGGER) != null || device.getMotionRange(MotionEvent.AXIS_GAS) != null) {
            state["rt"] = (maxOf(event.getAxisValue(MotionEvent.AXIS_RTRIGGER),event.getAxisValue(MotionEvent.AXIS_GAS)).coerceIn(0f,1f)*255).roundToInt()
        }
        val hatX=event.getAxisValue(MotionEvent.AXIS_HAT_X); val hatY=event.getAxisValue(MotionEvent.AXIS_HAT_Y)
        if (device.getMotionRange(MotionEvent.AXIS_HAT_X) != null || device.getMotionRange(MotionEvent.AXIS_HAT_Y) != null) {
            var buttons=state.getValue("buttons") and 15.inv()
            if(hatY < -.5f) buttons=buttons or 1
            if(hatY > .5f) buttons=buttons or 2
            if(hatX < -.5f) buttons=buttons or 4
            if(hatX > .5f) buttons=buttons or 8
            state["buttons"]=buttons
        }
        channel.invokeMethod("gamepad",state.toMap())
        return true
    }

    override fun onInputDeviceAdded(id: Int) { Log.i("PersonalRemote", "Game controller connected: $id") }
    override fun onInputDeviceChanged(id: Int) { onInputDeviceRemoved(id) }
    override fun onInputDeviceRemoved(id: Int) {
        if (states.remove(id) != null) channel.invokeMethod("gamepad", mapOf("device" to id,"removed" to true))
        slots.entries.removeAll { it.value == id }
    }
    fun dispose() { suspendInput(); input.unregisterInputDeviceListener(this); channel.setMethodCallHandler(null) }
}
