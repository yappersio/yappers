//! Real signed owner images use the shared account fixture and existing mailbox KDFs.
use super::Fixture;
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        authority::{AuthorityLocator, AuthorityRoute},
        provisioning::{AllocationCertificate, Plan, RootSlotRoster, RosterSlot},
        request::{RequestBootstrap, RequestEntry},
        service::StoreIntroduction,
        sync_types::RetainedSecret,
    },
    wire::Ed25519Signature,
};
use hub_core::{bounded::BoundedVec, codec::CanonicalBytes, mailbox::sync_types::MailboxSyncState};
use hub_crypto::mailbox::{
    MailboxSecret, MailboxSigningKey, PersistentDomain, authority_read_id, slot_id,
};

/// Stable service signer used by the isolated owner-control fixtures.
pub fn owner_service() -> MailboxSigningKey {
    MailboxSigningKey::from_seed([91; 32].into())
}
/// Creates the same real owner image with active exact authority-read decisions for publication tests.
pub fn owner_publication_image(
    f: &Fixture,
    outer: u32,
    authority: u32,
    request: u32,
) -> MailboxSyncState {
    owner_publication_image_for(
        &f.local.mnemonic,
        &f.local.root,
        &f.local.certificate,
        outer,
        authority,
        request,
    )
}
/// Builds the same publication fixture for existing product-test account credentials.
/// This creates signed test material only; it never installs authority or confirms a service.
pub fn owner_publication_image_for(
    mnemonic: &hub_crypto::AccountMnemonic,
    root: &hub_crypto::RootSigningKey,
    certificate: &hub_core::mailbox::ticket::DeviceCertificate,
    outer: u32,
    authority: u32,
    request: u32,
) -> MailboxSyncState {
    use hub_core::mailbox::{
        allocation_binding::AllocationBindingExtensions,
        grants::{AuthorityReadGrant, GrantKind, GrantState, GrantUpdate, StoreGrantState},
    };
    let mut state = owner_image_for(mnemonic, root, certificate, outer, authority, request);
    let locator = state.own_authority.decode().unwrap();
    state.grants = BoundedVec::new(
        locator
            .routes
            .as_slice()
            .iter()
            .map(|route| {
                let route = route.decode().unwrap();
                let store = route.store.decode().unwrap().store_id;
                let read = MailboxSigningKey::from_seed(route.read_seed.into()).public_key();
                let grant = AuthorityReadGrant {
                    id: route.read_grant,
                    read_key: read.into_bytes(),
                    revision: 1,
                    state: GrantState::ACTIVE,
                    ext: Default::default(),
                };
                let update = GrantUpdate {
                    kind: GrantKind::AUTHORITY_READ,
                    id: route.read_grant,
                    payload: BoundedBytes::new(
                        hub_core::codec::encode_canonical_body(&grant).unwrap(),
                    )
                    .unwrap(),
                    ext: AllocationBindingExtensions::new(read.into_bytes()),
                };
                CanonicalBytes::from_value(&StoreGrantState {
                    store_id: store,
                    updates: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()])
                        .unwrap(),
                    ext: Default::default(),
                })
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    state
}
/// Creates a real signed two-store image with independently selected key epochs.
pub fn owner_image(f: &Fixture, outer: u32, authority: u32, request: u32) -> MailboxSyncState {
    owner_image_for(
        &f.local.mnemonic,
        &f.local.root,
        &f.local.certificate,
        outer,
        authority,
        request,
    )
}
/// Builds a root/service-signed owner image for an existing isolated test account.
pub fn owner_image_for(
    mnemonic: &hub_crypto::AccountMnemonic,
    root: &hub_crypto::RootSigningKey,
    certificate: &hub_core::mailbox::ticket::DeviceCertificate,
    outer: u32,
    authority: u32,
    request: u32,
) -> MailboxSyncState {
    let service = owner_service();
    let mrs = [37; 32];
    let secret = MailboxSecret::from_bytes(mrs.into());
    let zero = Ed25519Signature::from_bytes([0; 64]);
    let mut rosters = Vec::new();
    let mut routes = Vec::new();
    let mut entries = Vec::new();
    for (index, store) in Fixture::stores().into_iter().enumerate() {
        let mailbox_root = mnemonic.derive_mailbox_root(store).unwrap();
        let slot = MailboxSigningKey::from_seed([60 + index as u8; 32].into());
        let plan = CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap();
        let certificate = service
            .sign_allocation_certificate(
                service.public_key(),
                AllocationCertificate {
                    store_id: store,
                    allocation: mailbox_root.allocation(),
                    recovery_key: mailbox_root.recovery_signing().public_key().into_bytes(),
                    recovery_encryption_key: mailbox_root
                        .recovery_encryption()
                        .public_key()
                        .into_bytes(),
                    plan: plan.clone(),
                    certificate_id: [61; 16],
                    signature: zero,
                    ext: Default::default(),
                },
            )
            .unwrap();
        let roster = mailbox_root
            .recovery_signing()
            .sign_root_slot_roster(
                service.public_key(),
                RootSlotRoster {
                    store_id: store,
                    allocation: mailbox_root.allocation(),
                    recovery_key: certificate.recovery_key,
                    recovery_encryption_key: certificate.recovery_encryption_key,
                    certificate: CanonicalBytes::from_value(&certificate).unwrap(),
                    plan,
                    revision: u64::from(outer),
                    epoch: outer,
                    slots: BoundedVec::new(vec![
                        CanonicalBytes::from_value(&RosterSlot {
                            slot: slot_id(slot.public_key(), store).unwrap(),
                            slot_key: slot.public_key().into_bytes(),
                            pending: false,
                            activation_rule: None,
                            ext: Default::default(),
                        })
                        .unwrap(),
                    ])
                    .unwrap(),
                    signature: zero,
                    ext: Default::default(),
                },
            )
            .unwrap();
        rosters.push(CanonicalBytes::from_value(&roster).unwrap());
        let mut intro = StoreIntroduction {
            store_id: store,
            endpoint: [62; 32],
            service_key: service.public_key().into_bytes(),
            relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
            expires_at: 1000000,
            signature: zero,
            ext: Default::default(),
        };
        intro.signature = service
            .sign_persistent(
                PersistentDomain::StoreIntroduction,
                &[],
                &intro.unsigned_bytes().unwrap(),
            )
            .unwrap();
        let read = secret.authority_read_key(store, authority).unwrap();
        routes.push(
            CanonicalBytes::from_value(&AuthorityRoute {
                store: CanonicalBytes::from_value(&intro).unwrap(),
                record_id: [0; 32],
                read_grant: authority_read_id(mailbox_root.allocation(), read.public_key())
                    .unwrap(),
                read_seed: *read.export_seed(),
                ext: Default::default(),
            })
            .unwrap(),
        );
        entries.push(
            CanonicalBytes::from_value(&RequestEntry {
                store_id: store,
                entry_id: secret
                    .request_entry(store, mailbox_root.allocation(), request)
                    .unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let locator = AuthorityLocator {
        manifest_id: [0; 32],
        revision: 0,
        plaintext_hash: [0; 32],
        seal_key: *secret.authority_seal_key(authority).unwrap(),
        routes: BoundedVec::new(routes).unwrap(),
        ext: Default::default(),
    };
    let bootstrap = root
        .sign_mailbox_request_bootstrap(RequestBootstrap {
            epoch: request,
            request_key: secret
                .request_key(request)
                .unwrap()
                .public_key()
                .into_bytes(),
            copy_key: *secret.request_copy_key(request).unwrap(),
            entries: BoundedVec::new(entries).unwrap(),
            invitation_token: *secret.invitation(request).unwrap(),
            authority_access_hash: owner_access_hash(&locator),
            root_signature: zero,
            ext: Default::default(),
        })
        .unwrap();
    MailboxSyncState {
        account: root.account_id(),
        publisher_revision: 100 - u64::from(outer),
        mrs,
        epoch: outer,
        authority_epoch: authority,
        request_epoch: request,
        retained: BoundedVec::new(
            (1..outer)
                .map(|epoch| {
                    CanonicalBytes::from_value(&RetainedSecret {
                        mrs,
                        epoch,
                        last_not_after: 1000000,
                        ext: Default::default(),
                    })
                    .unwrap()
                })
                .collect(),
        )
        .unwrap(),
        rosters: BoundedVec::new(rosters).unwrap(),
        certificates: BoundedVec::new(vec![CanonicalBytes::from_value(certificate).unwrap()])
            .unwrap(),
        grants: BoundedVec::new(Vec::new()).unwrap(),
        received: BoundedVec::new(Vec::new()).unwrap(),
        own_authority: CanonicalBytes::from_value(&locator).unwrap(),
        root_bootstrap: CanonicalBytes::from_value(&bootstrap).unwrap(),
        ext: Default::default(),
    }
}
/// Computes the existing root discovery commitment for a test owner locator.
pub fn owner_access_hash(locator: &AuthorityLocator) -> [u8; 32] {
    let tuples = locator
        .routes
        .as_slice()
        .iter()
        .map(|v| {
            let route = v.decode().unwrap();
            let intro = route.store.decode().unwrap();
            let read = MailboxSigningKey::from_seed(route.read_seed.into()).public_key();
            [
                intro.store_id.as_bytes().as_slice(),
                intro.service_key.as_slice(),
                route.read_grant.as_bytes(),
                read.as_bytes(),
            ]
            .concat()
            .try_into()
            .unwrap()
        })
        .collect::<Vec<_>>();
    hub_crypto::mailbox::authority_access_hash(&locator.seal_key, &tuples).unwrap()
}

/// Real signed daily Describe inputs for the fixed owner-control fixture service.
pub fn owner_description(
    introduction: &StoreIntroduction,
    plan: CanonicalBytes<Plan, 98>,
    now_ms: u64,
) -> (hub_core::mailbox::service::Descriptor, StoreIntroduction) {
    owner_service()
        .sign_service_description(
            hub_core::mailbox::service::Descriptor {
                store_id: introduction.store_id,
                endpoint: hub_crypto::IrohEndpointSecret::from_bytes([99; 32])
                    .endpoint_id()
                    .into_bytes(),
                service_key: introduction.service_key,
                region: BoundedBytes::new(b"fixture".to_vec()).unwrap(),
                relays: BoundedVec::new(Vec::new()).unwrap(),
                issued_at: now_ms,
                expires_at: now_ms + hub_crypto::mailbox::DESCRIPTOR_LIFETIME_MS,
                optional_flags: 0,
                plan,
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
            introduction.relay_hint.clone(),
        )
        .unwrap()
}
