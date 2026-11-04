//! Provider replacement changes outer routing only; positive custody remains final.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::{Fixture, owner_image, owner_service};
use hub_core::{
    mailbox::{
        request::{RequestBootstrap, RequestEntry, TicketExchange},
        ticket::ContactTicket,
    },
    wire::Ed25519Signature,
};

fn install(f: &Fixture, stores: &[StoreId], generation: u32) -> MailboxResult<()> {
    let prior = f
        .store
        .mailbox()
        .load_ticket(f.local.account(), f.peer.account())?
        .unwrap();
    let mut locator = prior.authority().decode()?;
    let template = locator.routes.as_slice()[0].decode()?;
    let capability = prior.stores()?[0].clone();
    let mut routes = Vec::new();
    let mut capabilities = Vec::new();
    let mut entries = Vec::new();
    let mut tuples = Vec::new();
    for service in stores {
        let mut route = template.clone();
        let mut intro = route.store.decode()?;
        intro.store_id = *service;
        intro.signature = owner_service().sign_persistent(
            hub_crypto::mailbox::PersistentDomain::StoreIntroduction,
            &[],
            &intro.unsigned_bytes()?,
        )?;
        route.store = CanonicalBytes::from_value(&intro)?;
        let key =
            hub_crypto::mailbox::MailboxSigningKey::from_seed(route.read_seed.into()).public_key();
        let tuple: [u8; 96] = [
            service.as_bytes().as_slice(),
            &intro.service_key,
            route.read_grant.as_bytes(),
            key.as_bytes(),
        ]
        .concat()
        .try_into()
        .unwrap();
        tuples.push(tuple);
        routes.push(CanonicalBytes::from_value(&route)?);
        let mut cap = capability.clone();
        cap.store_id = *service;
        cap.copy_key = [service.as_bytes()[0]; 32];
        cap.outer_key = hub_crypto::mailbox::MailboxSecret::from_bytes([77; 32].into())
            .outer_key(*service, cap.epoch)?
            .public_key()
            .into_bytes();
        capabilities.push(CanonicalBytes::from_value(&cap)?);
        entries.push(CanonicalBytes::from_value(&RequestEntry {
            store_id: *service,
            entry_id: [1; 16],
            ext: Default::default(),
        })?);
    }
    locator.routes = BoundedVec::new(routes).unwrap();
    let mut bootstrap = owner_image(f, 1, 1, 1).root_bootstrap.decode()?;
    bootstrap.entries = BoundedVec::new(entries).unwrap();
    bootstrap.epoch = generation;
    bootstrap.authority_access_hash =
        hub_crypto::mailbox::authority_access_hash(&locator.seal_key, &tuples)?;
    bootstrap.ext.authority_epoch = Some(generation);
    let bootstrap: RequestBootstrap = f.peer.root.sign_mailbox_request_bootstrap(bootstrap)?;
    let ticket = f.peer.device.sign_mailbox_ticket(
        f.peer.account(),
        f.local.account(),
        ContactTicket {
            stores: BoundedVec::new(capabilities).unwrap(),
            issuer_device: f.peer.device.device_id(),
            issuer_generation: f.peer.device.generation(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: hub_core::mailbox::ticket::ContactTicketExtensions {
                provider_revision: Some(generation),
                ..Default::default()
            },
        },
    )?;
    let exchange = f.peer.device.sign_mailbox_ticket_exchange(TicketExchange {
        logical_id: DeliveryId::from_bytes([generation as u8; 16]),
        sender: f.peer.account(),
        recipient: f.local.account(),
        certificate: CanonicalBytes::from_value(&f.peer.certificate)?,
        ticket: CanonicalBytes::from_value(&ticket)?,
        authority: CanonicalBytes::from_value(&locator)?,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: hub_core::mailbox::request::TicketExchangeExtensions {
            bootstrap: Some(CanonicalBytes::from_value(&bootstrap)?),
            ..Default::default()
        },
    })?;
    let prepared = f.store.mailbox().prepare_ticket_exchange(
        f.local.account(),
        &exchange,
        &f.peer.authority,
        |_| Some(owner_service().public_key()),
    )?;
    f.store.mailbox().install_ticket(prepared)
}

#[test]
fn queued_and_frozen_unsaved_messages_use_the_new_ticket_without_new_message_bytes_or_lifetime() {
    let f = Fixture::new();
    let (key, inner) = super::super::epochs::tests::frozen(&f);
    let before = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    let home = StoreId::from_bytes([3; 16]);
    install(&f, &[home], 2).unwrap();
    let ticket = f
        .store
        .mailbox()
        .load_ticket(key.account, f.peer.account())
        .unwrap()
        .unwrap();
    let row = f
        .store
        .mailbox()
        .retarget_unsaved_send(key, &ticket, 172_800_001)
        .unwrap();
    assert_eq!(
        row.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .ticket
            .decode()
            .unwrap()
            .store_id,
        home
    );
    assert_eq!(row.logical_id, before.logical_id);
    assert_eq!(row.intent_seed, before.intent_seed);
    assert_eq!(row.not_after, before.not_after);
    assert_eq!(row.inner_hash, before.inner_hash);
    assert_eq!(
        f.store.mailbox().load_send(key).unwrap().unwrap().inner,
        Some(inner.clone())
    );
    let delivered = f.store.mailbox().sealed_send_copy(key, home).unwrap();
    let received = hub_crypto::mailbox::open_outer(
        &hub_crypto::mailbox::MailboxSecret::from_bytes([77; 32].into())
            .outer_key(home, 1)
            .unwrap(),
        home,
        delivered.header.as_bytes(),
        &hub_crypto::mailbox::SealedOuter {
            enc: delivered.enc,
            ciphertext: delivered.ciphertext.into_inner(),
        },
    )
    .unwrap();
    assert_eq!(received.exact_bytes(), inner);
    let generation = row.generation;
    assert_eq!(
        f.store
            .mailbox()
            .retarget_unsaved_send(key, &ticket, 172_800_002)
            .unwrap()
            .generation,
        generation
    );
}

#[test]
fn a_closed_store_refusal_remains_unsaved_and_a_replaced_ticket_retargets_the_same_message() {
    let f = Fixture::new();
    let (key, _) = super::super::epochs::tests::frozen(&f);
    f.store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::Uncertain {
                store: Fixture::stores()[0],
                retry_at_ms: 172_800_002,
            },
        )
        .unwrap();
    let home = StoreId::from_bytes([3; 16]);
    install(&f, &[home], 2).unwrap();
    let ticket = f
        .store
        .mailbox()
        .load_ticket(key.account, f.peer.account())
        .unwrap()
        .unwrap();
    let row = f
        .store
        .mailbox()
        .retarget_unsaved_send(key, &ticket, 172_800_003)
        .unwrap();
    assert_eq!(row.destinations.len(), 1);
    assert!(!row.destinations.as_slice()[0].decode().unwrap().uncertain);
    assert_eq!(row.progress, DeliveryProgress::SENDING);
}

#[test]
fn stored_messages_keep_their_positive_custody_and_switching_back_rejects_a_delayed_old_ticket() {
    let f = Fixture::new();
    let (key, _) = super::super::epochs::tests::frozen(&f);
    f.store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::StoreCommitted {
                store: Fixture::stores()[0],
                observed_at_ms: 172_800_001,
            },
        )
        .unwrap();
    let old = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    let home = StoreId::from_bytes([3; 16]);
    install(&f, &[home], 2).unwrap();
    let ticket = f
        .store
        .mailbox()
        .load_ticket(key.account, f.peer.account())
        .unwrap()
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .retarget_unsaved_send(key, &ticket, 172_800_002)
            .unwrap()
            .destinations
            == old.destinations
    );
    install(&f, &Fixture::stores(), 3).unwrap();
    assert!(matches!(install(&f, &[home], 2), Err(MailboxError::Stale)));
}
