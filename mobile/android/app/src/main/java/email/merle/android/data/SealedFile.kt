package email.merle.android.data

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.system.Os
import android.system.OsConstants
import java.io.File
import java.io.FileOutputStream
import java.security.KeyStore
import java.security.UnrecoverableKeyException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

private const val KEYSTORE = "AndroidKeyStore"
private const val TRANSFORMATION = "AES/GCM/NoPadding"
private const val IV_BYTES = 12
private const val TAG_BITS = 128

/**
 * A secret in [file]. The Android Keystore doesn't give its keys out, so the secret is sealed under the one named
 * [alias], which never leaves the phone's secure hardware.
 */
class SealedFile(private val file: File, private val alias: String) {
    /** The secret; null when none was kept. One that can't be opened is an error, and its file stays as it is. */
    fun read(): ByteArray? {
        if (!file.exists()) return null
        val sealed = file.readBytes()
        val wrapping = wrappingKey() ?: throw UnrecoverableKeyException("The key that seals ${file.name} is gone from this phone.")
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, wrapping, GCMParameterSpec(TAG_BITS, sealed, 0, IV_BYTES))
        return cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
    }

    fun write(secret: ByteArray) {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, wrappingKey() ?: newWrappingKey())
        val unfinished = File(file.path + ".new")
        FileOutputStream(unfinished).use {
            it.write(cipher.iv + cipher.doFinal(secret))
            it.fd.sync()
        }
        check(unfinished.renameTo(file)) { "${file.name} can't be saved on this phone." }
        // The new name is only kept through a loss of power once the folder is written as well.
        val folder = Os.open(file.parent, OsConstants.O_RDONLY, 0)
        try {
            Os.fsync(folder)
        } finally {
            Os.close(folder)
        }
    }

    private fun wrappingKey(): SecretKey? =
        KeyStore.getInstance(KEYSTORE).apply { load(null) }.getKey(alias, null) as SecretKey?

    private fun newWrappingKey(): SecretKey {
        val purposes = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val spec = KeyGenParameterSpec.Builder(alias, purposes)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE).apply { init(spec) }.generateKey()
    }
}
