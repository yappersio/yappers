package io.yappers.app

/** Notification choices that do not need an Android context, kept testable on the JVM. */
object PushNoticePolicy {
    internal const val RECEIPT_LIFETIME_MS = 24 * 60 * 60 * 1000L

    /** Keep the private dismissal key while Android still shows the message. */
    internal fun receiptExpiry(expires: Long, now: Long, systemTag: String, active: (String) -> Boolean): Long? =
        when {
            expires > now -> expires
            expires <= 0 || systemTag.isEmpty() || systemTag.startsWith("ring:") -> null
            active(systemTag) -> now + RECEIPT_LIFETIME_MS
            else -> null
        }

    /** The conversation key never leaves the private receipt. A notification
     * listener may see the system tag, so it must also be independent of the tap token. */
    internal data class WarmTag(
        val accountId: String,
        val conversation: String,
        val privacy: String,
        val systemTag: String = java.util.UUID.randomUUID().toString()
    ) {
        fun matches(account: String, key: String) = accountId == account && conversation == key
    }

    internal fun warmTag(
        accountId: String, warmTag: String?, targetTag: String?, token: String,
        privacy: String, previous: Sequence<WarmTag>, active: (String) -> Boolean
    ): WarmTag {
        val key = warmTag ?: targetTag ?: token
        val old = previous.firstOrNull { it.matches(accountId, key) && it.privacy == privacy }
        return old?.takeIf { active(it.systemTag) } ?: WarmTag(accountId, key, privacy)
    }

    /** Run the ordered native dismissal independently of how receipts are stored. */
    internal fun dismiss(tag: String, cancelAll: () -> Unit, dismissConversation: () -> Unit) {
        // Tap receipts expire. The OS can still be displaying their previews.
        if (tag == "warm:privacy-clear") cancelAll() else dismissConversation()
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
