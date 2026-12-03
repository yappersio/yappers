//! Canonical local send state; these rows are never additional transport messages.
//! Exact Inner bytes live separately and every rewrite preserves E64 extensions.
use super::super::{
    copy::{CopyHeader, InnerKind},
    mailbox_body,
    ticket::StoreTicket,
};
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, CanonicalShapeError},
    ids::{AccountId, DeliveryId, DeviceId},
};

crate::wire::open_u16_registry!(
    /// Local transport work state, independent of visible positive delivery evidence.
    SendPhase { WAITING_TICKET=0, PENDING=1, HARD_PENDING=2, HARD_COMPLETE=3, CANCEL_PENDING=4, CANCELED=5, EXPIRED=6, PROTECTION_INCOMPLETE=7, FEATURE_UNAVAILABLE=8, INTEGRITY_BLOCKED=9 }
);
crate::wire::open_u16_registry!(
    /// Monotonic user-visible progress; storage never implies device persistence/read.
    DeliveryProgress { SENDING=0, SENT=1, DELIVERED=2, READ=3 }
);
impl crate::codec::ValidateField for SendPhase {}
impl crate::codec::ValidateField for DeliveryProgress {}
impl super::super::limits::WireMaximum for SendPhase {
    const MAX: usize = 3;
}
impl super::super::limits::WireMaximum for DeliveryProgress {
    const MAX: usize = 3;
}

/// At most four retired outer variants retain exact inputs and unresolved custody evidence.
///
/// bound: live -- prior variants waiting on custody; ones with no possible custody make room (R11).
pub const MAX_PRIOR_SEND_VARIANTS: usize = 4;

crate::codec::extensions! {
    /// Local interpreter capability marker, independent of frozen transport inputs.
    pub struct SendDestinationExtensions {
        /// Build format that refused these semantics; absent for non-format degradation.
        2 => unavailable_format: u32,
    }
}

crate::codec::extensions! {
    /// Durable local send ordering; unrelated signed/artifact extension bytes are unchanged.
    pub struct ClientSendExtensions {
        /// Standalone switch update, gated by this locally active provider generation.
        6 => mailbox_update: u32,
        /// Last signed provider replacement applied to this unsaved send.
        4 => provider_revision: u32,
        /// A ticket follow-up waits for this decision's positive custody or recipient evidence.
        2 => after_decision: DeliveryId,
    }
}

mailbox_body! {
    /// An earlier authorized outer variant; it shares the intent's complete frozen Inner.
    ClientSendVariant, max=431, ext=64, {
        /// Exact previous store capability including all signed optional fields.
        ticket: CanonicalBytes<StoreTicket, 207>,
        /// Exact previous header, deadline and extension region.
        header: CanonicalBytes<CopyHeader, 133>,
        /// Current known body-or-tombstone custody for this specific prior ID.
        committed: bool,
        /// Historical positive evidence is retained even after a later Gone.
        ever_committed: bool,
        /// A lost result still requires Status for this exact prior ID.
        uncertain: bool,
        /// Earliest bounded Status retry time.
        retry_at_ms: u64,
        /// Last successful Status observation for this exact prior ID.
        last_status_at_ms: u64,
    }
}

