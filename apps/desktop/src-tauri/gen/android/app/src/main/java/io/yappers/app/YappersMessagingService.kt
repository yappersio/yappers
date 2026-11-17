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
    if (!BuildConfig.HUB_FCM_CONFIGURED || !AndroidPushBridge.enabled(context)) return false
    val wake = PushPayload.wake(data, hasNotification) ?: return false
    val answer = AndroidPushBridge.wake(wake.kind, wake.tag ?: "")
    if (answer == null) return true
    return ColdPushNotifications.show(context, wake.kind, answer.ifEmpty { null })
}
