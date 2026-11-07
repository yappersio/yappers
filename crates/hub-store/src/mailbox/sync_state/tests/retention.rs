//! Transfer replacement and own-governance commits release obsolete secret staging.
use super::*;

#[test]
fn a_new_digest_reclaims_old_staging_only_for_its_authenticated_peer() {
    let f = Fixture::new();
    let (account, peer) = (f.local.account(), f.sibling.device_id());
    let old = pages(&owner_publication_image(&f, 1, 1, 1));
    let other = f.local.device.device_id();
    f.store
        .mailbox()
        .stage_sync_page(account, peer, &old[0])
        .unwrap();
    f.store
        .mailbox()
        .stage_sync_page(account, other, &old[0])
        .unwrap();
    let mut next = old[0].clone();
    next.state_id = [101; 32];
    next.digest = [102; 32];
    f.store
        .mailbox()
        .stage_sync_page(account, peer, &next)
        .unwrap();
    let read = f.store.database().begin_read().unwrap();
    let table = read.open_table(schema::MAILBOX_SYNC).unwrap();
    for (device, expected) in [(peer, 0), (other, 1)] {
        let prefix = page_prefix(account, device, old[0].state_id);
        assert_eq!(
            table
                .range(prefix.as_slice()..)
                .unwrap()
                .take_while(|entry| entry.as_ref().unwrap().0.value().starts_with(&prefix))
                .count(),
            expected
        );
    }
}

#[test]
fn installing_own_revocation_erases_only_the_removed_peers_frozen_source() {
    let f = Fixture::new();
    let account = f.local.account();
    let peer = f.sibling.device_id();
    let state = owner_publication_image(&f, 1, 1, 1);
    for device in [peer, f.local.device.device_id()] {
        f.store
            .mailbox()
            .capture_sync_source(
                account,
                device,
                state.clone(),
                1000,
                &mut crate::mailbox::test_support::Entropy(110),
            )
            .unwrap();
    }
    let mut operations = f.local.authority.operations().to_vec();
    let height = operations
        .iter()
        .map(|op| op.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
    operations.push(
        f.local
            .root
            .revoke_device_with_lanes(
                peer,
                f.sibling.generation(),
                0,
                None,
                hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
                None,
                hub_core::governance::GovernanceRefs::new(
                    f.local.authority.governance_heads().to_vec(),
                )
                .unwrap(),
                height,
                1,
            )
            .unwrap(),
    );
    let current = hub_viewbase::ValidatedMailboxAuthority::validate(account, operations).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(account, current)
        .unwrap();
    f.store
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .sync_source(account, peer)
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .sync_source(account, f.local.device.device_id())
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_not_yet_active_peers_source_survives_an_unrelated_own_authority_install() {
    let f = Fixture::new();
    let account = f.local.account();
    let peer = hub_core::ids::DeviceId::from_bytes([111; 32]);
    let state = owner_publication_image(&f, 1, 1, 1);
    let original = f
        .store
        .mailbox()
        .capture_sync_source(
            account,
            peer,
            state,
            1000,
            &mut crate::mailbox::test_support::Entropy(112),
        )
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(account, f.local.authority.clone())
        .unwrap();
    f.store
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    let current = f
        .store
        .mailbox()
        .sync_source(account, peer)
        .unwrap()
        .unwrap();
    assert!(current.state == original.state);
    assert_eq!(current.state_id, original.state_id);
}