mailbox_body! {
    /// One device in the immutable packet recipient snapshot.
    ClientSendTarget, max=101, ext=64, {
        /// Certified target identity.
        device: DeviceId,
        /// Generation in the exact target snapshot.
        generation: u32,
    }; validate = |v: &ClientSendTarget| if v.generation == 0 { Err(CanonicalShapeError::new("zero target generation")) } else { Ok(()) }
}
mailbox_body! {
    /// One named store's frozen input and independently observed custody evidence.
    ClientSendDestination, max=2182, ext=64, ext_type=SendDestinationExtensions, {
        /// Exact installed store capability frozen for this intent.
        ticket: CanonicalBytes<StoreTicket, 207>,
        /// Present after materialization; immutable header including original deadline.
        header: Option<CanonicalBytes<CopyHeader, 133>>,
        /// Last understood status of this copy while hard work remains open.
        committed: bool,
        /// Historical positive custody evidence; a later Gone never erases Sent.
        ever_committed: bool,
        /// A transmission lost its response and requires Status or identical PUT.
        uncertain: bool,
        /// This destination has unsupported semantics and must not hot retry.
        unavailable: bool,
        /// Earliest bounded retry time in corrected milliseconds.
        retry_at_ms: u64,
        /// Last successful custody recheck; hard work checks every six hours.
        last_status_at_ms: u64,
        /// Last observed message-image identity; changes trigger reconciliation.
        incarnation: [u8; 16],
        /// Earlier exact outer variants; capacity refuses another without dropping evidence.
        prior: BoundedVec<CanonicalBytes<ClientSendVariant, 431>, MAX_PRIOR_SEND_VARIANTS>,
    }
}
mailbox_body! {
    /// Compact send intent and evidence; complete frozen Inner bytes are a separate row.
    ClientSendRow, max=Self::STRUCTURAL_MAX_BYTES, ext=64, ext_type=ClientSendExtensions, {
        /// Account owning this local work.
        account: AccountId,
        /// Intended peer, or this account for own history.
        peer: AccountId,
        /// Immutable transport logical identity.
        logical_id: DeliveryId,
        /// Immutable artifact revision.
        revision: u32,
        /// Packet, receipt, own-history or ticket-control artifact kind.
        kind: InnerKind,
        /// Existing semantic history identity, distinct from an own-history carrier ID.
        semantic_id: DeliveryId,
        /// Source revision used to refuse stale top-up candidates.
        source_revision: u64,
        /// Original composition/history timestamp, never renewed on retry.
        created_at_ms: u64,
        /// Per-intent deterministic outer sealing seed; never log this value.
        intent_seed: [u8; 32],
        /// Exact sealed artifact hash; zero is allowed only before first materialization.
        artifact_hash: [u8; 32],
        /// Exact recipient snapshot identity; changes require a distinct transport intent.
        target_manifest: [u8; 32],
        /// Frozen ordered device/generation target snapshot.
        targets: BoundedVec<CanonicalBytes<ClientSendTarget, 101>, 32>,
        /// Authenticated target persistence bits, never populated from store status.
        confirmed_targets: u32,
        /// Named destinations in primary then optional secondary order.
        destinations: BoundedVec<CanonicalBytes<ClientSendDestination, 2182>, 2>,
        /// Internal transport state, independently terminal from visible progress.
        phase: SendPhase,
        /// Sending, Sent, Delivered or Read, monotonic across retries and expiry.
        progress: DeliveryProgress,
        /// Latched completion; later store failures cannot reopen hard work.
        hard_complete: bool,
        /// Bounded soft work bits: primary bit zero, secondary bit one.
        soft_pending: u8,
        /// Whether supplied positive device signals are permitted evidence for this intent.
        receipts_allowed: bool,
        /// Intrinsic artifact expiry, if any, capped into the first storage deadline.
        intrinsic_expiry_ms: Option<u64>,
        /// Deadline fixed atomically with the first full Inner materialization.
        not_after: Option<u64>,
        /// BLAKE3 of the complete persisted canonical Inner, including authority and ext.
        inner_hash: Option<[u8; 32]>,
        /// Reserved metadata bytes including bounded future evidence-state growth.
        metadata_reservation: u32,
        /// Monotonic local compare-and-set version, unrelated to artifact revision.
        generation: u64,
        /// Earliest work time for the bounded due index.
        due_at_ms: u64,
    }; validate = validate_send
}
impl ClientSendDestination {
    /// Whether this destination retains custody of the current or an earlier authorized ID.
    pub fn has_custody(&self) -> Result<bool, crate::codec::CanonicalWireError> {
        self.prior
            .as_slice()
            .iter()
            .try_fold(self.committed, |held, prior| {
                Ok(held | prior.decode()?.committed)
            })
    }
    /// Whether any current or earlier outer attempt still has a lost result to resolve.
    pub fn has_uncertainty(&self) -> Result<bool, crate::codec::CanonicalWireError> {
        self.prior
            .as_slice()
            .iter()
            .try_fold(self.uncertain, |held, prior| {
                Ok(held | prior.decode()?.uncertain)
            })
    }
}
mailbox_body! {
    /// Separate frozen-body and compact-metadata pool accounting.
    ClientSendUsage, max=94, ext=64, {
        /// Exact staged own packet or complete Inner bytes, sharing one bounded pool.
        frozen_bytes: u64,
        /// Materialized packet/Inner identities, at most 4,096; replacement keeps one item.
        frozen_items: u32,
        /// Metadata rows and both bounded index key/value charges.
        metadata_bytes: u64,
        /// Compact intent count, bounded by metadata bytes rather than body materialization.
        metadata_items: u32,
    }
}
fn validate_send(v: &ClientSendRow) -> Result<(), CanonicalShapeError> {
    if !v.phase.is_known() {
        return Err(CanonicalShapeError::unknown(v.phase.code()));
    }
    if !v.progress.is_known() {
        return Err(CanonicalShapeError::unknown(v.progress.code()));
    }
    if !v.kind.is_known() {
        return Err(CanonicalShapeError::unknown(v.kind.code()));
    }
    let target_mask = if v.targets.len() == 32 {
        u32::MAX
    } else {
        (1_u32 << v.targets.len()) - 1
    };
    if v.generation == 0
        || v.confirmed_targets & !target_mask != 0
        || v.soft_pending
            > if v.destinations.is_empty() {
                1
            } else {
                (1_u8 << v.destinations.len()) - 1
            }
        || v.not_after.is_some() != v.inner_hash.is_some()
        || (v.inner_hash.is_some() && v.destinations.is_empty())
    {
        return Err(CanonicalShapeError::new("invalid compact send state"));
    }
    let mut target_order = None;
    for target in v.targets.as_slice() {
        let t = target
            .decode()
            .map_err(super::super::validation::child_error)?;
        let key = (t.device, t.generation);
        if target_order.is_some_and(|last| last >= key) {
            return Err(CanonicalShapeError::new("unordered target snapshot"));
        }
        target_order = Some(key);
    }
    let mut stores = std::collections::BTreeSet::new();
    for destination in v.destinations.as_slice() {
        let d = destination
            .decode()
            .map_err(super::super::validation::child_error)?;
        let t = d
            .ticket
            .decode()
            .map_err(super::super::validation::child_error)?;
        if !stores.insert(t.store_id) || d.header.is_some() != v.inner_hash.is_some() {
            return Err(CanonicalShapeError::new("inconsistent frozen destination"));
        }
        if let Some(h) = d.header {
            let h = h.decode().map_err(super::super::validation::child_error)?;
            if Some(h.not_after) != v.not_after || h.epoch != t.epoch || h.grant_id != t.grant_id {
                return Err(CanonicalShapeError::new(
                    "frozen header differs from ticket",
                ));
            }
        }
        let mut previous_epoch = None;
        for prior in d.prior.as_slice() {
            let prior = prior
                .decode()
                .map_err(super::super::validation::child_error)?;
            let ticket = prior
                .ticket
                .decode()
                .map_err(super::super::validation::child_error)?;
            let header = prior
                .header
                .decode()
                .map_err(super::super::validation::child_error)?;
            if ticket.store_id != t.store_id
                || header.grant_id != ticket.grant_id
                || header.epoch != ticket.epoch
                || Some(header.not_after) != v.not_after
                || ticket.epoch >= t.epoch
                || previous_epoch.is_some_and(|epoch| epoch >= ticket.epoch)
            {
                return Err(CanonicalShapeError::new(
                    "inconsistent previous outer variant",
                ));
            }
            previous_epoch = Some(ticket.epoch);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
