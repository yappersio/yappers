//! Active devices compose offline reply capabilities from synchronized secrets without invoking a root signer.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use hub_core::mailbox::{
    allocation_binding::AllocationBindingExtensions,
    grants::{Grant, GrantKind, GrantState, GrantUpdate, StoreGrantState},
};
use hub_crypto::mailbox::MailboxSecret;
use hub_store::mailbox::test_support::{Fixture, owner_image, owner_service};
#[test]
fn current_device_issues_request_reply_ticket_and_retired_ledger_cannot_be_reissued() {
    let f = Fixture::new();
    let mut state = owner_image(&f, 1, 1, 1);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), state.clone(), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    let secret = MailboxSecret::from_bytes(state.mrs.into());
    let mut revoked = Vec::new();
    for roster in state.rosters.as_slice() {
        let roster = roster.decode().unwrap();
        let store = roster.store_id;
        let id = secret
            .grant_id(store, roster.allocation, f.peer.account())
            .unwrap();
        let mut grant = Grant {
            id,
            write_key: secret
                .grant_write_key(store, f.peer.account(), 1)
                .unwrap()
                .public_key()
                .into_bytes(),
            revision: 1,
            max_items: 32,
            max_bytes: 1024 * 1024,
            message_wakes_per_hour: 10,
            call_wakes_per_hour: 2,
            state: GrantState::ACTIVE,
            ext: Default::default(),
        };
        let update = |grant: &Grant| {
            CanonicalBytes::from_value(&GrantUpdate {
                kind: GrantKind::WRITE,
                id,
                payload: BoundedBytes::new(hub_core::codec::encode_canonical_body(grant).unwrap())
                    .unwrap(),
                ext: AllocationBindingExtensions::new(
                    *secret.grant_tag(store, f.peer.account()).unwrap(),
                ),
            })
            .unwrap()
        };
        f.store
            .mailbox()
            .bind_owned_grant(f.local.account(), f.peer.account(), store, update(&grant))
            .unwrap();
        grant.revision = 2;
        grant.state = GrantState::REVOKED;
        grant.write_key = secret
            .grant_write_key(store, f.peer.account(), 2)
            .unwrap()
            .public_key()
            .into_bytes();
        revoked.push(
            CanonicalBytes::from_value(&StoreGrantState {
                store_id: store,
                updates: BoundedVec::new(vec![update(&grant)]).unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let request = compose_request(
        &f.store,
        f.local.account(),
        &f.local.device,
        &f.local.certificate,
        RequestDraft {
            request_id: [4; 16],
            recipient: f.peer.account(),
            name: "Local",
            greeting: "Hello",
            created_at: 1000,
        },
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    hub_crypto::mailbox::verify_request_for_current_manifest(
        &request,
        f.peer.account(),
        f.local.manifest(),
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    assert_eq!(request.reply_ticket.decode().unwrap().stores.len(), 2);
    assert_eq!(
        f.store
            .mailbox()
            .own_grant_page(f.local.account(), Fixture::stores()[0], None, 64)
            .unwrap()
            .updates
            .len(),
        1
    );
    state.grants = BoundedVec::new(revoked).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), state, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    assert!(
        issue_contact_ticket(
            &f.store,
            f.local.account(),
            f.peer.account(),
            &f.local.device,
            &f.local.certificate,
            &Fixture::stores()
        )
        .is_err()
    );
}
