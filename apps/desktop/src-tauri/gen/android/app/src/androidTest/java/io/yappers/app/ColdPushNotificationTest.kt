package io.yappers.app

import android.app.Notification
import android.app.NotificationManager
import android.content.Intent
import android.os.Build
import android.os.FileObserver
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.After
import org.junit.Assume.assumeFalse
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.util.Collections

/** Runs without launching MainActivity; exercise the service's exact delivery entry point. */
@RunWith(AndroidJUnit4::class)
class ColdPushNotificationTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val manager get() = context.getSystemService(NotificationManager::class.java)
    private val storage get() = context.getSharedPreferences("hub-native-notifications", 0)
    private val accesses = Collections.synchronizedList(mutableListOf<String>())
    private lateinit var observers: List<FileObserver>
    private lateinit var guards: List<File>
    private lateinit var filesBefore: Set<String>
    private fun sdkFile(path: String) = path == "datastore" || Regex("datastore/FirebaseHeartBeat[^/]+\\.preferences_pb(?:\\.tmp)?").matches(path)
    private fun coreFiles() = context.filesDir.walkTopDown().map { it.relativeTo(context.filesDir).path }.filterNot(::sdkFile).toSet()
    private fun nativeLoaded() = File("/proc/self/maps").readText().contains("libhub_desktop_lib.so")
    private fun token() = JSONObject(storage.getString("coldCallReceipt", "{}")!!).getString("token")
    private fun notice(tag: String): Notification {
        // NotificationManager queues posts/replacements in the system process. Let that
        // delivery settle before asserting the exact notification, including a locale change.
        SystemClock.sleep(150)
        return manager.activeNotifications.single { it.tag == tag }.notification
    }

    @Before fun coldProcess() {
        assertFalse("The test must start without Tauri/Rust", nativeLoaded())
        assertTrue("Use the dummy-config test build", BuildConfig.HUB_FCM_CONFIGURED)
        AndroidPushBridge.setEnabled(context, true)
        storage.edit().clear().putBoolean("pushNotifyEnabled", true).commit()
        manager.cancelAll()
        val vault = File(context.filesDir, "vault").apply { mkdirs() }
        guards = listOf(File(context.filesDir, "hub.redb"), File(vault, "identity"))
        guards.forEach { assertFalse(it.exists()); it.writeText("cold-path-guard") }
        filesBefore = coreFiles()
        val observedRead = java.util.concurrent.CountDownLatch(1)
        @Suppress("DEPRECATION")
        observers = listOf(context.filesDir, vault).map { folder ->
            object : FileObserver(folder.absolutePath, OPEN or ACCESS or CREATE or MODIFY) {
                override fun onEvent(event: Int, path: String?) {
                    if (path == "observer-probe") {
                        if (event and (OPEN or ACCESS) != 0) observedRead.countDown()
                    } else if (path != null) accesses.add(if (folder == vault) "vault/$path" else path)
                }
            }.also { it.startWatching() }
        }
        // Positive control: prove this observer sees file reads before using it to guard the vault.
        val probe = File(context.filesDir, "observer-probe")
        probe.writeText("probe"); probe.readBytes(); probe.delete()
        assertTrue(observedRead.await(2, java.util.concurrent.TimeUnit.SECONDS))
    }
    @After fun stillCold() {
        observers.forEach { it.stopWatching() }
        try {
            assertFalse("No native library/core startup", nativeLoaded())
            assertFalse(AndroidConnectionService.running)
            assertEquals("No core or vault files created", filesBefore, coreFiles())
            assertTrue("No core/vault file access: $accesses", accesses.none { !sdkFile(it) })
            guards.forEach { assertEquals("cold-path-guard", it.readText()) }
        } finally {
            guards.forEach { it.delete() }
            File(context.filesDir, "vault").delete()
            storage.edit().clear().commit()
            AndroidPushBridge.setEnabled(context, false)
            manager.cancelAll()
        }
    }
    @Test fun messageIsDirectGenericAndPublicInBothLanguages() {
        for ((locale, body) in listOf("en" to "New message", "tr" to "Yeni mesaj")) {
            context.getSharedPreferences("voice_ui", 0).edit().putString("locale", locale).commit()
            assertTrue(deliverPush(context, mapOf("w" to "1"), false))
            val n = notice(ColdPushNotifications.MESSAGE_TAG)
            assertEquals("Yappers", n.extras.getString(Notification.EXTRA_TITLE))
            assertEquals(body, n.extras.getString(Notification.EXTRA_TEXT))
            assertEquals(Notification.VISIBILITY_PUBLIC, n.visibility)
            assertEquals(body, n.publicVersion.extras.getString(Notification.EXTRA_TEXT))
            assertEquals(AndroidNotificationEngine.AUDIBLE, n.channelId)
        }
    }
    @Test fun callHasOnlyGenericActionsAndDeclineDismissesWithoutCore() {
        context.getSharedPreferences("voice_ui", 0).edit().putString("locale", "tr").commit()
        assertTrue(deliverPush(context, mapOf("w" to "2"), false))
        val n = notice(ColdPushNotifications.CALL_TAG)
        assertEquals(Notification.CATEGORY_CALL, n.category)
        assertEquals("Gelen arama", n.publicVersion.extras.getString(Notification.EXTRA_TITLE))
        assertEquals(Notification.VISIBILITY_PUBLIC, n.visibility)
        assertTrue(n.actions.size >= 2)
        assertNotNull(n.fullScreenIntent)
        val receipt = token()
        assertTrue(ColdPushNotifications.ringing(context, receipt))
        ColdPushDismissReceiver().onReceive(context, Intent(ColdPushNotifications.DISMISS).putExtra(LockedCallActivity.TOKEN, receipt))
        assertFalse(ColdPushNotifications.ringing(context, receipt))
        assertEquals(0L, ColdPushNotifications.consume(context, receipt))
    }
    @Test fun coldCallScreenStaysNativeAndProducesReviewShots() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        for (locale in listOf("en", "tr")) {
            context.getSharedPreferences("voice_ui", 0).edit().putString("locale", locale).commit()
            assertTrue(deliverPush(context, mapOf("w" to "2"), false))
            val activity = instrumentation.startActivitySync(Intent(context, LockedCallActivity::class.java)
                .putExtra(ColdPushNotifications.COLD, true).putExtra(LockedCallActivity.TOKEN, token())
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            instrumentation.waitForIdleSync()
            val drawn = java.util.concurrent.CountDownLatch(1)
            instrumentation.runOnMainSync {
                val decor = activity.window.decorView
                decor.postOnAnimation { decor.postOnAnimation { decor.postOnAnimation { drawn.countDown() } } }
            }
            assertTrue(drawn.await(2, java.util.concurrent.TimeUnit.SECONDS))
            assertTrue(activity is LockedCallActivity)
            assertFalse("Showing the generic screen must not initialize Rust", nativeLoaded())
            val screenshot = instrumentation.uiAutomation.takeScreenshot()
            assertNotNull(screenshot)
            val output = File(context.getExternalFilesDir(null), "cold-call-$locale.png")
            output.outputStream().use { screenshot.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it) }
            ColdPushDismissReceiver().onReceive(context, Intent(ColdPushNotifications.DISMISS).putExtra(LockedCallActivity.TOKEN, token()))
            instrumentation.waitForIdleSync()
            assertTrue("Decline closes the native screen without starting the core", activity.isFinishing || activity.isDestroyed)
        }
    }

    @Test fun callNoticePostsWhenFullScreenPermissionIsMissing() {
        if (Build.VERSION.SDK_INT < 34) return
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val wasAllowed = manager.canUseFullScreenIntent()
        fun appOp(mode: String) {
            val command = instrumentation.uiAutomation.executeShellCommand(
                "appops set ${context.packageName} USE_FULL_SCREEN_INTENT $mode")
            android.os.ParcelFileDescriptor.AutoCloseInputStream(command).use { it.readBytes() }
            SystemClock.sleep(100)
        }
        try {
            if (wasAllowed) runCatching { appOp("ignore") }
            assumeFalse("The full-screen permission could not be removed for this test",
                manager.canUseFullScreenIntent())
            assertTrue(deliverPush(context, mapOf("w" to "2"), false))
            val n = notice(ColdPushNotifications.CALL_TAG)
            assertNotNull(n.fullScreenIntent)
            assertEquals(Notification.CATEGORY_CALL, n.category)
            assertTrue(n.actions.size >= 2)
            assertTrue(ColdPushNotifications.ringing(context, token()))
        } finally {
            runCatching { appOp(if (wasAllowed) "allow" else "default") }
        }
    }

    @Test fun acceptRequiresOwnedLiveReceiptAndIsConsumedOnlyOnce() {
        assertTrue(deliverPush(context, mapOf("w" to "2"), false))
        val receipt = token()
        assertFalse(ColdPushNotifications.beginAccept(context, "forged"))
        assertEquals(0L, ColdPushNotifications.consume(context, receipt))
        assertTrue(ColdPushNotifications.beginAccept(context, receipt))
        assertFalse(ColdPushNotifications.beginAccept(context, receipt))
        assertEquals(0L, ColdPushNotifications.consume(context, "forged"))
        assertTrue(ColdPushNotifications.consume(context, receipt) in 1..60_000)
        assertEquals(0L, ColdPushNotifications.consume(context, receipt))
    }
    @Test fun expiryOffAndNonHintPayloadsDoNotAuthorizeAnything() {
        assertTrue(deliverPush(context, mapOf("w" to "2"), false))
        val receipt = token()
        val value = JSONObject(storage.getString("coldCallReceipt", "{}")!!)
        value.put("issued", SystemClock.elapsedRealtime() - 60_001)
        storage.edit().putString("coldCallReceipt", value.toString()).commit()
        assertFalse(ColdPushNotifications.beginAccept(context, receipt))
        manager.cancelAll()
        assertFalse(deliverPush(context, mapOf("w" to "1", "body" to "not allowed"), false))
        assertFalse(deliverPush(context, mapOf("w" to "2"), true))
        AndroidPushBridge.setEnabled(context, false)
        assertFalse(deliverPush(context, mapOf("w" to "2"), false))
        assertTrue(manager.activeNotifications.isEmpty())
    }
}
