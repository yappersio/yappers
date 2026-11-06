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
    assert_eq!(
        request
            .mailbox()
            .unwrap()
            .reply_ticket
            .decode()
            .unwrap()
            .stores
            .len(),
        2
    );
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

#[test]
fn pending_authority_refuses_composition_before_discovery_or_ticket_work() {
    let f = Fixture::new();
    let pending = hub_crypto::DeviceKeyBundle::generate(
        1,
        &mut hub_store::mailbox::test_support::Entropy(197),
    )
    .unwrap();
    let mut certificate = f.local.certificate.clone();
    certificate.device_id = pending.device_id();
    certificate.device_generation = pending.generation();
    certificate.signing_key = pending.signing_key().public_key().into_bytes();
    certificate.encryption_key = pending.encryption_key().public_key().into_bytes();
    certificate.pending = true;
    let certificate = f
        .local
        .root
        .sign_mailbox_device_certificate(certificate)
        .unwrap();
    assert!(matches!(
        compose_request(
            &f.store,
            f.local.account(),
            &pending,
            &certificate,
            RequestDraft {
                request_id: [197; 16],
                recipient: f.peer.account(),
                name: "Pending",
                greeting: "",
                created_at: 1000
            },
            |_| Some(owner_service().public_key())
        ),
        Err(TicketIssueError::Repository(
            hub_store::mailbox::MailboxError::PendingAuthority
        ))
    ));
    assert!(
        f.store
            .mailbox()
            .request_intent(f.local.account(), [197; 16])
            .unwrap()
            .is_none()
    );
}

#[test]
fn composing_before_and_after_pairing_revocation_and_fifty_other_operations_keeps_exact_r() {
    let f = Fixture::new();
    crate::mailbox::fetch::tests::production::install(&f);
    let compose = || {
        compose_request(
            &f.store,
            f.local.account(),
            &f.local.device,
            &f.local.certificate,
            RequestDraft {
                request_id: [198; 16],
                recipient: f.peer.account(),
                name: "Local",
                greeting: "Hello",
                created_at: 1000,
            },
            |_| Some(owner_service().public_key()),
        )
        .unwrap()
    };
    let before = compose();
    let another = hub_crypto::DeviceKeyBundle::generate(
        1,
        &mut hub_store::mailbox::test_support::Entropy(199),
    )
    .unwrap();
    let mut operations = f.local.authority.operations().to_vec();
    operations.push(hub_store::mailbox::test_support::authorize(
        &f.local.root,
        &another,
        hub_core::ids::IrohEndpointId::from_bytes([199; 32]),
        f.local.authority.governance_heads().to_vec(),
        2,
    ));
    operations.push(
        f.local
            .root
            .revoke_device_with_lanes(
                f.sibling.device_id(),
                f.sibling.generation(),
                0,
                None,
                hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
                None,
                hub_core::governance::GovernanceRefs::new(vec![
                    operations.last().unwrap().unsigned.governance_op_id,
                ])
                .unwrap(),
                3,
                1,
            )
            .unwrap(),
    );
    for height in 4..54 {
        operations.push(hub_store::mailbox::test_support::authorize(
            &f.local.root,
            &another,
            hub_core::ids::IrohEndpointId::from_bytes([199; 32]),
            vec![operations.last().unwrap().unsigned.governance_op_id],
            height,
        ));
    }
    let updated =
        hub_viewbase::ValidatedMailboxAuthority::validate(f.local.account(), operations).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(f.local.account(), updated)
        .unwrap();
    f.store
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    let after = compose();
    assert_eq!(before.ext.author_manifest_id, after.ext.author_manifest_id);
    assert_eq!(
        hub_core::relationship_publication::derive_relationship_mailbox_request_id(&before)
            .unwrap(),
        hub_core::relationship_publication::derive_relationship_mailbox_request_id(&after).unwrap()
    );
    assert_eq!(
        hub_core::codec::encode_canonical_body(&before).unwrap(),
        hub_core::codec::encode_canonical_body(&after).unwrap()
    );
}
