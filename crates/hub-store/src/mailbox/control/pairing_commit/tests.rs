//! Real same-writer success, replay and rollback across governance and mailbox credentials.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::test_support::{Fixture, owner_image, owner_service};
use hub_core::bounded::BoundedVec;
mod activation;
mod fixture;
use fixture::{plan, prepared};

#[test]
fn authorization_rosters_certificate_and_cache_commit_and_replay_together() {
    let f = Fixture::new();
    let plan = plan(&f);
    f.store
        .commit_pairing_authority(prepared(&f, &plan, PairingCommitKind::Append))
        .unwrap();
    assert_eq!(
        f.store
            .governance()
            .persisted_frontier_token(f.local.account())
            .unwrap(),
        plan.authority.governance_heads()
    );
    let state = f
        .store
        .mailbox()
        .current_sync_state(f.local.account())
        .unwrap()
        .unwrap();
    assert!(state.certificates.as_slice().contains(&plan.certificate));
    let certificate = plan.certificate.decode().unwrap();
    let fragment = f
        .store
        .mailbox()
        .pairing_bootstrap_fragment(
            f.local.account(),
            certificate.device_id,
            certificate.device_generation,
            plan.operation.unsigned.governance_op_id,
        )
        .unwrap()
        .unwrap();
    let seed = fragment.mailbox.decode().unwrap();
    assert!(seed.certificate == plan.certificate);
    assert_eq!(seed.rosters.len(), 2);
    assert!(encode_canonical_body(&fragment).unwrap().len() <= 40 * 1024);
    for exact in state.rosters.as_slice() {
        let roster = exact.decode().unwrap();
        assert_eq!(roster.revision, 2);
        assert!(roster.slots.as_slice().iter().any(|slot| {
            slot.decode()
                .unwrap()
                .activation_rule
                .as_ref()
                .is_some_and(|rule| {
                    rule.decode().unwrap().authorization_id
                        == plan.operation.unsigned.governance_op_id.into_bytes()
                })
        }));
    }
    f.store
        .commit_pairing_authority(prepared(&f, &plan, PairingCommitKind::Existing))
        .unwrap();
    assert_eq!(
        f.store
            .governance()
            .persisted_frontier_token(f.local.account())
            .unwrap(),
        plan.authority.governance_heads()
    );
}

#[test]
fn a_stale_control_source_rolls_back_the_already_staged_governance_and_cache() {
    let f = Fixture::new();
    let plan = plan(&f);
    let prepared = prepared(&f, &plan, PairingCommitKind::Append);
    let mut changed = owner_image(&f, 1, 1, 1);
    changed.publisher_revision = 100;
    let changed = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), changed, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(changed).unwrap();
    assert!(matches!(
        f.store.commit_pairing_authority(prepared),
        Err(PairingAuthorityCommitError::Mailbox(
            MailboxError::StateChanged
        ))
    ));
    assert_eq!(
        f.store
            .governance()
            .persisted_frontier_token(f.local.account())
            .unwrap(),
        plan.frontier
    );
    assert!(
        f.store
            .manifests()
            .get_trusted(f.local.account(), plan.manifest.manifest().manifest_id)
            .unwrap()
            .is_none()
    );
    let cached = f
        .store
        .mailbox()
        .load_control_authority(f.local.account(), f.local.account())
        .unwrap()
        .unwrap();
    assert_eq!(
        cached.governance_heads(),
        f.local.authority.governance_heads()
    );
    let state = f
        .store
        .mailbox()
        .current_sync_state(f.local.account())
        .unwrap()
        .unwrap();
    assert!(!state.certificates.as_slice().contains(&plan.certificate));
}

#[test]
fn a_nonpending_certificate_cannot_skip_the_pending_authorization() {
    let f = Fixture::new();
    let plan = plan(&f);
    let mut input = prepared(&f, &plan, PairingCommitKind::Append);
    let mut cert = plan.certificate.decode().unwrap();
    cert.pending = false;
    input.certificate =
        CanonicalBytes::from_value(&f.local.root.sign_mailbox_device_certificate(cert).unwrap())
            .unwrap();
    assert!(matches!(
        f.store.commit_pairing_authority(input),
        Err(PairingAuthorityCommitError::Binding)
    ));
    assert_eq!(
        f.store
            .governance()
            .persisted_frontier_token(f.local.account())
            .unwrap(),
        plan.frontier
    );
}

#[test]
fn the_control_image_cannot_shadow_the_exact_pending_certificate() {
    let f = Fixture::new();
    let mut plan = plan(&f);
    let mut cert = plan.certificate.decode().unwrap();
    cert.pending = false;
    let shadow =
        CanonicalBytes::from_value(&f.local.root.sign_mailbox_device_certificate(cert).unwrap())
            .unwrap();
    let target = plan.certificate.decode().unwrap().device_id;
    plan.state.certificates = BoundedVec::new(
        plan.state
            .certificates
            .as_slice()
            .iter()
            .map(|exact| {
                if exact.decode().unwrap().device_id == target {
                    shadow.clone()
                } else {
                    exact.clone()
                }
            })
            .collect(),
    )
    .unwrap();
    assert!(matches!(
        f.store
            .commit_pairing_authority(prepared(&f, &plan, PairingCommitKind::Append)),
        Err(PairingAuthorityCommitError::Binding)
    ));
    assert_eq!(
        f.store
            .governance()
            .persisted_frontier_token(f.local.account())
            .unwrap(),
        plan.frontier
    );
}

#[test]
fn a_newer_roster_cannot_silently_skip_the_approved_slot() {
    let f = Fixture::new();
    let plan = plan(&f);
    let input = prepared(&f, &plan, PairingCommitKind::Append);
    let mut changed = owner_image(&f, 1, 1, 1);
    changed.rosters = BoundedVec::new(
        changed
            .rosters
            .as_slice()
            .iter()
            .map(|exact| {
                let mut roster = exact.decode().unwrap();
                roster.revision = 3;
                let root = f
                    .local
                    .mnemonic
                    .derive_mailbox_root(roster.store_id)
                    .unwrap();
                CanonicalBytes::from_value(
                    &root
                        .recovery_signing()
                        .sign_root_slot_roster(owner_service().public_key(), roster)
                        .unwrap(),
                )
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    let changed = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), changed, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(changed).unwrap();
    assert!(matches!(
        f.store.commit_pairing_authority(input),
        Err(PairingAuthorityCommitError::Mailbox(
            MailboxError::StateChanged
        ))
    ));
    assert_eq!(
        f.store
            .governance()
            .persisted_frontier_token(f.local.account())
            .unwrap(),
        plan.frontier
    );
    let state = f
        .store
        .mailbox()
        .current_sync_state(f.local.account())
        .unwrap()
        .unwrap();
    assert!(!state.certificates.as_slice().contains(&plan.certificate));
    assert!(
        state
            .rosters
            .as_slice()
            .iter()
            .all(|roster| roster.decode().unwrap().revision == 3)
    );
}
