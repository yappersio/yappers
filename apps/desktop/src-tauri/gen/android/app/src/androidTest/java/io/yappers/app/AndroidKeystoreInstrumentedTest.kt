package io.yappers.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.security.KeyStore
import java.nio.charset.StandardCharsets
import java.util.Locale
import java.util.UUID
import javax.crypto.AEADBadTagException

@RunWith(AndroidJUnit4::class)
class AndroidKeystoreInstrumentedTest {
  private val context = InstrumentationRegistry.getInstrumentation().targetContext
  // The test APK runs against a minified target. Use the Java platform's
  // charset and formatting, rather than Kotlin helpers used only by tests
  // that R8 can correctly remove from the production target's runtime.
  private fun alias(): String {
    val first = UUID.randomUUID()
    val second = UUID.randomUUID()
    return "hub.vault.android.v1." + java.lang.String.format(Locale.ROOT, "%016x%016x%016x%016x",
      first.mostSignificantBits, first.leastSignificantBits,
      second.mostSignificantBits, second.leastSignificantBits)
  }
  private val aad = "native-provider/account/device/locator/v1".toByteArray(StandardCharsets.UTF_8)
  private val dek = ByteArray(32) { it.toByte() }

  @Test fun persistentNonExportableKeyRoundTrip() {
    val alias = alias()
    val first = AndroidKeystoreEngine(context)
    try {
      val wrapped = first.wrap(alias, aad, dek)
      val key = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.getKey(alias, null)
      assertNull(key.encoded)
      assertArrayEquals(dek, AndroidKeystoreEngine(context).unwrap(alias, aad, wrapped.nonce, wrapped.ciphertext))
      assertThrows(IllegalStateException::class.java) { first.wrap(alias, aad, dek) }
      assertArrayEquals(dek, first.unwrap(alias, aad, wrapped.nonce, wrapped.ciphertext))
    } finally { first.remove(alias) }
  }

  @Test fun missingKeyAndBadTagNeverRegenerate() {
    val alias = alias()
    val engine = AndroidKeystoreEngine(context)
    try {
      val wrapped = engine.wrap(alias, aad, dek)
      assertTrue(engine.contains(alias))
      assertThrows(AEADBadTagException::class.java) { engine.unwrap(alias, "wrong-account".toByteArray(StandardCharsets.UTF_8), wrapped.nonce, wrapped.ciphertext) }
      assertArrayEquals(dek, engine.unwrap(alias, aad, wrapped.nonce, wrapped.ciphertext))
      engine.remove(alias)
      assertFalse(engine.contains(alias))
      assertThrows(IllegalStateException::class.java) { engine.unwrap(alias, aad, wrapped.nonce, wrapped.ciphertext) }
      val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
      assertFalse(store.containsAlias(alias))
    } finally { engine.remove(alias) }
  }
}
