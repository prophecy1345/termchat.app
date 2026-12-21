package app.termchat

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import app.termchat.engine.StateWrapper
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import java.io.File
import java.io.FileOutputStream
import java.io.IOException

/**
 * ADR-070: the one object that knows Android Keystore. It exposes only the
 * fixed byte operations Rust asks for and reports every platform failure as
 * null; neither key bytes nor provider exceptions cross the FFI boundary.
 */
class StateKeyStore(context: Context) : StateWrapper {
    companion object {
        private const val STORE = "AndroidKeyStore"
        // ADR-088: two keys; a new seal takes the free one, the old one goes.
        private val ALIASES = arrayOf("termchat.state.v1", "termchat.state.v1b")
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val IV_BYTES = 12
        private const val TAG_BITS = 128
        // The slots alone (ADR-070), or the slots and the seal (ADR-088).
        private val PLAINTEXT_BYTES = setOf(176, 192)
    }

    private val lock = Any()
    private val strongBox = context.packageManager
        .hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)

    override fun wrap(alias: UByte, aad: ByteArray, plaintext: ByteArray): ByteArray? {
        val size = plaintext.size
        return try {
            if (size !in PLAINTEXT_BYTES) return null
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, key(name(alias) ?: return null))
            cipher.updateAAD(aad)
            val body = cipher.doFinal(plaintext)
            val iv = cipher.iv
            if (iv.size != IV_BYTES || body.size != size + TAG_BITS / 8) {
                null
            } else {
                iv + body
            }
        } catch (_: Exception) {
            null
        } finally {
            plaintext.fill(0)
        }
    }

    override fun unwrap(alias: UByte, aad: ByteArray, payload: ByteArray): ByteArray? {
        if (payload.size - IV_BYTES - TAG_BITS / 8 !in PLAINTEXT_BYTES) return null
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            val iv = payload.copyOfRange(0, IV_BYTES)
            val body = payload.copyOfRange(IV_BYTES, payload.size)
            // Decryption never creates a key: a missing alias is a lost state.
            val key = existing(name(alias) ?: return null) ?: return null
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, iv))
            cipher.updateAAD(aad)
            val plain = cipher.doFinal(body)
            if (plain.size !in PLAINTEXT_BYTES) {
                plain.fill(0)
                null
            } else {
                val out = plain.copyOf()
                plain.fill(0)
                out
            }
        } catch (_: Exception) {
            null
        }
    }

    override fun fresh(alias: UByte): Boolean = try {
        val name = name(alias) ?: throw IOException("alias")
        synchronized(lock) {
            store().deleteEntry(name)
            generateKey(name, strongBox, false)
        }
        true
    } catch (_: Exception) {
        false
    }

    override fun forget(alias: UByte) {
        try {
            store().deleteEntry(name(alias) ?: return)
        } catch (_: Exception) {
            // Best effort: the next new seal replaces this key anyway.
        }
    }

    override fun delete() {
        for (name in ALIASES) {
            try {
                store().deleteEntry(name)
            } catch (_: Exception) {
                // Best effort by design: wiping the files must not depend on the provider.
            }
        }
    }

    private fun name(alias: UByte): String? = ALIASES.getOrNull(alias.toInt())

    private fun store(): KeyStore = KeyStore.getInstance(STORE).apply { load(null) }

    private fun existing(name: String): SecretKey? =
        (store().getEntry(name, null) as? KeyStore.SecretKeyEntry)?.secretKey

    private fun key(name: String): SecretKey = synchronized(lock) { existing(name) ?: generateKey(name, strongBox, false) }
}

/**
 * An AES-256-GCM Keystore key under [alias], StrongBox when the phone has
 * it. [unlockedDevice]: on API 28+ it works only while the phone is unlocked.
 */
private fun generateKey(alias: String, strongBox: Boolean, unlockedDevice: Boolean): SecretKey {
    val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
    fun spec(strongBox: Boolean): KeyGenParameterSpec {
        val builder = KeyGenParameterSpec.Builder(
            alias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(false)
            .setRandomizedEncryptionRequired(true)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            builder.setIsStrongBoxBacked(strongBox)
            builder.setUnlockedDeviceRequired(unlockedDevice)
        }
        return builder.build()
    }

    if (strongBox && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
        try {
            generator.init(spec(true))
            return generator.generateKey()
        } catch (_: StrongBoxUnavailableException) {
            // StrongBox is optional hardware; TEE/Keystore2 is the documented fallback.
        }
    }
    generator.init(spec(false))
    return generator.generateKey()
}

/**
 * ADR-083: the resume blob of an account open in "stay connected", under its
 * own Keystore key, in [file] as `iv | ciphertext | tag`. The plaintext
 * never touches the disk; every failure is null or false, never an exception.
 */
class ResumeStore(context: Context, private val file: File) {
    companion object {
        private const val ALIAS = "termchat-resume"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val IV_BYTES = 12
        private const val TAG_BITS = 128
        private const val BLOB_BYTES = 33
        private val AAD = "termchat-resume-v1".toByteArray()
    }

    private val strongBox = context.packageManager
        .hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)

    fun exists(): Boolean = file.exists()

    /** Encrypts and writes [blob], then zeroes it. False (and nothing kept) on any failure. */
    fun save(blob: ByteArray): Boolean = try {
        // ADR-088: a new key on every save, so an older resume file opens nothing.
        store().deleteEntry(ALIAS)
        val key = generateKey(ALIAS, strongBox, true)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        cipher.updateAAD(AAD)
        val out = cipher.iv + cipher.doFinal(blob)
        val tmp = File(file.path + ".tmp")
        FileOutputStream(tmp).use { it.write(out); it.fd.sync() }
        if (!tmp.renameTo(file)) throw IOException("rename")
        true
    } catch (_: Exception) {
        delete()
        false
    } finally {
        blob.fill(0)
    }

    /** The blob, or null when it is missing or does not decrypt. The caller zeroes it. */
    fun load(): ByteArray? = try {
        val bytes = file.readBytes()
        val key = existing()
        if (key == null || bytes.size != IV_BYTES + BLOB_BYTES + TAG_BITS / 8) {
            null
        } else {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, bytes.copyOfRange(0, IV_BYTES)))
            cipher.updateAAD(AAD)
            cipher.doFinal(bytes, IV_BYTES, bytes.size - IV_BYTES)
        }
    } catch (_: Exception) {
        null
    }

    /** The file and the key, so a copy of the file taken earlier opens nothing. */
    fun delete() {
        file.delete()
        File(file.path + ".tmp").delete()
        try {
            store().deleteEntry(ALIAS)
        } catch (_: Exception) {
            // Best effort: without the file the key decrypts nothing.
        }
    }

    private fun store(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun existing(): SecretKey? =
        (store().getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.secretKey
}
