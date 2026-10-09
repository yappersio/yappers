package io.yappers.app

import android.app.Activity
import android.util.Base64
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.concurrent.Executors
import javax.crypto.AEADBadTagException

@InvokeArg internal class VaultAliasArgs { lateinit var alias: String }
@InvokeArg internal class VaultWrapArgs {
  lateinit var alias: String
  lateinit var aad: String
  lateinit var dek: String
}
@InvokeArg internal class VaultUnwrapArgs {
  lateinit var alias: String
  lateinit var aad: String
  lateinit var nonce: String
  lateinit var ciphertext: String
}

/** Private Rust-to-JNI channel. No JS command handler or capability is registered. */
@TauriPlugin
class AndroidVaultPlugin(activity: Activity) : Plugin(activity) {
  private val appContext = activity.applicationContext
  private val engine by lazy { AndroidKeystoreEngine(appContext) }

  @Command fun wrap(invoke: Invoke) = submit(invoke) {
    val args = invoke.parseArgs(VaultWrapArgs::class.java)
    val aad = decode(args.aad, AndroidKeystoreEngine.MAX_AAD)
    val dek = decode(args.dek, AndroidKeystoreEngine.DEK_BYTES)
    try {
      val wrapped = engine.wrap(args.alias, aad, dek)
      invoke.resolve(JSObject().apply {
        put("nonce", encode(wrapped.nonce))
        put("ciphertext", encode(wrapped.ciphertext))
        put("strongBox", wrapped.strongBox)
      })
    } finally { dek.fill(0); aad.fill(0); args.dek = "" }
  }

  @Command fun unwrap(invoke: Invoke) = submit(invoke) {
    val args = invoke.parseArgs(VaultUnwrapArgs::class.java)
    val aad = decode(args.aad, AndroidKeystoreEngine.MAX_AAD)
    val nonce = decode(args.nonce, AndroidKeystoreEngine.NONCE_BYTES)
    val ciphertext = decode(args.ciphertext, AndroidKeystoreEngine.CIPHERTEXT_BYTES)
    val dek = engine.unwrap(args.alias, aad, nonce, ciphertext)
    try { invoke.resolve(JSObject().apply { put("dek", encode(dek)) }) }
    finally { dek.fill(0); aad.fill(0) }
  }

  @Command fun contains(invoke: Invoke) = submit(invoke) {
    val present = engine.contains(invoke.parseArgs(VaultAliasArgs::class.java).alias)
    invoke.resolve(JSObject().apply { put("present", present) })
  }

  @Command fun remove(invoke: Invoke) = submit(invoke) {
    engine.remove(invoke.parseArgs(VaultAliasArgs::class.java).alias)
    invoke.resolve(JSObject())
  }

  private fun submit(invoke: Invoke, operation: () -> Unit) {
    worker.execute {
      try { operation() }
      catch (_: AEADBadTagException) { invoke.reject("Protected key authentication failed", "authentication_failed") }
      catch (_: IllegalArgumentException) { invoke.reject("Invalid protected key request", "invalid_request") }
      catch (_: Exception) { invoke.reject("Android Keystore unavailable", "protector_unavailable") }
      // Never pass exception text/arguments to Tauri's logging reject overload.
    }
  }

  companion object {
    // Process-owned, independent of activity recreation (font size, rotation).
    private val worker = Executors.newSingleThreadExecutor()
  }

  private fun decode(value: String, maximum: Int): ByteArray {
    require(value.length <= ((maximum + 2) / 3) * 4)
    val bytes = Base64.decode(value, Base64.NO_WRAP)
    require(bytes.size <= maximum && encode(bytes) == value)
    return bytes
  }
  private fun encode(value: ByteArray): String = Base64.encodeToString(value, Base64.NO_WRAP)
}
