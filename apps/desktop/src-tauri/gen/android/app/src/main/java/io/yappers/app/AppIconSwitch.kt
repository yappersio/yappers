package io.yappers.app

import android.app.Activity
import android.content.ComponentName
import android.content.pm.PackageManager

/** Applies [AppIconAliases.plan] to the package manager without killing the app. */
object AppIconSwitch {
  fun apply(activity: Activity, look: String?) {
    val packageName = activity.packageName
    for ((alias, enabled) in AppIconAliases.plan(look)) {
      activity.packageManager.setComponentEnabledSetting(
        ComponentName(packageName, "$packageName.$alias"),
        if (enabled) PackageManager.COMPONENT_ENABLED_STATE_ENABLED
        else PackageManager.COMPONENT_ENABLED_STATE_DISABLED,
        PackageManager.DONT_KILL_APP,
      )
    }
  }
}
