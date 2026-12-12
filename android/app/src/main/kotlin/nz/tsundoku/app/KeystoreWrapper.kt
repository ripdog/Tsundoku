package nz.tsundoku.app

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import uniffi.tsundoku_ffi.KeyWrapper
import uniffi.tsundoku_ffi.TsundokuException

/**
 * Seals the sync secrets with an AES-256-GCM key that never leaves the Android
 * Keystore (hardware-backed where the device has it). The sealed form is
 * `version (1) ‖ IV (12) ‖ ciphertext and tag`.
 */
class KeystoreWrapper : KeyWrapper {
    private val keyStore = KeyStore.getInstance(PROVIDER).apply { load(null) }

    private fun key(): SecretKey {
        (keyStore.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
        generator.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return generator.generateKey()
    }

    override fun wrap(secret: ByteArray): ByteArray = guarded {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        cipher.updateAAD(AAD)
        byteArrayOf(VERSION) + cipher.iv + cipher.doFinal(secret)
    }

    override fun unwrap(wrapped: ByteArray): ByteArray = guarded {
        require(wrapped.size > 1 + IV_BYTES && wrapped[0] == VERSION) { "Unknown sealed format" }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, wrapped, 1, IV_BYTES))
        cipher.updateAAD(AAD)
        cipher.doFinal(wrapped, 1 + IV_BYTES, wrapped.size - 1 - IV_BYTES)
    }

    private inline fun guarded(work: () -> ByteArray): ByteArray =
        try {
            work()
        } catch (error: Exception) {
            throw TsundokuException.Failed(error.message ?: error.javaClass.simpleName)
        }

    private companion object {
        const val PROVIDER = "AndroidKeyStore"
        const val ALIAS = "tsundoku-sync-secrets"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val VERSION: Byte = 1
        const val IV_BYTES = 12
        val AAD = "tsundoku sync secrets v1".toByteArray()
    }
}
