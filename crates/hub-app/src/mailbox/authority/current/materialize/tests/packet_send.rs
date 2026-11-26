//! Published authority evidence is reused without remote work or retention changes.
use super::*;
use crate::mailbox::send::materialize::{MaterializeError, packet as freeze};
use hub_core::{
    mailbox::{
        copy::{Inner, Wake},
        ids::GrantId,
        ticket::StoreTicket,
    },
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_store::mailbox::{
    send_intent::{CompactSend, PacketSendOptions, SendKey},
    test_support::Entropy,
};

fn compose(
    f: &Fixture,
    own: &hub_core::manifest::DeviceManifest,
) -> (hub_core::packet::PacketEnvelope, SendKey) {
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.local.device,
        own,
        f.peer.manifest(),
        hub_crypto::PacketMetadata {
            delivery_id: hub_core::direct_message::dm_delivery_id(f.local.account(), &[145; 16]),
            delivery_revision: 0,
            packet_seq: 145,
            created_at_ms: 3000,
            expires_at_ms: Some(500_000),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &hub_core::direct_message::DirectMessage::encode_text(
            "frozen with published authority",
            None,
            [145; 16],
        )
        .unwrap(),
        &mut Entropy(145),
    )
    .unwrap();
    let compact = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [146; 32],
            receipts_allowed: true,
        },
    )
    .unwrap();
    let row = f.store.mailbox().insert_compact_send(&compact).unwrap();
    let tickets = Fixture::stores()
        .into_iter()
        .map(|store_id| StoreTicket {
            store_id,
            grant_id: GrantId::from_bytes([147; 16]),
            grant_revision: 1,
            write_seed: [148; 32],
            outer_key: hub_crypto::mailbox::MailboxRecipientKey::from_ikm([149; 32].into())
                .public_key()
                .into_bytes(),
            epoch: 1,
            copy_key: [150; 32],
            retention_seconds: 3600,
            ext: Default::default(),
        })
        .collect::<Vec<_>>();
    f.store
        .mailbox()
        .prepare_send(compact.key(), row.generation, &tickets)
        .unwrap();
    (packet, compact.key())
}
pub(super) fn confirm(f: &Fixture, publication: &DurablePublication) {
    let count = publication.head().decode().unwrap().page_count;
    for index in 0..count {
        f.store
            .mailbox()
            .record_publication_result(publication, index, index + 1 == count)
            .unwrap();
    }
    let owner = f
        .store
        .mailbox()
        .current_control_image(f.local.account())
        .unwrap()
        .unwrap();
    let locator = owner.row().own_authority.decode().unwrap();
    let publications = locator
        .routes
        .as_slice()
        .iter()
        .map(|route| {
            let service = route.decode().unwrap().store.decode().unwrap().store_id;
            let job = hub_store::mailbox::restore::publication_job(
                f.local.account(),
                f.local.device.device_id(),
                f.local.device.generation(),
                service,
                hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
            );
            f.store
                .mailbox()
                .current_publication(f.local.account(), job)
                .unwrap()
                .unwrap()
        })
        .collect::<Vec<_>>();
    if publications.iter().all(DurablePublication::published) {
        f.store
            .mailbox()
            .select_authority_publications(
                f.local.account(),
                &publications.iter().collect::<Vec<_>>(),
            )
            .unwrap();
    }
}

#[test]
fn first_freeze_uses_one_confirmed_source_and_replication_keeps_the_same_inner() {
    let f = Fixture::new();
    setup(&f);
    let publications = prepare(&f.store, &f.local.device, &card(&f, 1), 100).unwrap();
    let (packet, key) = compose(&f, f.local.manifest());
    let pins = |_| Some(owner_service().public_key());
    assert!(matches!(
        freeze(
            &f.store,
            &f.local.device,
            &packet,
            pins,
            3000,
            Wake::MESSAGE
        ),
        Err(MaterializeError::Repository(MailboxError::PendingAuthority))
    ));
    confirm(&f, publications.first().unwrap());
    assert_eq!(
        freeze(
            &f.store,
            &f.local.device,
            &packet,
            pins,
            3000,
            Wake::MESSAGE
        )
        .unwrap(),
        key
    );
    let first = f.store.mailbox().load_send(key).unwrap().unwrap().inner;
    for publication in publications.iter().skip(1) {
        confirm(&f, publication);
    }
    let before = publications
        .iter()
        .map(|p| f.store.mailbox().publication_page(p, 0).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        freeze(
            &f.store,
            &f.local.device,
            &packet,
            pins,
            3000,
            Wake::MESSAGE
        )
        .unwrap(),
        key
    );
    let original = f.store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(original.inner, first);
    let inner: Inner = decode_canonical_body(original.inner.as_ref().unwrap()).unwrap();
    assert_eq!(
        inner.artifact.as_slice(),
        hub_core::codec::encode_canonical_body(&packet).unwrap()
    );
    let proof = inner.authority.unwrap().decode().unwrap();
    assert_eq!(proof.account.decode().unwrap().routes.len(), 1);
    assert_eq!(
        proof.account.decode().unwrap().manifest_id,
        packet.sender_manifest_id.into_bytes()
    );
    hub_crypto::mailbox::verify_offline_authority(
        f.local.account(),
        f.local.device.device_id(),
        f.local.device.generation(),
        &proof,
        inner.artifact.as_slice(),
        |_, _| false,
    )
    .unwrap();
    // An already frozen send does not need another publication or a new timestamp.
    freeze(
        &f.store,
        &f.local.device,
        &packet,
        |_| None,
        40_000,
        Wake::NONE,
    )
    .unwrap();
    let retry = f.store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(original.inner, retry.inner);
    assert_eq!(original.row.not_after, retry.row.not_after);
    for (publication, before) in publications.iter().zip(before) {
        assert!(f.store.mailbox().publication_page(publication, 0).unwrap() == before);
    }
}

#[test]
fn stale_sender_manifest_and_removed_service_pins_cannot_freeze_new_authority() {
    let f = Fixture::new();
    setup(&f);
    let publications = prepare(&f.store, &f.local.device, &card(&f, 1), 100).unwrap();
    for publication in &publications {
        confirm(&f, publication);
    }
    let old = hub_viewbase::ValidatedMailboxAuthority::validate(
        f.local.account(),
        f.local
            .authority
            .operations()
            .iter()
            .filter(|operation| operation.unsigned.id_body.parents.is_empty())
            .cloned()
            .collect(),
    )
    .unwrap();
    let (packet, key) = compose(&f, old.manifest().unwrap());
    assert!(matches!(
        freeze(
            &f.store,
            &f.local.device,
            &packet,
            |_| Some(owner_service().public_key()),
            3000,
            Wake::MESSAGE
        ),
        Err(MaterializeError::Repository(MailboxError::PendingAuthority))
    ));
    assert!(
        f.store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .is_none()
    );
    let f = Fixture::new();
    setup(&f);
    let publications = prepare(&f.store, &f.local.device, &card(&f, 1), 100).unwrap();
    for publication in &publications {
        confirm(&f, publication);
    }
    let (packet, key) = compose(&f, f.local.manifest());
    assert!(
        freeze(
            &f.store,
            &f.local.device,
            &packet,
            |_| None,
            3000,
            Wake::MESSAGE
        )
        .is_err()
    );
    assert!(
        freeze(
            &f.store,
            &f.local.device,
            &packet,
            |_| Some(hub_core::wire::Ed25519PublicKey::from_bytes([99; 32])),
            3000,
            Wake::MESSAGE
        )
        .is_err()
    );
    assert!(
        f.store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .is_none()
    );
}
