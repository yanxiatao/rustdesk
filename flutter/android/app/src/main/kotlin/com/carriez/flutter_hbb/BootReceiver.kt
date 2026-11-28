package com.carriez.flutter_hbb

import android.Manifest.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS
import android.Manifest.permission.SYSTEM_ALERT_WINDOW
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log
import android.widget.Toast
import com.hjq.permissions.XXPermissions

const val DEBUG_BOOT_COMPLETED = "com.carriez.flutter_hbb.DEBUG_BOOT_COMPLETED"

class BootReceiver : BroadcastReceiver() {
    private val logTag = "tagBootReceiver"

    override fun onReceive(context: Context, intent: Intent) {
        val personalBuild = context.resources.getBoolean(R.bool.personal_build)
        if (intent.action != Intent.ACTION_BOOT_COMPLETED &&
            (personalBuild || intent.action != DEBUG_BOOT_COMPLETED)) {
            return
        }
        val prefs = context.getSharedPreferences(KEY_SHARED_PREFERENCES, Context.MODE_PRIVATE)
        if (!prefs.getBoolean(KEY_START_ON_BOOT_OPT, false)) {
            return
        }
        Log.d(logTag, "onReceive ${intent.action}")
        if (!personalBuild &&
            !XXPermissions.isGranted(context, REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, SYSTEM_ALERT_WINDOW)) {
            Log.d(logTag, "REQUEST_IGNORE_BATTERY_OPTIMIZATIONS or SYSTEM_ALERT_WINDOW is not granted")
            return
        }

        val service = Intent(context, MainService::class.java).apply {
            if (personalBuild) {
                action = ACT_START_HOST_AT_BOOT
            } else {
                action = ACT_INIT_MEDIA_PROJECTION_AND_SERVICE
                putExtra(EXT_INIT_FROM_BOOT, true)
            }
        }
        if (!personalBuild) {
            Toast.makeText(context, "RustDesk is Open", Toast.LENGTH_LONG).show()
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(service)
            } else {
                context.startService(service)
            }
        } catch (error: IllegalStateException) {
            Log.e(logTag, "Android blocked starting the host after boot", error)
        } catch (error: SecurityException) {
            Log.e(logTag, "Cannot start the host after boot", error)
        }
    }
}
