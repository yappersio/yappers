package io.yappers.app

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal class AndroidKeystoreEngine(context: Context) {
  private val appContext = context.applicationContext
  private val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

  fun wrap(alias: String, aad: ByteArray, dek: ByteArray): WrappedDek = synchronized(keyStoreLock) {
    validateAlias(alias)
    validateInput(aad, dek)
    check(!store.containsAlias(alias)) { "alias_conflict" }
    try {
      val preferStrongBox = Build.VERSION.SDK_INT >= 28 &&
        appContext.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
      val (key, strongBox) = chooseProtection(preferStrongBox,
        strong = { generate(alias, true) },
        ordinary = {
          // A partially created or existing key must never be replaced by fallback.
          check(!store.containsAlias(alias)) { "alias_conflict" }
          generate(alias, false)
        },
        unavailable = { it is StrongBoxUnavailableException })
      check(key.encoded == null) { "exportable_key" }
      encrypt(key, aad, dek).copy(strongBox = strongBox)
    } catch (error: Exception) {
      // Only this call's newly created key belongs to a failed prepare operation.
      if (store.containsAlias(alias)) store.deleteEntry(alias)
      throw error
    }
  }

  fun unwrap(alias: String, aad: ByteArray, nonce: ByteArray, ciphertext: ByteArray): ByteArray = synchronized(keyStoreLock) {
    validateAlias(alias)
    require(aad.isNotEmpty() && aad.size <= MAX_AAD)
    require(nonce.size == NONCE_BYTES && ciphertext.size == CIPHERTEXT_BYTES)
    val key = store.getKey(alias, null) as? SecretKey ?: error("key_missing")
    // No generation, fallback, or recovery on an absent/invalidated key or an invalid tag.
    decrypt(key, aad, nonce, ciphertext)
  }

  fun contains(alias: String): Boolean = synchronized(keyStoreLock) {
    validateAlias(alias)
    store.containsAlias(alias)
  }

  fun remove(alias: String) = synchronized(keyStoreLock) {
    validateAlias(alias)
    if (store.containsAlias(alias)) store.deleteEntry(alias)
  }

  private fun generate(alias: String, strongBox: Boolean): SecretKey {
    val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
      .setKeySize(256)
      .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
      .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
      .setRandomizedEncryptionRequired(true)
      .setUserAuthenticationRequired(false)
    if (strongBox) {
      check(Build.VERSION.SDK_INT >= 28)
      spec.setIsStrongBoxBacked(true)
    }
    return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply {
      init(spec.build())
    }.generateKey()
  }

  companion object {
    private val keyStoreLock = Any()
    const val DEK_BYTES = 32
    const val NONCE_BYTES = 12
    const val CIPHERTEXT_BYTES = DEK_BYTES + 16
    const val MAX_AAD = 256
    private val ownedAlias = Regex("^hub\\.vault\\.android\\.v1\\.[a-f0-9]{64}$")
    fun validateAlias(alias: String) { require(ownedAlias.matches(alias)) }
    private fun validateInput(aad: ByteArray, dek: ByteArray) {
      require(dek.size == DEK_BYTES && aad.isNotEmpty() && aad.size <= MAX_AAD)
    }
    fun encrypt(key: SecretKey, aad: ByteArray, dek: ByteArray): WrappedDek {
      validateInput(aad, dek)
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      // The provider generates every IV. Caller-supplied encryption IVs are forbidden.
      cipher.init(Cipher.ENCRYPT_MODE, key)
      cipher.updateAAD(aad)
      val ciphertext = cipher.doFinal(dek)
      check(cipher.iv.size == NONCE_BYTES && ciphertext.size == CIPHERTEXT_BYTES)
      return WrappedDek(cipher.iv.copyOf(), ciphertext, false)
    }
    fun decrypt(key: SecretKey, aad: ByteArray, nonce: ByteArray, ciphertext: ByteArray): ByteArray {
      require(aad.isNotEmpty() && aad.size <= MAX_AAD)
      require(nonce.size == NONCE_BYTES && ciphertext.size == CIPHERTEXT_BYTES)
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, nonce))
      cipher.updateAAD(aad)
      val dek = cipher.doFinal(ciphertext)
      check(dek.size == DEK_BYTES)
      return dek
    }
  }
}

internal data class WrappedDek(val nonce: ByteArray, val ciphertext: ByteArray, val strongBox: Boolean)

internal fun <T> chooseProtection(preferStrongBox: Boolean, strong: () -> T,
  ordinary: () -> T, unavailable: (Exception) -> Boolean): Pair<T, Boolean> {
  if (!preferStrongBox) return Pair(ordinary(), false)
  return try { Pair(strong(), true) }
  catch (error: Exception) {
    if (!unavailable(error)) throw error
    Pair(ordinary(), false)
  }
}
