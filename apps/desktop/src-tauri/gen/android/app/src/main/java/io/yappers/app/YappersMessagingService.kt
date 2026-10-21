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
    val wakeClass = PushPayload.wakeClass(data, hasNotification) ?: return false
    if (AndroidPushBridge.wake(wakeClass)) return true
    return ColdPushNotifications.show(context, wakeClass)
}
