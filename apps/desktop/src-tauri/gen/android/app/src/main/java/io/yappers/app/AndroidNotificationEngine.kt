package io.yappers.app

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

/** Local OS delivery from the running Hub process. This is not a push/foreground service. */
class AndroidNotificationEngine(private val activity: ComponentActivity) {
  companion object {
    const val TAP_ACTION = "io.yappers.app.NOTIFICATION_TAP"
    private const val TOKEN_EXTRA = "hubNotificationReceipt"
    private const val AUDIBLE = "hub_messages_audible_v1"
    private const val SILENT = "hub_messages_silent_v1"
  }
  private val main = Handler(Looper.getMainLooper())
  private val manager = NotificationManagerCompat.from(activity)
  private val storage = activity.getSharedPreferences("hub-native-notifications", 0)
  private var context = JSONObject()
  private var queued: JSONObject? = null
  private var permissionReply: ((JSONObject) -> Unit)? = null
  private var closed = false
  init {
    queued = try { JSONObject(storage.getString("queuedClick", "{}") ?: "{}").takeIf { it.optLong("expires") > System.currentTimeMillis() } } catch (_: Exception) { null }
  }
  private val permission = activity.activityResultRegistry.register("hub-notification-permission", ActivityResultContracts.RequestPermission()) {
    val callback = permissionReply; permissionReply = null
    callback?.invoke(ok(status()))
  }

