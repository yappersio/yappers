//! Pure pairing composition; callers release targets/proposals only at the approved handoff.
#![deny(warnings)]

use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, CanonicalWireError},
    ids::AccountId,
    mailbox::{
        bootstrap::{SlotProposal, SlotProposalBatch},
        ids::StoreId,
    },
    manifest::DeviceRouteEnvelope,
    pairing::{
        PairingAuthorizationProposal, PairingChallengeExtensions,
        PairingPreAuthorizationTranscript, PairingSlotTargets, derive_pairing_transcript_digest,
    },
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, create_pairing_authorization_proposal,
    create_pairing_authorization_proposal_with_slot_proposals,
    mailbox::{SlotProposalContext, slot_id},
};
use hub_store::mailbox::MailboxResult;

/// Validates the installed private seed before root-free activation.
pub(crate) mod install;
/// Root-only approval over verified slot proposals and current signed rosters.
pub(crate) mod root;
/// Foreground root-free setup of the installed pairing's already approved slots.
pub(crate) mod setup;
#[cfg(test)]
mod tests;

/// Captures current durable signed-roster targets without a root key or ledger scan.
pub(crate) fn challenge_extensions(
    store: &hub_store::Store,
    account: AccountId,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> MailboxResult<PairingChallengeExtensions> {
    let targets = store.mailbox().pairing_slot_targets(account, pins)?;
    let mut ext = PairingChallengeExtensions::default();
    if !targets.is_empty() {
        ext.slot_targets = Some(PairingSlotTargets::from_targets(targets)?);
    }
    Ok(ext)
}

/// Derives and signs every known target, or returns a typed failure without omission.
/// Call only after manifest verification, confirmation opening and request/peer binding.
pub(crate) fn authorization_proposal_for_targets(
    device: &DeviceKeyBundle,
    transcript: &PairingPreAuthorizationTranscript,
    initial_route: Option<DeviceRouteEnvelope>,
) -> Result<PairingAuthorizationProposal, CryptoError> {
    let targets = transcript
        .challenge
        .known_slot_targets()
        .map_err(canonical)?;
    if targets.is_empty() {
        return create_pairing_authorization_proposal(device, transcript, initial_route);
    }
    let digest = derive_pairing_transcript_digest(transcript).map_err(canonical)?;
    let context = SlotProposalContext::pairing(*digest.as_bytes());
    let account = transcript.challenge.requested_account_id;
    let proposals = targets
        .into_iter()
        .map(|target| {
            let key = device.derive_mailbox_slot(target.store_id, target.allocation)?;
            key.sign_slot_proposal(
                account,
                device.device_id(),
                device.generation(),
                &context,
                SlotProposal {
                    store_id: target.store_id,
                    allocation: target.allocation,
                    slot: slot_id(key.public_key(), target.store_id)?,
                    slot_key: key.public_key().into_bytes(),
                    slot_signature: Ed25519Signature::from_bytes([0; 64]),
                    ext: Default::default(),
                },
            )
            .and_then(|value| CanonicalBytes::from_value(&value).map_err(canonical))
        })
        .collect::<Result<Vec<_>, CryptoError>>()?;
    let batch = device.sign_mailbox_slot_proposals(
        &context,
        SlotProposalBatch {
            account,
            device: device.device_id(),
            generation: device.generation(),
            purpose: context.purpose(),
            context: *context.digest(),
            proposals: BoundedVec::new(proposals).map_err(|_| CryptoError::InvalidProtocolBody)?,
            device_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        },
    )?;
    create_pairing_authorization_proposal_with_slot_proposals(
        device,
        transcript,
        initial_route,
        &batch,
    )
}

fn canonical(error: CanonicalWireError) -> CryptoError {
    match error {
        CanonicalWireError::Unknown(_) => CryptoError::UnsupportedMailboxBody,
        _ => CryptoError::InvalidProtocolBody,
    }
}
