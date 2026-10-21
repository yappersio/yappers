package io.yappers.app

import org.junit.Assert.*
import org.junit.Test

class PushPayloadTest {
    @Test fun acceptsOnlyTheTwoDataOnlyHints() {
        assertEquals(1, PushPayload.wakeClass(mapOf("w" to "1"), false))
        assertEquals(2, PushPayload.wakeClass(mapOf("w" to "2"), false))
    }
    @Test fun ignoresNotificationAndContentPayloads() {
        assertNull(PushPayload.wakeClass(mapOf("w" to "1"), true))
        assertNull(PushPayload.wakeClass(mapOf("w" to "1", "body" to "secret"), false))
        for (value in listOf("", "0", "3", "CALL", " 1", "01"))
            assertNull(PushPayload.wakeClass(mapOf("w" to value), false))
        assertNull(PushPayload.wakeClass(emptyMap(), false))
    }
}
