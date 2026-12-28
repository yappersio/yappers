package io.yappers.app

import android.app.Activity
import android.app.NotificationManager
import android.content.Context
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.google.android.gms.common.ConnectionResult
import com.google.android.gms.common.GoogleApiAvailabilityLight
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import org.json.JSONObject

/** Only Rust's persisted choice enables this adapter. No webview token storage or polling. */
@TauriPlugin
class AndroidPushPlugin(private val activity: Activity) : Plugin(activity) {
    private fun answer(invoke: Invoke, reason: String? = null) = invoke.resolve(JSObject().apply {
        put("reason", reason ?: JSONObject.NULL)
    })
    private fun messaging(): FirebaseMessaging? {
        if (!BuildConfig.HUB_FCM_CONFIGURED ||
            GoogleApiAvailabilityLight.getInstance().isGooglePlayServicesAvailable(activity) != ConnectionResult.SUCCESS) return null
        return try {
            FirebaseApp.initializeApp(activity) ?: return null
            FirebaseMessaging.getInstance()
        } catch (_: IllegalStateException) { null }
    }

    @Command fun enable(invoke: Invoke) = activity.runOnUiThread {
        if (!AndroidPushBridge.allowedToEnable()) { answer(invoke, "no native push"); return@runOnUiThread }
        val fcm = messaging() ?: run { answer(invoke, "no native push"); return@runOnUiThread }
        val engine = (activity as? MainActivity)?.notifications()
            ?: run { answer(invoke, "no native push"); return@runOnUiThread }
        engine.handle("notifications.permission", JSONObject()) { result ->
            if (!result.optBoolean("ok") || result.optJSONObject("value")?.optBoolean("enabled") != true) {
                answer(invoke, "permission")
            } else if (!AndroidPushBridge.allowedToEnable()) {
                answer(invoke, "no native push")
            } else {
                AndroidPushBridge.setEnabled(activity, true)
                fcm.isAutoInitEnabled = true
                fcm.token.addOnCompleteListener { task ->
                    if (task.isSuccessful && AndroidPushBridge.enabled(activity)) {
                        AndroidPushBridge.token(task.result)
                        answer(invoke)
                    } else answer(invoke, "retry")
                }
            }
        }
    }

    @Command fun suspendDelivery(invoke: Invoke) {
        // An older Off event must not overwrite a later On choice.
        if (!AndroidPushBridge.allowedToEnable()) {
            AndroidPushBridge.setEnabled(activity, false)
            ColdPushNotifications.clear(activity)
        }
        answer(invoke)
    }

    /** A swap drops the old account's delivered notifications before the page reloads. */
    @Command fun clearDelivered(invoke: Invoke) {
        (activity as? MainActivity)?.notifications()?.handle("notifications.clear", JSONObject()) { }
        ColdPushNotifications.clear(activity)
        // An app lock, a chat lock or a wipe leaves no notice text behind, whichever path posted
        // it; a running foreground service keeps its own notification.
        (activity.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager)?.cancelAll()
        answer(invoke)
    }

    @Command fun consumeColdCall(invoke: Invoke) {
        val token = invoke.getArgs().optString("token")
        invoke.resolve(JSObject().apply { put("remainingMs", ColdPushNotifications.consume(activity, token)) })
    }

    @Command fun clearColdCall(invoke: Invoke) {
        ColdPushNotifications.endCall(activity)
        answer(invoke)
    }

    /** Hands the earlier call-push trace to the exported log once, at the next app start. */
    @Command fun consumePushTrace(invoke: Invoke) {
        invoke.resolve(JSObject().apply { put("traces", PushTrace.consume(activity).toString()) })
    }

    /** M9: a deadhand wipe leaves no push state behind: the cold notices and the hub-fcm prefs go. */
    @Command fun forget(invoke: Invoke) {
        ColdPushNotifications.clear(activity)
        activity.getSharedPreferences("hub-fcm", Context.MODE_PRIVATE).edit().clear().commit()
        answer(invoke)
    }

    @Command fun disable(invoke: Invoke) {
        AndroidPushBridge.setEnabled(activity, false)
        val fcm = messaging() ?: run { answer(invoke); return }
        fcm.isAutoInitEnabled = false
        fcm.deleteToken().addOnCompleteListener { task ->
            answer(invoke, if (task.isSuccessful) null else "no native push")
        }
    }
}

/** Probe the existing runtime only; a missing runtime returns to the native cold-notification path. */
internal object AndroidPushBridge {
    fun enabled(context: Context) = context.getSharedPreferences("hub-fcm", Context.MODE_PRIVATE).getBoolean("enabled", false)
    fun setEnabled(context: Context, enabled: Boolean) { context.getSharedPreferences("hub-fcm", Context.MODE_PRIVATE).edit().putBoolean("enabled", enabled).commit() }
    private external fun nativeToken(token: String)
    private external fun nativeWake(wakeClass: Int, tag: String): String?
    private external fun nativeEnabled(): Boolean
    fun allowedToEnable(): Boolean = try { nativeEnabled() } catch (_: UnsatisfiedLinkError) { false }
    fun token(token: String) { try { nativeToken(token) } catch (_: UnsatisfiedLinkError) { /* App start fetches the current token again. */ } }
    /** null: handled; empty: the ordinary cold notice; a label: an inactive account's notice. */
    fun wake(wakeClass: Int, tag: String): String? = try { nativeWake(wakeClass, tag) } catch (_: UnsatisfiedLinkError) { "" }
}
