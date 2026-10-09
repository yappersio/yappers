package io.yappers.app

import android.app.Activity
import android.content.Intent
import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import org.json.JSONObject

/** One scan owned by one trusted main-frame request. No payload is logged or stored. */
class AndroidQrScanScope(private val activity: ComponentActivity) {
  private data class Pending(val id: String, val reply: (JSONObject) -> Unit, val timeout: Runnable)
  private val main = Handler(Looper.getMainLooper())
  private var pending: Pending? = null
  private var inFlight = false
  private var closed = false
  private val launcher = activity.activityResultRegistry.register("hub-qr-scan", ActivityResultContracts.StartActivityForResult()) { result ->
    inFlight = false
    val operation = pending ?: return@register
    val data = result.data
    if (data != null && data.getStringExtra(QrScannerActivity.OPERATION) != operation.id) return@register
    val text = if (result.resultCode == Activity.RESULT_OK) data?.getStringExtra("text") else null
    val error = data?.getStringExtra("error")
    finish(operation, text, error)
  }
  fun handle(method: String, args: JSONObject, reply: (JSONObject) -> Unit): Boolean {
    if (method != "qr.scan" && method != "qr.cancel") return false
    if (Looper.myLooper() != Looper.getMainLooper()) { main.post { handle(method, args, reply) }; return true }
    val id = args.optString("operationId")
    if (!id.matches(Regex("[A-Za-z0-9_-]{1,96}"))) { reply(failure("qr_request_invalid")); return true }
    if (method == "qr.cancel") {
      pending?.takeIf { it.id == id }?.let { QrScannerActivity.cancel(id); finish(it, null, null) }
      reply(JSONObject().put("ok", true).put("value", JSONObject.NULL)); return true
    }
    if (closed || pending != null || inFlight) { reply(failure("qr_busy")); return true }
    try {
      val intent = Intent(activity, QrScannerActivity::class.java).putExtra(QrScannerActivity.OPERATION, id)
      for (key in listOf("title", "hint", "cancel")) {
        val value = args.getString(key)
        if (value.isBlank() || value.length > 300) { reply(failure("qr_request_invalid")); return true }
        intent.putExtra(key, value)
      }
      for (key in listOf("surface", "text")) args.optString(key).takeIf { it.matches(Regex("#[A-Fa-f0-9]{6}([A-Fa-f0-9]{2})?")) }?.let { intent.putExtra(key, it) }
      intent.putExtra("lightBars", args.optBoolean("lightBars", false))
      val deadline = Runnable { pending?.takeIf { it.id == id }?.let { QrScannerActivity.cancel(id); finish(it, null, "qr_timeout") } }
      pending = Pending(id, reply, deadline)
      QrScannerActivity.prepare(id)
      main.postDelayed(deadline, 295_000)
      inFlight = true
      launcher.launch(intent)
    } catch (_: Exception) {
      inFlight = false
      pending?.let { finish(it, null, "qr_camera_unavailable") } ?: reply(failure("qr_request_invalid"))
    }
    return true
  }
  private fun finish(operation: Pending, text: String?, error: String?) {
    if (pending !== operation) return
    pending = null; main.removeCallbacks(operation.timeout); QrScannerActivity.clear(operation.id)
    operation.reply(JSONObject().put("ok", true).put("value", JSONObject()
      .put("text", text ?: JSONObject.NULL).put("cancelled", text == null && error == null).put("error", error ?: JSONObject.NULL)))
  }
  private fun failure(code: String) = JSONObject().put("ok", false).put("error", code)
  fun close() { closed = true; pending?.let { QrScannerActivity.cancel(it.id); finish(it, null, null) }; launcher.unregister() }
}
