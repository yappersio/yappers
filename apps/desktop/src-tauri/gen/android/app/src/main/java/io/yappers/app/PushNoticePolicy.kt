package io.yappers.app

/** Notification choices that do not need an Android context, kept testable on the JVM. */
object PushNoticePolicy {
    /**
     * One notice per conversation is updated in place. A later real message must alert again;
     * only a call ring (one notice) and a silent catch-up stay quiet on update.
     */
    fun onlyAlertOnce(call: String?, silent: Boolean): Boolean = call != null || silent

    /** A tap queues the newest conversation only for the generic message hint, never a routed slot. */
    fun opensNewest(slot: String?): Boolean = slot == null

    /** A routed call is not a message: its notice carries no "New message" body. */
    const val ROUTED_CALL_BODY: String = ""
}
