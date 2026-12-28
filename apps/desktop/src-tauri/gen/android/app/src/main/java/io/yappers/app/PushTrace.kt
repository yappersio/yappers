package io.yappers.app

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

/**
 * Cold call push outcomes kept for the next app start's exported log: wall time and one closed
 * outcome code only, never a token, slot, label or account.
 */
internal object PushTrace {
    private const val KEY = "pushTraces"
    private const val LIMIT = 16
    private val OUTCOMES = setOf(
        "disabled",
        "ignored_payload",
        "handled_live",
        "routed_invalid",
        "invalid_wake",
        "push_off",
        "notifications_off",
        "do_not_disturb",
        "permission_missing",
        "notifications_blocked",
        "channel_blocked",
        "receipt_failed",
        "shown",
        "shown_plain",
        "notify_denied",
        "notify_failed",
    )

    private fun prefs(c: Context) = c.getSharedPreferences("hub-native-notifications", Context.MODE_PRIVATE)

    @Synchronized
    fun record(c: Context, outcome: String, at: Long = System.currentTimeMillis()) {
        val token = outcome.takeIf { it in OUTCOMES } ?: "notify_failed"
        val traces = try {
            JSONArray(prefs(c).getString(KEY, "[]"))
        } catch (_: Exception) {
            JSONArray()
        }
        val kept = JSONArray()
        for (index in maxOf(0, traces.length() - (LIMIT - 1)) until traces.length()) {
            val entry = traces.optJSONObject(index) ?: continue
            val old = entry.optString("outcome", "")
            if (old in OUTCOMES) kept.put(JSONObject().put("at", entry.optLong("at")).put("outcome", old))
        }
        kept.put(JSONObject().put("at", at).put("outcome", token))
        prefs(c).edit().putString(KEY, kept.toString()).commit()
    }

    @Synchronized
    fun consume(c: Context): JSONArray {
        val traces = try {
            JSONArray(prefs(c).getString(KEY, "[]"))
        } catch (_: Exception) {
            JSONArray()
        }
        prefs(c).edit().remove(KEY).commit()
        return traces
    }
}
