package io.yappers.app

/** The push is only a hint; mailbox admission authenticates every fetched item. */
internal object PushPayload {
    class Wake(val kind: Int, val tag: String?)

    /** `w` is the class; an optional `t` is the slot route, 16 lowercase hex characters. */
    fun wake(data: Map<String, String>, hasNotification: Boolean): Wake? {
        if (hasNotification || data.keys.any { it != "w" && it != "t" }) return null
        val kind = when (data["w"]) {
            "1" -> 1
            "2" -> 2
            else -> return null
        }
        val tag = data["t"]?.takeIf { it.length == 16 && it.all { c -> c in "0123456789abcdef" } }
        return Wake(kind, tag)
    }
}
