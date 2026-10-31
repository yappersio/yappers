//! Real pinned introductions and current peer-signed ticket installation for receipt tests.
use crate::mailbox::test_support::Fixture;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBytes,
    ids::DeliveryId,
    mailbox::{
        authority::{AuthorityLocator, AuthorityRoute},
        ids::GrantId,
        request::TicketExchange,
        service::StoreIntroduction,
        ticket::{ContactTicket, StoreTicket},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{MailboxSigningKey, PersistentDomain};

/// Installs a current peer-signed capability in the isolated account fixture.
pub fn install_ticket(f: &Fixture) {
    install_ticket_epoch(f, 1, 1, [95; 16], [97; 32]);
}

/// Installs a verified peer capability with the selected epoch, revision and copy namespace.
pub fn install_ticket_epoch(
    f: &Fixture,
    epoch: u32,
    revision: u32,
    grant: [u8; 16],
    copy_key: [u8; 32],
) {
    let service = MailboxSigningKey::from_seed([91; 32].into());
    let signature = Ed25519Signature::from_bytes([0; 64]);
    let mut stores = Vec::new();
    let mut routes = Vec::new();
    for (i, store_id) in Fixture::stores().into_iter().enumerate() {
        let mut introduction = StoreIntroduction {
            store_id,
            endpoint: [92; 32],
            service_key: service.public_key().into_bytes(),
            relay_hint: BoundedBytes::new(vec![]).unwrap(),
            expires_at: 900_000,
            signature,
            ext: Default::default(),
        };
        introduction.signature = service
            .sign_persistent(
                PersistentDomain::StoreIntroduction,
                &[],
                &introduction.unsigned_bytes().unwrap(),
            )
            .unwrap();
        routes.push(
            CanonicalBytes::from_value(&AuthorityRoute {
                store: CanonicalBytes::from_value(&introduction).unwrap(),
                record_id: [0; 32],
                read_grant: GrantId::from_bytes([93; 16]),
                read_seed: [94; 32],
                ext: Default::default(),
            })
            .unwrap(),
        );
        stores.push(
            CanonicalBytes::from_value(&StoreTicket {
                store_id,
                grant_id: GrantId::from_bytes(grant),
                grant_revision: revision,
                write_seed: [96; 32],
                outer_key: f.peer.device.encryption_key().public_key().into_bytes(),
                epoch,
                copy_key,
                retention_seconds: if i == 0 { 86400 } else { 3600 },
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let ticket = f
        .peer
        .device
        .sign_mailbox_ticket(
            f.peer.account(),
            f.local.account(),
            ContactTicket {
                stores: BoundedVec::new(stores).unwrap(),
                issuer_device: f.peer.device.device_id(),
                issuer_generation: 1,
                signature,
                ext: Default::default(),
            },
        )
        .unwrap();
    let locator = AuthorityLocator {
        manifest_id: [0; 32],
        revision: 0,
        plaintext_hash: [0; 32],
        seal_key: [98; 32],
        routes: BoundedVec::new(routes).unwrap(),
        ext: Default::default(),
    };
    let exchange = f
        .peer
        .device
        .sign_mailbox_ticket_exchange(TicketExchange {
            logical_id: DeliveryId::from_bytes([99; 16]),
            sender: f.peer.account(),
            recipient: f.local.account(),
            certificate: CanonicalBytes::from_value(&f.peer.certificate).unwrap(),
            ticket: CanonicalBytes::from_value(&ticket).unwrap(),
            authority: CanonicalBytes::from_value(&locator).unwrap(),
            signature,
            ext: Default::default(),
        })
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_ticket_exchange(f.local.account(), &exchange, &f.peer.authority, |store| {
            Fixture::stores()
                .contains(&store)
                .then_some(service.public_key())
        })
        .unwrap();
    f.store.mailbox().install_ticket(prepared).unwrap();
}
