package io.yappers.app

import org.junit.Assert.*
import org.junit.Test

class TransferServiceGateTest {
    /** M2: a transfer that ends before the service started never stops it from outside. */
    @Test fun aStopWhileTheStartIsPendingIsLeftToTheService() {
        val gate = TransferServiceGate()
        assertTrue(gate.starting())
        assertFalse("the start still owes startForeground", gate.mayStop())
        assertFalse("the service stops itself once started", gate.started(false))
        assertTrue(gate.mayStop())
    }

    @Test fun aRunningServiceStopsFromOutsideAndAStartOnItsWayCoversTheNext() {
        val gate = TransferServiceGate()
        assertTrue(gate.starting())
        assertFalse(gate.starting())
        assertTrue(gate.started(true))
        assertTrue(gate.mayStop())
        assertTrue(gate.starting())
    }

    @Test fun aRefusedStartOwesNothing() {
        val gate = TransferServiceGate()
        assertTrue(gate.starting())
        gate.startFailed()
        assertTrue(gate.mayStop())
        assertTrue(gate.starting())
    }
}
