package io.yappers.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import org.json.JSONObject

/**
 * The microphone grant the onboarding asks for before any call (decision, 2026-10-25), and this
 * app's details page in Settings, where a grant Android no longer asks for is given; and the
 * system date and time settings the clock warning opens.
 */
class AndroidMicrophonePermission(private val activity: ComponentActivity) {
  private val main = Handler(Looper.getMainLooper())
  private val storage = activity.getSharedPreferences("hub-microphone", Context.MODE_PRIVATE)
  private var permissionReply: ((JSONObject) -> Unit)? = null
  private var closed = false
  private val permission = activity.activityResultRegistry.register("hub-microphone-permission", ActivityResultContracts.RequestPermission()) {
    val callback = permissionReply; permissionReply = null
    callback?.invoke(ok(status()))
  }

  fun handle(method: String, args: JSONObject, reply: (JSONObject) -> Unit): Boolean {
    if (method != "microphone.status" && method != "microphone.permission" && method != "app.settings" && method != "date.settings") return false
    if (Looper.myLooper() != Looper.getMainLooper()) { main.post { handle(method, args, reply) }; return true }
    if (closed) { reply(failure("android_native_unavailable")); return true }
    try {
      when (method) {
        "microphone.status" -> reply(ok(status()))
        "microphone.permission" -> requestPermission(reply)
        "app.settings" -> {
          activity.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", activity.packageName, null)))
          reply(ok(JSONObject()))
        }
        "date.settings" -> {
          activity.startActivity(Intent(Settings.ACTION_DATE_SETTINGS))
          reply(ok(JSONObject()))
        }
      }
    } catch (_: Exception) { reply(failure("microphone_native_failed")) }
    return true
  }

  private fun status(): JSONObject {
    val granted = ContextCompat.checkSelfPermission(activity, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    // Android asks again after one refusal and stops after the second; before the first ask
    // there is no rationale either, so the stored ask tells the two apart.
    val canRequest = !granted && (!storage.getBoolean("permissionAsked", false) || activity.shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO))
    return JSONObject().put("permissionGranted", granted).put("canRequest", canRequest)
  }

  private fun requestPermission(reply: (JSONObject) -> Unit) {
    if (status().optBoolean("permissionGranted")) { reply(ok(status())); return }
    if (permissionReply != null) { reply(failure("microphone_permission_busy")); return }
    permissionReply = reply
    storage.edit().putBoolean("permissionAsked", true).apply()
    try { permission.launch(Manifest.permission.RECORD_AUDIO) }
    catch (_: Exception) { permissionReply = null; reply(failure("microphone_permission_failed")) }
  }

  private fun ok(value: JSONObject) = JSONObject().put("ok", true).put("value", value)
  private fun failure(code: String) = JSONObject().put("ok", false).put("error", code)

  fun close() { closed = true; permissionReply?.invoke(failure("android_native_cancelled")); permissionReply = null; permission.unregister() }
}
