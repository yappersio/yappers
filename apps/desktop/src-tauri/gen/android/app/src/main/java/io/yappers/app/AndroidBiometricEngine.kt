package io.yappers.app

import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import org.json.JSONObject
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The biometric unlock of the app lock (`hub_app::biometric_unlock`). The app password's data key
 * is wrapped a second time by an Android Keystore key that needs a strong biometric check for
 * every use and is invalidated when a new biometric is enrolled; the only way to the key is a
 * successful BiometricPrompt with a CryptoObject on that key. Biometrics only: the prompt's other
 * button is "Use app password", never the phone's PIN (owner decision). Rust supplies the alias,
 * the additional data and (to wrap) the key; this class answers hex, and zeroes what it held.
 */
internal class AndroidBiometricEngine(private val activity: FragmentActivity) {
  companion object {
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private val ALIAS = Regex("hub\\.vault\\.biometric\\.v1\\.[0-9a-z]{1,128}")
  }

  fun available(): Boolean =
    BiometricManager.from(activity).canAuthenticate(BIOMETRIC_STRONG) == BiometricManager.BIOMETRIC_SUCCESS

  /** #173: a plain presence prompt, no key: the platform's biometric or the device credential. */
  fun presenceAvailable(): Boolean =
    BiometricManager.from(activity).canAuthenticate(BIOMETRIC_STRONG or DEVICE_CREDENTIAL) == BiometricManager.BIOMETRIC_SUCCESS

