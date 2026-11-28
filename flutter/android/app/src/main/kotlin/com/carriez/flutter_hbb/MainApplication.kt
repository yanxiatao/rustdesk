package com.carriez.flutter_hbb

import android.app.Application
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import ffi.FFI
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

class MainApplication : Application() {
    internal val documentStorage by lazy { DocumentStorage(this) }

    @androidx.annotation.Keep
    fun rustDocumentStorage(request: String): String = documentStorage.request(request)

    @androidx.annotation.Keep
    fun rustPersonalStreamRoute(local: ByteArray, remote: ByteArray): Int =
        PersonalStreamRoute.classify(this, local, remote)

    @androidx.annotation.Keep
    @Synchronized
    fun rustPersonalCredential(value: String, seal: Boolean): String {
        check(Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            "Personal credentials require Android 6 or greater"
        }
        val alias = "rustdesk.personal.credentials.v1"
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val key = if (seal && !store.containsAlias(alias)) {
            val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
            generator.init(
                KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build()
            )
            generator.generateKey()
        } else {
            store.getKey(alias, null) as? SecretKey ?: error("The personal credential key is unavailable")
        }
        val bytes = Base64.decode(value, Base64.DEFAULT)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        val result = if (seal) {
            cipher.init(Cipher.ENCRYPT_MODE, key)
            check(cipher.iv.size == 12)
            cipher.iv + cipher.doFinal(bytes)
        } else {
            require(bytes.size >= 28)
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, bytes, 0, 12))
            cipher.doFinal(bytes, 12, bytes.size - 12)
        }
        return Base64.encodeToString(result, Base64.NO_WRAP)
    }

    companion object {
        private const val TAG = "MainApplication"
    }

    override fun onCreate() {
        super.onCreate()
        Log.d(TAG, "App start")
        FFI.onAppStart(applicationContext)
    }
}
