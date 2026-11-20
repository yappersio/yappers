package io.yappers.app

/** The push is only a hint; mailbox admission authenticates every fetched item. */
internal object PushPayload {
    class Wake(val kind: Int, val tag: String?)

    /** A routed notice: its local label and the slot a tap opens. */
    class Routed(val label: String, val slot: String)

    /** `w` is the class; an optional `t` is a per-wake nonce and tag, 48 lowercase hex characters. */
    fun wake(data: Map<String, String>, hasNotification: Boolean): Wake? {
        if (hasNotification || data.keys.any { it != "w" && it != "t" }) return null
        val kind = when (data["w"]) {
            "1" -> 1
            "2" -> 2
            else -> return null
        }
        val tag = data["t"]?.takeIf(::isWakeTag)
        return Wake(kind, tag)
    }

    /** Whether `value` is a per-wake tag: a 16-byte nonce and an 8-byte tag in lowercase hex. */
    fun isWakeTag(value: String): Boolean =
        value.length == 48 && value.all { it in '0'..'9' || it in 'a'..'f' }

    /** Whether `value` is a slot: 16 lowercase hex characters. */
    fun isSlot(value: String): Boolean =
        value.length == 16 && value.all { it in '0'..'9' || it in 'a'..'f' }

    /**
     * Rust's routed answer: `\u0001<label>\u0002<slot>`. A malformed routed answer is null,
     * never the ordinary cold notice.
     */
    fun routedAnswer(answer: String): Routed? {
        if (!answer.startsWith('\u0001')) return null
        val rest = answer.substring(1)
        val separator = rest.indexOf('\u0002')
        if (separator < 0) return null
        val slot = rest.substring(separator + 1)
        if (!isSlot(slot)) return null
        return Routed(rest.substring(0, separator), slot)
    }
}
