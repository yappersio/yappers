//! Real root/service control and discovery shared by product and integration fixtures.
//! Public repository gates validate all supplied account credentials; no network work runs here.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use hub_app::HubApp;
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, decode_canonical_body},
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope},
    mailbox::{request::FriendDiscovery, service::CatalogEntry, sync_types::MailboxSyncState},
    wire::{Ed25519Signature, GovernanceActionKind},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, mailbox::PersistentDomain};
use hub_net::{mailbox_catalog::MailboxCatalog, mailbox_probe::StorePin};
use hub_store::mailbox::test_support::{
    Fixture, certificate, owner_publication_image_for, owner_service,
};
use hub_viewbase::ValidatedMailboxAuthority;
#[path = "setup/card.rs"]
mod card;

/// Creates a current legal two-store owner image using the fixture's actual root/device.
fn image(
    mnemonic: &AccountMnemonic,
    device: &DeviceKeyBundle,
    operations: &[GovernanceEnvelope],
    epoch: u32,
) -> MailboxSyncState {
    let root = mnemonic.derive_root_signing_key().unwrap();
    let authorization = operations
        .iter()
        .find(|operation| {
            operation.unsigned.id_body.action_kind == GovernanceActionKind::AUTHORIZE
                && decode_canonical_body::<DeviceAuthorizedPayload>(
                    operation.unsigned.id_body.action_payload.as_slice(),
                )
                .is_ok_and(|author| {
                    author.device_id == device.device_id()
                        && author.device_generation == device.generation()
                })
        })
        .expect("fixture author has a real root authorization");
    let certificate = certificate(
        &root,
        device,
        authorization.unsigned.governance_op_id.into_bytes(),
    );
    let mut image = owner_publication_image_for(mnemonic, &root, &certificate, epoch, epoch, epoch);
    image.rosters = BoundedVec::new(
        image
            .rosters
            .as_slice()
            .iter()
            .map(|exact| {
                let mut roster = exact.decode().unwrap();
                let slot = device
                    .derive_mailbox_slot(roster.store_id, roster.allocation)
                    .unwrap();
                roster.slots = BoundedVec::new(vec![
                    CanonicalBytes::from_value(&hub_core::mailbox::provisioning::RosterSlot {
                        slot: hub_crypto::mailbox::slot_id(slot.public_key(), roster.store_id)
                            .unwrap(),
                        slot_key: slot.public_key().into_bytes(),
                        pending: false,
                        activation_rule: None,
                        ext: Default::default(),
                    })
                    .unwrap(),
                ])
                .unwrap();
                let root = mnemonic.derive_mailbox_root(roster.store_id).unwrap();
                CanonicalBytes::from_value(
                    &root
                        .recovery_signing()
                        .sign_root_slot_roster(owner_service().public_key(), roster)
                        .unwrap(),
                )
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    let mut locator = image.own_authority.decode().unwrap();
    locator.routes = BoundedVec::new(
        locator
            .routes
            .as_slice()
            .iter()
            .map(|exact| {
                let mut route = exact.decode().unwrap();
                let mut intro = route.store.decode().unwrap();
                // Product fixtures use both small logical clocks and wall-clock dates.
                intro.expires_at = u64::MAX;
                intro.signature = owner_service()
                    .sign_persistent(
                        PersistentDomain::StoreIntroduction,
                        &[],
                        &intro.unsigned_bytes().unwrap(),
                    )
                    .unwrap();
                route.store = CanonicalBytes::from_value(&intro).unwrap();
                CanonicalBytes::from_value(&route).unwrap()
            })
            .collect(),
    )
    .unwrap();
    image.own_authority = CanonicalBytes::from_value(&locator).unwrap();
    image
}

/// Installs explicit test service pins, without constructing an endpoint or contacting a server.
pub fn configure(app: &HubApp) {
    let service = owner_service();
    let sources = Fixture::stores()
        .into_iter()
        .map(|store_id| {
            let mut entry = CatalogEntry {
                service_key: service.public_key().into_bytes(),
                store_id,
                endpoints: BoundedVec::new(vec![
                    *hub_net::IrohSecretKey::from_bytes(&[92; 32])
                        .public()
                        .as_bytes(),
                ])
                .unwrap(),
                trusted_relays: BoundedVec::new(Vec::new()).unwrap(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            };
            entry.signature = service
                .sign_persistent(
                    PersistentDomain::Catalog,
                    &[],
                    &entry.unsigned_bytes().unwrap(),
                )
                .unwrap();
            (
                StorePin::configured(store_id, service.public_key()),
                CanonicalBytes::from_value(&entry).unwrap(),
            )
        })
        .collect();
    let loaded = MailboxCatalog::from_configuration(sources).unwrap();
    assert!(loaded.issues.is_empty());
    app.configure_mailbox_catalog(loaded.catalog).unwrap();
}

/// Installs the local fixture's real root/control state; this grants no friendship.
pub fn install_local(
    app: &HubApp,
    mnemonic: &AccountMnemonic,
    device: &DeviceKeyBundle,
    operations: &[GovernanceEnvelope],
) {
    configure(app);
    let account = mnemonic.derive_root_signing_key().unwrap().account_id();
    assert_eq!(
        app.store().local_identity().unwrap().unwrap().account_id(),
        account
    );
    let authority = ValidatedMailboxAuthority::validate(account, operations.to_vec()).unwrap();
    let local_card = card::compose(device, &authority);
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_authority(account, authority)
        .unwrap();
    app.store()
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(account, image(mnemonic, device, operations, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    app.store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
    if app
        .store()
        .hub_cards()
        .local_route_card(account)
        .unwrap()
        .is_none()
    {
        app.install_local_hub_card(&local_card, 1_000).unwrap();
    }
}

/// Advances explicitly root/service-signed control components without network work.
#[allow(
    dead_code,
    reason = "shared fixture operation used by epoch-rotation targets"
)]
pub fn advance_epoch(
    app: &HubApp,
    mnemonic: &AccountMnemonic,
    device: &DeviceKeyBundle,
    operations: &[GovernanceEnvelope],
    epoch: u32,
) {
    let account = mnemonic.derive_root_signing_key().unwrap().account_id();
    let current = app
        .store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    assert!(epoch > current.row().epoch);
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(account, image(mnemonic, device, operations, epoch), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    app.store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
}

/// Retains a fixture peer's verified governance and exact signed discovery without accepting it.
pub fn install_peer(
    app: &HubApp,
    mnemonic: &AccountMnemonic,
    device: &DeviceKeyBundle,
    operations: &[GovernanceEnvelope],
) {
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    let account = mnemonic.derive_root_signing_key().unwrap().account_id();
    install_peer_authority(app, account, operations);
    let peer = ValidatedMailboxAuthority::validate(account, operations.to_vec()).unwrap();
    install_peer_card(app, &card::compose(device, &peer), operations);
    let image = image(mnemonic, device, operations, 1);
    let discovery = FriendDiscovery {
        account_id: account,
        name: hub_core::bounded::BoundedBytes::new(b"Test peer".to_vec()).unwrap(),
        ext: hub_core::mailbox::request::FriendDiscoveryExtensions {
            mailbox: Some(hub_core::mailbox::request::MailboxDiscovery {
                bootstrap: image.root_bootstrap,
                authority: image.own_authority,
                ext: Default::default(),
            }),
            ..Default::default()
        },
    };
    app.store()
        .mailbox()
        .cache_request_discovery(
            local,
            &CanonicalBytes::from_value(&discovery).unwrap(),
            |_| Some(owner_service().public_key()),
        )
        .unwrap();
}

/// Installs a peer's complete authority through the real control and manifest repositories.
pub fn install_peer_authority(
    app: &HubApp,
    account: hub_core::ids::AccountId,
    operations: &[GovernanceEnvelope],
) {
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    let authority = ValidatedMailboxAuthority::validate(account, operations.to_vec()).unwrap();
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_authority(local, authority)
        .unwrap();
    app.store()
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    app.store()
        .peer_governance()
        .merge_verified_closure(local, account, operations)
        .unwrap();
    let complete = hub_viewbase::validate_complete_governance(account, operations).unwrap();
    let manifest = complete.authority_snapshot().unwrap();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(manifest.manifest(), operations)
        .unwrap();
    app.persist_validated_manifest(&catalog, manifest.manifest().manifest_id)
        .unwrap();
}

/// Installs the exact live card through the same verified-closure gate as discovery import.
pub fn install_peer_card(
    app: &HubApp,
    card: &hub_core::hub_card::HubCard,
    operations: &[GovernanceEnvelope],
) {
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    let closure = hub_viewbase::ValidatedGovernanceClosure::validate(
        card.unsigned.account_id,
        operations.to_vec(),
    )
    .unwrap();
    let verified = hub_crypto::verify_hub_card(card, closure.manifest()).unwrap();
    app.store()
        .hub_cards()
        .put_bootstrap_contact_validated(local, &closure, &verified)
        .unwrap();
}
