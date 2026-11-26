//! The optional mailbox intent shares the actual outbox/history commit and cancellation.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod capacity;
mod live_receipt;
mod topup_binding;

use super::*;
use crate::mailbox::MailboxError;
use crate::mailbox::send_intent::{
    AuthoredPacket, CompactSend, MAX_SEND_FROZEN_BYTES, MAX_SEND_METADATA_BYTES, PacketSendOptions,
    SendEvidence, SendKey, materialize_send,
};
use hub_core::mailbox::{
    copy::{InnerKind, Wake},
    ids::StoreId,
    storage_types::client_send::{ClientSendUsage, SendPhase},
};

struct Fixture {
    local: AccountId,
    peer: AccountId,
    device: DeviceKeyBundle,
    manifest: DeviceManifest,
    peer_manifest: DeviceManifest,
}
impl Fixture {
    fn new(store: &Store) -> Self {
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([9; 32]);
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let remote = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let manifest = test_manifest(local, &device, vec![]);
        let peer_manifest = test_manifest(peer, &remote, vec![]);
        install_accepted_contact_for_test(store, local, &manifest, peer);
        Self {
            local,
            peer,
            device,
            manifest,
            peer_manifest,
        }
    }
    fn author(&self, store: &Store) -> crate::mailbox::MailboxResult<OutboxDelivery> {
        self.author_with_signals(store, true)
    }
    fn author_with_signals(
        &self,
        store: &Store,
        receipts_allowed: bool,
    ) -> crate::mailbox::MailboxResult<OutboxDelivery> {
        self.author_at(store, receipts_allowed, 1000)
    }
    fn author_at(
        &self,
        store: &Store,
        receipts_allowed: bool,
        created_at_ms: u64,
    ) -> crate::mailbox::MailboxResult<OutboxDelivery> {
        store.mailbox().author_and_enqueue(
            AuthoredPacket {
                sender: SenderSelector {
                    account_id: self.local,
                    device_id: self.device.device_id(),
                    device_generation: 1,
                },
                peer: self.peer,
                expected_frontier: &[],
                local_device: &self.device,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                plaintext: &hub_core::direct_message::DirectMessage::encode_text(
                    "one atomic message",
                    None,
                    hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                )
                .unwrap(),
                admitted_at_ms: 1000,
                completes: None,
                carry_to_siblings: true,
                owed_poll: None,
                mailbox: PacketSendOptions {
                    intent_seed: [20; 32],
                    receipts_allowed,
                },
            },
            &mut PatternEntropy(80),
            |allocation, entropy| {
                let packet = encrypt_packet_with_nonce(
                    &self.device,
                    &self.manifest,
                    &self.peer_manifest,
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: ContentType::new(
                            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                        )
                        .unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    &hub_core::direct_message::DirectMessage::encode_text(
                        "one atomic message",
                        None,
                        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                    )
                    .unwrap(),
                    entropy,
                )?;
                Ok((packet, b"sealed source".to_vec()))
            },
        )
    }
}

#[test]
fn future_stamped_packet_is_due_on_its_first_local_wake_on_both_paths() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new(&store);
    let future = hub_core::time::unix_now_ms_saturating() + 150_000;
    let delivery = fixture.author_at(&store, true, future).unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    assert_eq!(delivery.envelope.created_at_ms, future);
    let direct = store.outbox().pending_due(now, 64).unwrap();
    assert_eq!(direct.len(), 1);
    assert_eq!(
        direct[0].envelope.delivery_id,
        delivery.envelope.delivery_id
    );
    let mailbox = store
        .mailbox()
        .due_sends(fixture.local, now, None, 64)
        .unwrap();
    assert!(mailbox.rows.iter().any(|row| {
        row.logical_id == delivery.envelope.delivery_id && row.created_at_ms == future
    }));
}

