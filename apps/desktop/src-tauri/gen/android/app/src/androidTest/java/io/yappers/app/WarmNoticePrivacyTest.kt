package io.yappers.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Use a disposable test application ID with POST_NOTIFICATIONS granted. */
@RunWith(AndroidJUnit4::class)
class WarmNoticePrivacyTest {
    @Test fun orderedPrivacyClearCancelsAnOsPreviewWithNoReceipt() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        assumeTrue(context.packageName != "io.yappers.app")
        val manager = context.getSystemService(NotificationManager::class.java)
        assertTrue(manager.areNotificationsEnabled())
        val channel = "warm-clear-test"
        manager.createNotificationChannel(NotificationChannel(channel, channel, NotificationManager.IMPORTANCE_LOW))
        val tag = "channel:test/receipt-missing"
        fun visible() = manager.activeNotifications.any { it.tag == tag && it.id == 1 }
        fun awaitVisible(expected: Boolean) {
            val until = SystemClock.elapsedRealtime() + 3_000
            while (visible() != expected && SystemClock.elapsedRealtime() < until) SystemClock.sleep(25)
            assertTrue(visible() == expected)
        }
        try {
            // Post directly so the OS owns a preview with no corresponding tap receipt.
            manager.notify(tag, 1, Notification.Builder(context, channel)
                .setSmallIcon(R.drawable.ic_notification).setContentText("Test preview").build())
            awaitVisible(true)
            dismissBackgroundNotice(context, null, "test", "warm:privacy-clear")
            awaitVisible(false)
        } finally {
            manager.cancel(tag, 1)
            manager.deleteNotificationChannel(channel)
        }
    }
}