  fun handle(method: String, args: JSONObject, reply: (JSONObject) -> Unit): Boolean {
    if (!method.startsWith("notifications.")) return false
    if (Looper.myLooper() != Looper.getMainLooper()) { main.post { handle(method, args, reply) }; return true }
    if (closed) { reply(failure("android_native_unavailable")); return true }
    try {
      when (method) {
        "notifications.context" -> { updateContext(args); reply(ok(status())) }
        "notifications.status" -> reply(ok(status()))
        "notifications.permission" -> requestPermission(reply)
        "notifications.show" -> reply(ok(show(args)))
        "notifications.takeClicks" -> {
          val clicks = JSONArray()
          val held = queued
          if (held != null && !context.optBoolean("locked", true) && !context.isNull("accountId")) {
            queued = null
            storage.edit().remove("queuedClick").apply()
            if (held.optLong("expires") > System.currentTimeMillis() && held.optString("accountId") == context.optString("accountId")) clicks.put(held)
          }
          reply(ok(clicks))
        }
        "notifications.settings" -> {
          activity.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName))
          reply(ok(JSONObject()))
        }
        "notifications.clear" -> { clear(); reply(ok(JSONObject())) }
        else -> reply(failure("android_native_unavailable"))
      }
    } catch (_: Exception) { reply(failure("notification_native_failed")) }
    return true
  }

  private fun updateContext(args: JSONObject) {
    val account = if (args.isNull("accountId")) "" else args.optString("accountId", "")
    val previous = context.optString("accountId", "")
    if (account.isNotEmpty() && !account.matches(Regex("[0-9A-Za-z_.:-]{1,128}"))) error("account")
    if (account != previous || !args.optBoolean("enabled", false) || args.optBoolean("doNotDisturb", false) ||
      (args.optBoolean("locked", true) && !context.optBoolean("locked", true)) ||
      (!args.optBoolean("showContent", false) && context.optBoolean("showContent", false))) clear()
    context = JSONObject(args.toString())
    context.put("accountId", if (account.isEmpty()) JSONObject.NULL else account)
    if (args.optBoolean("resetQueued", false) || (account.isNotEmpty() && queued?.optString("accountId") != account) ||
      (queued != null && queued!!.optLong("expires") <= System.currentTimeMillis())) {
      queued = null; storage.edit().remove("queuedClick").apply()
    }
    channels(args)
  }

  private fun channels(args: JSONObject) {
    if (Build.VERSION.SDK_INT < 26) return
    val native = activity.getSystemService(NotificationManager::class.java)
    val fallback = activity.getString(R.string.app_name)
    native.createNotificationChannel(NotificationChannel(AUDIBLE, bounded(args.optString("channelName", fallback), 100), NotificationManager.IMPORTANCE_DEFAULT).apply {
      lockscreenVisibility = NotificationCompat.VISIBILITY_PRIVATE
    })
    native.createNotificationChannel(NotificationChannel(SILENT, bounded(args.optString("silentChannelName", fallback), 100), NotificationManager.IMPORTANCE_LOW).apply {
      setSound(null, null); enableVibration(false); lockscreenVisibility = NotificationCompat.VISIBILITY_PRIVATE
    })
  }

  private fun status(): JSONObject {
    val granted = Build.VERSION.SDK_INT < 33 || ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
    val native = activity.getSystemService(NotificationManager::class.java)
    val audible = Build.VERSION.SDK_INT < 26 || native.getNotificationChannel(AUDIBLE)?.importance != NotificationManager.IMPORTANCE_NONE
    val silent = Build.VERSION.SDK_INT < 26 || native.getNotificationChannel(SILENT)?.importance != NotificationManager.IMPORTANCE_NONE
    val canRequest = Build.VERSION.SDK_INT >= 33 && !granted && (!storage.getBoolean("permissionAsked", false) || activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))
    return JSONObject().put("permissionGranted", granted).put("enabled", granted && manager.areNotificationsEnabled())
      .put("audibleChannelEnabled", audible).put("silentChannelEnabled", silent).put("canRequest", canRequest)
  }

  private fun requestPermission(reply: (JSONObject) -> Unit) {
    if (Build.VERSION.SDK_INT < 33 || status().optBoolean("permissionGranted")) { reply(ok(status())); return }
    if (permissionReply != null) { reply(failure("notification_permission_busy")); return }
    permissionReply = reply
    storage.edit().putBoolean("permissionAsked", true).apply()
    try { permission.launch(Manifest.permission.POST_NOTIFICATIONS) }
    catch (_: Exception) { permissionReply = null; reply(failure("notification_permission_failed")) }
  }

  private fun show(args: JSONObject): JSONObject {
    if (args.optString("accountId") != context.optString("accountId") || args.optString("sessionId") != context.optString("sessionId") ||
      context.optString("accountId").isEmpty() || !context.optBoolean("enabled", false) || context.optBoolean("doNotDisturb", false) || !status().optBoolean("enabled")) return JSONObject().put("shown", false)
    val locked = context.optBoolean("locked", true)
    val silent = !context.optBoolean("sounds", false)
    if (!status().optBoolean(if (silent) "silentChannelEnabled" else "audibleChannelEnabled")) return JSONObject().put("shown", false)
    val genericTitle = bounded(context.optString("genericTitle", activity.getString(R.string.app_name)), 120)
    val genericBody = bounded(context.optString("genericBody", ""), 240)
    val title = if (locked) genericTitle else bounded(args.optString("title", genericTitle), 120)
    val body = if (locked) genericBody else if (!context.optBoolean("showContent", false)) bounded(context.optString("hiddenBody", genericBody), 240) else bounded(args.optString("body", ""), 240)
    val token = UUID.randomUUID().toString()
    // IDs remain in the private owned receipt while visible title/body are masked.
    val rawTarget = args.optString("target", "").takeIf { validTarget(it) }
    val receipt = JSONObject().put("token", token).put("accountId", context.getString("accountId"))
      .put("target", rawTarget ?: JSONObject.NULL).put("expires", System.currentTimeMillis() + 24 * 60 * 60 * 1000L)
    val receipts = readReceipts()
    receipts.add(receipt)
    while (receipts.size > 128) { val old = receipts.removeAt(0); manager.cancel(old.getString("token"), 1) }
    saveReceipts(receipts)
    val tap = Intent(activity, activity.javaClass).apply {
      action = TAP_ACTION; data = Uri.parse("hub-notification://tap/$token")
      putExtra(TOKEN_EXTRA, token); addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
    }
    val pending = PendingIntent.getActivity(activity, token.hashCode(), tap, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    val channel = if (silent) SILENT else AUDIBLE
    val public = NotificationCompat.Builder(activity, channel).setSmallIcon(R.drawable.ic_notification).setContentTitle(genericTitle).setContentText(genericBody).build()
    val builder = NotificationCompat.Builder(activity, channel).setSmallIcon(R.drawable.ic_notification)
      .setContentTitle(title).setContentText(body).setContentIntent(pending).setAutoCancel(true)
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setPublicVersion(public).setCategory(NotificationCompat.CATEGORY_MESSAGE)
      .setOnlyAlertOnce(true)
    if (silent) builder.setSilent(true) else if (Build.VERSION.SDK_INT < 26) builder.setDefaults(android.app.Notification.DEFAULT_SOUND)
    manager.notify(token, 1, builder.build())
    return JSONObject().put("shown", true)
  }

  /** Explicit activity intent carries only an unguessable owned receipt token. */
  fun acceptIntent(intent: Intent): Boolean {
    if (intent.action != TAP_ACTION) return false
    val token = intent.getStringExtra(TOKEN_EXTRA) ?: return true
    val receipts = readReceipts()
    val receipt = receipts.firstOrNull { it.optString("token") == token } ?: return true
    receipts.remove(receipt); saveReceipts(receipts)
    queued = JSONObject().put("accountId", receipt.getString("accountId")).put("target", receipt.opt("target") ?: JSONObject.NULL).put("expires", receipt.getLong("expires"))
    storage.edit().putString("queuedClick", queued.toString()).apply()
    manager.cancel(token, 1)
    return true
  }

  private fun validTarget(text: String): Boolean {
    if (text.isEmpty() || text.length > 1024) return false
    return try {
      val target = JSONObject(text)
      val keys = when (target.optString("kind")) { "direct" -> listOf("peerAccountId"); "channel" -> listOf("spaceId", "channelId"); "person" -> listOf("accountId"); else -> return false }
      keys.all { target.optString(it).matches(Regex("[0-9A-Za-z_.:-]{1,128}")) }
    } catch (_: Exception) { false }
  }
  private fun readReceipts(): MutableList<JSONObject> = try {
    val array = JSONArray(storage.getString("receipts", "[]"))
    (0 until minOf(array.length(), 128)).map { array.getJSONObject(it) }.filter { it.optLong("expires") > System.currentTimeMillis() }.toMutableList()
  } catch (_: Exception) { mutableListOf() }
  private fun saveReceipts(rows: List<JSONObject>) { storage.edit().putString("receipts", JSONArray(rows).toString()).apply() }
  private fun clear() { readReceipts().forEach { manager.cancel(it.optString("token"), 1) }; saveReceipts(emptyList()) }
  private fun bounded(text: String, max: Int) = text.replace(Regex("[\\p{Cntrl}]"), " ").take(max)
  private fun ok(value: Any) = JSONObject().put("ok", true).put("value", value)
  private fun failure(code: String) = JSONObject().put("ok", false).put("error", code)
  fun close() { closed = true; permissionReply?.invoke(failure("android_native_cancelled")); permissionReply = null; permission.unregister() }
}
