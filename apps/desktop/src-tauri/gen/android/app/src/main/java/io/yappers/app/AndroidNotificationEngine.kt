package io.yappers.app

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.RingtoneManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import androidx.lifecycle.Lifecycle
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

/**
 * Local OS delivery from the running Hub process. The webview asks for notifications while it
 * runs; while it is paused Rust asks through `AndroidBackgroundPlugin` (#3) for as long as Android
 * keeps the process; FCM push wakes it after that, and the opt-in background connection service
 * keeps it running. One notification per conversation, so
 * a later one (the webview's after a resume) replaces it.
 */
class AndroidNotificationEngine(private val activity: ComponentActivity) {
  companion object {
    const val TAP_ACTION = "io.yappers.app.NOTIFICATION_TAP"
    const val TOKEN_EXTRA = "hubNotificationReceipt"
    internal const val AUDIBLE = "hub_messages_audible_v1"
    internal const val SILENT = "hub_messages_silent_v1"
    internal const val CALLS = "hub_calls_v1"
    private const val MESSAGE_ID = 1
    private const val RING_ID = 2
    private const val RING_TIMEOUT_MS = 60_000L

    /**
     * Whether `token` is this app's own, unexpired receipt for the ring of `callId`, and that
     * ring still shows (Rust cancels it when the call stops ringing). The lock-screen call screen
     * checks this before it touches any window flag (security review F1).
     */
    fun ringStillValid(context: android.content.Context, token: String, callId: String): Boolean {
      if (token.isEmpty() || !callId.matches(Regex("[0-9A-Za-z_.:-]{1,128}"))) return false
      val stored = context.getSharedPreferences("hub-native-notifications", 0).getString("receipts", "[]") ?: "[]"
      val owned = try {
        val rows = JSONArray(stored)
        (0 until minOf(rows.length(), 128)).map { rows.getJSONObject(it) }.any {
          it.optString("token") == token && it.optString("tag") == "ring:$callId" && it.optLong("expires") > System.currentTimeMillis()
        }
      } catch (_: Exception) { false }
      if (!owned) return false
      val native = context.getSystemService(NotificationManager::class.java) ?: return false
      return native.activeNotifications.any { it.tag == "ring:$callId" && it.id == RING_ID }
    }
  }
  private val main = Handler(Looper.getMainLooper())
  private val manager = NotificationManagerCompat.from(activity)
  private val storage = activity.getSharedPreferences("hub-native-notifications", 0)
  private var context = JSONObject()
  private var queued: JSONObject? = null
  private var permissionReply: ((JSONObject) -> Unit)? = null
  private var closed = false
  /** Whether an account's session runs in the webview: the background connection follows it. */
  private var sessionActive = false
  init {
    queued = try { JSONObject(storage.getString("queuedClick", "{}") ?: "{}").takeIf { it.optLong("expires") > System.currentTimeMillis() } } catch (_: Exception) { null }
  }
  private val permission = activity.activityResultRegistry.register("hub-notification-permission", ActivityResultContracts.RequestPermission()) {
    val callback = permissionReply; permissionReply = null
    callback?.invoke(ok(status()))
  }

