//! Actual paired-journal decoding enforces the same target membership after restart.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::test_support::Entropy;
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox::{
        bootstrap::{PairingSlotTarget, SlotProposal, SlotProposalBatch},
        ids::{AllocationId, StoreId},
    },
    pairing::{PairingSlotProposals, PairingSlotTargets, derive_pairing_transcript_digest},
    wire::Ed25519Signature,
};
use hub_crypto::{
    DeviceKeyBundle, IrohEndpointSecret, VaultPassword,
    mailbox::{SlotProposalContext, slot_id},
};

fn batch(
    device: &DeviceKeyBundle,
    transcript: &PairingPreAuthorizationTranscript,
    targets: &[(StoreId, AllocationId)],
) -> SlotProposalBatch {
    let context = SlotProposalContext::pairing(
        *derive_pairing_transcript_digest(transcript)
            .unwrap()
            .as_bytes(),
    );
    let account = transcript.challenge.requested_account_id;
    let proposals = targets
        .iter()
        .map(|(store, allocation)| {
            let key = device.derive_mailbox_slot(*store, *allocation).unwrap();
            CanonicalBytes::from_value(
                &key.sign_slot_proposal(
                    account,
                    device.device_id(),
                    device.generation(),
                    &context,
                    SlotProposal {
                        store_id: *store,
                        allocation: *allocation,
                        slot: slot_id(key.public_key(), *store).unwrap(),
                        slot_key: key.public_key().into_bytes(),
                        slot_signature: Ed25519Signature::from_bytes([0; 64]),
                        ext: Default::default(),
                    },
                )
                .unwrap(),
            )
            .unwrap()
        })
        .collect();
    device
        .sign_mailbox_slot_proposals(
            &context,
            SlotProposalBatch {
                account,
                device: device.device_id(),
                generation: device.generation(),
                purpose: context.purpose(),
                context: *context.digest(),
                proposals: BoundedVec::new(proposals).unwrap(),
                device_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap()
}
fn fixture() -> (DeviceKeyBundle, PairedIdentity) {
    let device = DeviceKeyBundle::generate(2, &mut Entropy(201)).unwrap();
    let mut transcript = crate::identity_init::tests::pairing_transcript(&device);
    let targets = [
        (
            StoreId::from_bytes([1; 16]),
            AllocationId::from_bytes([21; 32]),
        ),
        (
            StoreId::from_bytes([2; 16]),
            AllocationId::from_bytes([22; 32]),
        ),
    ];
    transcript.challenge.ext.slot_targets = Some(
        PairingSlotTargets::from_targets(
            targets
                .iter()
                .map(|(store_id, allocation)| {
                    CanonicalBytes::from_value(&PairingSlotTarget {
                        store_id: *store_id,
                        allocation: *allocation,
                        ext: Default::default(),
                    })
                    .unwrap()
                })
                .collect(),
        )
        .unwrap(),
    );
    let proposal = hub_crypto::create_pairing_authorization_proposal_with_slot_proposals(
        &device,
        &transcript,
        None,
        &batch(&device, &transcript, &targets),
    )
    .unwrap();
    let vault = VaultRecord::seal_device_password(
        proposal.requested_account_id,
        &device,
        &IrohEndpointSecret::from_bytes([41; 32]),
        &VaultPassword::new("paired-target-journal-test"),
        &mut Entropy(220),
    )
    .unwrap();
    let paired = PairedIdentity::new(vault, transcript, proposal).unwrap();
    (device, paired)
}

#[test]
fn exact_pairing_targets_and_proposal_survive_a_real_journal_restart() {
    let (_, paired) = fixture();
    let directory = tempfile::tempdir().unwrap();
    let expected = encode(&paired).unwrap();
    {
        let store = Store::open(Some(directory.path())).unwrap();
        store
            .begin_pairing_attempt(paired.transcript.offer.session_id)
            .unwrap();
        store.bind_pairing_attempt(&paired).unwrap();
        store.stage_paired_identity(&paired).unwrap();
        assert_eq!(
            crate::identity_init::read_identity_file_for_test(&directory.path().join(JOURNAL_FILE)),
            expected
        );
    }
    let store = Store::open(Some(directory.path())).unwrap();
    let loaded = store.pending_paired_identity().unwrap().unwrap();
    assert_eq!(encode(&loaded).unwrap(), expected);
    assert!(loaded.matches_authorization(&paired.transcript, &paired.proposal));
}

#[test]
fn journal_load_refuses_validly_signed_extra_missing_wrong_or_targetless_batches() {
    let (device, paired) = fixture();
    for targets in [
        vec![(1, 21)],
        vec![(1, 99), (2, 22)],
        vec![(1, 21), (2, 22), (3, 23)],
        vec![],
    ] {
        let mut candidate = paired.clone();
        let named = if targets.is_empty() {
            candidate.transcript.challenge.ext = Default::default();
            candidate.proposal = hub_crypto::create_pairing_authorization_proposal(
                &device,
                &candidate.transcript,
                None,
            )
            .unwrap();
            vec![(1, 21)]
        } else {
            targets
        };
        let named = named
            .into_iter()
            .map(|(store, allocation)| {
                (
                    StoreId::from_bytes([store; 16]),
                    AllocationId::from_bytes([allocation; 32]),
                )
            })
            .collect::<Vec<_>>();
        let invalid = batch(&device, &candidate.transcript, &named);
        hub_crypto::mailbox::verify_pairing_slot_proposals(&invalid, &candidate.transcript)
            .unwrap();
        candidate.proposal.ext.slot_proposals =
            Some(PairingSlotProposals::from_batch(&invalid).unwrap());
        hub_crypto::verify_pairing_stable_device_proof(
            candidate.proposal.signing_public_key,
            &candidate.proposal.stable_device_proof,
        )
        .unwrap();
        // Encode the untrusted disk image directly, bypassing the constructor's
        // identical membership gate, then exercise the actual journal loader.
        let wire = PairedIdentityWire {
            version: 2,
            device_vault: candidate.device_vault.encode().unwrap(),
            transcript: encode_canonical_body(&candidate.transcript).unwrap(),
            proposal: encode_canonical_body(&candidate.proposal).unwrap(),
            verified_approver_manifest: None,
        };
        let encoded = [
            JOURNAL_MAGIC.as_slice(),
            postcard::to_allocvec(&wire).unwrap().as_slice(),
        ]
        .concat();
        assert!(decode(&encoded).is_err());
    }
}
