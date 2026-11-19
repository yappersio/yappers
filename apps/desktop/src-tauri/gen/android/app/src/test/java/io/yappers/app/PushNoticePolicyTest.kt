package io.yappers.app

import org.junit.Assert.*
import org.junit.Test

class PushNoticePolicyTest {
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
}
