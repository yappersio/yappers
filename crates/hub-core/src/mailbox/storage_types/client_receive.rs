//! Client receive identities, per-store ACK work and isolated retry quarantine.
//! Rows describe local effects; they never substitute for authenticated evidence.

use crate::mailbox::{
    copy::{Copy, InnerKind},
    ids::{CopyId, StoreId},
    inbox::AckDisposition,
    mailbox_body,
    receipt::ReceiptState,
};
use crate::{
    codec::{CanonicalBytes, CanonicalShapeError},
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
};

crate::wire::open_u16_registry!(
    /// Durable per-store acknowledgement progress.
    ReceiveAckState { PENDING=0, ACKED=1, LIVE_HELD=2 }
);
crate::wire::open_u16_registry!(
    /// A receipt obligation never authorizes another receipt for itself.
    ReceiptIntentState { OWED=0, SENDING=1, SETTLED=2, EXPIRED=3 }
);
crate::wire::open_u16_registry!(
    /// Why exact encrypted custody is awaiting a separate bounded recovery turn. `NOT_DUE`
    /// content is dated past this device's clock skew and retries at its due time.
    QuarantineState { PENDING_KEYS=0, INTEGRITY_BLOCKED=1, UNSUPPORTED_AUTHORITY=2, NOT_DUE=3 }
);
macro_rules! registry_width { ($($ty:ty),+) => {$ (
    impl crate::codec::ValidateField for $ty {}
    impl crate::mailbox::limits::WireMaximum for $ty { const MAX:usize=3; }
)*}; }
registry_width!(ReceiveAckState, ReceiptIntentState, QuarantineState);

crate::codec::extensions! {
    /// Local holder evidence learned before a mailbox transport deadline exists.
    pub struct HeldIdentityExtensions {
        /// The packet arrived live; not_after is its finite duplicate-index horizon.
        4 => live_received: bool,
        /// The identity was received from `peer` and charged to that peer's share of the
        /// receive metadata, which its expiry gives back (MC-2).
        6 => peer_share: bool,
    }
}
crate::codec::extensions! {
    /// Local custody isolation and capped retry progress, without altering ciphertext.
    pub struct QuarantineExtensions {
        /// Locally derived grant owner; absent when authority is still missing.
        2 => peer: AccountId,
        /// Number of claimed PendingKeys retries; never reset by another observation.
        4 => attempts: u32,
        /// Initial evidence category charged for this immutable custody lifetime.
        6 => pool_kind: u16,
    }
}

