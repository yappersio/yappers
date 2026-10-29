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
