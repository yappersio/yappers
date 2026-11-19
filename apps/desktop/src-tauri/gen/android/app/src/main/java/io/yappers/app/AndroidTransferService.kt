package io.yappers.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.content.ContextCompat

/**
 * FT-08: keeps the process alive while a file upload or download runs and the app is in the
 * background. It is the Android counterpart of the iOS background task in
 * `IOSNativeBridge.swift`: Rust begins it with the first active transfer and ends it with the
 * last, and its quiet ongoing notification opens the app. Android 15 gives a `dataSync` service
 * six hours in a day; `onTimeout` tells Rust to pause the transfers, and the app's resume path
 * re-arms them.
 */
class AndroidTransferService : Service() {
  companion object {
    private const val ID = 841
    private const val CHANNEL = "hub_transfers_v1"
    @Volatile private var wanted = false
    @Volatile private var foreground = false
    @Volatile private var title = ""
    @Volatile private var body = ""
    @Volatile private var channel = ""
    private val gate = TransferServiceGate()

    /** Rust's transfer set changed: remember the words, and start or stop the service. */
    fun transfersActive(context: Context, active: Boolean, title: String, body: String, channel: String) {
      wanted = active
      this.title = title
      this.body = body
      this.channel = channel
      if (!active) stop(context) else if (!foreground) start(context)
    }

    /** The activity came on screen (no notice needed) or left it (the transfer needs the service). */
    fun appForeground(context: Context, foreground: Boolean) {
      this.foreground = foreground
      if (foreground) stop(context) else if (wanted) start(context)
    }

    /** A start still owing `startForeground` is never stopped here: the service stops itself. */
    fun stop(context: Context) {
      if (gate.mayStop()) context.stopService(Intent(context, AndroidTransferService::class.java))
    }

    private fun start(context: Context) {
      if (!gate.starting()) return
      try {
        ContextCompat.startForegroundService(context, Intent(context, AndroidTransferService::class.java))
      } catch (_: Exception) {
        // The OS may refuse a start from the background; the transfer keeps its retry path.
        gate.startFailed()
      }
    }
  }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    try {
      if (Build.VERSION.SDK_INT >= 29) startForeground(ID, notice(), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
      else startForeground(ID, notice())
    } catch (_: Exception) {
      gate.started(false)
      stopSelf(startId)
      return START_NOT_STICKY
    }
    // A transfer may have ended, or the app come on screen, between the start request and
    // this call: satisfy the foreground contract above, then leave.
    if (!gate.started(wanted && !foreground)) stopSelf(startId)
    return START_NOT_STICKY
  }

  private fun notice(): Notification {
    val manager = getSystemService(NotificationManager::class.java)
    manager.createNotificationChannel(
      NotificationChannel(CHANNEL, channel.ifEmpty { getString(R.string.app_name) }, NotificationManager.IMPORTANCE_LOW).apply {
        setShowBadge(false)
        setSound(null, null)
        enableVibration(false)
      })
    val open = PendingIntent.getActivity(this, ID, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    return Notification.Builder(this, CHANNEL)
      .setSmallIcon(R.drawable.ic_notification)
      .setContentTitle(title.ifEmpty { getString(R.string.app_name) })
      .setContentText(body)
      .setOngoing(true).setOnlyAlertOnce(true).setShowWhen(false)
      .setContentIntent(open).setCategory(Notification.CATEGORY_PROGRESS)
      .setVisibility(Notification.VISIBILITY_PUBLIC)
      .apply { if (Build.VERSION.SDK_INT >= 31) setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE) }
      .build()
  }

  /** Android 15: the `dataSync` daily limit ran out. Stop the transfer work cleanly. */
  override fun onTimeout(startId: Int, fgsType: Int) {
    if (fgsType == ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC) timedOut(startId)
  }

  /** Android 14's shorter foreground-service types use this callback; a `dataSync` never does. */
  override fun onTimeout(startId: Int) = timedOut(startId)

  private fun timedOut(startId: Int) {
    try { nativeTransferTimeout() } catch (_: Throwable) { /* The process may be going away. */ }
    stopSelf(startId)
  }

  override fun onTaskRemoved(rootIntent: Intent?) { stopSelf() }

  override fun onDestroy() {
    stopForeground(STOP_FOREGROUND_REMOVE)
    super.onDestroy()
  }

  /** Rust: pause the transfers; their retry book keeps every wait due for the next resume. */
  private external fun nativeTransferTimeout()
}

/**
 * M2: the start and stop rules of [AndroidTransferService], apart so the JVM tests them. A
 * stop never reaches the system while a start still owes `startForeground` (Android crashes the
 * app for that); the started service checks whether it is still wanted and stops itself.
 */
internal class TransferServiceGate {
  private var startPending = false

  /** Whether to send a start now; a start already on its way covers this one. */
  @Synchronized fun starting(): Boolean {
    if (startPending) return false
    startPending = true
    return true
  }

  /** The system refused the start: nothing is owed. */
  @Synchronized fun startFailed() { startPending = false }

  /** Whether a stop may go to the system now. */
  @Synchronized fun mayStop(): Boolean = !startPending

  /** The service started and paid its `startForeground`; answers whether it keeps running. */
  @Synchronized fun started(stillWanted: Boolean): Boolean {
    startPending = false
    return stillWanted
  }
}