fn set_usage(store: &Store, metadata: u64, frozen: u64) {
    let write = crate::durable_write(&store.database()).unwrap();
    let usage = ClientSendUsage {
        frozen_bytes: frozen,
        frozen_items: 0,
        metadata_bytes: metadata,
        metadata_items: 0,
        ext: Default::default(),
    };
    write
        .open_table(crate::mailbox::schema::MAILBOX_SEND_USAGE)
        .unwrap()
        .insert(
            b"send".as_slice(),
            encode_canonical_body(&usage).unwrap().as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
}

#[test]
fn frozen_pool_pressure_keeps_atomic_history_outbox_and_compact_authoring_available() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new(&store);
    set_usage(&store, 0, MAX_SEND_FROZEN_BYTES);
    let delivery = fixture.author(&store).unwrap();
    let key = SendKey {
        account: fixture.local,
        logical_id: delivery.envelope.delivery_id,
        revision: 0,
        kind: InnerKind::PACKET,
    };
    let intent = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(
        intent.row.artifact_hash,
        *blake3::hash(&encode_canonical_body(&delivery.envelope).unwrap()).as_bytes()
    );
    assert!(intent.inner.is_none());
    assert!(intent.artifact.is_none());
    assert!(
        store
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .message_archive()
            .history_page_at(fixture.local, 0, 64, 1_048_576, 1000)
            .unwrap()
            .entries
            .len(),
        1
    );
    assert_eq!(
        store.mailbox().send_pool_usage().unwrap().frozen_bytes,
        MAX_SEND_FROZEN_BYTES
    );
}

#[test]
fn compact_metadata_capacity_commits_live_outbox_history_activity_and_visible_marker() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new(&store);
    set_usage(&store, MAX_SEND_METADATA_BYTES, 0);
    let delivery = fixture.author(&store).unwrap();
    let key = SendKey {
        account: fixture.local,
        logical_id: delivery.envelope.delivery_id,
        revision: 0,
        kind: InnerKind::PACKET,
    };
    assert_eq!(
        store.mailbox().send_availability(key).unwrap(),
        crate::mailbox::send_intent::SendAvailability::LiveOnly
    );
    assert!(store.mailbox().load_send(key).unwrap().is_none());
    assert_eq!(store.outbox().pending_due(1000, 64).unwrap().len(), 1);
    assert_eq!(store.message_archive().history_log().unwrap().1, 1);
    assert_eq!(store.packet_activity().count(fixture.local).unwrap(), 1);
}

#[test]
fn atomic_route_cancellation_stops_puts_but_preserves_uncertain_status_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new(&store);
    let delivery = fixture.author(&store).unwrap();
    let key = SendKey {
        account: fixture.local,
        logical_id: delivery.envelope.delivery_id,
        revision: 0,
        kind: InnerKind::PACKET,
    };
    let row = store.mailbox().load_send(key).unwrap().unwrap().row;
    let tickets = [crate::mailbox::send_intent::tests::fixtures::ticket(
        1, false, 86400,
    )];
    let row = store
        .mailbox()
        .prepare_send(key, row.generation, &tickets)
        .unwrap();
    let artifact = encode_canonical_body(&delivery.envelope).unwrap();
    let authority = crate::mailbox::send_intent::tests::fixtures::authority(&artifact);
    let frozen = materialize_send(&row, &artifact, Some(authority), 1000, Wake::NONE).unwrap();
    store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::Uncertain {
                store: StoreId::from_bytes([1; 16]),
                retry_at_ms: 2000,
            },
        )
        .unwrap();
    assert!(
        store
            .outbox()
            .cancel_pending_for_route(fixture.local, fixture.peer, key.logical_id, 3000)
            .unwrap()
    );
    let row = store.mailbox().load_send(key).unwrap().unwrap().row;
    assert_eq!(row.phase, SendPhase::CANCEL_PENDING);
    assert!(
        store
            .mailbox()
            .sealed_send_copy(key, StoreId::from_bytes([1; 16]))
            .is_err()
    );
    let row = store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::StoreGone {
                store: StoreId::from_bytes([1; 16]),
                observed_at_ms: 3001,
            },
        )
        .unwrap();
    assert_eq!(row.phase, SendPhase::CANCELED);
    assert!(!store.mailbox().release_send_inner(key).unwrap());
}

#[test]
fn topup_checkpoint_rechecks_real_current_held_history_in_the_same_writer() {
    topup_binding::assert_current_held_checkpoint();
}
