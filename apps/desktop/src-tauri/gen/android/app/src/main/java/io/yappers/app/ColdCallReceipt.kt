package io.yappers.app

/** One local UI receipt, never a protocol call id or authority to join a call. */
internal data class ColdCallReceipt(val token: String, val issued: Long, val boot: Int, val pending: Boolean = false) {
    companion object { const val TTL_MS = 60_000L }
    fun remaining(candidate: String, now: Long, currentBoot: Int): Long {
        if (candidate != token || token.length != 36 || boot < 0 || boot != currentBoot || issued < 0 || now < issued) return 0
        return (TTL_MS - (now - issued)).coerceAtLeast(0)
    }
    fun accept(candidate: String, now: Long, currentBoot: Int): ColdCallReceipt? =
        if (!pending && remaining(candidate, now, currentBoot) > 0) copy(pending = true) else null
}
