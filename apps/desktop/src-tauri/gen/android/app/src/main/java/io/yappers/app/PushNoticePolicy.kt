package io.yappers.app

/** Notification choices that do not need an Android context, kept testable on the JVM. */
object PushNoticePolicy {
    /** Run the ordered native dismissal independently of how receipts are stored. */
    internal fun <T> dismiss(tag: String, matching: List<T>, cancel: (T) -> Unit, cancelAll: () -> Unit) {
        matching.forEach(cancel)
    }

    /**
     * One notice per conversation is updated in place. A later real message must alert again;
     * only a call ring (one notice) and a silent catch-up stay quiet on update.
     */
    fun onlyAlertOnce(call: String?, silent: Boolean): Boolean = call != null || silent

    /** A tap queues the newest conversation only for the generic message hint, never a routed slot. */
    fun opensNewest(slot: String?): Boolean = slot == null

    /** A routed call is not a message: its notice carries no "New message" body. */
    const val ROUTED_CALL_BODY: String = ""

    /**
     * The notification id and tap request code of a cold notice. The generic hint keeps [base];
     * each routed slot has its own, far from the small ids beside [base], so one account's
     * notice never replaces another's or rewrites the slot its tap opens (M1).
     */
    fun noticeId(base: Int, slot: String?): Int =
        if (slot == null) base else (slot.hashCode() and 0x3FFFFFFF) or 0x40000000

    /** A cold notice's tap counts only with the token this app put in it (M7). */
    fun tokenMatches(expected: String?, presented: String?): Boolean =
        !expected.isNullOrEmpty() && presented != null &&
            java.security.MessageDigest.isEqual(expected.toByteArray(), presented.toByteArray())
}
