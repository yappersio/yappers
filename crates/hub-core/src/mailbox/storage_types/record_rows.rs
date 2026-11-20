//! Canonical record publication bookkeeping; encrypted pages remain exact opaque bytes.
//! Reservation charges use 1,024 bytes per record plus 64 bytes per declared page,
//! in addition to the immutable ciphertext total; physical headroom is separate.

use super::super::{mailbox_body, records::RecordHead};
use crate::codec::{CanonicalBytes, CanonicalShapeError};

crate::wire::open_u16_registry!(
    /// Durable record lifecycle; unknown states never expose readable pages.
    StoredRecordState { CURRENT = 0, RETIRED = 1, DELETING = 2 }
);
impl crate::codec::ValidateField for StoredRecordState {}
impl super::super::limits::WireMaximum for StoredRecordState {
    const MAX: usize = 3;
}

mailbox_body! {
    /// Per-allocation/kind current and candidate pointers with charged usage.
    RecordPointerRow, max=160, ext=64, {
        /// Protected complete record, absent before the first activation.
        current: Option<[u8;32]>,
        /// Sole incomplete publication for this allocation and kind.
        candidate: Option<[u8;32]>,
        /// Durable monotonic ordering for authority supersession and eviction.
        supersession_sequence: u64,
        /// Charged current, candidate, retired and not-yet-reclaimed garbage bytes.
        charged_bytes: u64,
        /// Charged complete readable records, excluding candidates and garbage.
        steady_bytes: u64,
    }
}
mailbox_body! {
    /// Exact candidate commitment, reservation and restart-safe page progress.
    CandidateRecordRow, max=402, ext=64, {
        /// Exact slot-signed commitment shared by every page.
        head: CanonicalBytes<RecordHead,296>,
        /// Last admission of a new page; duplicates do not renew stall lifetime.
        last_progress_ms: u64,
        /// Distinct inserted pages, never incremented by identical retries.
        received_pages: u32,
        /// Sum of distinct inserted ciphertext page lengths.
        received_bytes: u64,
        /// Full declared ciphertext plus modeled head/page metadata reservation.
        reserved_charge: u64,
        /// Frozen owner request for previous authority retirement; zero uses the floor.
        retire_previous_day: u32,
    }
}
mailbox_body! {
    /// A completed or deleting record's exact public head and private charge.
    StoredRecordRow, max=375, ext=64, {
        /// Exact complete publication commitment; unchanged while retired/deleting.
        head: CanonicalBytes<RecordHead,296>,
        /// Open lifecycle: 0 current, 1 retired authority, 2 deleting/inaccessible.
        state: StoredRecordState,
        /// Charged immutable ciphertext and modeled record metadata.
        charged_bytes: u64,
    }; validate = |value:&StoredRecordRow| {
        if !value.state.is_known() { Err(CanonicalShapeError::unknown(value.state.code())) } else { Ok(()) }
    }
}
mailbox_body! {
    /// Bounded deletion progress; reservations remain charged until reclamation.
    RecordGcRow, max=79, ext=64, {
        /// Unreleased ciphertext/metadata reservation of a retired complete record.
        remaining_charge: u64,
        /// Smallest page index not yet examined by the cleanup cursor.
        next_page: u32,
    }
}

mailbox_body! {
    /// Fair restart-safe scan hints for bounded candidate and retirement maintenance.
    RecordMaintenanceCursor, max=268, ext=64, {
        /// Last scanned allocation/kind/record key; absent starts or wraps the scan.
        candidate_after: Option<crate::bounded::BoundedBytes<66>>,
        /// Last scanned private retirement key; absent starts or wraps the scan.
        retired_after: Option<crate::bounded::BoundedBytes<66>>,
        /// Last serviced garbage record, for round-robin page reclamation.
        gc_after: Option<crate::bounded::BoundedBytes<66>>,
    }
}

#[cfg(test)]
mod tests {
    //! Every private record boundary keeps explicit E64 structural headroom.
    use super::*;
    use crate::codec::CanonicalBody;

    #[test]
    fn record_row_maxima_include_their_complete_extension_regions() {
        macro_rules! check { ($($ty:ty),*) => {$(
            assert_eq!(<$ty>::STRUCTURAL_MAX_BYTES, <$ty>::MAX_BODY_BYTES);
            assert_eq!(<$ty>::MAX_EXTENSION_BYTES,64);
        )*}; }
        check!(
            RecordPointerRow,
            CandidateRecordRow,
            StoredRecordRow,
            RecordGcRow,
            RecordMaintenanceCursor
        );
    }
}
