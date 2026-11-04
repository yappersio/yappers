//! Current first-contact, issuer/recipient and service-pin vectors.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use hub_core::bounded::BoundedBytes;
use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::governance::GovernanceRefs;
use hub_core::ids::AccountId;
use hub_core::ids::IrohEndpointId;
use hub_core::mailbox::authority::AuthorityLocator;
use hub_core::mailbox::authority::AuthorityRoute;
use hub_core::mailbox::ids::GrantId;
use hub_core::mailbox::ids::StoreId;
use hub_core::mailbox::request::RequestBootstrap;
use hub_core::mailbox::request::RequestEntry;
use hub_core::mailbox::request::RequestPlain;
use hub_core::mailbox::service::StoreIntroduction;
use hub_core::mailbox::ticket::ContactTicket;
use hub_core::mailbox::ticket::StoreTicket;
use hub_core::manifest::ActiveDeviceEntry;
use hub_core::manifest::ActiveDevices;
use hub_core::manifest::DeviceManifest;
use hub_core::manifest::ManifestIdBody;
use hub_core::manifest::derive_manifest_id;
use hub_core::wire::Ed25519PublicKey;
use hub_core::wire::Ed25519Signature;
use hub_core::wire::WireVersion;
use zeroize::Zeroizing;

use super::*;

