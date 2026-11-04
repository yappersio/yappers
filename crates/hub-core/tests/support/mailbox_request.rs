//! Canonical first-contact fixtures; dummy signatures grant no cryptographic authority.
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBytes,
    ids::{AccountId, DeviceId, ManifestId},
    mailbox::{
        authority::{AuthorityLocator, AuthorityRoute},
        ids::{GrantId, StoreId},
        request::{RequestBootstrap, RequestEntry, RequestPlain, RequestPlainExtensions},
        service::StoreIntroduction,
        ticket::{ContactTicket, DeviceCertificate, StoreTicket},
    },
    wire::Ed25519Signature,
};
/// Builds bounded shape fixtures; dummy signatures establish no author authority.
pub fn request(sender: AccountId, recipient: AccountId, manifest: ManifestId) -> RequestPlain {
    RequestPlain {
        request_id: [20; 16],
        sender,
        recipient,
        name: BoundedBytes::new(b"Peer".to_vec()).unwrap(),
        greeting: BoundedBytes::new(b"Hello".to_vec()).unwrap(),
        created_at: 3,
        signature: Ed25519Signature::from_bytes([20; 64]),
        ext: RequestPlainExtensions {
            mailbox: Some(hub_core::mailbox::request::RequestMailbox {
                certificate: certificate(),
                reply_ticket: ticket(),
                sender_bootstrap: bootstrap(),
                authority: locator(),
                ext: Default::default(),
            }),
            author_manifest_id: Some(manifest.into_bytes()),
            ..Default::default()
        },
    }
}
fn locator() -> CanonicalBytes<AuthorityLocator, 1419> {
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
fn bootstrap() -> CanonicalBytes<RequestBootstrap, 456> {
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
fn certificate() -> CanonicalBytes<DeviceCertificate, 262> {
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
fn ticket() -> CanonicalBytes<ContactTicket, 584> {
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
