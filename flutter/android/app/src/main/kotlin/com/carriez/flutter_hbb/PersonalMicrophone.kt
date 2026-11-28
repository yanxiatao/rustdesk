package com.carriez.flutter_hbb

import android.Manifest
import android.annotation.SuppressLint
import android.content.Intent
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioRecordingConfiguration
import android.media.MediaRecorder
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import androidx.annotation.RequiresApi
import com.hjq.permissions.OnPermissionCallback
import com.hjq.permissions.XXPermissions
import ffi.FFI
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread

internal object MicrophoneLease {
    private var owner: Any? = null

    @Synchronized
    fun acquire(candidate: Any): Boolean {
        if (owner != null) return false
        owner = candidate
        return true
    }

    @Synchronized
    fun release(candidate: Any) {
        if (owner === candidate) owner = null
    }

    @Synchronized
    fun available(): Boolean = owner == null
}

internal class PersonalMicrophone(
    private val activity: MainActivity,
    messenger: BinaryMessenger,
) {
    private val channel = MethodChannel(messenger, "rustdesk/personal_microphone")
    private val main = Handler(Looper.getMainLooper())
    private var foreground = false
    private var disposed = false
    private var permissionResult: MethodChannel.Result? = null
    private var permissionGranted = false
    private var capture: Capture? = null

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "supported" -> result.success(Build.VERSION.SDK_INT >= Build.VERSION_CODES.R)
                "permission" -> requestPermission(result)
                "settings" -> {
                    try {
                        val target = Uri.fromParts("package", activity.packageName, null)
                        activity.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, target))
                        result.success(null)
                    } catch (error: Exception) {
                        Log.e(TAG, "Unable to open microphone permission settings", error)
                        result.error("mic_settings", error.message, null)
                    }
                }
                "start" -> {
                    val run = (call.arguments as? Number)?.toLong()
                    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R || run == null || run <= 0) {
                        result.error("unsupported", "此设备不支持虚拟麦克风", null)
                    } else {
                        try {
                            start(run)
                            result.success(null)
                        } catch (error: Exception) {
                            Log.e(TAG, "Unable to start virtual microphone", error)
                            result.error("mic_start", error.message, null)
                        }
                    }
                }
                "stop" -> {
                    stop((call.arguments as? Number)?.toLong(), null)
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
    }

    fun resumed() {
        foreground = true
        if (permissionGranted) finishPermission("granted")
    }

    fun paused() {
        foreground = false
        suspendCapture()
    }

    fun suspendCapture() {
        stop(capture?.run, "远控已离开前台，虚拟麦克风已停止")
    }

    fun dispose() {
        disposed = true
        paused()
        permissionResult?.error("mic_permission", "远控已关闭", null)
        permissionResult = null
        channel.setMethodCallHandler(null)
    }

    private fun requestPermission(result: MethodChannel.Result) {
        if (!foreground || disposed || permissionResult != null) {
            result.error("mic_permission", "请在远控前台开启麦克风", null)
            return
        }
        if (XXPermissions.isGranted(activity, Manifest.permission.RECORD_AUDIO)) {
            result.success("granted")
            return
        }
        permissionResult = result
        try {
            XXPermissions.with(activity).permission(Manifest.permission.RECORD_AUDIO)
                .request(object : OnPermissionCallback {
                    override fun onGranted(permissions: List<String>, allGranted: Boolean) {
                        if (!allGranted) return
                        if (disposed) return
                        permissionGranted = true
                        if (foreground) finishPermission("granted")
                    }

                    override fun onDenied(permissions: List<String>, doNotAskAgain: Boolean) {
                        finishPermission(if (doNotAskAgain) "settings" else "denied")
                    }
                })
        } catch (error: Exception) {
            permissionResult = null
            Log.e(TAG, "Unable to request virtual microphone permission", error)
            result.error("mic_permission", error.message, null)
        }
    }

    private fun finishPermission(outcome: String) {
        val pending = permissionResult
        permissionResult = null
        permissionGranted = false
        pending?.success(outcome)
    }

    @RequiresApi(Build.VERSION_CODES.R)
    @SuppressLint("MissingPermission")
    private fun start(run: Long) {
        check(foreground && !disposed && !activity.isInPictureInPictureMode) {
            "请在远控前台开启麦克风"
        }
        check(XXPermissions.isGranted(activity, Manifest.permission.RECORD_AUDIO)) {
            "请允许 RustDesk 使用麦克风"
        }
        check(capture == null && MicrophoneLease.acquire(this)) {
            "麦克风正在使用，请先结束 RustDesk 语音通话"
        }
        var recorder: AudioRecord? = null
        try {
            val bufferSize = AudioRecord.getMinBufferSize(
                RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT,
            )
            check(bufferSize > 0) { "手机不支持 48 kHz 单声道录音" }
            val input = AudioRecord.Builder()
                .setAudioSource(MediaRecorder.AudioSource.VOICE_COMMUNICATION)
                .setAudioFormat(AudioFormat.Builder()
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setSampleRate(RATE)
                    .setChannelMask(AudioFormat.CHANNEL_IN_MONO)
                    .build())
                .setBufferSizeInBytes(maxOf(bufferSize, FRAME_SAMPLES * 4))
                .build()
            recorder = input
            val active = Capture(run, input)
            input.registerAudioRecordingCallback(activity.mainExecutor, active.callback)
            input.startRecording()
            check(input.recordingState == AudioRecord.RECORDSTATE_RECORDING &&
                input.activeRecordingConfiguration?.isClientSilenced != true) {
                "系统未提供麦克风输入，请检查麦克风开关和其他通话"
            }
            capture = active
            thread(name = "personal-microphone") { read(active) }
        } catch (error: Exception) {
            capture = null
            try {
                recorder?.release()
            } finally {
                MicrophoneLease.release(this)
            }
            throw error
        }
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun read(active: Capture) {
        val samples = ShortArray(FRAME_SAMPLES)
        val pcm = ByteBuffer.allocateDirect(FRAME_SAMPLES * 2).order(ByteOrder.nativeOrder())
        val pcmSamples = pcm.asShortBuffer()
        try {
            var offset = 0
            while (!active.stopped) {
                val count = active.record.read(
                    samples, offset, samples.size - offset, AudioRecord.READ_BLOCKING,
                )
                if (active.stopped) break
                check(count > 0) { "读取手机麦克风失败（$count）" }
                offset += count
                if (offset == samples.size) {
                    pcmSamples.clear()
                    pcmSamples.put(samples)
                    check(FFI.onPersonalMicPcm(active.run, pcm)) { "虚拟麦克风会话已关闭" }
                    offset = 0
                }
            }
        } catch (error: Exception) {
            if (!active.stopped) {
                Log.e(TAG, "Virtual microphone capture failed", error)
                main.post { stop(active.run, error.message ?: "读取手机麦克风失败") }
            }
        } finally {
            try {
                synchronized(active) {
                    active.stopped = true
                    try {
                        active.record.unregisterAudioRecordingCallback(active.callback)
                    } finally {
                        active.record.release()
                    }
                }
            } finally {
                MicrophoneLease.release(this)
            }
        }
    }

    private fun stop(run: Long?, reason: String?) {
        val active = capture ?: return
        if (active.run != run) return
        capture = null
        synchronized(active) {
            if (!active.stopped) {
                active.stopped = true
                try {
                    active.record.stop()
                } catch (error: Exception) {
                    Log.w(TAG, "Unable to stop virtual microphone recorder", error)
                }
            }
        }
        if (reason != null && !disposed) {
            channel.invokeMethod("stopped", mapOf("run" to run, "message" to reason))
        }
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    private inner class Capture(val run: Long, val record: AudioRecord) {
        @Volatile var stopped = false
        val callback = object : AudioManager.AudioRecordingCallback() {
            override fun onRecordingConfigChanged(configs: List<AudioRecordingConfiguration>) {
                if (configs.any { it.clientAudioSessionId == record.audioSessionId && it.isClientSilenced }) {
                    stop(run, "系统暂停了麦克风输入，请检查麦克风开关和其他通话")
                }
            }
        }
    }

    private companion object {
        const val TAG = "PersonalMicrophone"
        const val RATE = 48000
        const val FRAME_SAMPLES = 960
    }
}
