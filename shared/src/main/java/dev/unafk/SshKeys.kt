package dev.unafk

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Log
import tsbridge.Tsbridge
import java.io.File
import java.security.KeyStore
import java.util.Arrays
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * This device's SSH key (ed25519), made on first use. The private key is kept
 * in the app's private files, encrypted with an AES-GCM key that lives in the
 * Android Keystore and cannot be copied out. It is decrypted only to hand it to
 * the bridge for one connection; Go never writes it anywhere.
 *
 * Files under filesDir/ssh: `id_ed25519.enc` (12-byte IV, then ciphertext) and
 * `id_ed25519.pub` (the authorized_keys line, not secret).
 */
object SshKeys {
    private const val TAG = "unafk"
    private const val ALIAS = "unafk-ssh-wrap"
    private const val IV_BYTES = 12
    private const val TAG_BITS = 128

    private fun dir(c: Context) = File(c.filesDir, "ssh").apply { mkdirs() }
    private fun sealed(c: Context) = File(dir(c), "id_ed25519.enc")
    private fun pub(c: Context) = File(dir(c), "id_ed25519.pub")

    /**
     * The private key in OpenSSH PEM form. Makes and stores one the first time.
     * The caller owns the returned bytes and should zero them once used.
     */
    @Synchronized
    fun privateKey(c: Context): ByteArray {
        val file = sealed(c)
        if (file.exists()) {
            try {
                return open(file.readBytes())
            } catch (e: Exception) {
                // The Keystore key is gone (app data restored elsewhere, or the
                // Keystore was reset): the stored key cannot be read any more.
                Log.w(TAG, "ssh key unreadable, making a new one", e)
            }
        }
        val key = Tsbridge.newSSHKey()
        file.writeBytes(seal(key))
        pub(c).writeText(Tsbridge.sshPublicKey(key, comment()))
        return key
    }

    /** The line to add to `~/.ssh/authorized_keys` on a computer. */
    @Synchronized
    fun publicKeyLine(c: Context): String {
        val p = pub(c)
        if (p.exists() && sealed(c).exists()) return p.readText().trim()
        val key = privateKey(c)
        try {
            return Tsbridge.sshPublicKey(key, comment()).trim().also { p.writeText(it) }
        } finally {
            Arrays.fill(key, 0)
        }
    }

    private fun comment() = "unafk@" + (Build.MODEL ?: "android").lowercase().replace(Regex("[^a-z0-9]+"), "-").trim('-')

    private fun wrapKey(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
        )
        return gen.generateKey()
    }

    private fun seal(plain: ByteArray): ByteArray {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, wrapKey())
        val iv = cipher.iv
        check(iv.size == IV_BYTES) { "unexpected IV size ${iv.size}" }
        return iv + cipher.doFinal(plain)
    }

    private fun open(blob: ByteArray): ByteArray {
        require(blob.size > IV_BYTES) { "stored key too short" }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, wrapKey(), GCMParameterSpec(TAG_BITS, blob, 0, IV_BYTES))
        return cipher.doFinal(blob, IV_BYTES, blob.size - IV_BYTES)
    }
}
