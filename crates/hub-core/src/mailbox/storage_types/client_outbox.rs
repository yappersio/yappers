//! Local house outbox metadata retains retry/history identity independently of
//! current mailbox send intents. This is a stored body, never a transport frame.
use crate::{
    codec::CanonicalShapeError,
    ids::{AccountId, DeviceId},
    mailbox::mailbox_body,
};

/// Metadata body format. Baseline 1 includes the queue sequence the pending index orders a
/// route by; any other value is another build's row.
pub const OUTBOX_METADATA_VERSION: u16 = 1;

crate::codec::extensions! {
    /// Optional house outbox metadata fields; every one is ignorable.
    pub struct HouseOutboxMetadataExtensions {
        /// Never-brick R4 (hostile audit of land/c2): a delivery given up as not delivered
        /// keeps one digest of its given-up revision's packet id and recipient manifest id,
        /// which a late receipt must name exactly.
        4 => given_up: [u8; 32],
    }
}

mailbox_body! {
    /// Current house outbox metadata; custody belongs only to ClientSendRow.
    HouseOutboxMetadata, max=256, ext=64, ext_type=HouseOutboxMetadataExtensions, {
        /// Exact local body discriminator, currently 1; no retired-layout reader.
        version: u16,
        /// Open local state: 1 pending, 2 delivered, 3 canceled, 4 expired, 5 dead letter.
        state: u16,
        /// Account that composed the immutable packet identity.
        account: AccountId,
        /// Author device recorded by the house outbox allocator.
        device: DeviceId,
        /// Author device generation; repository validation requires nonzero.
        device_generation: u32,
        /// Intended recipient account.
        peer: AccountId,
        /// Current immutable transport revision.
        active_revision: u32,
        /// Original composition timestamp, in corrected milliseconds.
        created_at_ms: u64,
        /// When this device queued it, by the outbox queue clock (a jump-bounded clock kept
        /// across restarts): what the undelivered give-up measures its age from.
        queued_at_ms: u64,
        /// The sender allocator's sequence when the delivery was queued; later revisions keep it,
        /// so a route's pending deliveries leave in the order they were queued.
        queue_seq: u64,
        /// Number of retained house retry observations.
        attempt_count: u32,
        /// Earliest house retry time, in corrected milliseconds.
        next_retry_at_ms: u64,
        /// Exact currently retained envelope bytes, zero after terminal retirement.
        envelope_bytes: u64,
        /// Last house attempt timestamp, absent before the first attempt.
        last_attempt_at_ms: Option<u64>,
        /// House terminal timestamp, absent while pending.
        terminal_at_ms: Option<u64>,
    }; validate = |value: &HouseOutboxMetadata| {
        if value.version != OUTBOX_METADATA_VERSION {
            return Err(CanonicalShapeError::new("unsupported house outbox metadata layout"));
        }
        if !(1..=5).contains(&value.state) {
            return Err(CanonicalShapeError::unknown(value.state));
        }
        Ok(())
    }
}
