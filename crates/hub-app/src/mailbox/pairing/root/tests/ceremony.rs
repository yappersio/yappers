//! Actual root authorization keeps ordinary pairing available when mailbox pins are absent.
use super::*;

#[test]
fn the_actual_root_ceremony_persists_the_small_seed_before_releasing_authorization() {
    let f = Fixture::new();
    let (proposal, _) = ceremony(&f);
    let delta = f
        .store
        .governance()
        .prepare_full_closure(
            f.local.authority.operations(),
            f.local.authority.governance_heads(),
        )
        .unwrap();
    f.store.governance().apply_prepared(&delta).unwrap();
    let prepared = crate::pairing_authorization::prepare_pairing_authorization(
        &proposal,
        &f.store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let password = hub_crypto::VaultPassword::new("root-pairing-mailbox-test");
    let record = hub_crypto::VaultRecord::seal_root_password(
        &f.local.mnemonic,
        &password,
        &mut hub_store::mailbox::test_support::Entropy(157),
    )
    .unwrap();
    let vault = record
        .unlock_root_password(&password, &mut hub_crypto::UnlockThrottle::default(), 0)
        .unwrap();
    let outcome = crate::pairing_authorization::authorize_prepared_pairing_device_with_outcome(
        vault,
        prepared,
        &f.store,
        |_| Some(owner_service().public_key()),
    )
    .unwrap()
    .0;
    assert!(outcome.changed);
    let fragment = f
        .store
        .mailbox()
        .pairing_bootstrap_fragment(
            f.local.account(),
            f.peer.device.device_id(),
            f.peer.device.generation(),
            outcome.authorization.operation().unsigned.governance_op_id,
        )
        .unwrap()
        .unwrap();
    let seed = fragment.mailbox.decode().unwrap();
    assert!(seed.certificate.decode().unwrap().pending);
    assert_eq!(seed.rosters.len(), 2);
    let exact = CanonicalBytes::from_value(&fragment).unwrap();
    let image = crate::mailbox::pairing::install::prepare(
        &f.store,
        f.local.account(),
        &f.peer.device,
        outcome.authorization.operation().unsigned.governance_op_id,
        &exact,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let incoming = hub_viewbase::ValidatedMailboxAuthority::validate(
        f.local.account(),
        outcome.authorization.governance().operations().to_vec(),
    )
    .unwrap();
    let authority = f
        .store
        .mailbox()
        .prepare_control_authority(f.local.account(), incoming)
        .unwrap();
    f.store
        .install_pairing_mailbox(authority, Some(image))
        .unwrap();
    assert!(matches!(
        crate::mailbox::pairing::install::prepare(
            &f.store,
            f.local.account(),
            &f.local.device,
            outcome.authorization.operation().unsigned.governance_op_id,
            &exact,
            |_| Some(owner_service().public_key()),
        ),
        Err(hub_store::mailbox::MailboxError::InvalidInput(_))
    ));
    assert!(matches!(
        crate::mailbox::pairing::install::prepare(
            &f.store,
            f.local.account(),
            &f.peer.device,
            outcome.authorization.operation().unsigned.governance_op_id,
            &exact,
            |_| None,
        ),
        Err(hub_store::mailbox::MailboxError::PendingAuthority)
    ));
    for exact in seed.rosters.as_slice() {
        let roster = exact.decode().unwrap();
        let key = f
            .peer
            .device
            .derive_mailbox_slot(roster.store_id, roster.allocation)
            .unwrap();
        assert!(
            roster
                .slots
                .as_slice()
                .iter()
                .any(|slot| slot.decode().unwrap().slot_key == key.public_key().into_bytes())
        );
    }
}

#[test]
fn missing_service_pins_leave_slots_pending_without_blocking_root_pairing() {
    let f = Fixture::new();
    let (proposal, _) = ceremony(&f);
    let before = f
        .store
        .mailbox()
        .current_sync_state(f.local.account())
        .unwrap()
        .unwrap()
        .rosters;
    let delta = f
        .store
        .governance()
        .prepare_full_closure(
            f.local.authority.operations(),
            f.local.authority.governance_heads(),
        )
        .unwrap();
    f.store.governance().apply_prepared(&delta).unwrap();
    let prepared = crate::pairing_authorization::prepare_pairing_authorization(
        &proposal,
        &f.store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let password = hub_crypto::VaultPassword::new("root-pairing-without-pins-test");
    let record = hub_crypto::VaultRecord::seal_root_password(
        &f.local.mnemonic,
        &password,
        &mut hub_store::mailbox::test_support::Entropy(159),
    )
    .unwrap();
    let vault = record
        .unlock_root_password(&password, &mut hub_crypto::UnlockThrottle::default(), 0)
        .unwrap();
    let outcome = crate::pairing_authorization::authorize_prepared_pairing_device_with_outcome(
        vault,
        prepared,
        &f.store,
        |_| None,
    )
    .unwrap()
    .0;
    assert!(outcome.changed);
    let after = f
        .store
        .mailbox()
        .current_sync_state(f.local.account())
        .unwrap()
        .unwrap();
    assert!(before == after.rosters);
    let certificate = after
        .certificates
        .as_slice()
        .iter()
        .map(|exact| exact.decode().unwrap())
        .find(|cert| cert.device_id == f.peer.device.device_id())
        .unwrap();
    assert!(certificate.pending);
    assert_eq!(
        certificate.authorization_id,
        outcome
            .authorization
            .operation()
            .unsigned
            .governance_op_id
            .into_bytes()
    );
}

/// Real-network swarm: the account's own mailbox control may move between the credentials read
/// and the pairing commit (an equal-revision conflict). The root ceremony reads the control again
/// and commits, a bounded few times; past the bound the conflict is the approval's error.
#[test]
fn the_root_ceremony_retries_a_raced_mailbox_commit_a_bounded_few_times() {
    for (refusals, succeeds) in [(2, true), (3, false)] {
        let f = Fixture::new();
        let (proposal, _) = ceremony(&f);
        let delta = f
            .store
            .governance()
            .prepare_full_closure(
                f.local.authority.operations(),
                f.local.authority.governance_heads(),
            )
            .unwrap();
        f.store.governance().apply_prepared(&delta).unwrap();
        let prepared = crate::pairing_authorization::prepare_pairing_authorization(
            &proposal,
            &f.store,
            &crate::pairing_comparison::unchecked_authority(),
        )
        .unwrap();
        let password = hub_crypto::VaultPassword::new("root-pairing-retry-test");
        let record = hub_crypto::VaultRecord::seal_root_password(
            &f.local.mnemonic,
            &password,
            &mut hub_store::mailbox::test_support::Entropy(158),
        )
        .unwrap();
        let vault = record
            .unlock_root_password(&password, &mut hub_crypto::UnlockThrottle::default(), 0)
            .unwrap();
        crate::pairing_authorization::refuse_next_commits_for_test(refusals);
        let outcome = crate::pairing_authorization::authorize_prepared_pairing_device_with_outcome(
            vault,
            prepared,
            &f.store,
            |_| Some(owner_service().public_key()),
        );
        crate::pairing_authorization::refuse_next_commits_for_test(0);
        if succeeds {
            assert!(
                outcome.unwrap().0.changed,
                "{refusals} refusals are retried past"
            );
        } else {
            assert!(
                matches!(
                    outcome,
                    Err(crate::pairing_authorization::PairingRootAuthorizationError::Mailbox(
                        ref error
                    )) if matches!(**error, hub_store::mailbox::MailboxError::Conflict)
                ),
                "{refusals} refusals exhaust the attempts"
            );
        }
    }
}
