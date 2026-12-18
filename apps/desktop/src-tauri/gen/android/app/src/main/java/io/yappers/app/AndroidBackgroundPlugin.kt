package io.yappers.app

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg internal class BackgroundNoticeArgs {
  var accountId: String = ""; var title: String = ""; var body: String = ""
  var video: Boolean = false
  var videoTitleHidden: String = ""
  var target: String? = null; var callId: String? = null; var callerName: String? = null
}

/** FT-08: the transfer set and the catalog's words for its quiet notice. */
@InvokeArg internal class TransferArgs {
  var active: Boolean = false
  var title: String = ""; var body: String = ""; var channel: String = ""
}

/** What `background_notify.rs` decided while the webview is paused (#3); Rust calls only. */
@TauriPlugin
class AndroidBackgroundPlugin(private val activity: Activity) : Plugin(activity) {
  private fun engine() = (activity as? MainActivity)?.notifications()
  private fun shown(invoke: Invoke, value: Boolean) = invoke.resolve(JSObject().apply { put("shown", value) })

  /** H4: a wipe or Start fresh restarts the app: the activity relaunches in a new process. */
  @Command fun relaunch(invoke: Invoke) {
    val restart = android.content.Intent.makeRestartActivityTask(android.content.ComponentName(activity, MainActivity::class.java))
    activity.startActivity(restart)
    invoke.resolve(JSObject())
    Runtime.getRuntime().exit(0)
  }

  /** L10: with the app lock on, no screenshots and no content in the recents preview. */
  @Command fun secureWindow(invoke: Invoke) = activity.runOnUiThread {
    val flag = android.view.WindowManager.LayoutParams.FLAG_SECURE
    if (invoke.getArgs().optBoolean("secure")) activity.window.addFlags(flag) else activity.window.clearFlags(flag)
    if (android.os.Build.VERSION.SDK_INT >= 33) activity.setRecentsScreenshotEnabled(!invoke.getArgs().optBoolean("secure"))
    invoke.resolve(JSObject())
  }

  @Command fun notify(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.parseArgs(BackgroundNoticeArgs::class.java)
    shown(invoke, engine()?.showBackground(args.accountId, args.target) == true)
  }

  /** FT-08: Rust's transfer set starts or stops the `dataSync` foreground service. */
  @Command fun transfers(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.parseArgs(TransferArgs::class.java)
    AndroidTransferService.transfersActive(activity, args.active, args.title, args.body, args.channel)
    shown(invoke, false)
  }

  @Command fun ring(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.parseArgs(BackgroundNoticeArgs::class.java)
    shown(invoke, engine()?.ring(args.accountId, args.callId ?: "", args.title, args.body,
      args.target, args.video, args.videoTitleHidden, args.callerName) == true)
  }

  /** A read here or on a sibling device: the conversation's notices go (owner decision 2026-11-21). */
  @Command fun dismissConversation(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.getArgs()
    dismissBackgroundNotice(activity, engine(), args.optString("accountId"), args.optString("tag"))
    shown(invoke, false)
  }

  @Command fun cancelRing(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.parseArgs(BackgroundNoticeArgs::class.java)
    args.callId?.let { engine()?.cancelRing(it) }
    shown(invoke, false)
  }
  @Command fun callEnded(invoke: Invoke) = activity.runOnUiThread {
    invoke.parseArgs(BackgroundNoticeArgs::class.java).callId?.let { LockedCallActivity.callEnded(it) }
    shown(invoke, false)
  }
  /** Rust's answer to Accept on the lock-screen call screen. */
  @Command fun answerResult(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.getArgs()
    args.optString("callId").takeIf { it.isNotEmpty() }?.let { LockedCallActivity.answerResult(it, args.optBoolean("ok", false)) }
    shown(invoke, false)
  }

  /** Rust's Lock setting, mirrored for the call screen to read when a ring starts. */
  @Command fun lockCalls(invoke: Invoke) {
    LockedCallActivity.setCallsRequireUnlock(activity, invoke.getArgs().optBoolean("requireUnlock", true))
    shown(invoke, false)
  }

  private val biometric by lazy { (activity as? androidx.fragment.app.FragmentActivity)?.let { AndroidBiometricEngine(it) } }
  private fun answer(invoke: Invoke, value: org.json.JSONObject) = invoke.resolve(JSObject(value.toString()))

  @Command fun biometricStatus(invoke: Invoke) = activity.runOnUiThread {
    answer(invoke, org.json.JSONObject().put("available", biometric?.available() == true))
  }
  @Command fun presenceStatus(invoke: Invoke) = activity.runOnUiThread {
    answer(invoke, org.json.JSONObject().put("available", biometric?.presenceAvailable() == true))
  }
  @Command fun presencePrompt(invoke: Invoke) = activity.runOnUiThread {
    val engine = biometric ?: run { answer(invoke, org.json.JSONObject().put("verified", false).put("error", "unavailable")); return@runOnUiThread }
    engine.presence(invoke.getArgs()) { answer(invoke, it) }
  }
  @Command fun biometricDelete(invoke: Invoke) = activity.runOnUiThread {
    biometric?.delete(invoke.getArgs().optString("alias")); shown(invoke, false)
  }
  @Command fun biometricWrap(invoke: Invoke) = activity.runOnUiThread {
    val engine = biometric ?: run { answer(invoke, org.json.JSONObject().put("error", "unavailable")); return@runOnUiThread }
    engine.wrap(invoke.getArgs()) { answer(invoke, it) }
  }
  @Command fun biometricUnwrap(invoke: Invoke) = activity.runOnUiThread {
    val engine = biometric ?: run { answer(invoke, org.json.JSONObject().put("error", "unavailable")); return@runOnUiThread }
    engine.unwrap(invoke.getArgs()) { answer(invoke, it) }
  }
}

/** Runs inside Rust's ordered UI command. No engine or receipt is needed to retract OS previews. */
internal fun dismissBackgroundNotice(context: android.content.Context, engine: AndroidNotificationEngine?,
    accountId: String, tag: String) {
  PushNoticePolicy.dismiss(tag, cancelAll = {
    context.getSystemService(android.app.NotificationManager::class.java).cancelAll()
    engine?.forgetWarmReceipts()
    ColdPushNotifications.clear(context)
  }) { engine?.dismissConversation(accountId, tag) }
}
