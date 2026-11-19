package io.yappers.app

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
internal class AppIconArgs {
  var look: String? = null
}

/** `set_app_icon` from Rust: switches the one enabled launcher alias. */
@TauriPlugin
class AndroidAppIconPlugin(private val activity: Activity) : Plugin(activity) {
  @Command fun setAppIcon(invoke: Invoke) = activity.runOnUiThread {
    AppIconSwitch.apply(activity, invoke.parseArgs(AppIconArgs::class.java).look)
    invoke.resolve(JSObject())
  }
}
