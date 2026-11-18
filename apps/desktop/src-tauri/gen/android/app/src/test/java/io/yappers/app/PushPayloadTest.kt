package io.yappers.app

import org.junit.Assert.*
import org.junit.Test

class PushPayloadTest {
    @Test fun acceptsOnlyTheTwoDataOnlyHints() {
        assertEquals(1, PushPayload.wake(mapOf("w" to "1"), false)?.kind)
        assertEquals(2, PushPayload.wake(mapOf("w" to "2"), false)?.kind)
    }
    @Test fun carriesAValidSlotTagAndIgnoresAnInvalidOne() {
        val tag = "0123456789abcdef"
        assertEquals(tag, PushPayload.wake(mapOf("w" to "1", "t" to tag), false)?.tag)
        assertNull(PushPayload.wake(mapOf("w" to "1", "t" to "0123456789ABCDEF"), false)?.tag)
        assertNull(PushPayload.wake(mapOf("w" to "1", "t" to "short"), false)?.tag)
    }
    @Test fun ignoresNotificationAndContentPayloads() {
        assertNull(PushPayload.wake(mapOf("w" to "1"), true))
        assertNull(PushPayload.wake(mapOf("w" to "1", "body" to "secret"), false))
        for (value in listOf("", "0", "3", "CALL", " 1", "01"))
            assertNull(PushPayload.wake(mapOf("w" to value), false))
        assertNull(PushPayload.wake(emptyMap(), false))
    }
}
