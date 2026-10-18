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
  var target: String? = null; var callId: String? = null
}

/** What `background_notify.rs` decided while the webview is paused (#3); Rust calls only. */
@TauriPlugin
class AndroidBackgroundPlugin(private val activity: Activity) : Plugin(activity) {
  private fun engine() = (activity as? MainActivity)?.notifications()
  private fun shown(invoke: Invoke, value: Boolean) = invoke.resolve(JSObject().apply { put("shown", value) })

  @Command fun notify(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.parseArgs(BackgroundNoticeArgs::class.java)
    shown(invoke, engine()?.showBackground(args.accountId, args.title, args.body, args.target) == true)
  }

  @Command fun ring(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.parseArgs(BackgroundNoticeArgs::class.java)
    shown(invoke, engine()?.ring(args.accountId, args.callId ?: "", args.title, args.body, args.target) == true)
  }

  @Command fun cancelRing(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.parseArgs(BackgroundNoticeArgs::class.java)
    args.callId?.let { engine()?.cancelRing(it) }
    shown(invoke, false)
  }
}
