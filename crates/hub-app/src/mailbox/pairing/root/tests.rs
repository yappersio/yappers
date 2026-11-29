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
        |_, _| false,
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
        |_, _| false,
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
        |_, _| false,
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
        |_, _| false,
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
        |_, _| false,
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

/// `state` as an account that paired and retired `retired` more devices over its life: each
/// left a certificate and a slot in every roster.
fn with_retired_devices(f: &Fixture, mut state: MailboxSyncState, retired: u8) -> MailboxSyncState {
    use hub_core::mailbox::provisioning::RootSlotRoster;
    let service = owner_service();
    let mut rosters = Vec::new();
    for exact in state.rosters.as_slice() {
        let mut roster: RootSlotRoster = exact.decode().unwrap();
        let mut slots = roster.slots.as_slice().to_vec();
        for index in 0..retired {
            let key = hub_crypto::mailbox::MailboxSigningKey::from_seed([100 + index; 32].into());
            slots.push(
                CanonicalBytes::from_value(
                    &RosterSlot {
                        slot: hub_crypto::mailbox::slot_id(key.public_key(), roster.store_id)
                            .unwrap(),
                        slot_key: key.public_key().into_bytes(),
                        pending: false,
                        activation_rule: None,
                        ext: Default::default(),
                    }
                    .bound_to(retired_device(index), 1),
                )
                .unwrap(),
            );
        }
        slots.sort_by_key(|slot| slot.decode().unwrap().slot);
        roster.slots = BoundedVec::new(slots).unwrap();
        roster.revision += 1;
        let signed = f
            .local
            .mnemonic
            .derive_mailbox_root(roster.store_id)
            .unwrap()
            .recovery_signing()
            .sign_root_slot_roster(service.public_key(), roster)
            .unwrap();
        rosters.push(CanonicalBytes::from_value(&signed).unwrap());
    }
    state.rosters = BoundedVec::new(rosters).unwrap();
    let mut certificates = state.certificates.as_slice().to_vec();
    for index in 0..retired {
        let certificate = f
            .local
            .root
            .sign_mailbox_device_certificate(DeviceCertificate {
                device_id: retired_device(index),
                device_generation: 1,
                signing_key: [index + 1; 32],
                encryption_key: [index + 1; 32],
                pending: false,
                authorization_id: [index + 1; 32],
                root_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            })
            .unwrap();
        certificates.push(CanonicalBytes::from_value(&certificate).unwrap());
    }
    state.certificates = BoundedVec::new(certificates).unwrap();
    state
}

fn retired_device(index: u8) -> hub_core::ids::DeviceId {
    hub_core::ids::DeviceId::from_bytes([0xd0u8.wrapping_add(index); 32])
}

/// Claim 6 (external review): every device the account ever paired left its certificate and
/// its slot behind, revoked or not, so after 32 of them over the account's life the next
/// pairing failed for good. Pairing drops what belongs to revoked devices, so the lifetime
/// device count is unbounded while the active ones stay within the roster's bound.
#[test]
fn pairing_after_thirty_one_retired_devices_still_signs() {
    let f = Fixture::new();
    let (proposal, operation) = ceremony(&f);
    let state = with_retired_devices(&f, owner_image(&f, 1, 1, 1), 31);
    assert_eq!(state.certificates.len(), 32);
    let result = approve(
        &f.local.root,
        &proposal,
        &operation,
        true,
        Some(state),
        |store| f.local.mnemonic.derive_mailbox_root(store),
        |_| Some(owner_service().public_key()),
        |device, generation| {
            generation == 1 && (0..31).any(|index| retired_device(index) == device)
        },
    )
    // A pairing after many retired devices still signs.
    .unwrap();
    let state = result.state.unwrap();
    // The local device's and the new device's certificates stay; the retired ones go.
    assert_eq!(state.certificates.len(), 2);
    for exact in state.rosters.as_slice() {
        let roster = exact.decode().unwrap();
        // The local device's slot and the new device's, bound to it.
        assert_eq!(roster.slots.len(), 2);
        assert!(roster.slots.as_slice().iter().any(|slot| {
            slot.decode().unwrap().device()
                == Some((
                    f.peer.device.device_id(),
                    proposal.proposal().proposed_device_generation,
                ))
        }));
    }
    // Only revocation evidence drops anything: with none, the same roster is refused at its bound
    // rather than silently losing a live device's slot.
    assert!(
        approve(
            &f.local.root,
            &proposal,
            &operation,
            true,
            Some(with_retired_devices(&f, owner_image(&f, 1, 1, 1), 31)),
            |store| f.local.mnemonic.derive_mailbox_root(store),
            |_| Some(owner_service().public_key()),
            |_, _| false,
        )
        .is_err()
    );
}
