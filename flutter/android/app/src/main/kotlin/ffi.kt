// ffi.kt

package ffi

import android.content.Context
import java.nio.ByteBuffer

import com.carriez.flutter_hbb.RdClipboardManager

object FFI {
    init {
        System.loadLibrary("rustdesk")
    }

    external fun init(ctx: Context)
    external fun onAppStart(ctx: Context)
    external fun setClipboardManager(clipboardManager: RdClipboardManager)
    external fun startServer(app_dir: String, home_dir: String, custom_client_config: String)
    external fun startService()
    external fun onVideoFrameUpdate(buf: ByteBuffer)
    external fun onAudioFrameUpdate(buf: ByteBuffer)
    external fun onPersonalMicPcm(run: Long, buffer: ByteBuffer): Boolean
    external fun translateLocale(localeName: String, input: String): String
    external fun refreshScreen()
    external fun closeAllSessions()
    external fun setFrameRawEnable(name: String, value: Boolean)
    external fun setCodecInfo(info: String)
    external fun getLocalOption(key: String): String
    external fun getBuildinOption(key: String): String
    external fun onClipboardUpdate(clips: ByteBuffer)
    external fun isServiceClipboardEnabled(): Boolean
    external fun setDocumentLogsEnabled(enabled: Boolean)
    external fun setInputServiceOpen(open: Boolean)
    external fun setPersonalVideo(renderer: Any, attached: Boolean)
    external fun onPersonalVideoSubmitted(token: Long, texture: Long, width: Int, height: Int, pts: Long, capacity: Int)
    external fun onPersonalVideoRendered(token: Long, micros: Long, decoder: String)
    external fun onPersonalVideoSurface(token: Long)
    external fun onPersonalVideoError(token: Long, message: String)
}