  /**
   * The chat-lock gate's fresh check: a BiometricPrompt with no CryptoObject, allowed to use the
   * phone's biometric or its PIN/pattern/password. `{verified: true}` or `{verified: false, error}`.
   */
  fun presence(args: JSONObject, done: (JSONObject) -> Unit) {
    if (!presenceAvailable()) { done(JSONObject().put("verified", false).put("error", "unavailable")); return }
    var settled = false
    val callback = object : BiometricPrompt.AuthenticationCallback() {
      override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
        if (settled) return; settled = true
        done(JSONObject().put("verified", true))
      }
      override fun onAuthenticationFailed() {}
      override fun onAuthenticationError(code: Int, message: CharSequence) {
        if (settled) return; settled = true
        val error = when (code) {
          BiometricPrompt.ERROR_NEGATIVE_BUTTON, BiometricPrompt.ERROR_USER_CANCELED, BiometricPrompt.ERROR_CANCELED -> "cancelled"
          BiometricPrompt.ERROR_LOCKOUT, BiometricPrompt.ERROR_LOCKOUT_PERMANENT -> "lockout"
          BiometricPrompt.ERROR_NO_BIOMETRICS, BiometricPrompt.ERROR_HW_NOT_PRESENT, BiometricPrompt.ERROR_HW_UNAVAILABLE -> "unavailable"
          else -> "failed"
        }
        done(JSONObject().put("verified", false).put("error", error))
      }
    }
    val info = BiometricPrompt.PromptInfo.Builder()
      .setTitle(args.optString("reason").take(80).ifBlank { activity.getString(R.string.app_name) })
      .setAllowedAuthenticators(BIOMETRIC_STRONG or DEVICE_CREDENTIAL)
      .setConfirmationRequired(false)
      .build()
    BiometricPrompt(activity, ContextCompat.getMainExecutor(activity), callback).authenticate(info)
  }

  fun delete(alias: String) {
    if (!ALIAS.matches(alias)) return
    val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    if (store.containsAlias(alias)) store.deleteEntry(alias)
  }

  /** A new key, one biometric check, the key wrapped: `{nonce, ciphertext}` or `{error}`. */
  fun wrap(args: JSONObject, done: (JSONObject) -> Unit) {
    val alias = args.optString("alias")
    val aad = hex(args.optString("aad")); val dek = hex(args.optString("dek"))
    if (!ALIAS.matches(alias) || aad == null || dek == null || dek.size != 32 || !available()) { dek?.fill(0); done(error("unavailable")); return }
    val cipher = try {
      delete(alias)
      Cipher.getInstance(TRANSFORMATION).apply { init(Cipher.ENCRYPT_MODE, generate(alias)) }
    } catch (_: Exception) { dek.fill(0); delete(alias); done(error("failed")); return }
    prompt(args, cipher, onKey = { ready ->
      try {
        ready.updateAAD(aad)
        val sealed = ready.doFinal(dek)
        done(JSONObject().put("nonce", hex(ready.iv)).put("ciphertext", hex(sealed)))
      } catch (_: Exception) { delete(alias); done(error("failed")) } finally { dek.fill(0) }
    }, onRefused = { code, _ -> dek.fill(0); delete(alias); done(error(code)) })
  }

  /** One biometric check, the key unwrapped: `{key, failures}` or `{error, failures}`. */
  fun unwrap(args: JSONObject, done: (JSONObject) -> Unit) {
    val alias = args.optString("alias")
    val aad = hex(args.optString("aad")); val nonce = hex(args.optString("nonce")); val sealed = hex(args.optString("ciphertext"))
    if (!ALIAS.matches(alias) || aad == null || nonce == null || nonce.size != 12 || sealed == null || sealed.size != 48) { done(error("failed")); return }
    val cipher = try {
      val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
      val key = store.getKey(alias, null) as? SecretKey ?: run { done(error("invalidated")); return }
      Cipher.getInstance(TRANSFORMATION).apply { init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, nonce)) }
    } catch (_: KeyPermanentlyInvalidatedException) { delete(alias); done(error("invalidated")); return }
      catch (_: Exception) { done(error("failed")); return }
    prompt(args, cipher, onKey = { ready ->
      val key = try { ready.updateAAD(aad); ready.doFinal(sealed) } catch (_: Exception) { null }
      if (key == null || key.size != 32) done(error("failed").put("failures", 0))
      else { done(JSONObject().put("key", hex(key)).put("failures", 0)); key.fill(0) }
    }, onRefused = { code, failures -> done(error(code).put("failures", failures)) })
  }

  private fun generate(alias: String): SecretKey {
    val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
      .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
      .setKeySize(256).setUserAuthenticationRequired(true).setInvalidatedByBiometricEnrollment(true)
      .apply {
        if (Build.VERSION.SDK_INT >= 30) setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
        else @Suppress("DEPRECATION") setUserAuthenticationValidityDurationSeconds(-1)
      }.build()
    return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run { init(spec); generateKey() }
  }

  private fun prompt(args: JSONObject, cipher: Cipher, onKey: (Cipher) -> Unit, onRefused: (String, Int) -> Unit) {
    val copy = args.optJSONObject("copy") ?: JSONObject()
    var failures = 0
    var settled = false
    val callback = object : BiometricPrompt.AuthenticationCallback() {
      override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
        if (settled) return; settled = true
        val ready = result.cryptoObject?.cipher ?: run { onRefused("failed", failures); return }
        onKey(ready)
      }
      override fun onAuthenticationFailed() { failures += 1 }
      override fun onAuthenticationError(code: Int, message: CharSequence) {
        if (settled) return; settled = true
        onRefused(when (code) {
          BiometricPrompt.ERROR_NEGATIVE_BUTTON, BiometricPrompt.ERROR_USER_CANCELED, BiometricPrompt.ERROR_CANCELED -> "cancelled"
          BiometricPrompt.ERROR_LOCKOUT, BiometricPrompt.ERROR_LOCKOUT_PERMANENT -> "lockout"
          BiometricPrompt.ERROR_NO_BIOMETRICS, BiometricPrompt.ERROR_HW_NOT_PRESENT, BiometricPrompt.ERROR_HW_UNAVAILABLE -> "unavailable"
          else -> "failed"
        }, if (code == BiometricPrompt.ERROR_LOCKOUT || code == BiometricPrompt.ERROR_LOCKOUT_PERMANENT) Int.MAX_VALUE else failures)
      }
    }
    val info = BiometricPrompt.PromptInfo.Builder()
      .setTitle(copy.optString("title").take(80).ifBlank { activity.getString(R.string.app_name) })
      .setNegativeButtonText(copy.optString("usePassword").take(40).ifBlank { "OK" })
      .setAllowedAuthenticators(BIOMETRIC_STRONG).setConfirmationRequired(false).build()
    BiometricPrompt(activity, ContextCompat.getMainExecutor(activity), callback).authenticate(info, BiometricPrompt.CryptoObject(cipher))
  }

  private fun error(code: String) = JSONObject().put("error", code)
  private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }
  private fun hex(text: String): ByteArray? {
    if (text.length % 2 != 0 || text.length > 256 || !text.matches(Regex("[0-9a-f]*"))) return null
    return ByteArray(text.length / 2) { text.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
  }
}
