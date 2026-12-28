package io.yappers.app

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.Person
import androidx.core.content.ContextCompat
import org.json.JSONObject
import java.util.UUID

/** Cold delivery reads native preferences only: no Activity, Rust library, vault or network boot. */
internal object ColdPushNotifications {
    const val COLD = "coldPushCall"
    const val ACCEPT = "coldPushAccept"
    const val OPEN = "io.yappers.app.COLD_PUSH_ACCEPT"
    const val DISMISS = "io.yappers.app.COLD_PUSH_DISMISS"
    /** A tap on the content-free message hint: open the newest conversation the fetch brings. */
    const val OPEN_NEWEST = "io.yappers.app.COLD_PUSH_NEWEST"
    /** The slot a routed notice belongs to; the tap switches the page to exactly it. */
    const val EXTRA_SLOT = "io.yappers.app.COLD_PUSH_SLOT"
    /** The token every cold notice's tap carries; [OPEN_NEWEST] without it is refused (M7). */
    const val EXTRA_TOKEN = "io.yappers.app.COLD_PUSH_TOKEN"
    const val CALL_TAG = "cold-push-call"
    const val MESSAGE_TAG = "cold-push-message"
    const val ROUTED_TAG = "cold-push-routed"
    private const val SLOT = "coldCallReceipt"
    private const val TAP_TOKEN = "coldTapToken"
    private const val ID = 940
    private fun prefs(c: Context) = c.getSharedPreferences("hub-native-notifications", Context.MODE_PRIVATE)
    private fun manager(c: Context) = c.getSystemService(NotificationManager::class.java)
    private fun boot(c: Context) = Settings.Global.getInt(c.contentResolver, Settings.Global.BOOT_COUNT, -1)
    private fun read(c: Context): ColdCallReceipt? = try {
        val v = JSONObject(prefs(c).getString(SLOT, "") ?: "")
        ColdCallReceipt(v.getString("token"), v.getLong("issued"), v.getInt("boot"), v.getBoolean("pending"))
    } catch (_: Exception) { null }
    private fun save(c: Context, r: ColdCallReceipt) = prefs(c).edit().putString(SLOT,
        JSONObject().put("token", r.token).put("issued", r.issued).put("boot", r.boot).put("pending", r.pending).toString()).commit()
    /** The secret the cold notices' taps carry, made on first use and replaced by [clear]. */
    private fun tapToken(c: Context): String = prefs(c).getString(TAP_TOKEN, null)
        ?: UUID.randomUUID().toString().also { prefs(c).edit().putString(TAP_TOKEN, it).commit() }
    /** Whether an [OPEN_NEWEST] intent came from one of this app's own cold notices (M7). */
    @Synchronized fun acceptsTap(c: Context, intent: Intent): Boolean =
        PushNoticePolicy.tokenMatches(prefs(c).getString(TAP_TOKEN, null), intent.getStringExtra(EXTRA_TOKEN))
    private fun strings(c: Context): Context {
        val locale = c.getSharedPreferences("voice_ui", 0).getString("locale", null)
        return NativeLocale.context(c, locale)
    }
    @Synchronized fun show(c: Context, wakeClass: Int, label: String? = null, routed: Boolean = false, slot: String? = null): Boolean {
        val outcome = showOutcomeLocked(c, wakeClass, label, routed, slot)
        return outcome == "shown" || outcome == "shown_plain"
    }

    @Synchronized fun showOutcome(c: Context, wakeClass: Int, label: String? = null, routed: Boolean = false, slot: String? = null): String =
        showOutcomeLocked(c, wakeClass, label, routed, slot)

