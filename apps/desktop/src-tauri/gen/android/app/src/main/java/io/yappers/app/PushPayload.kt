package io.yappers.app

/** The push is only a hint; mailbox admission authenticates every fetched item. */
internal object PushPayload {
    fun wakeClass(data: Map<String, String>, hasNotification: Boolean): Int? =
        if (hasNotification || data.keys != setOf("w")) null else when (data["w"]) {
            "1" -> 1
            "2" -> 2
            else -> null
        }
}