pub(super) fn fixture() -> (RequestPlain, DeviceManifest, Ed25519PublicKey) {
    let (root, device, certificate, _) = super::verification_tests::fixture();
    let service = MailboxSigningKey::from_seed(Zeroizing::new([6; 32]));
    let store_id = StoreId::from_bytes([0x11; 16]);
    let mut introduction = StoreIntroduction {
        store_id,
        endpoint: [8; 32],
        service_key: service.public_key().into_bytes(),
        relay_hint: BoundedBytes::new(vec![]).unwrap(),
        expires_at: 9000,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    introduction.signature = service
        .sign_persistent(
            PersistentDomain::StoreIntroduction,
            &[],
            &introduction.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let read_key = MailboxSigningKey::from_seed(Zeroizing::new([2; 32])).public_key();
    let read_grant = authority_read_id(
        hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
        read_key,
    )
    .unwrap();
    let route = AuthorityRoute {
        store: CanonicalBytes::from_value(&introduction).unwrap(),
        record_id: [0; 32],
        read_grant,
        read_seed: [2; 32],
        ext: Default::default(),
    };
    let locator = AuthorityLocator {
        manifest_id: [0; 32],
        revision: 0,
        plaintext_hash: [0; 32],
        seal_key: [8; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap(),
        ext: Default::default(),
    };
    let mut tuple = Vec::new();
    tuple.extend_from_slice(store_id.as_bytes());
    tuple.extend_from_slice(service.public_key().as_bytes());
    tuple.extend_from_slice(read_grant.as_bytes());
    tuple.extend_from_slice(read_key.as_bytes());
    let bootstrap = root
        .sign_mailbox_request_bootstrap(RequestBootstrap {
            epoch: 1,
            request_key: device.encryption_key().public_key().into_bytes(),
            copy_key: [3; 32],
            entries: BoundedVec::new(vec![
                CanonicalBytes::from_value(&RequestEntry {
                    store_id,
                    entry_id: [4; 16],
                    ext: Default::default(),
                })
                .unwrap(),
            ])
            .unwrap(),
            invitation_token: [5; 32],
            authority_access_hash: authority_access_hash(
                &locator.seal_key,
                &[tuple.try_into().unwrap()],
            )
            .unwrap(),
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap();
    let contact = AccountId::from_bytes([0x42; 32]);
    let ticket = device
        .sign_mailbox_ticket(
            root.account_id(),
            contact,
            ContactTicket {
                stores: BoundedVec::new(vec![
                    CanonicalBytes::from_value(&StoreTicket {
                        store_id,
                        grant_id: GrantId::from_bytes([9; 16]),
                        grant_revision: 1,
                        write_seed: [9; 32],
                        outer_key: device.encryption_key().public_key().into_bytes(),
                        epoch: 1,
                        copy_key: [10; 32],
                        retention_seconds: 2592000,
                        ext: Default::default(),
                    })
                    .unwrap(),
                ])
                .unwrap(),
                issuer_device: device.device_id(),
                issuer_generation: device.generation(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    let body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation: 1,
        governance_heads: GovernanceRefs::new(vec![]).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([11; 32]),
        }])
        .unwrap(),
        ext: Default::default(),
    };
    let current = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&body).unwrap(),
        id_body: body,
    };
    let mut request = RequestPlain {
        request_id: [12; 16],
        sender: root.account_id(),
        name: BoundedBytes::new(b"sender".to_vec()).unwrap(),
        recipient: contact,
        greeting: BoundedBytes::new(b"hello".to_vec()).unwrap(),
        created_at: 5000,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: hub_core::mailbox::request::RequestPlainExtensions {
            mailbox: Some(hub_core::mailbox::request::RequestMailbox {
                certificate: CanonicalBytes::from_value(&certificate).unwrap(),
                reply_ticket: CanonicalBytes::from_value(&ticket).unwrap(),
                sender_bootstrap: CanonicalBytes::from_value(&bootstrap).unwrap(),
                authority: CanonicalBytes::from_value(&locator).unwrap(),
                ext: Default::default(),
            }),
            author_manifest_id: Some(current.manifest_id.into_bytes()),
            ..Default::default()
        },
    };
    let (seed, _) = device.secret_parts();
    request.signature = MailboxSigningKey::from_seed(seed)
        .sign_persistent(
            PersistentDomain::Request,
            &[root.account_id().as_bytes()],
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    (request, current, service.public_key())
}

#[test]
fn first_contact_accepts_matching_latest_active_device_and_reply_authority() {
    let (request, current, pin) = fixture();
    verify_request_for_current_manifest(&request, request.recipient, &current, |_| Some(pin))
        .unwrap();
    assert!(
        verify_request_for_current_manifest(
            &request,
            AccountId::from_bytes([0x43; 32]),
            &current,
            |_| Some(pin)
        )
        .is_err()
    );
    assert!(
        verify_request_for_current_manifest(&request, request.recipient, &current, |_| None)
            .is_ok()
    );
    assert!(
        verify_request_for_current_manifest(&request, request.recipient, &current, |_| Some(
            Ed25519PublicKey::from_bytes([7; 32])
        ))
        .is_err()
    );
}

#[test]
fn removed_device_cannot_reuse_authentic_certificate_to_introduce_itself() {
    let (request, mut current, pin) = fixture();
    current.id_body.active_devices = ActiveDevices::new(vec![]).unwrap();
    current.manifest_id = derive_manifest_id(&current.id_body).unwrap();
    assert!(
        verify_request_for_current_manifest(&request, request.recipient, &current, |_| Some(pin))
            .is_err()
    );
    let certificate = request.mailbox().unwrap().certificate.decode().unwrap();
    let verified = verify_certificate(request.sender, &certificate).unwrap();
    let ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
    assert!(verify_contact_ticket(&verified, AccountId::from_bytes([0x43; 32]), &ticket).is_err());
}

#[test]
fn request_shape_rejects_zero_identity_and_non_utf8_text() {
    let (request, _, _) = fixture();
    let mutations: &[fn(&mut RequestPlain)] = &[
        |value| value.request_id = [0; 16],
        |value| value.name = BoundedBytes::new(vec![0xff]).unwrap(),
        |value| value.greeting = BoundedBytes::new(vec![0xff]).unwrap(),
    ];
    for mutate in mutations {
        let mut malformed = request.clone();
        mutate(&mut malformed);
        assert!(hub_core::codec::encode_canonical_body(&malformed).is_err());
    }
}

#[test]
fn tampered_allocation_bound_route_id_fails_root_access_commitment() {
    let (request, _, pin) = fixture();
    let bootstrap = request
        .mailbox()
        .unwrap()
        .sender_bootstrap
        .decode()
        .unwrap();
    let mut locator = request.mailbox().unwrap().authority.decode().unwrap();
    assert!(verify_bootstrap_access(request.sender, &bootstrap, &locator, |_| Some(pin)).is_ok());
    let mut route = locator.routes.as_slice().first().unwrap().decode().unwrap();
    route.read_grant = hub_core::mailbox::allocation_binding::grant_id(
        hub_core::mailbox::ids::AllocationId::from_bytes([0x45; 32]),
        MailboxSigningKey::from_seed(Zeroizing::new(route.read_seed))
            .public_key()
            .as_bytes(),
    )
    .unwrap();
    locator.routes = BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap();
    assert!(matches!(
        verify_bootstrap_access(request.sender, &bootstrap, &locator, |_| Some(pin)),
        Err(crate::CryptoError::SigningIdentityMismatch)
    ));
}

#[test]
fn root_scoped_home_service_does_not_allow_a_different_self_signed_service() {
    let (request, _, _) = fixture();
    let bootstrap = request
        .mailbox()
        .unwrap()
        .sender_bootstrap
        .decode()
        .unwrap();
    let mut locator = request.mailbox().unwrap().authority.decode().unwrap();
    verify_bootstrap_access(request.sender, &bootstrap, &locator, |_| None).unwrap();
    let mut route = locator.routes.as_slice().first().unwrap().decode().unwrap();
    let mut introduction = route.store.decode().unwrap();
    let impostor = MailboxSigningKey::from_seed(Zeroizing::new([91; 32]));
    introduction.service_key = impostor.public_key().into_bytes();
    introduction.signature = impostor
        .sign_persistent(
            PersistentDomain::StoreIntroduction,
            &[],
            &introduction.unsigned_bytes().unwrap(),
        )
        .unwrap();
    route.store = CanonicalBytes::from_value(&introduction).unwrap();
    locator.routes = BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap();
    assert!(verify_bootstrap_access(request.sender, &bootstrap, &locator, |_| None).is_err());
}