  fun handle(method: String, args: JSONObject, reply: (JSONObject) -> Unit): Boolean {
    if (!method.startsWith("notifications.") && !method.startsWith("background.")) return false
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
          // The ready, unlocked WebView drains clicks after catch-up and on resume.
          if (!context.optBoolean("locked", true) && !context.isNull("accountId") &&
            activity.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) ColdPushNotifications.clearMessage(activity)
          // A tap on the content-free cold hint names no conversation: the webview opens the
          // newest one its mailbox fetch brings (m12), for whichever account is unlocked.
          val newestUntil = storage.getLong("queuedNewest", 0)
          if (newestUntil > 0 && !context.optBoolean("locked", true) && !context.isNull("accountId")) {
            storage.edit().remove("queuedNewest").apply()
            if (newestUntil > System.currentTimeMillis()) clicks.put(JSONObject().put("accountId", context.getString("accountId")).put("newest", true))
          }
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
        "notifications.fullScreenSettings" -> {
          if (Build.VERSION.SDK_INT >= 34) {
            activity.startActivity(Intent(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT)
              .setData(Uri.parse("package:${activity.packageName}")))
          }
          reply(ok(JSONObject()))
        }
        "notifications.clear" -> { clear(); reply(ok(JSONObject())) }
        // The opt-in background connection (#3, m13): off by default, since FCM push wakes the app
        // like other messengers do. Only the Settings switch turns it on; the webview then starts it
        // for a running session. It starts only from here, in the foreground.
        "background.status" -> reply(ok(backgroundStatus()))
        "background.set" -> {
          storage.edit().putBoolean("backgroundEnabled", args.optBoolean("enabled", false)).apply()
          applyBackground(); reply(ok(backgroundStatus()))
        }
        "background.session" -> { sessionActive = args.optBoolean("active", false); applyBackground(); reply(ok(backgroundStatus())) }
        "background.batterySettings" -> {
          activity.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
          reply(ok(JSONObject()))
        }
        else -> reply(failure("android_native_unavailable"))
      }
    } catch (_: Exception) { reply(failure("notification_native_failed")) }
    return true
  }

  private fun backgroundEnabled() = storage.getBoolean("backgroundEnabled", false)
  private fun applyBackground() {
    if (backgroundEnabled() && sessionActive) AndroidConnectionService.start(activity) else AndroidConnectionService.stop(activity)
  }
  private fun backgroundStatus(): JSONObject {
    val power = activity.getSystemService(PowerManager::class.java)
    return JSONObject().put("enabled", backgroundEnabled()).put("running", AndroidConnectionService.running)
      .put("batteryOptimized", power?.isIgnoringBatteryOptimizations(activity.packageName) == false)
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
    storage.edit().putBoolean("pushNotifyEnabled", args.optBoolean("enabled", false))
      .putBoolean("pushDoNotDisturb", args.optBoolean("doNotDisturb", false))
      .putBoolean("pushSounds", args.optBoolean("sounds", true)).apply()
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
    native.createNotificationChannel(NotificationChannel(CALLS, bounded(args.optString("callChannelName", fallback), 100), NotificationManager.IMPORTANCE_HIGH).apply {
      setSound(RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE), AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build())
      enableVibration(true); lockscreenVisibility = NotificationCompat.VISIBILITY_PRIVATE
    })
  }

  private fun status(): JSONObject {
    val granted = Build.VERSION.SDK_INT < 33 || ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
    val native = activity.getSystemService(NotificationManager::class.java)
    val audible = Build.VERSION.SDK_INT < 26 || native.getNotificationChannel(AUDIBLE)?.importance != NotificationManager.IMPORTANCE_NONE
    val silent = Build.VERSION.SDK_INT < 26 || native.getNotificationChannel(SILENT)?.importance != NotificationManager.IMPORTANCE_NONE
    val canRequest = Build.VERSION.SDK_INT >= 33 && !granted && (!storage.getBoolean("permissionAsked", false) || activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))
    val fullScreenIntentAllowed = if (Build.VERSION.SDK_INT >= 34) {
      activity.getSystemService(NotificationManager::class.java)?.canUseFullScreenIntent() ?: false
    } else true
    return JSONObject().put("permissionGranted", granted).put("enabled", granted && manager.areNotificationsEnabled())
      .put("audibleChannelEnabled", audible).put("silentChannelEnabled", silent).put("canRequest", canRequest)
      .put("fullScreenIntentAllowed", fullScreenIntentAllowed)
  }

  private fun requestPermission(reply: (JSONObject) -> Unit) {
    if (Build.VERSION.SDK_INT < 33 || status().optBoolean("permissionGranted")) { reply(ok(status())); return }
    if (permissionReply != null) { reply(failure("notification_permission_busy")); return }
    permissionReply = reply
    storage.edit().putBoolean("permissionAsked", true).apply()
    try { permission.launch(Manifest.permission.POST_NOTIFICATIONS) }
    catch (_: Exception) { permissionReply = null; reply(failure("notification_permission_failed")) }
  }

  /** The webview's own notification; `quiet` while it is on screen, where the app plays its own sound (#10). */
  private fun show(args: JSONObject): JSONObject {
    if (args.optString("sessionId") != context.optString("sessionId")) return JSONObject().put("shown", false)
    return JSONObject().put("shown", post(args.optString("accountId"), args.optString("title"), args.optString("body"),
      args.optString("target", ""), args.optBoolean("quiet", false), null, false, ""))
  }

  /** Rust holds the pending batch. Only this activity's synchronous callback
   * can obtain the current display text and commit its private tap receipt. */
  fun showBackground(accountId: String, ticket: String?): Boolean {
    if (closed || activity.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) || ticket.isNullOrEmpty()) return false
    return nativeDisplayWarmNotice(accountId, ticket) { payload ->
      val notice = JSONObject(payload)
      val tag = if (notice.isNull("tag")) null else notice.getString("tag")
      val navigation = if (notice.isNull("navigation")) "" else notice.getString("navigation")
      if (tag != null && navigation.isNotEmpty() && conversationTag(navigation) != tag) false
      else post(accountId, notice.getString("title"), notice.getString("body"), navigation,
        false, null, false, "", warmTag = tag, chatLocked = notice.optBoolean("chatLocked"),
        replacement = notice.optBoolean("replacement", false))
    }
  }

  private external fun nativeDisplayWarmNotice(accountId: String, ticket: String,
    display: java.util.function.Predicate<String>): Boolean

  /** An incoming call while the webview is paused: full screen where allowed, else heads-up. */
  fun ring(accountId: String, callId: String, title: String, body: String, target: String?,
    video: Boolean, videoTitleHidden: String, caller: String? = null): Boolean =
    !closed && callId.matches(Regex("[0-9A-Za-z_.:-]{1,128}")) && post(accountId, title, body,
      target ?: "", false, callId, video, videoTitleHidden, caller)

  fun forgetWarmReceipts() {
    queued = null
    storage.edit().remove("queuedClick").remove("receipts").apply()
  }

  /** Removes `accountId`'s notices of the conversation `tag` names, as `conversationTag` posts them. */
  fun dismissConversation(accountId: String, tag: String) {
    if (accountId.isEmpty() || tag.isEmpty() || tag.startsWith("ring:")) return
    val receipts = readReceipts()
    val read = receipts.filter {
      it.optString("accountId") == accountId && it.optString("tag") == tag
    }
    if (read.isEmpty()) return
    read.forEach { cancel(it) }
    receipts.removeAll {
      it.optString("accountId") == accountId && it.optString("tag") == tag
    }
    saveReceipts(receipts)
  }
  fun cancelRing(callId: String) { manager.cancel("ring:$callId", RING_ID); LockedCallActivity.endFor(callId) }

  private fun post(accountId: String, rawTitle: String, rawBody: String, targetText: String,
    quiet: Boolean, call: String?, video: Boolean, videoTitleHidden: String,
    caller: String? = null,
    forceGeneric: Boolean = false,
    warmTag: String? = null, chatLocked: Boolean = false, replacement: Boolean = false): Boolean {
    if (accountId != context.optString("accountId") || context.optString("accountId").isEmpty() || !context.optBoolean("enabled", false) ||
      context.optBoolean("doNotDisturb", false) || !status().optBoolean("enabled")) return false
    val locked = context.optBoolean("locked", true)
    val silent = call == null && (quiet || !context.optBoolean("sounds", false))
    if (call == null && !status().optBoolean(if (silent) "silentChannelEnabled" else "audibleChannelEnabled")) return false
    val genericTitle = bounded(context.optString("genericTitle", activity.getString(R.string.app_name)), 120)
    val genericBody = if (forceGeneric) rawBody else bounded(context.optString("genericBody", ""), 240)
    // Preserve the kind, while redacting again if the app locked after Rust made the notice.
    val displayedVideo = video && !forceGeneric &&
      (if (locked) videoTitleHidden.isNotBlank() else rawTitle.isNotBlank())
    val title = when {
      forceGeneric -> activity.getString(R.string.app_name)
      locked && call != null && displayedVideo -> bounded(videoTitleHidden, 120)
      locked -> genericTitle
      else -> bounded(rawTitle.ifEmpty { genericTitle }, 120)
    }
    val body = if (forceGeneric) genericBody else if (locked && call == null) genericBody else if (!context.optBoolean("showContent", false) && call == null) bounded(context.optString("hiddenBody", genericBody), 240) else bounded(rawBody, 240)
    val token = UUID.randomUUID().toString()
    // IDs remain in the private owned receipt while visible title/body are masked.
    val rawTarget = targetText.takeIf { !locked && validTarget(it) }
    val receipts = readReceipts()
    val privacy = when {
      locked -> "locked"
      rawTarget == null -> "hidden"
      chatLocked -> "chat-locked"
      !context.optBoolean("showContent", false) -> "masked"
      else -> "visible"
    }
    val tags = if (call != null) PushNoticePolicy.WarmTag(accountId, "ring:$call", privacy, "ring:$call")
      else PushNoticePolicy.warmTag(accountId, warmTag, rawTarget?.let { conversationTag(it) }, token,
        privacy, receipts.asSequence().mapNotNull { row ->
          val systemTag = row.optString("systemTag").takeIf { it.isNotEmpty() } ?: return@mapNotNull null
          PushNoticePolicy.WarmTag(row.optString("accountId"), row.optString("tag"), row.optString("privacy"), systemTag)
        }) { candidate ->
          // A swipe can retire the notice without consuming its private tap receipt.
          val native = activity.getSystemService(NotificationManager::class.java)
          native?.activeNotifications?.any { it.id == MESSAGE_ID && it.tag == candidate } == true
        }
    val id = if (call != null) RING_ID else MESSAGE_ID
    val receipt = JSONObject().put("token", token).put("tag", tags.conversation).put("accountId", accountId)
      .put("systemTag", tags.systemTag).put("privacy", privacy)
      .put("target", rawTarget ?: JSONObject.NULL).put("expires", System.currentTimeMillis() + PushNoticePolicy.RECEIPT_LIFETIME_MS)
    // A ring opens only the narrow lock-screen call screen, never the app over the lock (F1).
    val tap = if (call != null) Intent(activity, LockedCallActivity::class.java).apply {
      data = Uri.parse("hub-notification://ring/$token")
      putExtra(LockedCallActivity.TOKEN, token); putExtra(LockedCallActivity.CALL, call)
      putExtra(LockedCallActivity.TITLE, title); putExtra(LockedCallActivity.BODY, body)
      putExtra(LockedCallActivity.VIDEO, displayedVideo)
      if (!locked && !caller.isNullOrBlank()) putExtra(LockedCallActivity.NAME, bounded(caller, 80))
      addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_USER_ACTION)
    } else Intent(activity, activity.javaClass).apply {
      action = TAP_ACTION; data = Uri.parse("hub-notification://tap/$token")
      putExtra(TOKEN_EXTRA, token)
      addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
    }
    val pending = PendingIntent.getActivity(activity, token.hashCode(), tap, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    val channel = if (call != null) CALLS else if (silent) SILENT else AUDIBLE
    val public = NotificationCompat.Builder(activity, channel).setSmallIcon(R.drawable.ic_notification).setContentTitle(genericTitle).setContentText(genericBody).build()
    val builder = NotificationCompat.Builder(activity, channel).setSmallIcon(R.drawable.ic_notification)
      .setContentTitle(title).setContentText(body).setContentIntent(pending).setAutoCancel(true)
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setPublicVersion(public).setCategory(NotificationCompat.CATEGORY_MESSAGE)
      // One notice per conversation (m12): a later real message alerts again; only a call ring
      // and a silent catch-up stay quiet when the same notice is updated.
      .setOnlyAlertOnce(replacement || PushNoticePolicy.onlyAlertOnce(call, silent))
    if (call != null) {
      builder.setCategory(NotificationCompat.CATEGORY_CALL).setPriority(NotificationCompat.PRIORITY_MAX).setOngoing(true).setTimeoutAfter(RING_TIMEOUT_MS)
      // Without the permission (Android 14 and later) the system shows a heads-up notice instead.
      builder.setFullScreenIntent(pending, true)
    } else if (silent || replacement) builder.setSilent(true) else if (Build.VERSION.SDK_INT < 26) builder.setDefaults(Notification.DEFAULT_SOUND)
    val notice = builder.build()
    if (call != null) notice.flags = notice.flags or Notification.FLAG_INSISTENT
    receipts.removeAll { old ->
      val same = tags.matches(old.optString("accountId"), old.optString("tag"))
      if (same && systemTag(old) != tags.systemTag) cancel(old)
      same
    }
    receipts.add(receipt)
    while (receipts.size > 128) { val old = receipts.removeAt(0); cancel(old) }
    saveReceipts(receipts)
    manager.notify(tags.systemTag, id, notice)
    if (call == null) ColdPushNotifications.clearMessage(activity) else ColdPushNotifications.clearCall(activity)
    return true
  }

  /** Private receipt key shared by Rust and webview displays. */
  private fun conversationTag(text: String): String? = try {
    val target = JSONObject(text)
    when (target.optString("kind")) {
      "direct" -> "direct:" + target.getString("peerAccountId")
      "channel" -> "channel:" + target.getString("spaceId") + "/" + target.getString("channelId")
      "person" -> "person:" + target.getString("accountId")
      else -> null
    }
  } catch (_: Exception) { null }

  /** The cold hint was tapped; held ten minutes so an unlock in between still routes. */
  fun queueNewest() { storage.edit().putLong("queuedNewest", System.currentTimeMillis() + 10 * 60 * 1000L).apply() }

  /** Explicit activity intent carries only an unguessable owned receipt token. */
  fun acceptIntent(intent: Intent): Boolean {
    if (intent.action != TAP_ACTION) return false
    // A missing or unknown receipt is no notification of ours: nothing to open (F1).
    val token = intent.getStringExtra(TOKEN_EXTRA) ?: return false
    val receipts = readReceipts()
    val receipt = receipts.firstOrNull { it.optString("token") == token } ?: return false
    receipts.remove(receipt); saveReceipts(receipts)
    queued = JSONObject().put("accountId", receipt.getString("accountId")).put("target", receipt.opt("target") ?: JSONObject.NULL).put("expires", receipt.getLong("expires"))
    storage.edit().putString("queuedClick", queued.toString()).apply()
    cancel(receipt)
    return true
  }

  /** On screen the webview rings and shows the call itself: a background ring stops. */
  fun foreground() { readReceipts().filter { it.optString("tag").startsWith("ring:") }.forEach { cancel(it) } }

  private fun systemTag(receipt: JSONObject) =
    receipt.optString("systemTag").ifEmpty { receipt.optString("tag") }

  private fun cancel(receipt: JSONObject) {
    val tag = systemTag(receipt)
    manager.cancel(tag, if (tag.startsWith("ring:")) RING_ID else MESSAGE_ID)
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
    val now = System.currentTimeMillis()
    // One OS snapshot for the entire pass, only when a message has expired.
    val active by lazy(LazyThreadSafetyMode.NONE) {
      runCatching {
        val native = activity.getSystemService(NotificationManager::class.java)
        native?.activeNotifications?.mapNotNullTo(HashSet()) {
          if (it.id == MESSAGE_ID) it.tag else null
        }.orEmpty()
      }.getOrDefault(emptySet())
    }
    var renewed = false
    val rows = (0 until minOf(array.length(), 128)).map { array.getJSONObject(it) }.filter { row ->
      val previous = row.optLong("expires")
      val expires = PushNoticePolicy.receiptExpiry(previous, now, systemTag(row)) { it in active }
      if (expires == null) cancel(row)
      else if (expires != previous) {
        row.put("expires", expires)
        renewed = true
      }
      expires != null
    }.toMutableList()
    if (renewed) saveReceipts(rows)
    rows
  } catch (_: Exception) { mutableListOf() }
  private fun saveReceipts(rows: List<JSONObject>) { storage.edit().putString("receipts", JSONArray(rows).toString()).apply() }
  private fun clear() { readReceipts().forEach { cancel(it) }; saveReceipts(emptyList()); ColdPushNotifications.clearMessage(activity) }
  private fun bounded(text: String, max: Int) = text.replace(Regex("[\\p{Cntrl}]"), " ").take(max)
  private fun ok(value: Any) = JSONObject().put("ok", true).put("value", value)
  private fun failure(code: String) = JSONObject().put("ok", false).put("error", code)
  fun close() { closed = true; permissionReply?.invoke(failure("android_native_cancelled")); permissionReply = null; permission.unregister() }
}
