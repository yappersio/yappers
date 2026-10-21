package io.yappers.app

import org.junit.Assert.*
import org.junit.Test

class ColdCallReceiptTest {
    private val token = "01234567-89ab-cdef-0123-456789abcdef"
    @Test fun onlyAnUnexpiredSameBootReceiptCanAdvanceOnce() {
        val ring = ColdCallReceipt(token, 100, 3)
        assertEquals(60_000L, ring.remaining(token, 100, 3))
        assertEquals(1L, ring.remaining(token, 60_099, 3))
        assertNotNull(ring.accept(token, 101, 3))
        assertNull(ring.accept(token, 101, 3)!!.accept(token, 102, 3))
    }
    @Test fun forgedExpiredRebootedAndClockRollbackReceiptsFailClosed() {
        val ring = ColdCallReceipt(token, 100, 3)
        assertNull(ring.accept("another", 101, 3))
        assertNull(ring.accept(token, 60_100, 3))
        assertNull(ring.accept(token, 101, 4))
        assertNull(ring.accept(token, 99, 3))
        assertNull(ColdCallReceipt(token, -1, 3).accept(token, 100, 3))
        assertNull(ColdCallReceipt(token, 0, -1).accept(token, 100, -1))
        assertEquals(0L, ring.remaining(token, Long.MAX_VALUE, 3))
    }
}
