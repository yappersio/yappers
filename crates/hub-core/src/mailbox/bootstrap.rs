//! Slot possession proposals and the small activation-ready pairing fragment.

use crate::{
    bounded::BoundedVec,
    codec::CanonicalShapeError,
    ids::{AccountId, DeviceId},
    wire::Ed25519Signature,
};

use super::authority::AuthorityLocator;
use super::ids::AllocationId;
use super::ids::SlotId;
use super::ids::StoreId;
use super::mailbox_body;
use super::provisioning::RootSlotRoster;
use super::request::RequestBootstrap;
use super::ticket::DeviceCertificate;
use crate::codec::CanonicalBytes;

/// Maximum advisory pairing targets and their corresponding slot proposals.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_PAIRING_SLOT_TARGETS: usize = 3;

mailbox_body! {
    /// Advisory allocation target inside the authenticated pairing challenge.
    PairingSlotTarget, max = 112, ext = 64, {
        /// Stable store whose root-signed current roster supplied this target.
        store_id: StoreId,
        /// Seed-derived allocation; only root may approve the resulting slot.
        allocation: AllocationId,
    }; retain_unknown = true
}

crate::wire::open_u16_registry!(
    /// Device slot proposal context, preventing cross-purpose replay.
    SlotProposalPurpose { PAIRING = 0, ENROLLMENT = 1 }
);
impl crate::codec::ValidateField for SlotProposalPurpose {}

mailbox_body! {
    /// Device-created slot verifier with proof of the device-held slot key.
    SlotProposal, max = 224, ext = 64, {
        /// Store in which the slot is being enrolled.
        store_id: StoreId,
        /// Seed-derived allocation to which the slot belongs.
        allocation: AllocationId,
        /// Store-scoped slot identity derived from its verification key.
        slot: SlotId,
        /// Slot verification key; the root never receives its seed.
        slot_key: [u8; 32],
        /// Slot-key signature binding the proposal and batch context.
        slot_signature: Ed25519Signature,
    }; signature = slot_signature
}

mailbox_body! {
    /// Device-signed slot proposals for pairing or later store enrollment.
    SlotProposalBatch, max = 911, ext = 64, {
        /// Owning account whose root approves the resulting roster.
        account: AccountId,
        /// Device proving ownership of all proposed slot keys.
        device: DeviceId,
        /// Current authorized device generation.
        generation: u32,
        /// Open purpose: 0 pairing, 1 later store enrollment.
        purpose: SlotProposalPurpose,
        /// Pairing transcript digest or current allocation-certificate hash.
        context: [u8; 32],
        /// Bounded per-store slot proposals.
        proposals: BoundedVec<CanonicalBytes<SlotProposal, 224>, MAX_PAIRING_SLOT_TARGETS>,
        /// Device signature over the complete batch.
        device_signature: Ed25519Signature,
    }; signature = device_signature; validate = validate_proposals
}

mailbox_body! {
    /// Small durable seed installed before root-free device activation.
    MailboxBootstrapSeed, max = 36365, ext = 64, ext_type=super::sync_types::AuthorityKeyGeneration, {
        /// Current mailbox root secret; excludes root signing seeds.
        mrs: [u8; 32],
        /// Current outer encryption epoch.
        epoch: u32,
        /// Current authority-access content version.
        authority_epoch: u32,
        /// Current request-key derivation epoch.
        request_epoch: u32,
        /// Root-signed store rosters containing pending device credentials.
        rosters: BoundedVec<CanonicalBytes<RootSlotRoster, 11368>, 3>,
        /// Root-certified device binding for activation and later sends.
        certificate: CanonicalBytes<DeviceCertificate, 262>,
        /// Root-signed current request bootstrap.
        root_bootstrap: CanonicalBytes<RequestBootstrap, 456>,
        /// Owning account's authenticated authority access.
        own_authority: CanonicalBytes<AuthorityLocator, 1419>,
    }
}

mailbox_body! {
    /// Account-route pairing fragment within the reserved 40 KiB bundle portion.
    PairingBootstrapAccountRoute, max = 36624, ext = 256, {
        /// Activation-ready credentials; full contact state follows DeviceSync.
        mailbox: CanonicalBytes<MailboxBootstrapSeed, 36365>,
    }
}

fn validate_proposals(batch: &SlotProposalBatch) -> Result<(), CanonicalShapeError> {
    if !batch.purpose.is_known() {
        return Err(CanonicalShapeError::unknown(batch.purpose.code()));
    }
    if batch.account.as_bytes() == &[0; 32]
        || batch.device.as_bytes() == &[0; 32]
        || batch.generation == 0
        || batch.proposals.is_empty()
    {
        return Err(CanonicalShapeError::new(
            "slot proposals require an identified device and nonempty batch",
        ));
    }
    let mut previous = None;
    for bytes in batch.proposals.as_slice() {
        let proposal = bytes.decode().map_err(super::validation::child_error)?;
        if previous.is_some_and(|store| store >= proposal.store_id)
            || proposal.slot.is_zero()
            || proposal.slot_key == [0; 32]
        {
            return Err(CanonicalShapeError::new(
                "slot proposals require ordered distinct stores and nonzero slot keys",
            ));
        }
        previous = Some(proposal.store_id);
    }
    Ok(())
}
