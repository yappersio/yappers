//! Actual root-vault fresh setup uses admitted service material and real device-derived slots.
//! Service-signed test admissions exercise composition; no remote Allocate or publication is claimed.
use hub_app::mailbox::initial_setup::{InitialSetupError, InitialStore, compose_initial_state};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalBytes},
    mailbox::{
        ids::StoreId,
        provisioning::{AllocationCertificate, Plan},
        replies::DescribeReply,
        service::Descriptor,
    },
    wire::Ed25519Signature,
};
use hub_crypto::{
    RootVaultSession, VaultPassword, VaultRecordKind,
    mailbox::{MailboxSigningKey, verify_roster},
};
use hub_net::mailbox_probe::{StorePin, VerifiedStoreRoute, verify_probe_description};
use hub_store::{VaultKey, mailbox::test_support::Entropy};
use hub_viewbase::ValidatedMailboxAuthority;
#[path = "support/current_account.rs"]
#[allow(
    dead_code,
    reason = "shared fixture also serves consent and discovery integration tests"
)]
mod current_account;
use current_account::Account;
const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
#[path = "mailbox_initial_setup/signup_transport.rs"]
mod signup_transport;

fn root(account: &Account) -> RootVaultSession {
    account
        .app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account.id, VaultRecordKind::Root),
            &VaultPassword::new("current-first-contact-fixture"),
            1000,
        )
        .unwrap()
}
fn admission(
    root: &RootVaultSession,
    marker: u8,
) -> (
    VerifiedStoreRoute,
    CanonicalBytes<AllocationCertificate, { AllocationCertificate::MAX_BODY_BYTES }>,
) {
    let store = StoreId::from_bytes([marker; 16]);
    let service = MailboxSigningKey::from_seed([91; 32].into());
    let plan = CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap();
    let (descriptor, introduction) = service
        .sign_service_description(
            Descriptor {
                store_id: store,
                endpoint: *hub_net::IrohSecretKey::from_bytes(&[marker + 100; 32])
                    .public()
                    .as_bytes(),
                service_key: service.public_key().into_bytes(),
                region: BoundedBytes::new(b"isolated-test".to_vec()).unwrap(),
                relays: BoundedVec::new(Vec::new()).unwrap(),
                issued_at: 1000,
                expires_at: 1000 + hub_crypto::mailbox::DESCRIPTOR_LIFETIME_MS,
                optional_flags: 0,
                plan: plan.clone(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
            BoundedBytes::new(Vec::new()).unwrap(),
        )
        .unwrap();
    let reply = DescribeReply {
        descriptor: CanonicalBytes::from_value(&descriptor).unwrap(),
        introduction: CanonicalBytes::from_value(&introduction).unwrap(),
        server_time_ms: Some(1000),
        certificate: None,
        ext: Default::default(),
    };
    let pin = StorePin::configured(store, service.public_key());
    let route = verify_probe_description(pin, descriptor.endpoint, &reply, 1000).unwrap();
    let derived = root.mailbox_root(store).unwrap();
    let certificate = service
        .sign_allocation_certificate(
            service.public_key(),
            AllocationCertificate {
                store_id: store,
                allocation: derived.allocation(),
                recovery_key: derived.recovery_signing().public_key().into_bytes(),
                recovery_encryption_key: derived.recovery_encryption().public_key().into_bytes(),
                plan,
                certificate_id: [marker; 16],
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    (route, CanonicalBytes::from_value(&certificate).unwrap())
}

#[test]
fn initial_image_uses_fresh_secret_actual_slots_and_existing_verified_install() {
    let account = Account::new_unconfigured(WORDS, 31);
    let root = root(&account);
    let (first_route, first_cert) = admission(&root, 1);
    let (second_route, second_cert) = admission(&root, 2);
    let stores = [
        InitialStore::verified(&root, &second_route, second_cert, 1000).unwrap(),
        InitialStore::verified(&root, &first_route, first_cert, 1000).unwrap(),
    ];
    let authority =
        ValidatedMailboxAuthority::validate(account.id, account.operations.clone()).unwrap();
    let image = compose_initial_state(
        &root,
        &account.device,
        &authority,
        &stores,
        &[],
        &mut Entropy(61),
    )
    .unwrap();
    let independent = compose_initial_state(
        &root,
        &account.device,
        &authority,
        &stores,
        &[],
        &mut Entropy(62),
    )
    .unwrap();
    assert_ne!(image.mrs, independent.mrs);
    assert_ne!(
        image.root_bootstrap.as_bytes(),
        independent.root_bootstrap.as_bytes()
    );
    for (index, exact) in image.rosters.as_slice().iter().enumerate() {
        let roster = exact.decode().unwrap();
        assert_eq!(
            roster.store_id,
            StoreId::from_bytes([u8::try_from(index + 1).unwrap(); 16])
        );
        let derived = root.mailbox_root(roster.store_id).unwrap();
        verify_roster(
            &roster,
            first_route.pin().service_key(),
            roster.store_id,
            derived.allocation(),
        )
        .unwrap();
        let actual = account
            .device
            .derive_mailbox_slot(roster.store_id, derived.allocation())
            .unwrap();
        assert_eq!(
            roster.slots.as_slice()[0].decode().unwrap().slot_key,
            actual.public_key().into_bytes()
        );
    }
    let control = account
        .app
        .store()
        .mailbox()
        .prepare_control_authority(account.id, authority)
        .unwrap();
    account
        .app
        .store()
        .mailbox()
        .install_control_authority(control)
        .unwrap();
    let prepared = account
        .app
        .store()
        .mailbox()
        .prepare_control_image(account.id, image, |_| Some(first_route.pin().service_key()))
        .unwrap();
    account
        .app
        .store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
    for route in [first_route, second_route] {
        assert!(
            !account
                .app
                .store()
                .mailbox()
                .store_control(account.id, route.pin().store_id())
                .unwrap()
                .unwrap()
                .ready,
            "local composition never fabricates remote readiness"
        );
    }
}

#[test]
fn another_root_and_expired_introduction_cannot_enter_initial_composition() {
    let account = Account::new_unconfigured(WORDS, 41);
    let other = Account::new_unconfigured(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
        51,
    );
    let root = root(&account);
    let other_root = self::root(&other);
    let (route, certificate) = admission(&root, 1);
    assert!(matches!(
        InitialStore::verified(&other_root, &route, certificate.clone(), 1000),
        Err(InitialSetupError::Binding)
    ));
    assert!(matches!(
        InitialStore::verified(&root, &route, certificate, route.introduction().expires_at),
        Err(InitialSetupError::Binding)
    ));
}

#[test]
fn forged_admission_and_duplicate_sources_never_install_fresh_control() {
    let account = Account::new_unconfigured(WORDS, 61);
    let root = root(&account);
    let (route, certificate) = admission(&root, 1);
    let mut forged = certificate.decode().unwrap();
    forged.signature = Ed25519Signature::from_bytes([0; 64]);
    assert!(matches!(
        InitialStore::verified(
            &root,
            &route,
            CanonicalBytes::from_value(&forged).unwrap(),
            1000
        ),
        Err(InitialSetupError::Crypto(_))
    ));
    let stores = [
        InitialStore::verified(&root, &route, certificate.clone(), 1000).unwrap(),
        InitialStore::verified(&root, &route, certificate, 1000).unwrap(),
    ];
    let authority =
        ValidatedMailboxAuthority::validate(account.id, account.operations.clone()).unwrap();
    assert!(matches!(
        compose_initial_state(
            &root,
            &account.device,
            &authority,
            &stores,
            &[],
            &mut Entropy(81)
        ),
        Err(InitialSetupError::Binding)
    ));
    assert!(
        account
            .app
            .store()
            .mailbox()
            .current_control_image(account.id)
            .unwrap()
            .is_none()
    );
}
