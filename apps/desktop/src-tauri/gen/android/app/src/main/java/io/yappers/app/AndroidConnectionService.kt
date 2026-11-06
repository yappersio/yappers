package io.yappers.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.os.Build
import android.os.IBinder
import androidx.core.content.ContextCompat
import java.util.Locale

/**
 * Keeps the Hub process running while the app is in the background (#3), so the node keeps
 * receiving and Rust can tell of messages and calls. It does no work of its own: no timer, no
 * wake lock, no polling; its ongoing low-importance notification is what Android asks for.
 * Opt-in (m13): runs only when the user turned on "Stay connected in the background" in Settings;
 * by default FCM push wakes the app instead. Started by the webview while the app is on screen
 * (`background.session`), stopped from Settings or when the account leaves; never restarted by
 * the system without the app.
 */
class AndroidConnectionService : Service() {
  companion object {
    private const val ID = 840
    private const val CHANNEL = "hub_connection_v1"
    @Volatile var running = false
      private set
    fun start(context: Context) {
      try { ContextCompat.startForegroundService(context, Intent(context, AndroidConnectionService::class.java)) }
      catch (_: Exception) { /* Not allowed now (for example started from the background): the next session start retries. */ }
    }
    fun stop(context: Context) { context.stopService(Intent(context, AndroidConnectionService::class.java)) }
  }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    try {
      val notice = notice()
      if (Build.VERSION.SDK_INT >= 34) startForeground(ID, notice, ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING)
      else startForeground(ID, notice)
      running = true
    } catch (_: Exception) { running = false; stopSelf() }
    return START_NOT_STICKY
  }

  private fun notice(): Notification {
    val locale = getSharedPreferences("voice_ui", MODE_PRIVATE).getString("locale", null)
    val strings = if (locale == "en" || locale == "tr") createConfigurationContext(Configuration(resources.configuration).apply { setLocale(Locale.forLanguageTag(locale)) }) else this
    getSystemService(NotificationManager::class.java).createNotificationChannel(
      NotificationChannel(CHANNEL, strings.getString(R.string.connection_channel), NotificationManager.IMPORTANCE_LOW).apply { setShowBadge(false) })
    val open = PendingIntent.getActivity(this, ID, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    return Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_notification)
      .setContentTitle(strings.getString(R.string.connection_title)).setContentText(strings.getString(R.string.connection_text))
      .setOngoing(true).setContentIntent(open).setCategory(Notification.CATEGORY_SERVICE).setVisibility(Notification.VISIBILITY_PUBLIC)
      .apply { if (Build.VERSION.SDK_INT >= 31) setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE) }
      .build()
  }

  override fun onDestroy() { running = false; stopForeground(STOP_FOREGROUND_REMOVE); super.onDestroy() }
}
