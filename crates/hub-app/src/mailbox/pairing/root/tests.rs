//! Root checks seed affinity/current rosters and retains exact approved pending rules.
#![allow(clippy::unwrap_used)]
use super::super::tests::{install, transcript};
use super::*;
use hub_core::{codec::encode_canonical_body, governance::GovernanceRefs};
use hub_store::mailbox::test_support::{Fixture, owner_image, owner_service};

fn ceremony(f: &Fixture) -> (VerifiedPairingAuthorizationProposal, GovernanceEnvelope) {
    install(f);
    let mut transcript = transcript(f);
    transcript.challenge.ext = challenge_extensions(&f.store, f.local.account(), |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    let proposal = authorization_proposal_for_targets(&f.peer.device, &transcript, None).unwrap();
    let verified =
        hub_crypto::verify_pairing_authorization_proposal(&proposal, &transcript).unwrap();
    let operation = f
        .local
        .root
        .authorize_pending_device(
            &f.peer.device,
            f.peer.endpoint.endpoint_id(),
            GovernanceRefs::new(f.local.authority.governance_heads().to_vec()).unwrap(),
            2,
        )
        .unwrap();
    (verified, operation)
}

#[path = "tests/ceremony.rs"]
mod ceremony_tests;

#[test]
fn the_root_signs_pending_slots_and_certificate_without_deriving_joiner_seeds() {
    let f = Fixture::new();
    let (proposal, operation) = ceremony(&f);
    let result = approve(
        &f.local.root,
        &proposal,
        &operation,
        true,
        Some(owner_image(&f, 1, 1, 1)),
        |store| f.local.mnemonic.derive_mailbox_root(store),
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    assert!(result.skipped.is_empty());
    let cert = result.certificate.decode().unwrap();
    assert!(cert.pending);
    assert_eq!(
        cert.authorization_id,
        operation.unsigned.governance_op_id.into_bytes()
    );
    hub_crypto::mailbox::verify_certificate(f.local.account(), &cert).unwrap();
    let state = result.state.unwrap();
    for exact in state.rosters.as_slice() {
        let roster = exact.decode().unwrap();
        assert_eq!(roster.revision, 2);
        verify_roster(
            &roster,
            owner_service().public_key(),
            roster.store_id,
            roster.allocation,
        )
        .unwrap();
        let slot = roster
            .slots
            .as_slice()
            .iter()
            .map(|slot| slot.decode().unwrap())
            .find(|slot| {
                slot.activation_rule
                    .as_ref()
                    .is_some_and(|rule| rule.decode().unwrap().device == f.peer.device.device_id())
            })
            .unwrap();
        assert!(slot.pending);
        let rule = slot.activation_rule.unwrap().decode().unwrap();
        assert_eq!(
            rule.authorization_id,
            operation.unsigned.governance_op_id.into_bytes()
        );
        assert_eq!(
            rule.signing_key,
            f.peer.device.signing_key().public_key().into_bytes()
        );
    }
    f.store
        .mailbox()
        .prepare_control_image(f.local.account(), state, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
}

#[test]
fn a_foreign_seed_never_signs_a_slot_and_missing_rosters_remain_pending() {
    let f = Fixture::new();
    let (proposal, operation) = ceremony(&f);
    let original = owner_image(&f, 1, 1, 1);
    let before = original
        .rosters
        .as_slice()
        .iter()
        .map(|roster| roster.as_bytes().to_vec())
        .collect::<Vec<_>>();
    let foreign = approve(
        &f.local.root,
        &proposal,
        &operation,
        true,
        Some(original.clone()),
        |store| f.peer.mnemonic.derive_mailbox_root(store),
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    assert_eq!(foreign.skipped, vec![RootSlotSkip::ForeignAllocation; 2]);
    let after = foreign
        .state
        .unwrap()
        .rosters
        .as_slice()
        .iter()
        .map(|roster| roster.as_bytes().to_vec())
        .collect::<Vec<_>>();
    assert_eq!(before, after);
    let mut missing = original;
    missing.rosters =
        BoundedVec::new(missing.rosters.as_slice().iter().take(1).cloned().collect()).unwrap();
    let missing = approve(
        &f.local.root,
        &proposal,
        &operation,
        true,
        Some(missing),
        |store| f.local.mnemonic.derive_mailbox_root(store),
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    assert_eq!(missing.skipped, vec![RootSlotSkip::MissingRoster]);
    assert_eq!(missing.state.unwrap().rosters.len(), 1);
    let absent = approve(
        &f.local.root,
        &proposal,
        &operation,
        true,
        None,
        |store| f.local.mnemonic.derive_mailbox_root(store),
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    assert_eq!(absent.skipped, vec![RootSlotSkip::MissingRoster; 2]);
}

#[test]
fn a_store_added_after_the_challenge_gets_no_unsigned_slot() {
    let f = Fixture::new();
    install(&f);
    let mut transcript = transcript(&f);
    let mut ext = challenge_extensions(&f.store, f.local.account(), |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    ext.slot_targets = Some(
        PairingSlotTargets::from_targets(
            ext.slot_targets
                .unwrap()
                .as_slice()
                .iter()
                .take(1)
                .cloned()
                .collect(),
        )
        .unwrap(),
    );
    transcript.challenge.ext = ext;
    let proposed = authorization_proposal_for_targets(&f.peer.device, &transcript, None).unwrap();
    let verified =
        hub_crypto::verify_pairing_authorization_proposal(&proposed, &transcript).unwrap();
    let operation = f
        .local
        .root
        .authorize_pending_device(
            &f.peer.device,
            f.peer.endpoint.endpoint_id(),
            GovernanceRefs::new(f.local.authority.governance_heads().to_vec()).unwrap(),
            2,
        )
        .unwrap();
    let result = approve(
        &f.local.root,
        &verified,
        &operation,
        true,
        Some(owner_image(&f, 1, 1, 1)),
        |store| f.local.mnemonic.derive_mailbox_root(store),
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    assert_eq!(result.skipped, vec![RootSlotSkip::NoProposal]);
    let state = result.state.unwrap();
    let revisions = state
        .rosters
        .as_slice()
        .iter()
        .map(|roster| roster.decode().unwrap().revision)
        .collect::<Vec<_>>();
    assert_eq!(revisions, vec![2, 1]);
    assert_eq!(
        encode_canonical_body(&state.root_bootstrap.decode().unwrap()).unwrap(),
        state.root_bootstrap.as_bytes()
    );
}
