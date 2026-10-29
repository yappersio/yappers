//! Shared peer governance updates revocation point reads atomically without allocating room-member mailbox state.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::test_support::{Entropy, Fixture, TestAccount, authorize};
use hub_core::governance::GovernanceRefs;
use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret};

fn revoked(
    f: &Fixture,
) -> (
    Vec<hub_core::governance::GovernanceEnvelope>,
    DeviceKeyBundle,
) {
    let replacement = DeviceKeyBundle::generate(1, &mut Entropy(131)).unwrap();
    let added = authorize(
        &f.peer.root,
        &replacement,
        IrohEndpointSecret::from_bytes([132; 32]).endpoint_id(),
        f.peer.authority.governance_heads().to_vec(),
        1,
    );
    let removal = f
        .peer
        .root
        .revoke_device(
            f.peer.device.device_id(),
            1,
            0,
            None,
            GovernanceRefs::new(vec![added.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut operations = f.peer.authority.operations().to_vec();
    operations.extend([added, removal]);
    (operations, replacement)
}
#[test]
fn peer_revocation_updates_the_existing_mailbox_index_and_room_only_peers_stay_unallocated() {
    let f = Fixture::new();
    let account = f.local.account();
    let peer = f.peer.account();
    let (operations, replacement) = revoked(&f);
    f.store
        .peer_governance()
        .merge_verified_closure(account, peer, &operations)
        .unwrap();
    let old = f
        .store
        .mailbox()
        .control_authority_snapshot(account, peer, f.peer.device.device_id(), 1)
        .unwrap()
        .unwrap();
    assert!(old.known_revoked());
    assert!(!old.active());
    assert!(
        f.store
            .mailbox()
            .control_authority_snapshot(account, peer, replacement.device_id(), 1)
            .unwrap()
            .unwrap()
            .active()
    );
    let room = TestAccount::new(141);
    f.store
        .peer_governance()
        .merge_verified_closure(account, room.account(), room.authority.operations())
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .load_control_authority(account, room.account())
            .unwrap()
            .is_none()
    );
}
#[test]
fn a_mailbox_authority_race_aborts_the_shared_peer_governance_writer() {
    let f = Fixture::new();
    let account = f.local.account();
    let peer = f.peer.account();
    let (operations, _) = revoked(&f);
    let prepared = f
        .store
        .peer_governance()
        .prepare_merge(account, peer, &operations)
        .unwrap();
    let before = f.store.peer_governance().snapshot(account, peer).unwrap();
    let device = DeviceKeyBundle::generate(1, &mut Entropy(151)).unwrap();
    let mut other = f.peer.authority.operations().to_vec();
    other.push(authorize(
        &f.peer.root,
        &device,
        IrohEndpointSecret::from_bytes([152; 32]).endpoint_id(),
        f.peer.authority.governance_heads().to_vec(),
        1,
    ));
    let authority = ValidatedMailboxAuthority::validate(peer, other).unwrap();
    let update = f
        .store
        .mailbox()
        .prepare_control_authority(account, authority)
        .unwrap();
    f.store.mailbox().install_control_authority(update).unwrap();
    assert!(matches!(
        f.store.peer_governance().apply_prepared(&prepared),
        Err(ApplyError::CasChanged)
    ));
    assert_eq!(
        f.store.peer_governance().snapshot(account, peer).unwrap(),
        before
    );
    assert!(
        !f.store
            .mailbox()
            .control_authority_snapshot(account, peer, f.peer.device.device_id(), 1)
            .unwrap()
            .unwrap()
            .known_revoked()
    );
}
