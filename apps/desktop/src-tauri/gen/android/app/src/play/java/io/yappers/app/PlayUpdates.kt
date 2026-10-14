package io.yappers.app

import org.json.JSONObject

/** Play owns updates. The APK downloader and installer are excluded from this build. */
class AndroidUpdateEngine(activity: MainActivity) {
  fun handle(method: String, args: JSONObject, reply: (JSONObject) -> Unit): Boolean {
    if (!method.startsWith("updates.")) return false
    reply(JSONObject().put("ok", false).put("error", "updates_managed_by_play"))
    return true
  }
  fun close() {}
}
