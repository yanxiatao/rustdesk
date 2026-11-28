package com.carriez.flutter_hbb

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.io.IOException
import java.util.Locale
import kotlin.concurrent.thread

class OfficeFileProvider : FileProvider()

internal class DocumentViewer(
    private val activity: Activity,
    private val storage: DocumentStorage,
) {
    fun open(path: String, result: MethodChannel.Result) {
        thread {
            val intent = try {
                viewIntent(path)
            } catch (error: Exception) {
                activity.runOnUiThread { result.error("document_view_failed", error.message, null) }
                return@thread
            }
            activity.runOnUiThread {
                try {
                    activity.startActivity(intent)
                    result.success(true)
                } catch (error: ActivityNotFoundException) {
                    result.error("document_viewer_missing", error.message, null)
                } catch (error: SecurityException) {
                    result.error("document_view_failed", error.message, null)
                }
            }
        }
    }

    private fun viewIntent(path: String): Intent {
        val uri = if (path.startsWith("/@rustdesk/")) {
            storage.backend(path).uri(path)
        } else {
            workspaceUri(path)
        }
        val reported = activity.contentResolver.getType(uri)
        require(reported != DocumentsContract.Document.MIME_TYPE_DIR) { "Select a file, not a folder" }
        val extension = path.substringAfterLast('.', "").lowercase(Locale.ROOT)
        val type = reported?.takeUnless { it == "application/octet-stream" }
            ?: MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
        if (type == null || !canPreview(type)) {
            throw IOException("The file type is not supported for viewing")
        }
        return Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, type)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
    }

    private fun workspaceUri(path: String): Uri {
        val workspace = (activity.getExternalFilesDir(null) ?: activity.filesDir).canonicalFile
        val file = File(path).canonicalFile
        require(file.isFile && file.path.startsWith(workspace.path + File.separator)) {
            "The file is outside the Android workspace or no longer exists"
        }
        return FileProvider.getUriForFile(activity, "${activity.packageName}.officefiles", file)
    }

    private fun canPreview(type: String): Boolean =
        type.startsWith("image/") || type.startsWith("audio/") ||
            type.startsWith("video/") || type.startsWith("text/") ||
            type.startsWith("application/vnd.openxmlformats-officedocument.") ||
            type.startsWith("application/vnd.oasis.opendocument.") ||
            type in officeTypes

    private companion object {
        val officeTypes = setOf("application/pdf", "application/rtf", "application/msword",
            "application/vnd.ms-excel", "application/vnd.ms-powerpoint")
    }
}
