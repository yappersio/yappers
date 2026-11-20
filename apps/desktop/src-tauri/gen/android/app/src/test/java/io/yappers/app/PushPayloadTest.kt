package io.yappers.app

import org.junit.Assert.*
import org.junit.Test

class PushPayloadTest {
    @Test fun acceptsOnlyTheTwoDataOnlyHints() {
        assertEquals(1, PushPayload.wake(mapOf("w" to "1"), false)?.kind)
        assertEquals(2, PushPayload.wake(mapOf("w" to "2"), false)?.kind)
    }
    @Test fun carriesAValidWakeTagAndIgnoresAnInvalidOne() {
        val tag = "0123456789abcdef0123456789abcdef0123456789abcdef"
        assertEquals(tag, PushPayload.wake(mapOf("w" to "1", "t" to tag), false)?.tag)
        assertNull(PushPayload.wake(mapOf("w" to "1", "t" to tag.uppercase()), false)?.tag)
        assertNull(PushPayload.wake(mapOf("w" to "1", "t" to "0123456789abcdef"), false)?.tag)
        assertNull(PushPayload.wake(mapOf("w" to "1", "t" to "short"), false)?.tag)
    }
    @Test fun ignoresNotificationAndContentPayloads() {
        assertNull(PushPayload.wake(mapOf("w" to "1"), true))
        assertNull(PushPayload.wake(mapOf("w" to "1", "body" to "secret"), false))
        for (value in listOf("", "0", "3", "CALL", " 1", "01"))
            assertNull(PushPayload.wake(mapOf("w" to value), false))
        assertNull(PushPayload.wake(emptyMap(), false))
    }
    @Test fun readsARoutedAnswerWithItsLabelAndSlot() {
        val slot = "0123456789abcdef"
        val routed = PushPayload.routedAnswer("\u0001Work\u0002$slot")
        assertEquals("Work", routed?.label)
        assertEquals(slot, routed?.slot)
        assertEquals("", PushPayload.routedAnswer("\u0001\u0002$slot")?.label)
    }
    @Test fun refusesAMalformedRoutedAnswer() {
        val slot = "0123456789abcdef"
        assertNull(PushPayload.routedAnswer(""))
        assertNull(PushPayload.routedAnswer("plain label"))
        assertNull(PushPayload.routedAnswer("\u0001Work"))
        assertNull(PushPayload.routedAnswer("\u0001Work\u0002short"))
        assertNull(PushPayload.routedAnswer("\u0001Work\u0002${slot.uppercase()}"))
    }
}
