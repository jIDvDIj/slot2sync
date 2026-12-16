package com.slot2sync.app

import android.app.Activity
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.security.KeyStore
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

// Native side of `secret_cipher.rs`. Output is base64(iv || ciphertext+tag); the
// Rust side owns the version prefix.

private const val KEYSTORE = "AndroidKeyStore"
private const val KEY_ALIAS = "slot2sync-secrets"
private const val TRANSFORMATION = "AES/GCM/NoPadding"
private const val IV_BYTES = 12
private const val TAG_BITS = 128

// Mirrored by SECRET_UNREADABLE_CODE in constants.rs. The Rust side discards the
// stored secret on this code, so it is only for values that can never be opened.
private const val CODE_UNREADABLE = "unreadable"

private class UnreadableValueException(message: String) : Exception(message)

@InvokeArg
class CipherArgs {
    lateinit var value: String
}

@TauriPlugin
class SecretCipherPlugin(activity: Activity) : Plugin(activity) {
    // Commands arrive on the UI thread; its own thread keeps secrets from
    // queuing behind StoragePlugin's file transfers.
    private val worker: ExecutorService = Executors.newSingleThreadExecutor()

    private fun run(invoke: Invoke, block: (String) -> String) {
        worker.execute {
            try {
                val args = invoke.parseArgs(CipherArgs::class.java)
                invoke.resolve(JSObject().put("value", block(args.value)))
            } catch (e: Exception) {
                val unreadable = e is UnreadableValueException ||
                    e is AEADBadTagException ||
                    e is KeyPermanentlyInvalidatedException
                invoke.reject(
                    "${invoke.command} failed: ${e.javaClass.simpleName}",
                    if (unreadable) CODE_UNREADABLE else null,
                )
            }
        }
    }

    private fun keyStore(): KeyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }

    private fun existingKey(): SecretKey? = keyStore().getKey(KEY_ALIAS, null) as SecretKey?

    private fun keyForEncryption(): SecretKey = existingKey() ?: KeyGenerator
        .getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        .apply {
            init(
                KeyGenParameterSpec.Builder(
                    KEY_ALIAS,
                    KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
                )
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build()
            )
        }
        .generateKey()

    @Command
    fun encrypt(invoke: Invoke) = run(invoke) { plain ->
        // The Keystore picks a random IV per call and refuses caller-supplied ones.
        val cipher = Cipher.getInstance(TRANSFORMATION).apply {
            init(Cipher.ENCRYPT_MODE, keyForEncryption())
        }
        val sealed = cipher.iv + cipher.doFinal(plain.toByteArray(Charsets.UTF_8))
        Base64.encodeToString(sealed, Base64.NO_WRAP)
    }

    @Command
    fun decrypt(invoke: Invoke) = run(invoke) { encoded ->
        // Never generate a key here: a missing key means the value is unreadable.
        val key = existingKey() ?: throw UnreadableValueException("no key")
        val sealed = try {
            Base64.decode(encoded, Base64.NO_WRAP)
        } catch (e: IllegalArgumentException) {
            throw UnreadableValueException("not base64")
        }
        if (sealed.size <= IV_BYTES) throw UnreadableValueException("truncated value")
        val cipher = Cipher.getInstance(TRANSFORMATION).apply {
            init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, sealed, 0, IV_BYTES))
        }
        String(cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES), Charsets.UTF_8)
    }
}