    private fun showOutcomeLocked(c: Context, wakeClass: Int, label: String? = null, routed: Boolean = false, slot: String? = null): String {
        if (wakeClass !in 1..2) return "invalid_wake"
        if (!AndroidPushBridge.enabled(c)) return "push_off"
        if (!prefs(c).getBoolean("pushNotifyEnabled", true)) return "notifications_off"
        if (prefs(c).getBoolean("pushDoNotDisturb", false)) return "do_not_disturb"
        if (Build.VERSION.SDK_INT >= 33 && ContextCompat.checkSelfPermission(c, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return "permission_missing"
        if (!manager(c).areNotificationsEnabled()) return "notifications_blocked"
        val routedSlot = slot?.takeIf(PushPayload::isSlot)
        val copy = strings(c)
        val calls = wakeClass == 2
        val localLabel = label?.takeIf { it.isNotEmpty() }
        // A routed notice names only the local label; an unnamed slot falls back to generic text.
        val routedText = if (routed) {
            if (calls) localLabel?.let { copy.getString(R.string.push_other_call, it) }
                ?: copy.getString(R.string.locked_call_title)
            else localLabel?.let { copy.getString(R.string.push_other_activity, it) }
                ?: copy.getString(R.string.push_new_message)
        } else null
        // L11: a cold message notice follows the in-app sounds choice, as a warm one does.
        val sounds = prefs(c).getBoolean("pushSounds", true)
        val channel = if (calls) AndroidNotificationEngine.CALLS
            else if (sounds) AndroidNotificationEngine.AUDIBLE else AndroidNotificationEngine.SILENT
        // Reuse existing channel preferences; never change an existing channel's visibility/sound.
        if (manager(c).getNotificationChannel(channel) == null) manager(c).createNotificationChannel(
            NotificationChannel(channel, copy.getString(if (calls) R.string.locked_call_title else R.string.push_new_message),
                if (calls) NotificationManager.IMPORTANCE_HIGH
                else if (sounds) NotificationManager.IMPORTANCE_DEFAULT else NotificationManager.IMPORTANCE_LOW))
        if (manager(c).getNotificationChannel(channel)?.importance == NotificationManager.IMPORTANCE_NONE) return "channel_blocked"
        val genericTitle = copy.getString(R.string.app_name)
        val title = when {
            routed -> routedText!!
            calls -> copy.getString(R.string.locked_call_title)
            else -> genericTitle
        }
        // M1: a routed notice has its own id and tap per slot; the generic hint keeps ID.
        val noticeSlot = if (routed) routedSlot else null
        val noticeId = PushNoticePolicy.noticeId(ID, noticeSlot)
        val openIntent = Intent(c, MainActivity::class.java).setAction(OPEN_NEWEST)
            .putExtra(EXTRA_TOKEN, tapToken(c)).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
        if (noticeSlot != null) openIntent.putExtra(EXTRA_SLOT, noticeSlot)
        val open = PendingIntent.getActivity(c, noticeId, openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val builder = NotificationCompat.Builder(copy, channel).setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title).setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setOnlyAlertOnce(true)
        // The public lock-screen version never carries a label or message text.
        val public = NotificationCompat.Builder(copy, channel).setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(if (calls) copy.getString(R.string.locked_call_title) else genericTitle)
            .setContentText(if (calls) "" else copy.getString(R.string.push_new_message))
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC).build()
        // Another account's call is a plain notice: its Accept could only reach the active account.
        if (calls && routed) {
            val notice = builder.setContentText(PushNoticePolicy.ROUTED_CALL_BODY)
                .setContentIntent(open).setAutoCancel(true)
                .setCategory(NotificationCompat.CATEGORY_CALL).setPriority(NotificationCompat.PRIORITY_HIGH)
                .setPublicVersion(public).build()
            return try { manager(c).notify(ROUTED_TAG, noticeId, notice); "shown" }
            catch (_: SecurityException) { "notify_denied" }
            catch (error: RuntimeException) {
                Log.w("HubPush", "The notification was refused", error)
                "notify_failed"
            }
        }
        if (!calls) {
            val body = routedText ?: copy.getString(R.string.push_new_message)
            val notice = builder.setContentText(body).setContentIntent(open).setAutoCancel(true)
                .setCategory(NotificationCompat.CATEGORY_MESSAGE)
                .setPublicVersion(public).build()
            // A routed message sits beside the generic hint, which an unlock of the active
            // account retires without touching another account's notice.
            val tag = if (noticeSlot != null) ROUTED_TAG else MESSAGE_TAG
            return try { manager(c).notify(tag, noticeId, notice); "shown" }
            catch (_: SecurityException) { "notify_denied" }
            catch (error: RuntimeException) {
                Log.w("HubPush", "The notification was refused", error)
                "notify_failed"
            }
        }
        val receipt = ColdCallReceipt(UUID.randomUUID().toString(), SystemClock.elapsedRealtime(), boot(c))
        if (receipt.boot < 0 || !save(c, receipt)) return "receipt_failed"
        fun screen(accept: Boolean) = PendingIntent.getActivity(c, if (accept) ID + 2 else ID + 1,
            Intent(c, LockedCallActivity::class.java).putExtra(COLD, true).putExtra(ACCEPT, accept)
                .putExtra(LockedCallActivity.TOKEN, receipt.token)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_USER_ACTION),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val decline = PendingIntent.getBroadcast(c, ID + 3, Intent(c, ColdPushDismissReceiver::class.java)
            .setAction(DISMISS).putExtra(LockedCallActivity.TOKEN, receipt.token), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val openCall = screen(false)
        builder.setContentIntent(openCall).setDeleteIntent(decline).setCategory(NotificationCompat.CATEGORY_CALL)
            .setPriority(NotificationCompat.PRIORITY_MAX).setOngoing(true).setTimeoutAfter(ColdCallReceipt.TTL_MS)
            .setStyle(NotificationCompat.CallStyle.forIncomingCall(Person.Builder().setName(title).build(), decline, screen(true)))
            // Set even without the permission, which Play installs lack on Android 14 and later: the
            // system then shows a heads-up notice, but it refuses a CallStyle notice that has none.
            .setFullScreenIntent(openCall, true)
        val notice = builder.setPublicVersion(public).build()
        return try { manager(c).notify(CALL_TAG, ID, notice); "shown" }
        catch (_: SecurityException) { dismiss(c, receipt.token); "notify_denied" }
        catch (error: IllegalArgumentException) {
            // A call must ring whatever the system thinks of its style, and never end the process.
            Log.w("HubPush", "The call notice was refused; showing it plain", error)
            // A tap opens the ring screen, which has both answers.
            val plain = builder.setStyle(null).build()
            try { manager(c).notify(CALL_TAG, ID, plain); "shown_plain" }
            catch (error: RuntimeException) {
                Log.w("HubPush", "The plain call notice was refused", error)
                dismiss(c, receipt.token)
                "notify_failed"
            }
        }
        catch (error: RuntimeException) {
            Log.w("HubPush", "The call notice was refused", error)
            dismiss(c, receipt.token)
            "notify_failed"
        }
    }
    @Synchronized fun ringing(c: Context, token: String): Boolean {
        val r = read(c) ?: return false
        return !r.pending && r.remaining(token, SystemClock.elapsedRealtime(), boot(c)) > 0 &&
            manager(c).activeNotifications.any { it.tag == CALL_TAG && it.id == ID }
    }
    @Synchronized fun remaining(c: Context, token: String): Long = read(c)?.remaining(token, SystemClock.elapsedRealtime(), boot(c)) ?: 0
    /** Only a validated user Accept enters the pending phase; notification intents carry no call id. */
    @Synchronized fun beginAccept(c: Context, token: String): Boolean {
        if (!ringing(c, token) || !AndroidPushBridge.enabled(c)) return false
        val accepted = read(c)?.accept(token, SystemClock.elapsedRealtime(), boot(c)) ?: return false
        if (!save(c, accepted)) return false
        manager(c).cancel(CALL_TAG, ID)
        return true
    }
    /** Rust calls this after normal app unlock; one consumption, bounded lifetime, same boot. */
    @Synchronized fun consume(c: Context, token: String): Long {
        val r = read(c) ?: return 0
        if (!r.pending || !AndroidPushBridge.enabled(c)) return 0
        val remaining = r.remaining(token, SystemClock.elapsedRealtime(), boot(c))
        if (remaining == 0L || !prefs(c).edit().remove(SLOT).commit()) return 0
        return remaining
    }
    /** The live ring shows itself now: its cold stand-in goes, unless the user accepted it already. */
    @Synchronized fun clearCall(c: Context) { read(c)?.takeIf { !it.pending }?.let { dismiss(c, it.token) } }
    /** The call was answered elsewhere or cancelled: its cold stand-in goes even if an accept was pending. */
    @Synchronized fun endCall(c: Context) { read(c)?.let { dismiss(c, it.token) } }
    /** Retire only the generic message hint; a pending cold call has its own lifetime. */
    @Synchronized fun clearMessage(c: Context) { manager(c).cancel(MESSAGE_TAG, ID) }
    @Synchronized fun clear(c: Context) {
        prefs(c).edit().remove(SLOT).remove(TAP_TOKEN).commit()
        manager(c).cancel(CALL_TAG, ID)
        manager(c).activeNotifications.filter { it.tag == ROUTED_TAG }
            .forEach { manager(c).cancel(ROUTED_TAG, it.id) }
        clearMessage(c)
        LockedCallActivity.endCold()
    }
    @Synchronized fun dismiss(c: Context, token: String) {
        if (read(c)?.token != token) return
        prefs(c).edit().remove(SLOT).apply()
        manager(c).cancel(CALL_TAG, ID)
        LockedCallActivity.endCold(token)
    }
}

/** Non-exported notification action. Decline does not load/call the native core. */
class ColdPushDismissReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == ColdPushNotifications.DISMISS)
            ColdPushNotifications.dismiss(context, intent.getStringExtra(LockedCallActivity.TOKEN) ?: "")
    }
}
