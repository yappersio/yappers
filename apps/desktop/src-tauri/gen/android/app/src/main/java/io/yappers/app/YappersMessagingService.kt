package io.yappers.app

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage

class YappersMessagingService : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        if (BuildConfig.HUB_FCM_CONFIGURED && AndroidPushBridge.enabled(this)) AndroidPushBridge.token(token)
    }
    override fun onMessageReceived(message: RemoteMessage) {
        deliverPush(this, message.data, message.notification != null)
    }
}

/** Same entry used by the service and cold-process integration checks. */
internal fun deliverPush(context: android.content.Context, data: Map<String, String>, hasNotification: Boolean): Boolean {
    val callHint = data["w"] == "2"
    if (!BuildConfig.HUB_FCM_CONFIGURED || !AndroidPushBridge.enabled(context)) {
        if (callHint) PushTrace.record(context, "disabled")
        return false
    }
    val wake = PushPayload.wake(data, hasNotification)
    if (wake == null) {
        if (callHint) PushTrace.record(context, "ignored_payload")
        return false
    }
    val answer = AndroidPushBridge.wake(wake.kind, wake.tag ?: "")
    if (answer == null) {
        if (wake.kind == 2) PushTrace.record(context, "handled_live")
        return true
    }
    // Rust prefixes a routed notice (including one from an unnamed slot) with \u0001 and
    // follows its label with \u0002<slot>; an empty answer is the ordinary cold notice.
    val routed = if (answer.startsWith('\u0001')) {
        val parsed = PushPayload.routedAnswer(answer)
        if (parsed == null) {
            if (wake.kind == 2) PushTrace.record(context, "routed_invalid")
            return false
        }
        parsed
    } else null
    val outcome = ColdPushNotifications.showOutcome(
        context, wake.kind, routed?.label, routed != null, routed?.slot,
    )
    if (wake.kind == 2) PushTrace.record(context, outcome)
    return outcome == "shown" || outcome == "shown_plain"
}
