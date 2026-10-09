package io.yappers.app

import org.junit.Assert.*
import org.junit.Test
import javax.crypto.AEADBadTagException
import javax.crypto.KeyGenerator

class AndroidKeystoreEngineTest {
  private fun key() = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
  private fun dek() = ByteArray(32) { (it + 1).toByte() }
  private fun aad() = "hub-vault/android/v1/account/root/locator".toByteArray()

  @Test fun aes256GcmRoundTripUsesFixedEnvelopeBounds() {
    val key = key()
    val wrapped = AndroidKeystoreEngine.encrypt(key, aad(), dek())
    assertEquals(12, wrapped.nonce.size)
    assertEquals(48, wrapped.ciphertext.size)
    assertArrayEquals(dek(), AndroidKeystoreEngine.decrypt(key, aad(), wrapped.nonce, wrapped.ciphertext))
  }

  @Test fun freshProviderNonceForEveryEncryption() {
    val key = key()
    val nonces = (1..64).map { AndroidKeystoreEngine.encrypt(key, aad(), dek()).nonce.toList() }
    assertEquals(nonces.size, nonces.toSet().size)
  }

  @Test fun authenticationRejectsWrongAccountKindLocatorAndKey() {
    val key = key()
    val wrapped = AndroidKeystoreEngine.encrypt(key, aad(), dek())
    for (wrong in listOf("account/device/locator", "other/root/locator", "account/root/other")) {
      assertThrows(AEADBadTagException::class.java) {
        AndroidKeystoreEngine.decrypt(key, wrong.toByteArray(), wrapped.nonce, wrapped.ciphertext)
      }
    }
    assertThrows(AEADBadTagException::class.java) {
      AndroidKeystoreEngine.decrypt(key(), aad(), wrapped.nonce, wrapped.ciphertext)
    }
  }

  @Test fun authenticationRejectsModifiedNonceAndCiphertext() {
    val key = key()
    val wrapped = AndroidKeystoreEngine.encrypt(key, aad(), dek())
    val nonce = wrapped.nonce.copyOf().apply { this[0] = (this[0].toInt() xor 1).toByte() }
    val ciphertext = wrapped.ciphertext.copyOf().apply { this[0] = (this[0].toInt() xor 1).toByte() }
    assertThrows(AEADBadTagException::class.java) { AndroidKeystoreEngine.decrypt(key, aad(), nonce, wrapped.ciphertext) }
    assertThrows(AEADBadTagException::class.java) { AndroidKeystoreEngine.decrypt(key, aad(), wrapped.nonce, ciphertext) }
  }

  @Test fun rejectsTruncationAndInvalidInputsBeforeCipher() {
    val key = key()
    val wrapped = AndroidKeystoreEngine.encrypt(key, aad(), dek())
    assertThrows(IllegalArgumentException::class.java) { AndroidKeystoreEngine.encrypt(key, aad(), ByteArray(31)) }
    assertThrows(IllegalArgumentException::class.java) { AndroidKeystoreEngine.encrypt(key, ByteArray(257), dek()) }
    assertThrows(IllegalArgumentException::class.java) { AndroidKeystoreEngine.encrypt(key, ByteArray(0), dek()) }
    assertThrows(IllegalArgumentException::class.java) { AndroidKeystoreEngine.decrypt(key, aad(), ByteArray(11), wrapped.ciphertext) }
    assertThrows(IllegalArgumentException::class.java) { AndroidKeystoreEngine.decrypt(key, aad(), wrapped.nonce, wrapped.ciphertext.copyOf(47)) }
  }

  @Test fun onlyOwnedRandomLocatorsCanNameKeys() {
    AndroidKeystoreEngine.validateAlias("hub.vault.android.v1." + "a".repeat(64))
    for (alias in listOf("other-key", "hub.vault.android.v1." + "a".repeat(63), "hub.vault.android.v1." + "A".repeat(64))) {
      assertThrows(IllegalArgumentException::class.java) { AndroidKeystoreEngine.validateAlias(alias) }
    }
  }

  @Test fun strongBoxFallbackOnlyForExplicitUnavailable() {
    class Unavailable : Exception()
    var ordinaryCalls = 0
    val ordinary = { ordinaryCalls++; "ordinary" }
    assertEquals(Pair("strong", true), chooseProtection(true, { "strong" }, ordinary) { it is Unavailable })
    assertEquals(0, ordinaryCalls)
    assertEquals(Pair("ordinary", false), chooseProtection(false, { error("must not call") }, ordinary) { it is Unavailable })
    assertEquals(Pair("ordinary", false), chooseProtection(true, { throw Unavailable() }, ordinary) { it is Unavailable })
    assertEquals(2, ordinaryCalls)
    assertThrows(IllegalStateException::class.java) {
      chooseProtection(true, { error("provider fault") }, ordinary) { it is Unavailable }
    }
    assertEquals(2, ordinaryCalls)
  }
}
