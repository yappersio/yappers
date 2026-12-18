package io.yappers.app

import org.junit.Assert.*
import org.junit.Test

class PushNoticePolicyTest {
    @Test fun hiddenWarmNoticeKeepsBothIdsOutOfTheSystemTag() {
        val room = "ab".repeat(32)
        val channel = "cd".repeat(32)
        val key = "channel:$room/$channel"
        val hidden = PushNoticePolicy.warmTag(key, null, "tap-token")
        assertEquals(key, hidden.conversation)
        assertFalse(hidden.systemTag.contains(room))
        assertFalse(hidden.systemTag.contains(channel))
        assertNotEquals("tap-token", hidden.systemTag)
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
