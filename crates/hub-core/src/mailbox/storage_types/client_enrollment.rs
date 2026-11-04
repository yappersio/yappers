//! Durable later-store enrollment targets and exact device-held proposals.
use crate::mailbox::{
    bootstrap::SlotProposalBatch,
    ids::StoreId,
    mailbox_body,
    provisioning::AllocationCertificate,
    service::{Descriptor, StoreIntroduction},
};
use crate::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    ids::{AccountId, DeviceId},
};

mailbox_body! {
    /// One bounded real-path verification probe, persisted before network effects.
    ClientMailboxCheck, max=Self::STRUCTURAL_MAX_BYTES, ext=64, {
        /// Account whose root authorized the check.
        account: AccountId,
        /// Explicitly selected provider.
        store: StoreId,
        /// Device whose write and fresh reader must round trip.
        device: DeviceId,
        /// Current provider generation before this check.
        source_generation: u32,
        /// Exact desired provider configuration fingerprint.
        selection: [u8;32],
        /// Original check start, also its one-minute retry limit.
        started_at: u64,
        /// Last complete successful check time.
        checked_at: u64,
        /// One-use random challenge and operation identity.
        challenge: [u8;32],
        /// Deterministic test sealing seed.
        seed: [u8;32],
        /// Private grant registration tag.
        grant_tag: [u8;32],
        /// Private one-use WRITE key seed.
        write_seed: [u8;32],
        /// Provisional admission, without advertising it to friends.
        admission: Option<CanonicalBytes<ClientPendingEnrollment,4396>>,
        /// Existing roster or provisional roster containing only this checking slot.
        roster: Option<CanonicalBytes<crate::mailbox::provisioning::RootSlotRoster,11368>>,
        /// Exact immutable encrypted test copy; at most the 4 KiB class.
        copy: Option<CanonicalBytes<crate::mailbox::copy::Copy,278762>>,
        /// Six passed check bits, in UI order.
        passed: u8,
        /// Temporary grant cleanup remains pending after interrupted work.
        cleanup_pending: bool,
        /// Typed consent binds this exact check and desired selection.
        confirmed: bool,
        /// A successful fresh pre-publication check, distinct from the review's initial check.
        final_verification: bool,
        /// An old closed allocation must be closed again when its check ends.
        restore_closed: bool,
        /// Only this checking device's read slot receives the temporary copy.
        probe_slot: crate::mailbox::ids::SlotId,
    }
}

mailbox_body! {
    /// Restartable, paced per-friend ticket publication; no account move transaction record.
    ClientMailboxUpdate, max=192, ext=64, {
        /// Local issuing account.
        account: AccountId,
        /// Accepted friend whose own mailbox receives the update.
        peer: AccountId,
        /// Current root-controlled provider generation.
        generation: u32,
        /// Exact ticket artifact identity, selected once before composition.
        logical: crate::ids::DeliveryId,
        /// Stable sealing seed for resumable publication.
        seed: [u8;32],
        /// Stable original composition time.
        created_at: u64,
        /// Compact send is durably staged.
        staged: bool,
    }
}

mailbox_body! {
    /// Durable per-account ticket publication rate, including restart recovery.
    ClientMailboxUpdatePace, max=117, ext=64, {
        /// Local issuing account.
        account: AccountId,
        /// Current provider generation.
        generation: u32,
        /// Earliest time another friend's ticket may enter the send queue.
        next_at_ms: u64,
        /// Number of independently staged friend updates.
        staged: u32,
        /// At least one friend's own mailbox accepted this generation's update.
        published: bool,
    }
}

mailbox_body! {
    /// Root-owned verified target, excluded from ready placement until every required slot exists.
    ClientPendingEnrollment, max=4396, ext=64, {
        /// Local account initiating enrollment.
        account: AccountId,
        /// Independently configured service identity.
        store: StoreId,
        /// Exact verified service admission, binding the root-derived allocation.
        certificate: CanonicalBytes<AllocationCertificate,355>,
        /// Exact service descriptor verified at attended signup.
        descriptor: CanonicalBytes<Descriptor,2422>,
        /// Exact verified routing introduction, never a source of local trust.
        introduction: CanonicalBytes<StoreIntroduction,476>,
        /// Current devices still lacking independently verified slot proofs.
        missing: BoundedVec<DeviceId,32>,
    }
}
mailbox_body! {
    /// One bounded enrollment context's signed proofs, without root approval or slot seeds.
    ClientEnrollmentProposals, max=29361, ext=64, {
        /// Local owning account.
        account: AccountId,
        /// Target service, independently pinned before admission.
        store: StoreId,
        /// Hash of the exact allocation certificate; never interpreted as its contents.
        context: [u8;32],
        /// At most one exact signed batch per current device.
        proposals: BoundedVec<CanonicalBytes<SlotProposalBatch,911>,32>,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::CanonicalBody;
    #[test]
    fn enrollment_rows_reserve_full_ext_and_all_device_proofs() {
        assert_eq!(
            ClientPendingEnrollment::STRUCTURAL_MAX_BYTES,
            ClientPendingEnrollment::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientEnrollmentProposals::STRUCTURAL_MAX_BYTES,
            ClientEnrollmentProposals::MAX_BODY_BYTES
        );
    }
}
