//! Pairing field-3 reader evolution, exact E1024 reservation and binding vectors.
//!
//! The earlier reader is test-only and proves critical-field fallback in the
//! current family; it is never a historical application decoder.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::bounded::BoundedVec;
use crate::codec::CanonicalBody;
use crate::codec::CanonicalBytes;
use crate::codec::CanonicalWireError;
use crate::codec::ExtensionRegion;
use crate::codec::OpaqueExtensions;
use crate::codec::UnknownPart;
use crate::codec::canonical_body;
use crate::codec::decode_canonical_body;
use crate::codec::encode_canonical_body;
use crate::ids::AccountId;
use crate::ids::DeviceId;
use crate::ids::IrohEndpointId;
use crate::ids::PairingSessionId;
use crate::mailbox_next::bootstrap::SlotProposal;
use crate::mailbox_next::bootstrap::SlotProposalBatch;
use crate::mailbox_next::ids::AllocationId;
use crate::mailbox_next::ids::SlotId;
use crate::mailbox_next::ids::StoreId;
use crate::pairing::PairingStableDeviceProof;
use crate::pairing::PairingStableDeviceProofUnsigned;
use crate::wire::Ed25519PublicKey;
use crate::wire::Ed25519Signature;
use crate::wire::PairingTranscriptDigest;
use crate::wire::WireVersion;
use crate::wire::X25519PublicKey;

#[derive(serde::Serialize, serde::Deserialize)]
struct ProposalCoreFields {
    version: WireVersion,
    session_id: PairingSessionId,
    requested_account_id: AccountId,
    initiator_device_id: DeviceId,
    proposed_device_generation: u32,
    signing_public_key: Ed25519PublicKey,
    encryption_public_key: X25519PublicKey,
    transcript_digest: PairingTranscriptDigest,
    stable_device_proof: PairingStableDeviceProof,
    initial_route: Option<crate::manifest::DeviceRouteEnvelope>,
}
canonical_body!(
    ProposalCoreFields,
    "pairing-proposal-core-test-fixture",
    crate::limits::PAIRING_AUTHORIZATION_PROPOSAL_CORE_BYTES
);

fn core() -> ProposalCoreFields {
    let stable = PairingStableDeviceProofUnsigned {
        version: WireVersion::new(),
        session_id: PairingSessionId::from_bytes([1; 16]),
        requested_account_id: AccountId::from_bytes([2; 32]),
        transcript_digest: PairingTranscriptDigest::from_bytes([3; 32]),
        device_id: DeviceId::from_bytes([4; 32]),
        device_generation: u32::MAX,
        signing_public_key: Ed25519PublicKey::from_bytes([5; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([6; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([7; 32]),
        ext: Default::default(),
    };
    ProposalCoreFields {
        version: WireVersion::new(),
        session_id: stable.session_id,
        requested_account_id: stable.requested_account_id,
        initiator_device_id: stable.device_id,
        proposed_device_generation: stable.device_generation,
        signing_public_key: stable.signing_public_key,
        encryption_public_key: stable.encryption_public_key,
        transcript_digest: stable.transcript_digest,
        stable_device_proof: PairingStableDeviceProof {
            version: WireVersion::new(),
            unsigned: stable,
            device_signature: Ed25519Signature::from_bytes([8; 64]),
        },
        initial_route: None,
    }
}

fn proposal() -> PairingAuthorizationProposal {
    let core = core();
    PairingAuthorizationProposal {
        version: core.version,
        session_id: core.session_id,
        requested_account_id: core.requested_account_id,
        initiator_device_id: core.initiator_device_id,
        proposed_device_generation: core.proposed_device_generation,
        signing_public_key: core.signing_public_key,
        encryption_public_key: core.encryption_public_key,
        transcript_digest: core.transcript_digest,
        stable_device_proof: core.stable_device_proof,
        initial_route: core.initial_route,
        ext: Default::default(),
    }
}

fn batch() -> SlotProposalBatch {
    let proposals = (1..=3)
        .map(|store| {
            let mut proposal = SlotProposal {
                store_id: StoreId::from_bytes([store; 16]),
                allocation: AllocationId::from_bytes([9; 32]),
                slot: SlotId::from_bytes([10; 16]),
                slot_key: [11; 32],
                slot_signature: Ed25519Signature::from_bytes([12; 64]),
                ext: Default::default(),
            };
            proposal.ext.unknown.push(2, vec![1; 61]);
            CanonicalBytes::from_value(&proposal).unwrap()
        })
        .collect();
    let mut batch = SlotProposalBatch {
        account: AccountId::from_bytes([2; 32]),
        device: DeviceId::from_bytes([4; 32]),
        generation: u32::MAX,
        purpose: crate::mailbox_next::bootstrap::SlotProposalPurpose::PAIRING,
        context: [3; 32],
        proposals: BoundedVec::new(proposals).unwrap(),
        device_signature: Ed25519Signature::from_bytes([13; 64]),
        ext: Default::default(),
    };
    batch.ext.unknown.push(2, vec![2; 61]);
    batch
}

#[derive(serde::Serialize, serde::Deserialize)]
struct EarlierProposal {
    core: ProposalCoreFields,
    ext: OpaqueExtensions,
}
canonical_body!(EarlierProposal, "pairing-proposal-earlier-reader", PAIRING_PROPOSAL_MAX_BYTES; ext = 1024);

#[test]
fn field_three_is_known_now_and_unknown_to_the_earlier_reader() {
    let mut value = proposal();
    assert_eq!(
        encode_canonical_body(&value).unwrap(),
        encode_canonical_body(&core()).unwrap()
    );
    value.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&batch()).unwrap());
    let bytes = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<PairingAuthorizationProposal>(&bytes).unwrap();
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
    assert!(matches!(
        decode_canonical_body::<EarlierProposal>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
}

#[test]
fn full_known_batch_and_forward_fields_fit_exact_e1024_region() {
    let mut value = proposal();
    let core_len = encode_canonical_body(&value).unwrap().len();
    let slot_batch = batch();
    assert_eq!(encode_canonical_body(&slot_batch).unwrap().len(), 909);
    assert_eq!(SlotProposalBatch::MAX_BODY_BYTES, 911);
    const {
        assert!(911 + 2 + 1 + 2 + 2 <= 1024);
    }
    value.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&slot_batch).unwrap());
    value.ext.unknown.push(4, vec![9; 106]);
    assert_eq!(value.ext.encoded_len(), 1024);
    let bytes = encode_canonical_body(&value).unwrap();
    assert_eq!(bytes.len(), core_len + 1024);
    assert_eq!(PairingAuthorizationProposal::MAX_BODY_BYTES, 9472);
    assert!(bytes.len() <= 9472);
    let decoded = decode_canonical_body::<PairingAuthorizationProposal>(&bytes).unwrap();
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
    value.ext.unknown.push(6, vec![1]);
    assert!(matches!(
        encode_canonical_body(&value),
        Err(CanonicalWireError::ExtensionTooLarge { .. })
    ));
}

#[test]
fn slot_batch_cannot_be_reused_for_another_device_or_transcript() {
    let mut value = proposal();
    let mut wrong = batch();
    wrong.context = [99; 32];
    value.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&wrong).unwrap());
    assert!(encode_canonical_body(&value).is_err());
    wrong.context = [3; 32];
    wrong.device = DeviceId::from_bytes([98; 32]);
    value.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&wrong).unwrap());
    assert!(encode_canonical_body(&value).is_err());
}
