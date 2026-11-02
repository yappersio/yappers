//! Later enrollment is certificate-bound, device-held and explicitly incomplete offline.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::mailbox::{MailboxRootSecrets, enrollment::enrollment_readiness};
use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::codec::encode_canonical_body;
use hub_core::governance::GovernanceRefs;
use hub_core::ids::IrohEndpointId;
use hub_core::mailbox::provisioning::Plan;
use hub_core::manifest::ActiveDeviceEntry;
use hub_core::manifest::ActiveDevices;
use hub_core::manifest::ManifestIdBody;
use hub_core::manifest::derive_manifest_id;
use hub_core::wire::Ed25519Signature;
use hub_core::wire::WireVersion;
use zeroize::Zeroizing;

pub(super) fn device(id: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::from_secret_parts(
        DeviceId::from_bytes([id; 32]),
        1,
        Zeroizing::new([id + 6; 32]),
        Zeroizing::new([id + 20; 32]),
    )
    .unwrap()
}

pub(super) fn certificate() -> AllocationCertificate {
    let store = StoreId::from_bytes([11; 16]);
    let root = MailboxRootSecrets::derive(&[1; 64], store).unwrap();
    let mut certificate = AllocationCertificate {
        store_id: store,
        allocation: root.allocation(),
        recovery_key: root.recovery_signing().public_key().into_bytes(),
        recovery_encryption_key: root.recovery_encryption().public_key().into_bytes(),
        plan: CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap(),
        certificate_id: [12; 16],
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    certificate.signature = MailboxSigningKey::from_seed(Zeroizing::new([90; 32]))
        .sign_persistent(
            PersistentDomain::Allocation,
            &[],
            &certificate.unsigned_bytes().unwrap(),
        )
        .unwrap();
    certificate
}

pub(super) fn current(devices: &[&DeviceKeyBundle]) -> DeviceManifest {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([3; 32]),
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(
            devices
                .iter()
                .map(|device| ActiveDeviceEntry {
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    signing_public_key: device.signing_key().public_key(),
                    encryption_public_key: device.encryption_key().public_key(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes(device.device_id().into_bytes()),
                })
                .collect(),
        )
        .unwrap(),
        ext: Default::default(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

pub(super) fn batch(
    device: &DeviceKeyBundle,
    context: &SlotProposalContext,
    certificate: &AllocationCertificate,
) -> SlotProposalBatch {
    let slot = device
        .derive_mailbox_slot(certificate.store_id, certificate.allocation)
        .unwrap();
    let account = AccountId::from_bytes([3; 32]);
    let proposal = slot
        .sign_slot_proposal(
            account,
            device.device_id(),
            device.generation(),
            context,
            SlotProposal {
                store_id: certificate.store_id,
                allocation: certificate.allocation,
                slot: slot_id(slot.public_key(), certificate.store_id).unwrap(),
                slot_key: slot.public_key().into_bytes(),
                slot_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: postcard::from_bytes(&[3, 2, 1, 9]).unwrap(),
            },
        )
        .unwrap();
    device
        .sign_mailbox_slot_proposals(
            context,
            SlotProposalBatch {
                account,
                device: device.device_id(),
                generation: device.generation(),
                purpose: context.purpose(),
                context: *context.digest(),
                proposals: BoundedVec::new(vec![CanonicalBytes::from_value(&proposal).unwrap()])
                    .unwrap(),
                device_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap()
}

#[test]
fn later_enrollment_waits_for_every_current_device_and_retains_exact_bytes() {
    let tablet = device(1);
    let phone = device(2);
    let manifest = current(&[&tablet, &phone]);
    let certificate = certificate();
    let context = SlotProposalContext::enrollment(&certificate).unwrap();
    assert_eq!(
        context.digest(),
        blake3::hash(&encode_canonical_body(&certificate).unwrap()).as_bytes()
    );
    let tablet_batch = batch(&tablet, &context, &certificate);
    let verified = verify_slot_proposal_batch(&tablet_batch, &context, &manifest).unwrap();
    let waiting = enrollment_readiness(&manifest, &context, &[verified]).unwrap();
    assert!(!waiting.is_ready());
    assert_eq!(waiting.missing_devices(), &[phone.device_id()]);
    let phone_batch = batch(&phone, &context, &certificate);
    let all = [
        verify_slot_proposal_batch(&tablet_batch, &context, &manifest).unwrap(),
        verify_slot_proposal_batch(&phone_batch, &context, &manifest).unwrap(),
    ];
    assert!(
        enrollment_readiness(&manifest, &context, &all)
            .unwrap()
            .is_ready()
    );
    assert_eq!(
        encode_canonical_body(all.first().unwrap().batch()).unwrap(),
        encode_canonical_body(&tablet_batch).unwrap()
    );
}

#[test]
fn later_context_device_removal_and_generation_changes_cannot_reuse_a_batch() {
    let tablet = device(1);
    let phone = device(2);
    let manifest = current(&[&tablet, &phone]);
    let mut certificate = certificate();
    let context = SlotProposalContext::enrollment(&certificate).unwrap();
    let phone_batch = batch(&phone, &context, &certificate);
    certificate.certificate_id = [99; 16];
    let changed = SlotProposalContext::enrollment(&certificate).unwrap();
    assert!(verify_slot_proposal_batch(&phone_batch, &changed, &manifest).is_err());
    assert!(verify_slot_proposal_batch(&phone_batch, &context, &current(&[&tablet])).is_err());
    let mut changed_batch = phone_batch.clone();
    changed_batch.generation += 1;
    assert!(verify_slot_proposal_batch(&changed_batch, &context, &manifest).is_err());
    let verified = verify_slot_proposal_batch(&phone_batch, &context, &manifest).unwrap();
    assert!(enrollment_readiness(&current(&[&tablet]), &context, &[verified]).is_err());
}

#[test]
fn root_recovery_key_cannot_substitute_for_the_phones_derived_slot_key() {
    let phone = device(2);
    let certificate = certificate();
    let context = SlotProposalContext::enrollment(&certificate).unwrap();
    let root = MailboxRootSecrets::derive(&[1; 64], certificate.store_id).unwrap();
    let own_slot = phone
        .derive_mailbox_slot(certificate.store_id, certificate.allocation)
        .unwrap();
    assert_ne!(own_slot.public_key(), root.recovery_signing().public_key());
    let mut body = batch(&phone, &context, &certificate);
    let mut proposal = body.proposals.as_slice().first().unwrap().decode().unwrap();
    proposal.slot_key = root.recovery_signing().public_key().into_bytes();
    proposal.slot = slot_id(root.recovery_signing().public_key(), certificate.store_id).unwrap();
    proposal = root
        .recovery_signing()
        .sign_slot_proposal(
            body.account,
            body.device,
            body.generation,
            &context,
            proposal,
        )
        .unwrap();
    body.proposals = BoundedVec::new(vec![CanonicalBytes::from_value(&proposal).unwrap()]).unwrap();
    assert!(matches!(
        phone.sign_mailbox_slot_proposals(&context, body),
        Err(CryptoError::SigningIdentityMismatch)
    ));
}

#[test]
fn pairing_purpose_and_context_are_in_each_slot_signature() {
    let phone = device(2);
    let certificate = certificate();
    let context = SlotProposalContext::pairing([40; 32]);
    let batch = batch(&phone, &context, &certificate);
    verify_with_key(&batch, &context, phone.signing_key().public_key()).unwrap();
    assert!(
        verify_with_key(
            &batch,
            &SlotProposalContext::pairing([41; 32]),
            phone.signing_key().public_key()
        )
        .is_err()
    );
    assert!(
        verify_with_key(
            &batch,
            &SlotProposalContext::enrollment(&certificate).unwrap(),
            phone.signing_key().public_key()
        )
        .is_err()
    );
}

#[test]
fn valid_device_signature_cannot_authorize_unknown_critical_batch_fields() {
    let phone = device(2);
    let certificate = certificate();
    let context = SlotProposalContext::enrollment(&certificate).unwrap();
    let mut body = batch(&phone, &context, &certificate);
    body.ext = postcard::from_bytes(&[3, 3, 1, 9]).unwrap();
    let (seed, _encryption) = phone.secret_parts();
    body.device_signature = MailboxSigningKey::from_seed(seed)
        .sign_persistent(
            PersistentDomain::SlotProposals,
            &[],
            &body.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert!(matches!(
        verify_slot_proposal_batch(&body, &context, &current(&[&phone])),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
}

#[test]
fn correctly_signed_slot_proof_still_requires_the_derived_slot_identity() {
    let phone = device(2);
    let certificate = certificate();
    let context = SlotProposalContext::enrollment(&certificate).unwrap();
    let slot = phone
        .derive_mailbox_slot(certificate.store_id, certificate.allocation)
        .unwrap();
    let mut body = batch(&phone, &context, &certificate);
    let mut proposal = body.proposals.as_slice().first().unwrap().decode().unwrap();
    proposal.slot = hub_core::mailbox::ids::SlotId::from_bytes([44; 16]);
    assert!(matches!(
        slot.sign_slot_proposal(
            body.account,
            body.device,
            body.generation,
            &context,
            proposal.clone()
        ),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    proposal.slot_signature = slot
        .sign_persistent(
            PersistentDomain::SlotProposal,
            &[
                body.account.as_bytes(),
                body.device.as_bytes(),
                &scalar(body.generation).unwrap(),
                &scalar(body.purpose.code()).unwrap(),
                &body.context,
            ],
            &proposal.unsigned_bytes().unwrap(),
        )
        .unwrap();
    body.proposals = BoundedVec::new(vec![CanonicalBytes::from_value(&proposal).unwrap()]).unwrap();
    let (seed, _encryption) = phone.secret_parts();
    body.device_signature = MailboxSigningKey::from_seed(seed)
        .sign_persistent(
            PersistentDomain::SlotProposals,
            &[],
            &body.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert!(matches!(
        verify_slot_proposal_batch(&body, &context, &current(&[&phone])),
        Err(CryptoError::SigningIdentityMismatch)
    ));
}
