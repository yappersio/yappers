package io.yappers.app

import org.junit.Assert.*
import org.junit.Test

class PushNoticePolicyTest {
    @Test fun anUnrelatedPostKeepsAnActiveMessageReceiptPastOneDay() {
        val day = 24 * 60 * 60 * 1000L
        val now = day + 1
        val active = setOf("friday")
        val kept = listOf("friday", "swiped", "ring:call").mapNotNull { tag ->
            PushNoticePolicy.receiptExpiry(day, now, tag) {
                assertFalse(it.startsWith("ring:"))
                it in active
            }?.let { tag to it }
        }.toMap()
        assertEquals(active, kept.keys)
        assertEquals(now + day, kept.getValue("friday"))
        assertEquals(now + day, PushNoticePolicy.receiptExpiry(now + day, now, "friday") {
            fail("unexpired receipts need no OS lookup")
            false
        })
    }

    @Test fun hiddenWarmNoticeKeepsBothIdsOutOfTheSystemTag() {
        val room = "ab".repeat(32)
        val channel = "cd".repeat(32)
        val key = "channel:$room/$channel"
        val named = PushNoticePolicy.warmTag("a", key, key, "initial", "visible", emptySequence()) { true }
        val hidden = PushNoticePolicy.warmTag("a", key, null, "tap-token", "hidden", sequenceOf(named)) { true }
        assertNotEquals(named.systemTag, hidden.systemTag)
        assertEquals(key, hidden.conversation)
        assertFalse(hidden.systemTag.contains(room))
        assertFalse(hidden.systemTag.contains(channel))
        assertNotEquals("tap-token", hidden.systemTag)
        val replacement = PushNoticePolicy.warmTag("a", key, null, "new-tap", "hidden", sequenceOf(hidden)) { it == hidden.systemTag }
        assertEquals(hidden.systemTag, replacement.systemTag)
        assertEquals(hidden.systemTag, listOf(replacement).single { it.matches("a", key) }.systemTag)
        assertNotEquals(hidden.systemTag,
            PushNoticePolicy.warmTag("b", key, null, "tap", "hidden", sequenceOf(hidden)) { true }.systemTag)
        assertNotEquals(hidden.systemTag,
            PushNoticePolicy.warmTag("a", key, null, "tap", "locked", sequenceOf(hidden)) { true }.systemTag)
        assertNotEquals(hidden.systemTag,
            PushNoticePolicy.warmTag("a", key, null, "tap", "hidden", emptySequence()) { true }.systemTag)
        assertNotEquals(hidden.systemTag,
            PushNoticePolicy.warmTag("a", key, null, "tap", "hidden", sequenceOf(hidden)) { false }.systemTag)
    }

    @Test fun privacyClearRetractsPreviewsEvenAfterReceiptExpiry() {
        val visible = mutableSetOf("missing", "expired", "other")
        val readable = listOf("other")
        PushNoticePolicy.dismiss("other", visible::clear) { visible.removeAll(readable) }
        assertEquals(setOf("missing", "expired"), visible)
        PushNoticePolicy.dismiss("warm:privacy-clear", visible::clear) { visible.removeAll(readable) }
        assertTrue(visible.isEmpty())
    }

    @Test fun aLaterRealMessageAlertsAgain() {
        assertFalse(PushNoticePolicy.onlyAlertOnce(null, false))
        assertTrue(PushNoticePolicy.onlyAlertOnce("ring", false))
        assertTrue(PushNoticePolicy.onlyAlertOnce(null, true))
    }

    @Test fun onlyTheGenericHintOpensTheNewestConversation() {
        assertTrue(PushNoticePolicy.opensNewest(null))
        assertFalse(PushNoticePolicy.opensNewest("0123456789abcdef"))
    }

    @Test fun aRoutedCallNoticeHasNoMessageBody() {
        assertEquals("", PushNoticePolicy.ROUTED_CALL_BODY)
    }

    /** M1: each account's notice and tap stand apart from the generic hint and from each other. */
    @Test fun eachRoutedSlotHasItsOwnNoticeAndTap() {
        val a = PushNoticePolicy.noticeId(940, "0123456789abcdef")
        val b = PushNoticePolicy.noticeId(940, "fedcba9876543210")
        assertEquals(940, PushNoticePolicy.noticeId(940, null))
        assertNotEquals(a, b)
        assertEquals(a, PushNoticePolicy.noticeId(940, "0123456789abcdef"))
        for (id in listOf(a, b)) assertTrue("clear of the small ids beside the base: $id", id >= 0x40000000)
    }

    /** M7: another app's bare intent carries no token, or a wrong one, and opens nothing. */
    @Test fun onlyTheAppsOwnTokenOpensTheNewestConversation() {
        assertTrue(PushNoticePolicy.tokenMatches("secret", "secret"))
        assertFalse(PushNoticePolicy.tokenMatches("secret", null))
        assertFalse(PushNoticePolicy.tokenMatches("secret", "guess"))
        assertFalse(PushNoticePolicy.tokenMatches(null, null))
        assertFalse(PushNoticePolicy.tokenMatches("", ""))
    }
}
