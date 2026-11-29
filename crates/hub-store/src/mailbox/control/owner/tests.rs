//! Per-component convergence, exact grant floors and retained receive keys are exercised together.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::Fixture;
use hub_core::bounded::BoundedBytes;
use hub_core::mailbox::{
    allocation_binding::AllocationBindingExtensions,
    grants::{Grant, GrantKind, GrantState, GrantUpdate},
    ids::GrantId,
};
use hub_crypto::mailbox::MailboxSecret;
mod additive;
mod fixtures;

#[test]
fn old_request_epoch_stays_available_after_an_independent_request_rotation() {
    let f = Fixture::new();
    let old = fixtures::image(&f, 1, 1, 1);
    let old_entry = old.root_bootstrap.decode().unwrap().entries.as_slice()[0]
        .decode()
        .unwrap();
    fixtures::install(&f, old);
    fixtures::install(&f, fixtures::image(&f, 1, 1, 2));
    assert!(
        f.store
            .mailbox()
            .receive_request_key(
                f.local.account(),
                old_entry.store_id,
                GrantId::from_bytes(old_entry.entry_id),
                1
            )
            .unwrap()
            .is_some()
    );
    assert!(
        f.store
            .mailbox()
            .receive_request_key(
                f.local.account(),
                old_entry.store_id,
                GrantId::from_bytes(old_entry.entry_id),
                2
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn incomparable_epochs_converge_in_both_orders_without_publisher_last_writer_wins() {
    let f = Fixture::new();
    let first = fixtures::image(&f, 3, 1, 1);
    let second = fixtures::image(&f, 2, 1, 2);
    let pin = fixtures::service().public_key();
    let prepare = |state| {
        f.store
            .mailbox()
            .prepare_control_image(f.local.account(), state, |_| Some(pin))
            .unwrap()
    };
    let a = prepare(first.clone());
    let b = prepare(second.clone());
    let left = components::merge(Some(&components::merge(None, &a).unwrap()), &b).unwrap();
    let right = components::merge(Some(&components::merge(None, &b).unwrap()), &a).unwrap();
    assert_eq!(
        encode_canonical_body(&left).unwrap(),
        encode_canonical_body(&right).unwrap()
    );
    assert_eq!(
        (left.epoch, left.authority_epoch, left.request_epoch),
        (3, 1, 2)
    );
    assert!(left.discovery_ready);
    fixtures::install(&f, first);
    fixtures::install(&f, second);
    let actual = f
        .store
        .mailbox()
        .current_control_image(f.local.account())
        .unwrap()
        .unwrap();
    assert_eq!(
        encode_canonical_body(actual.row()).unwrap(),
        encode_canonical_body(&left).unwrap()
    );
}
#[test]
fn mismatched_highest_access_components_grant_no_new_discovery_until_root_binding_arrives() {
    let f = Fixture::new();
    let outer = fixtures::image(&f, 3, 3, 1);
    let request = fixtures::image(&f, 2, 2, 2);
    let exact = request.root_bootstrap.as_bytes().to_vec();
    fixtures::install(&f, outer);
    fixtures::install(&f, request);
    let mixed = f
        .store
        .mailbox()
        .current_control_image(f.local.account())
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            mixed.row().epoch,
            mixed.row().authority_epoch,
            mixed.row().request_epoch
        ),
        (3, 3, 2)
    );
    assert!(!mixed.row().discovery_ready);
    assert_eq!(mixed.row().root_bootstrap.as_bytes(), exact);
    fixtures::install(&f, fixtures::image(&f, 3, 3, 2));
    assert!(
        f.store
            .mailbox()
            .current_control_image(f.local.account())
            .unwrap()
            .unwrap()
            .row()
            .discovery_ready
    );
}
#[test]
fn independently_advanced_components_retain_original_coherent_export_sources() {
    let f = Fixture::new();
    fixtures::install(&f, fixtures::image(&f, 1, 1, 1));
    let authority = fixtures::image(&f, 3, 3, 1);
    let exact_authority_bootstrap = authority.root_bootstrap.clone();
    fixtures::install(&f, authority);
    let request = fixtures::image(&f, 2, 2, 2);
    let exact_request_bootstrap = request.root_bootstrap.clone();
    fixtures::install(&f, request);
    let sources = f
        .store
        .mailbox()
        .current_discovery_sources(f.local.account())
        .unwrap();
    assert_eq!(sources.len(), 2);
    assert!(
        sources
            .iter()
            .any(|source| source.bootstrap == exact_authority_bootstrap)
    );
    assert!(
        sources
            .iter()
            .any(|source| source.bootstrap == exact_request_bootstrap)
    );
    for source in sources {
        hub_crypto::mailbox::verify_bootstrap_access(
            f.local.account(),
            &source.bootstrap.decode().unwrap(),
            &source.authority.decode().unwrap(),
            |_| Some(fixtures::service().public_key()),
        )
        .unwrap();
    }
}
#[test]
fn equal_epoch_different_root_key_decision_conflicts_instead_of_following_publication_revision() {
    let f = Fixture::new();
    fixtures::install(&f, fixtures::image(&f, 1, 1, 1));
    let mut changed = fixtures::image(&f, 1, 1, 1);
    changed.mrs = [99; 32];
    changed.publisher_revision = u64::MAX;
    let pin = fixtures::service().public_key();
    assert!(
        f.store
            .mailbox()
            .prepare_control_image(f.local.account(), changed, |_| Some(pin))
            .is_err()
    );
}
fn grant(
    f: &Fixture,
    state: &MailboxSyncState,
    revision: u32,
    maximum: u16,
) -> CanonicalBytes<GrantUpdate, 219> {
    let store = Fixture::stores()[0];
    let secret = MailboxSecret::from_bytes(state.mrs.into());
    let allocation = state.rosters.as_slice()[0].decode().unwrap().allocation;
    let id = secret
        .grant_id(store, allocation, f.peer.account())
        .unwrap();
    let policy = Grant {
        id,
        write_key: secret
            .grant_write_key(store, f.peer.account(), revision)
            .unwrap()
            .public_key()
            .into_bytes(),
        revision,
        max_items: maximum,
        max_bytes: 4096,
        message_wakes_per_hour: 1,
        call_wakes_per_hour: 1,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WRITE,
        id,
        payload: BoundedBytes::new(encode_canonical_body(&policy).unwrap()).unwrap(),
        ext: AllocationBindingExtensions::new(*secret.grant_tag(store, f.peer.account()).unwrap()),
    })
    .unwrap()
}
#[test]
fn stale_ledger_cannot_widen_policy_and_each_exact_decision_has_its_own_small_row() {
    let f = Fixture::new();
    let mut narrow = fixtures::image(&f, 1, 1, 1);
    let update = grant(&f, &narrow, 3, 4);
    narrow.grants = BoundedVec::new(vec![
        CanonicalBytes::from_value(&StoreGrantState {
            store_id: Fixture::stores()[0],
            updates: BoundedVec::new(vec![update.clone()]).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    ])
    .unwrap();
    fixtures::install(&f, narrow.clone());
    let mut old = narrow;
    old.publisher_revision = u64::MAX;
    old.grants = BoundedVec::new(vec![
        CanonicalBytes::from_value(&StoreGrantState {
            store_id: Fixture::stores()[0],
            updates: BoundedVec::new(vec![grant(&f, &old, 2, 2500)]).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    ])
    .unwrap();
    fixtures::install(&f, old);
    let page = f
        .store
        .mailbox()
        .own_grant_page(f.local.account(), Fixture::stores()[0], None, 64)
        .unwrap();
    assert_eq!(page.updates.len(), 1);
    assert_eq!(page.updates[0].as_bytes(), update.as_bytes());
    assert!(page.after.is_none());
    let read = f.store.database().begin_read().unwrap();
    let table = read.open_table(schema::MAILBOX_OWN_GRANTS).unwrap();
    for row in table.iter().unwrap() {
        let (_, value) = row.unwrap();
        assert!(value.value().len() < 512);
    }
}
#[test]
fn same_grant_remains_receivable_at_a_retained_outer_epoch_after_binding_refresh() {
    let f = Fixture::new();
    let first = fixtures::image(&f, 1, 1, 1);
    let update = grant(&f, &first, 1, 4);
    fixtures::install(&f, first);
    f.store
        .mailbox()
        .bind_owned_grant(
            f.local.account(),
            f.peer.account(),
            Fixture::stores()[0],
            update.clone(),
        )
        .unwrap();
    fixtures::install(&f, fixtures::image(&f, 2, 1, 1));
    f.store
        .mailbox()
        .bind_owned_grant(
            f.local.account(),
            f.peer.account(),
            Fixture::stores()[0],
            update.clone(),
        )
        .unwrap();
    let keys = f
        .store
        .mailbox()
        .receive_key_candidates(
            f.local.account(),
            Fixture::stores()[0],
            update.decode().unwrap().id,
            1,
        )
        .unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].peer(), f.peer.account());
    assert_eq!(keys[0].copy_keys().len(), 2);
    assert!(
        f.store
            .mailbox()
            .receive_key_candidates(
                f.local.account(),
                Fixture::stores()[0],
                GrantId::from_bytes([77; 16]),
                1
            )
            .is_err()
    );
}

/// Claim 6 (external review): a revoked device's certificate row stayed forever, so the
/// account's certificate rows grew with every device it ever had until the sync snapshot's
/// 32-row bound refused the whole image. Installing the account's own revocation drops the
/// row, and a stale image naming the revoked device again never brings it back.
#[test]
fn a_revoked_devices_certificate_leaves_the_owner_state() {
    let f = Fixture::new();
    let account = f.local.account();
    let sibling = f.sibling.device_id();
    let mut state = fixtures::image(&f, 1, 1, 1);
    let mut certificates = state.certificates.as_slice().to_vec();
    certificates.push(CanonicalBytes::from_value(&f.sibling_certificate).unwrap());
    state.certificates = hub_core::bounded::BoundedVec::new(certificates).unwrap();
    fixtures::install(&f, state.clone());
    assert!(
        f.store
            .mailbox()
            .preferred_device_certificate(account, sibling)
            .unwrap()
            .is_some()
    );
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
                sibling,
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
    let held = |f: &Fixture| {
        f.store
            .mailbox()
            .current_sync_state(account)
            .unwrap()
            .unwrap()
            .certificates
            .as_slice()
            .iter()
            .any(|exact| exact.decode().unwrap().device_id == sibling)
    };
    assert!(
        f.store
            .mailbox()
            .preferred_device_certificate(account, sibling)
            .unwrap()
            .is_none(),
        "the revoked device's certificate row stayed"
    );
    assert!(!held(&f));
    // A stale image from before the revocation names the device again.
    let mut stale = state;
    stale.publisher_revision += 1;
    fixtures::install(&f, stale);
    assert!(
        !held(&f),
        "a stale image brought the revoked certificate back"
    );
}
