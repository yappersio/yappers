//! Existing signed owner fixtures bind a contact grant without any network service.

use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        allocation_binding::AllocationBindingExtensions,
        grants::{Grant, GrantKind, GrantState, GrantUpdate},
    },
};
use hub_crypto::mailbox::MailboxSecret;

/// Installs a current owner image and locally derived peer grants for receive tests.
pub fn install_receive_grants(f: &Fixture) {
    let state = owner_image(f, 1, 1, 1);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), state, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    let secret = MailboxSecret::from_bytes([37; 32].into());
    for store in Fixture::stores() {
        let allocation = f
            .local
            .mnemonic
            .derive_mailbox_root(store)
            .unwrap()
            .allocation();
        let grant = Grant {
            id: secret
                .grant_id(store, allocation, f.peer.account())
                .unwrap(),
            write_key: secret
                .grant_write_key(store, f.peer.account(), 1)
                .unwrap()
                .public_key()
                .into_bytes(),
            revision: 1,
            max_items: 100,
            max_bytes: 400_000,
            message_wakes_per_hour: 20,
            call_wakes_per_hour: 4,
            state: GrantState::ACTIVE,
            ext: Default::default(),
        };
        let update = GrantUpdate {
            kind: GrantKind::WRITE,
            id: grant.id,
            payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
            ext: AllocationBindingExtensions::new(
                *secret.grant_tag(store, f.peer.account()).unwrap(),
            ),
        };
        f.store
            .mailbox()
            .bind_owned_grant(
                f.local.account(),
                f.peer.account(),
                store,
                CanonicalBytes::from_value(&update).unwrap(),
            )
            .unwrap();
    }
}
