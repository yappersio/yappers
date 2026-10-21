package io.yappers.app

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage

class YappersMessagingService : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        if (BuildConfig.HUB_FCM_CONFIGURED && AndroidPushBridge.enabled(this)) AndroidPushBridge.token(token)
    }
    override fun onMessageReceived(message: RemoteMessage) {
        if (!BuildConfig.HUB_FCM_CONFIGURED || !AndroidPushBridge.enabled(this)) return
        val wakeClass = PushPayload.wakeClass(message.data, message.notification != null) ?: return
        // FCM's worker thread stays alive for the bounded existing fetch (20s maximum).
        // Actual message admission drives generic notices; actual ringing state drives F1.
        // A class-only hint never fabricates a message or a call receipt.
        AndroidPushBridge.wake(wakeClass)
    }
}
