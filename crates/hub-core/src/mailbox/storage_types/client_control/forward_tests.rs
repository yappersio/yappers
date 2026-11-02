//! Every client control row retains future optional data through a known-field update.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalBody, CanonicalWireError, decode_canonical_body,
        decode_canonical_body_preserving_unknown, encode_canonical_body,
    },
    mailbox::{
        authority::AuthorityRoute,
        grants::{Grant, GrantKind, GrantState, GrantUpdate},
        request::{RequestBootstrap, RequestEntry},
        service::StoreIntroduction,
        ticket::{ContactTicket, DeviceCertificate, StoreTicket},
    },
    wire::Ed25519Signature,
};
pub(in crate::mailbox::storage_types) fn forward<T: CanonicalBody>(
    value: T,
    mutate: impl FnOnce(&mut T),
) {
    let original = encode_canonical_body(&value).unwrap();
    let mut even = original.clone();
    even.extend_from_slice(&[3, 2, 1, 9]);
    let mut row = decode_canonical_body::<T>(&even).unwrap();
    assert_eq!(encode_canonical_body(&row).unwrap(), even);
    mutate(&mut row);
    let rewritten = encode_canonical_body(&row).unwrap();
    assert!(rewritten.ends_with(&[3, 2, 1, 9]));
    assert_eq!(
        encode_canonical_body(&decode_canonical_body::<T>(&rewritten).unwrap()).unwrap(),
        rewritten
    );
    let mut critical = original;
    critical.extend_from_slice(&[3, 3, 1, 7]);
    assert!(matches!(
        decode_canonical_body::<T>(&critical),
        Err(CanonicalWireError::Unknown(_))
    ));
    let (retained, unknown) = decode_canonical_body_preserving_unknown::<T>(&critical).unwrap();
    assert!(unknown.is_some());
    assert_eq!(encode_canonical_body(&retained).unwrap(), critical);
}
#[test]
fn retained_request_keys_preserve_optional_fields_and_refuse_unknown_semantics() {
    forward(
        ClientControlRevision {
            account: AccountId::from_bytes([1; 32]),
            revision: 1,
            ext: Default::default(),
        },
        |r| r.revision += 1,
    );
    forward(
        ClientRequestKeyRow {
            account: AccountId::from_bytes([1; 32]),
            mrs: [2; 32],
            epoch: 1,
            bootstrap: bootstrap(),
            ext: Default::default(),
        },
        |r| r.epoch += 1,
    );
    forward(
        ClientDiscoverySourceRow {
            account: AccountId::from_bytes([1; 32]),
            authority_epoch: 1,
            request_epoch: 1,
            authority_mrs: [2; 32],
            request_mrs: [2; 32],
            authority: locator(),
            bootstrap: bootstrap(),
            ext: Default::default(),
        },
        |r| r.authority_epoch += 1,
    );
}
pub(in crate::mailbox::storage_types) fn locator() -> CanonicalBytes<AuthorityLocator, 1419> {
    CanonicalBytes::from_value(&AuthorityLocator {
        manifest_id: [0; 32],
        revision: 0,
        plaintext_hash: [0; 32],
        seal_key: [1; 32],
        routes: BoundedVec::new(vec![
            CanonicalBytes::from_value(&AuthorityRoute {
                store: CanonicalBytes::from_value(&StoreIntroduction {
                    store_id: StoreId::from_bytes([1; 16]),
                    endpoint: [2; 32],
                    service_key: [3; 32],
                    relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
                    expires_at: 1,
                    signature: Ed25519Signature::from_bytes([0; 64]),
                    ext: Default::default(),
                })
                .unwrap(),
                record_id: [0; 32],
                read_grant: GrantId::from_bytes([4; 16]),
                read_seed: [5; 32],
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}
pub(in crate::mailbox::storage_types) fn bootstrap() -> CanonicalBytes<RequestBootstrap, 456> {
    CanonicalBytes::from_value(&RequestBootstrap {
        epoch: 1,
        request_key: [1; 32],
        copy_key: [2; 32],
        entries: BoundedVec::new(vec![
            CanonicalBytes::from_value(&RequestEntry {
                store_id: StoreId::from_bytes([1; 16]),
                entry_id: [3; 16],
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        invitation_token: [4; 32],
        authority_access_hash: [5; 32],
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap()
}
pub(in crate::mailbox::storage_types) fn certificate() -> CanonicalBytes<DeviceCertificate, 262> {
    CanonicalBytes::from_value(&DeviceCertificate {
        device_id: DeviceId::from_bytes([1; 32]),
        device_generation: 1,
        signing_key: [2; 32],
        encryption_key: [3; 32],
        pending: false,
        authorization_id: [4; 32],
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap()
}
pub(in crate::mailbox::storage_types) fn ticket() -> CanonicalBytes<ContactTicket, 584> {
    CanonicalBytes::from_value(&ContactTicket {
        stores: BoundedVec::new(vec![
            CanonicalBytes::from_value(&StoreTicket {
                store_id: StoreId::from_bytes([1; 16]),
                grant_id: GrantId::from_bytes([2; 16]),
                grant_revision: 1,
                write_seed: [3; 32],
                outer_key: [4; 32],
                epoch: 1,
                copy_key: [5; 32],
                retention_seconds: 86400,
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        issuer_device: DeviceId::from_bytes([1; 32]),
        issuer_generation: 1,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap()
}
#[test]
fn all_control_rows_keep_even_fields_and_classify_critical_fields_unknown() {
    let account = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let store = StoreId::from_bytes([1; 16]);
    forward(
        ClientAuthorityRow {
            account,
            peer,
            fingerprint: [3; 32],
            revision: 1,
            operations: 1,
            operation_bytes: 1,
            read_only: false,
            format_level: 1,
            manifest: None,
            heads: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        },
        |r| r.revision += 1,
    );
    forward(
        ClientRevocationRow {
            account,
            peer,
            device: DeviceId::from_bytes([4; 32]),
            generation: 1,
            ext: Default::default(),
        },
        |r| r.generation += 1,
    );
    forward(
        ClientControlRow {
            account,
            mrs: [1; 32],
            authority_mrs: [2; 32],
            request_mrs: [3; 32],
            epoch: 1,
            authority_epoch: 1,
            request_epoch: 1,
            publisher_revision: 1,
            own_authority: locator(),
            root_bootstrap: bootstrap(),
            bootstrap_authority_epoch: 1,
            request_authority: locator(),
            discovery_ready: true,
            ext: Default::default(),
        },
        |r| r.publisher_revision += 1,
    );
    forward(
        ClientStoreControlRow {
            account,
            store,
            roster: CanonicalBytes::from_value(&crate::mailbox::control_tests::roster()).unwrap(),
            incarnation: [0; 16],
            control_revision: 1,
            ready: false,
            grant_digest: [0; 32],
            ext: Default::default(),
        },
        |r| r.control_revision += 1,
    );
    let grant = Grant {
        id: GrantId::from_bytes([2; 16]),
        write_key: [3; 32],
        revision: 1,
        max_items: 1,
        max_bytes: 1024,
        message_wakes_per_hour: 1,
        call_wakes_per_hour: 1,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    let decision = CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WRITE,
        id: grant.id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    forward(
        ClientGrantOwnerRow {
            account,
            store,
            grant: grant.id,
            peer,
            epoch: 1,
            decision,
            ext: Default::default(),
        },
        |r| r.epoch += 1,
    );
    forward(
        ClientRetainedSecretRow {
            account,
            secret: CanonicalBytes::from_value(&RetainedSecret {
                mrs: [8; 32],
                epoch: 1,
                last_not_after: 9,
                ext: Default::default(),
            })
            .unwrap(),
            ext: Default::default(),
        },
        |r| r.account = peer,
    );
    forward(
        ClientControlUsage {
            rows: 1,
            bytes: 2,
            ext: Default::default(),
        },
        |r| r.bytes += 1,
    );
    forward(
        ClientGrantCounts {
            account,
            store,
            active: 1,
            retired: 0,
            ext: Default::default(),
        },
        |r| r.active += 1,
    );
}

#[test]
fn initial_setup_keeps_the_full_extension_reservation_at_its_exact_maximum() {
    let mut ext = crate::codec::OpaqueExtensions::default();
    ext.unknown.push(2, vec![7; 61]);
    let row = super::ClientInitialSetup {
        account: crate::ids::AccountId::from_bytes([255; 32]),
        device: crate::ids::DeviceId::from_bytes([255; 32]),
        generation: u32::MAX,
        authorization: [255; 32],
        completed: true,
        ext,
    };
    assert_eq!(super::ClientInitialSetup::STRUCTURAL_MAX_BYTES, 166);
    let bytes = crate::codec::encode_canonical_body(&row).unwrap();
    assert_eq!(bytes.len(), 166);
    assert!(
        crate::codec::decode_canonical_body::<super::ClientInitialSetup>(&bytes).unwrap() == row
    );
}