mailbox_body! {
    /// Authenticated logical identity whose semantic effect is durably held.
    ClientHeldIdentity,max=237,ext=64,ext_type=HeldIdentityExtensions,{
        /// Receiving local account.
        account:AccountId,
        /// Authenticated sending account, never copied from an unverified header.
        peer:AccountId,
        /// Author-authenticated carrier identity.
        logical_id:DeliveryId,
        /// Immutable carrier revision.
        revision:u32,
        /// Packet, receipt or own-history kind authenticated before persistence.
        kind:InnerKind,
        /// Exact house packet identifier; receipt batches have no packet identity.
        packet_id:Option<PacketId>,
        /// BLAKE3 of the exact canonical authenticated artifact.
        artifact_hash:[u8;32],
        /// Original transport deadline, or the finite live-index horizon; never renewed by duplicates.
        not_after:u64,
        /// Corrected local admission time.
        received_at_ms:u64,
    };validate=|value:&ClientHeldIdentity| {
        if !matches!(value.kind,InnerKind::PACKET|InnerKind::OWN_HISTORY|InnerKind::RECEIPT) {
            return Err(CanonicalShapeError::unknown(value.kind.code()));
        }
        if value.packet_id.is_some() == (value.kind == InnerKind::RECEIPT) {
            return Err(CanonicalShapeError::new("receive packet identity does not match kind"));
        }
        if value.ext.live_received==Some(true) && value.kind!=InnerKind::PACKET {
            return Err(CanonicalShapeError::new("live holder kind scope"));
        }
        Ok(())
    }
}
mailbox_body! {
    /// Independent acknowledgement obligation for one authenticated store copy.
    ClientAckRow,max=193,ext=64,{
        /// Receiving account.
        account:AccountId,
        /// Store whose slot bit this acknowledgement may clear.
        store:StoreId,
        /// Exact copy identity at that store.
        copy_id:CopyId,
        /// Local authenticated identity commitment, or opaque artifact hash.
        identity:[u8;32],
        /// Original deadline, retained across ACK retries.
        not_after:u64,
        /// Stored, not-addressed, or rejected; only stored claims holding.
        disposition:AckDisposition,
        /// Unobserved live identity, pending disposition or confirmed acknowledgement.
        state:ReceiveAckState,
        /// A device omitted from the signed snapshot still needs sibling history.
        catchup_pending:bool,
    };validate=|value:&ClientAckRow| {
        if !value.state.is_known() {return Err(CanonicalShapeError::unknown(value.state.code()));}
        if !value.disposition.is_known() {return Err(CanonicalShapeError::unknown(value.disposition.code()));}
        Ok(())
    }
}
mailbox_body! {
    /// One exact delivered/read entry waiting for a bounded signed receipt batch.
    ClientReceiptIntent,max=239,ext=64,{
        /// Account issuing the receipt.
        account:AccountId,
        /// Original sender to which this receipt is owed.
        peer:AccountId,
        /// Authenticated logical message identity.
        logical_id:DeliveryId,
        /// Exact message revision.
        revision:u32,
        /// Delivered or read, with future states retained without interpretation.
        receipt_state:ReceiptState,
        /// Local device that accepted the message.
        device:DeviceId,
        /// Accepted device generation.
        generation:u32,
        /// Frozen batch deadline, zero until its first store attempt.
        not_after:u64,
        /// Original acknowledged message horizon, retained for duplicate suppression.
        source_not_after:u64,
        /// Corrected earliest send time after coalescing jitter.
        not_before_ms:u64,
        /// Durable obligation state.
        state:ReceiptIntentState,
        /// Frozen batch identity once materialized into an ordinary send intent.
        batch_id:Option<DeliveryId>,
    };validate=|value:&ClientReceiptIntent| {
        if !value.receipt_state.is_known() {return Err(CanonicalShapeError::unknown(value.receipt_state.code()));}
        if !value.state.is_known() {return Err(CanonicalShapeError::unknown(value.state.code()));}
        if value.generation==0 || (value.state==ReceiptIntentState::SENDING && value.batch_id.is_none()) {
            return Err(CanonicalShapeError::new("invalid receipt obligation"));
        }
        Ok(())
    }
}
mailbox_body! {
    /// Exact encrypted copy awaiting keys or authority, outside authenticated parking.
    ClientQuarantineRow,max=278905,ext=64,ext_type=QuarantineExtensions,{
        /// Receiving account.
        account:AccountId,
        /// Store that supplied this immutable copy.
        store:StoreId,
        /// Canonical encrypted body; retaining it does not authorize a stored ACK.
        copy:CanonicalBytes<Copy,278762>,
        /// Corrected first observation time.
        created_at_ms:u64,
        /// Separate bounded retry deadline; no retry loop inside a phone wake.
        next_retry_ms:u64,
        /// PendingKeys or an explicit recovery failure category.
        state:QuarantineState,
        /// House format level at the last interpretation attempt.
        format_level:u32,
    };validate=|value:&ClientQuarantineRow| {
        if !value.state.is_known() {return Err(CanonicalShapeError::unknown(value.state.code()));}
        Ok(())
    }
}
mailbox_body! {
    /// Fixed local pool counters updated in the same transaction as their rows.
    ClientReceiveUsage,max=79,ext=64,{
        /// Number of currently charged rows.
        rows:u32,
        /// Exact encoded key/value bytes charged to this pool.
        bytes:u64,
    }
}

mailbox_body! {
    /// Local receipt preference; disabling suppresses every outward receipt path.
    ClientReceiptPreference,max=97,ext=64,{
        /// Account whose signals are controlled.
        account:AccountId,
        /// Whether live and deferred delivered/read signals may be emitted.
        enabled:bool,
    }
}

mailbox_body! {
    /// Accepted exact receipt evidence with entries awaiting a newer local format.
    ClientReceiptEvidence,max=9969,ext=64,{
        /// Original sender and local account receiving the receipt.
        account:AccountId,
        /// Authenticated recipient account issuing the receipt.
        peer:AccountId,
        /// Exact signed batch; unknown entries retain their original bytes.
        receipt:CanonicalBytes<crate::mailbox::receipt::DeviceReceipt,5926>,
        /// Exact portable author evidence checked before custody was acknowledged.
        authority:CanonicalBytes<crate::mailbox::authority::OfflineAuthority,3896>,
        /// Original immutable transport horizon.
        not_after:u64,
        /// Last interpretation level; future entries are not retried in a hot loop.
        format_level:u32,
    }
}

#[cfg(test)]
mod tests;
