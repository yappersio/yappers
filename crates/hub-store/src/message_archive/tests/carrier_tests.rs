//! P-SIBLING-MAILBOX-CARRIER, slice SC2: the sibling mailbox carrier's intents. Every local DM
//! change the app asks to carry notes one in the write that makes the change; nothing a sibling,
//! a peer or a parked replay brings in does.

use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
        AccountViewIdBody, AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads,
        derive_account_view_id,
    },
    channel_reaction::ChannelReactionEmoji,
    codec::encode_canonical_body,
    device_sync::SyncHeads,
    direct_message::{
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessageDelete, DirectMessageEdit,
        DirectMessageReaction, DirectMessageText,
    },
    dm_history::{
        DmHistoryDelete, DmHistoryEdit, DmHistoryEditExt, DmHistoryEntryKind, DmHistoryReaction,
    },
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{
        AccountId, DeliveryId, DeviceId, FriendRequestId, IrohEndpointId, MailboxInboxId, PacketId,
        RelationshipEventId,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    receipt::ReceiptUnsigned,
    relationship_store::RelationshipQuarantineFrontier,
    view::{
        ContactView, RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
        RelationshipGovernanceHeads,
    },
    wire::{
        ActivityDirection, ContactState, ContentType, PacketKind, PayloadClass, ReceiptStatus,
        WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, LocalMessageDirection, PacketMetadata,
    decrypt_verified_packet, encrypt_packet, encrypt_packet_with_nonce,
    verify_receipt_for_manifest,
};
use hub_viewbase::validate_complete_governance;
use redb::{ReadableDatabase, ReadableTableMetadata, TableHandle};

use crate::{
    DM_SIBLING_CARRIER_MAX_INTENTS, DmSiblingCarrierIntent, OutboxDelivery, OutboxStoreError,
    PendingSendOwner, PendingSendRequest, SendRequestId, SenderSelector, Store, schema,
};

use super::super::{
    CopiedArchiveMessage, MESSAGE_ARCHIVE_CONTENT_TYPE, MessageArchiveHistoryEntry,
    MessageArchiveInsertOutcome, MessageArchiveStoreError,
    carrier::{carrier_mark_in_write, note_subject_in_write},
    history::{LogSubject, append_log_in_write},
};
use super::TestEntropy;

const PEER_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const NOW: u64 = 50_000;

/// This device of the local account, and a peer with real governance, so a peer packet passes
/// inbox admission and a DM to the peer passes the outbox.
struct Fixture {
    account: AccountId,
    device: DeviceKeyBundle,
    manifest: DeviceManifest,
    peer: AccountId,
    peer_device: DeviceKeyBundle,
    peer_governance: Vec<GovernanceEnvelope>,
    peer_manifest: DeviceManifest,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(PEER_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let peer = root.account_id();
        let peer_device = DeviceKeyBundle::generate(1, &mut TestEntropy(10)).unwrap();
        let authorization = root
            .authorize_device(
                &peer_device,
                IrohEndpointId::from_bytes([1; 32]),
                MailboxInboxId::from_bytes([1; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let peer_governance = vec![authorization];
        let peer_manifest = validate_complete_governance(peer, &peer_governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let account = AccountId::from_bytes([2; 32]);
        let device = DeviceKeyBundle::generate(1, &mut TestEntropy(40)).unwrap();
        Self {
            manifest: manifest(account, &device),
            account,
            device,
            peer,
            peer_device,
            peer_governance,
            peer_manifest,
        }
    }

    /// A store where the local account holds the peer as an accepted contact.
    fn open(&self, path: &std::path::Path) -> Store {
        let store = Store::open(Some(path)).unwrap();
        install_accepted_checkpoint(&store, self);
        store
    }

    fn sender(&self) -> SenderSelector {
        SenderSelector {
            account_id: self.account,
            device_id: self.device.device_id(),
            device_generation: self.device.generation(),
        }
    }

    /// Enqueues this device's DM change of `content_type` written at `at_ms`, through the outbox
    /// as the app does, carried to siblings when `carry`.
    #[allow(clippy::too_many_arguments)]
    fn send(
        &self,
        store: &Store,
        content_type: &str,
        plaintext: &[u8],
        at_ms: u64,
        completes: Option<PendingSendRequest>,
        carry: bool,
        seed: u8,
    ) -> Result<OutboxDelivery, OutboxStoreError> {
        store.outbox().enqueue_new_text_message_completing_send(
            self.sender(),
            self.peer,
            &[],
            &self.device,
            plaintext,
            at_ms,
            completes,
            carry,
            &mut TestEntropy(seed),
            |allocation, entropy| {
                let envelope = encrypt_packet_with_nonce(
                    &self.device,
                    &self.manifest,
                    &self.peer_manifest,
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: at_ms,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: ContentType::new(content_type.to_owned()).unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    plaintext,
                    entropy,
                )?;
                Ok((envelope, b"sealed payload source".to_vec()))
            },
        )
    }

    fn text(&self, store: &Store, text: &str, at_ms: u64, carry: bool, seed: u8) -> DeliveryId {
        self.send(
            store,
            MESSAGE_ARCHIVE_CONTENT_TYPE,
            text.as_bytes(),
            at_ms,
            None,
            carry,
            seed,
        )
        .unwrap()
        .envelope
        .delivery_id
    }

    fn edit(&self, store: &Store, target: DeliveryId, at_ms: u64, carry: bool, seed: u8) {
        let body = encode_canonical_body(&DirectMessageEdit {
            version: WireVersion::new(),
            target,
            text: DirectMessageText::new(format!("edited at {at_ms}")).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
        self.send(
            store,
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
            &body,
            at_ms,
            None,
            carry,
            seed,
        )
        .unwrap();
    }

    fn react(&self, store: &Store, target: DeliveryId, at_ms: u64, carry: bool, seed: u8) {
        let body = encode_canonical_body(&DirectMessageReaction {
            version: WireVersion::new(),
            target,
            emoji: ChannelReactionEmoji::new("\u{1f44d}".to_owned()).unwrap(),
            present: true,
            ext: Default::default(),
        })
        .unwrap();
        self.send(
            store,
            DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
            &body,
            at_ms,
            None,
            carry,
            seed,
        )
        .unwrap();
    }

    fn delete(&self, store: &Store, target: DeliveryId, at_ms: u64, carry: bool, seed: u8) {
        let body = encode_canonical_body(&DirectMessageDelete {
            version: WireVersion::new(),
            target,
            ext: Default::default(),
        })
        .unwrap();
        self.send(
            store,
            DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
            &body,
            at_ms,
            None,
            carry,
            seed,
        )
        .unwrap();
    }

    /// A sibling's copy of a DM the peer sent; returns its archive sequence.
    fn copied_incoming(&self, store: &Store, marker: u8, created_at_ms: u64) -> u64 {
        match store
            .message_archive()
            .admit_copied(
                &self.device,
                self.account,
                CopiedArchiveMessage {
                    sibling_device_id: DeviceId::from_bytes([0x5b; 32]),
                    sibling_device_generation: 1,
                    peer_account_id: self.peer,
                    direction: LocalMessageDirection::Incoming,
                    delivery_id: DeliveryId::from_bytes([marker; 16]),
                    packet_id: PacketId::from_bytes([marker; 32]),
                    created_at_ms,
                    content_type: MESSAGE_ARCHIVE_CONTENT_TYPE,
                    body: b"copied incoming",
                },
                created_at_ms + 1,
                &mut TestEntropy(marker),
            )
            .unwrap()
        {
            MessageArchiveInsertOutcome::Inserted { archive_seq }
            | MessageArchiveInsertOutcome::AlreadyPresent { archive_seq } => archive_seq,
            MessageArchiveInsertOutcome::Deleted => panic!("copied DM was kept out"),
        }
    }

    fn read(&self, store: &Store, archive_seq: u64, now_ms: u64, carry: bool) {
        store
            .message_archive()
            .mark_read_through_with_outcome_at(self.account, self.peer, archive_seq, now_ms, carry)
            .unwrap();
    }
}

fn intents(store: &Store, fixture: &Fixture) -> Vec<DmSiblingCarrierIntent> {
    store
        .message_archive()
        .carrier_intents(fixture.account, 0, DM_SIBLING_CARRIER_MAX_INTENTS)
        .unwrap()
}

fn kinds(intents: &[DmSiblingCarrierIntent]) -> Vec<DmHistoryEntryKind> {
    intents.iter().map(|intent| intent.subject.kind()).collect()
}

fn revisions(intents: &[DmSiblingCarrierIntent]) -> Vec<u32> {
    intents.iter().map(|intent| intent.revision).collect()
}

fn head(store: &Store) -> u64 {
    store.message_archive().history_log().unwrap().1
}

fn outbox_count(store: &Store) -> u64 {
    let read = store.database().begin_read().unwrap();
    read.open_table(schema::OUTBOX).unwrap().len().unwrap()
}

/// Every local DM change -- a sent DM, an edit, an own reaction and a delete through the outbox,
/// a read marker and a clear -- notes its intent with the history log row it appends, in that
/// write, only when the app asks to carry it. The intent names the row and the next revision,
/// and carries the entry a live page serves.
#[test]
fn send_with_carry_writes_the_intent_in_the_same_commit() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = fixture.open(directory.path());

    let first = fixture.text(&store, "first", 1_000, true, 100);
    let carried = intents(&store, &fixture);
    assert_eq!(carried.len(), 1);
    let intent = carried[0];
    assert_eq!(intent.subject.kind(), DmHistoryEntryKind::MESSAGE);
    assert_eq!(intent.subject.account_id(), fixture.account);
    assert_eq!(intent.subject.peer_account_id(), fixture.peer);
    assert_eq!(intent.history_seq, head(&store));
    assert_eq!(intent.revision, 1);
    assert_eq!(intent.created_at_ms, 1_000);
    assert_ne!(intent.delivery_id, first);
    assert_eq!(
        store
            .message_archive()
            .carrier_delivery_id(&intent.subject)
            .unwrap(),
        Some(intent.delivery_id)
    );
    let Some(MessageArchiveHistoryEntry::Message {
        history_seq,
        message,
    }) = store
        .message_archive()
        .carrier_entry_at(&intent, NOW)
        .unwrap()
    else {
        panic!("a sent DM's intent carries its message entry");
    };
    assert_eq!(history_seq, intent.history_seq);
    assert_eq!(message.delivery_id(), first);
    assert_eq!(message.direction(), LocalMessageDirection::Outgoing);

    // Without the flag (a one-device account) nothing is noted.
    let second = fixture.text(&store, "second", 1_100, false, 110);
    fixture.edit(&store, first, 1_200, false, 120);
    assert_eq!(intents(&store, &fixture), carried);

    fixture.edit(&store, first, 1_300, true, 130);
    fixture.react(&store, first, 1_400, true, 140);
    fixture.delete(&store, second, 1_500, true, 150);
    let incoming = fixture.copied_incoming(&store, 0x61, 1_600);
    fixture.read(&store, incoming, NOW, false);
    assert_eq!(intents(&store, &fixture).len(), 4);
    let incoming = fixture.copied_incoming(&store, 0x62, 1_700);
    fixture.read(&store, incoming, NOW, true);
    let carried = intents(&store, &fixture);
    assert_eq!(
        kinds(&carried),
        vec![
            DmHistoryEntryKind::MESSAGE,
            DmHistoryEntryKind::EDIT,
            DmHistoryEntryKind::REACTION,
            DmHistoryEntryKind::DELETE,
            DmHistoryEntryKind::READ,
        ]
    );
    assert_eq!(revisions(&carried), vec![1, 2, 3, 4, 5]);
    assert!(
        carried
            .windows(2)
            .all(|pair| pair[0].history_seq < pair[1].history_seq)
    );
    assert_eq!(carried[4].history_seq, head(&store));
    assert_eq!(carried[4].created_at_ms, NOW);
    for intent in &carried {
        let entry = store
            .message_archive()
            .carrier_entry_at(intent, NOW)
            .unwrap()
            .unwrap();
        assert_eq!(entry.history_seq(), intent.history_seq);
    }
    let Some(MessageArchiveHistoryEntry::Delete { target, .. }) = store
        .message_archive()
        .carrier_entry_at(&carried[3], NOW)
        .unwrap()
    else {
        panic!("a delete's intent carries its tombstone");
    };
    assert_eq!(target, second);

    // A clear is the last local change: it notes its own intent, and the DMs it removed leave
    // their intents naming rows that are gone.
    let (removed, changed) = store
        .message_archive()
        .clear_conversation_with_outcome_at(fixture.account, fixture.peer, NOW, true)
        .unwrap();
    assert!(removed > 0 && changed);
    let carried = intents(&store, &fixture);
    assert_eq!(carried.len(), 6);
    let clear = carried[5];
    assert_eq!(clear.subject.kind(), DmHistoryEntryKind::CLEAR);
    assert_eq!(clear.revision, 6);
    assert_eq!(clear.history_seq, head(&store));
    assert!(matches!(
        store
            .message_archive()
            .carrier_entry_at(&clear, NOW)
            .unwrap(),
        Some(MessageArchiveHistoryEntry::Clear { .. })
    ));
    assert_eq!(
        store
            .message_archive()
            .carrier_entry_at(&carried[0], NOW)
            .unwrap(),
        None
    );
}

/// The intent commits with the change or not at all: an own edit the archive refuses writes no
/// delivery and no intent, and a send refused after its archive row and intent were written in
/// the write (its send request committed already) leaves neither, nor the revision it took.
#[test]
fn archive_failure_leaves_no_intent() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = fixture.open(directory.path());

    let body = encode_canonical_body(&DirectMessageEdit {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([0x33; 16]),
        text: DirectMessageText::new("no such DM".to_owned()).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    assert!(matches!(
        fixture.send(
            &store,
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
            &body,
            1_000,
            None,
            true,
            100
        ),
        Err(OutboxStoreError::MessageArchive(
            MessageArchiveStoreError::ChangeRefused
        ))
    ));
    assert_eq!(outbox_count(&store), 0);
    assert!(intents(&store, &fixture).is_empty());

    let request = PendingSendRequest {
        owner: PendingSendOwner {
            account_id: fixture.account,
            device_id: fixture.device.device_id(),
            device_generation: fixture.device.generation(),
        },
        request_id: SendRequestId::from_bytes([7; 16]),
    };
    let sent = fixture
        .send(
            &store,
            MESSAGE_ARCHIVE_CONTENT_TYPE,
            b"once",
            1_100,
            Some(request),
            true,
            110,
        )
        .unwrap();
    let before = intents(&store, &fixture);
    assert_eq!(revisions(&before), vec![1]);
    let head_before = head(&store);
    assert!(matches!(
        fixture.send(
            &store,
            MESSAGE_ARCHIVE_CONTENT_TYPE,
            b"twice",
            1_200,
            Some(request),
            true,
            120
        ),
        Err(OutboxStoreError::PendingSend(
            crate::PendingSendError::AlreadySent(_)
        ))
    ));
    assert_eq!(intents(&store, &fixture), before);
    assert_eq!(head(&store), head_before);
    assert_eq!(outbox_count(&store), 1);
    assert!(
        store
            .message_archive()
            .page(fixture.account, fixture.peer, None, 10)
            .unwrap()
            .messages
            .iter()
            .all(|message| message.delivery_id() == sent.envelope.delivery_id)
    );

    fixture.text(&store, "next", 1_300, true, 130);
    assert_eq!(revisions(&intents(&store, &fixture)), vec![1, 2]);
}

/// Only local changes are carried: a peer's packet through the inbox, and a sibling's copies --
/// a DM either way, an edit, a delete, a reaction, a read marker and a clear, the entry points
/// live sync and the parked replay of `dm_history` admit through -- write no intent, not even
/// the carrier key.
#[test]
fn inbox_copied_and_parked_admissions_write_no_intent() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = fixture.open(directory.path());

    let plaintext = b"from the peer";
    let envelope = encrypt_packet(
        &fixture.peer_device,
        &fixture.peer_manifest,
        &fixture.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([0x21; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        plaintext,
        &mut TestEntropy(0x22),
    )
    .unwrap();
    let packet = decrypt_verified_packet(
        &fixture.device,
        &fixture.manifest,
        &fixture.peer_manifest,
        &envelope,
        10_000,
    )
    .unwrap()
    .0;
    let guard = store
        .peer_governance()
        .snapshot_with_guard(fixture.account, fixture.peer)
        .unwrap()
        .1;
    store
        .inbox()
        .receive_text_message(
            &packet,
            &guard,
            &fixture.device,
            plaintext,
            2_000,
            &mut TestEntropy(0x23),
            |context| {
                let receipt = fixture
                    .device
                    .sign_receipt(ReceiptUnsigned {
                        version: WireVersion::new(),
                        delivery_id: context.envelope.delivery_id,
                        delivery_revision: context.envelope.delivery_revision,
                        packet_id: context.envelope.packet_id,
                        sender_account: context.envelope.from_account,
                        receiver_account: context.envelope.to_account,
                        receiving_device: fixture.device.device_id(),
                        receiving_device_generation: fixture.device.generation(),
                        recipient_manifest_id: context.envelope.recipient_manifest_id,
                        receipt_seq: context.receipt_seq,
                        status: ReceiptStatus::RECEIVED,
                        received_at_ms: 2_000,
                        ext: Default::default(),
                    })
                    .unwrap();
                Ok(verify_receipt_for_manifest(&receipt, &fixture.manifest).unwrap())
            },
        )
        .unwrap();
    let head_after_inbox = head(&store);
    assert!(head_after_inbox > 0);

    let archive = store.message_archive();
    let sent = DeliveryId::from_bytes([0x31; 16]);
    assert!(matches!(
        archive
            .admit_copied(
                &fixture.device,
                fixture.account,
                CopiedArchiveMessage {
                    sibling_device_id: DeviceId::from_bytes([0x5b; 32]),
                    sibling_device_generation: 1,
                    peer_account_id: fixture.peer,
                    direction: LocalMessageDirection::Outgoing,
                    delivery_id: sent,
                    packet_id: PacketId::from_bytes([0x31; 32]),
                    created_at_ms: 3_000,
                    content_type: MESSAGE_ARCHIVE_CONTENT_TYPE,
                    body: b"a sibling sent this",
                },
                3_001,
                &mut TestEntropy(0x32),
            )
            .unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    let incoming = fixture.copied_incoming(&store, 0x41, 3_100);
    assert!(
        archive
            .admit_copied_edit(
                &fixture.device,
                fixture.account,
                fixture.peer,
                &DmHistoryEdit {
                    target: sent,
                    edit_delivery_id: DeliveryId::from_bytes([0x33; 16]),
                    edit_packet_id: PacketId::from_bytes([0x33; 32]),
                    edited_at_ms: 3_200,
                    text: DirectMessageText::new("a sibling edited this".to_owned()).unwrap(),
                    ext: DmHistoryEditExt {
                        direction: Some(ActivityDirection::SENT),
                        ..DmHistoryEditExt::default()
                    },
                },
                3_201,
                &mut TestEntropy(0x34),
            )
            .unwrap()
    );
    assert!(
        archive
            .admit_copied_reaction(
                &fixture.device,
                fixture.account,
                fixture.peer,
                &DmHistoryReaction {
                    target: sent,
                    reaction_delivery_id: DeliveryId::from_bytes([0x35; 16]),
                    reactor: fixture.account,
                    emoji: ChannelReactionEmoji::new("\u{1f44d}".to_owned()).unwrap(),
                    present: true,
                    reacted_at_ms: 3_300,
                    ext: Default::default(),
                },
                3_301,
                &mut TestEntropy(0x36),
            )
            .unwrap()
    );
    assert!(
        archive
            .admit_copied_delete(
                fixture.account,
                fixture.peer,
                &DmHistoryDelete {
                    target: sent,
                    deleted_at_ms: 3_400,
                    ext: Default::default(),
                },
                3_401,
            )
            .unwrap()
    );
    assert!(
        archive
            .apply_copied_read_at(fixture.account, fixture.peer, 3_100, NOW)
            .unwrap()
    );
    // A read this device marks without the flag is local, but carries nothing either.
    fixture.read(&store, incoming, NOW, false);
    assert!(
        archive
            .apply_copied_clear_at(fixture.account, fixture.peer, 3_150, NOW)
            .unwrap()
    );
    assert!(head(&store) > head_after_inbox + 5);

    assert!(intents(&store, &fixture).is_empty());
    // Not even the carrier key: no note ran.
    let read = store.database().begin_read().unwrap();
    for table in [schema::DM_SIBLING_CARRIER, schema::DM_SIBLING_CARRIER_ORDER] {
        assert!(read.open_table(table).unwrap().is_empty().unwrap());
    }
}

/// A newer local event for a subject replaces its intent: one row per subject, under the
/// subject's new log row and a higher revision, and the same delivery id, so the mailbox
/// replaces the older copy.
#[test]
fn newer_local_event_supersedes_the_intent_with_a_higher_revision() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = fixture.open(directory.path());

    let first = fixture.text(&store, "first", 1_000, true, 100);
    fixture.edit(&store, first, 1_100, true, 110);
    let before = intents(&store, &fixture);
    assert_eq!(revisions(&before), vec![1, 2]);
    let edit = before[1];
    fixture.edit(&store, first, 1_200, true, 120);
    let after = intents(&store, &fixture);
    assert_eq!(after.len(), 2);
    assert_eq!(after[0], before[0]);
    let newer = after[1];
    assert_eq!(newer.subject, edit.subject);
    assert_eq!(newer.revision, 3);
    assert!(newer.history_seq > edit.history_seq);
    assert_eq!(newer.history_seq, head(&store));
    assert_eq!(newer.created_at_ms, 1_200);
    assert_eq!(newer.delivery_id, edit.delivery_id);
    assert_ne!(newer.delivery_id, after[0].delivery_id);
    let Some(MessageArchiveHistoryEntry::Edit { edit: overlay, .. }) = store
        .message_archive()
        .carrier_entry_at(&newer, NOW)
        .unwrap()
    else {
        panic!("an edit's intent carries the newest edit");
    };
    assert_eq!(overlay.edited_at_ms(), 1_200);
    // The superseded intent names a row the subject left.
    assert_eq!(
        store
            .message_archive()
            .carrier_entry_at(&edit, NOW)
            .unwrap(),
        None
    );

    let older = fixture.copied_incoming(&store, 0x61, 1_300);
    let newest = fixture.copied_incoming(&store, 0x62, 1_400);
    fixture.read(&store, older, NOW, true);
    fixture.read(&store, newest, NOW + 1, true);
    let after = intents(&store, &fixture);
    assert_eq!(
        kinds(&after),
        vec![
            DmHistoryEntryKind::MESSAGE,
            DmHistoryEntryKind::EDIT,
            DmHistoryEntryKind::READ,
        ]
    );
    assert_eq!(revisions(&after), vec![1, 3, 5]);
    assert_eq!(after[2].created_at_ms, NOW + 1);
    assert!(matches!(
        store
            .message_archive()
            .carrier_entry_at(&after[2], NOW)
            .unwrap(),
        Some(MessageArchiveHistoryEntry::Read {
            through_created_at_ms: 1_400,
            ..
        })
    ));
    // The order index holds exactly one row per intent.
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::DM_SIBLING_CARRIER_ORDER)
            .unwrap()
            .len()
            .unwrap(),
        3
    );
}

/// An event this device did not author -- a sibling's newer edit or read marker -- moves the
/// subject's log row on and leaves the intent as it was: the intent then carries nothing, and the
/// worker settles it away.
#[test]
fn foreign_newer_event_leaves_the_intent_stale() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = fixture.open(directory.path());

    let first = fixture.text(&store, "first", 1_000, true, 100);
    fixture.edit(&store, first, 1_100, true, 110);
    let incoming = fixture.copied_incoming(&store, 0x61, 1_200);
    fixture.read(&store, incoming, NOW, true);
    let before = intents(&store, &fixture);
    assert_eq!(
        kinds(&before),
        vec![
            DmHistoryEntryKind::MESSAGE,
            DmHistoryEntryKind::EDIT,
            DmHistoryEntryKind::READ,
        ]
    );
    let (edit, read) = (before[1], before[2]);

    let archive = store.message_archive();
    assert!(
        archive
            .admit_copied_edit(
                &fixture.device,
                fixture.account,
                fixture.peer,
                &DmHistoryEdit {
                    target: first,
                    edit_delivery_id: DeliveryId::from_bytes([0x71; 16]),
                    edit_packet_id: PacketId::from_bytes([0x71; 32]),
                    edited_at_ms: 1_500,
                    text: DirectMessageText::new("a sibling's newer edit".to_owned()).unwrap(),
                    ext: DmHistoryEditExt {
                        direction: Some(ActivityDirection::SENT),
                        ..DmHistoryEditExt::default()
                    },
                },
                1_501,
                &mut TestEntropy(0x72),
            )
            .unwrap()
    );
    let later = fixture.copied_incoming(&store, 0x62, 1_600);
    assert!(
        archive
            .apply_copied_read_at(fixture.account, fixture.peer, 1_600, NOW)
            .unwrap()
    );
    assert!(later > incoming);

    assert_eq!(intents(&store, &fixture), before);
    assert!(archive.carrier_entry_at(&before[0], NOW).unwrap().is_some());
    assert_eq!(archive.carrier_entry_at(&edit, NOW).unwrap(), None);
    assert_eq!(archive.carrier_entry_at(&read, NOW).unwrap(), None);
    assert!(
        archive
            .settle_carrier(&edit.subject, edit.revision)
            .unwrap()
    );
    assert!(
        archive
            .settle_carrier(&read.subject, read.revision)
            .unwrap()
    );
    assert_eq!(intents(&store, &fixture), vec![before[0]]);
}

/// Settling is a compare-and-delete: it removes the intent written under the revision the worker
/// submitted, never one a newer local event wrote meanwhile, and twice is a no-op.
#[test]
fn settle_deletes_only_the_submitted_revision() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = fixture.open(directory.path());

    fixture.text(&store, "first", 1_000, true, 100);
    let older = fixture.copied_incoming(&store, 0x61, 1_100);
    let newer = fixture.copied_incoming(&store, 0x62, 1_200);
    fixture.read(&store, older, NOW, true);
    let submitted = intents(&store, &fixture);
    assert_eq!(revisions(&submitted), vec![1, 2]);
    let (message, read) = (submitted[0], submitted[1]);
    // While the copy of the read marker is in flight, a newer read replaces its intent.
    fixture.read(&store, newer, NOW, true);

    let archive = store.message_archive();
    assert!(
        !archive
            .settle_carrier(&read.subject, read.revision)
            .unwrap()
    );
    let kept = intents(&store, &fixture);
    assert_eq!(revisions(&kept), vec![1, 3]);
    assert_eq!(kept[1].subject, read.subject);
    assert!(
        archive
            .settle_carrier(&kept[1].subject, kept[1].revision)
            .unwrap()
    );
    assert!(
        archive
            .settle_carrier(&message.subject, message.revision)
            .unwrap()
    );
    assert!(
        !archive
            .settle_carrier(&message.subject, message.revision)
            .unwrap()
    );
    assert!(intents(&store, &fixture).is_empty());
    let read_tables = store.database().begin_read().unwrap();
    assert_eq!(
        read_tables
            .open_table(schema::DM_SIBLING_CARRIER_ORDER)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
    // The carrier key and revision counter stay; the next intent continues the count.
    drop(read_tables);
    fixture.text(&store, "second", 1_300, true, 110);
    assert_eq!(revisions(&intents(&store, &fixture)), vec![4]);
}

/// At most 1,024 intents are kept: the next one drops the one with the lowest history sequence,
/// in the write that notes it, and the two tables stay one row per intent.
#[test]
fn intents_keep_at_most_1024_rows_dropping_the_oldest() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([2; 32]);
    let peer = |index: usize| {
        let mut bytes = [0x40; 32];
        bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
        AccountId::from_bytes(bytes)
    };
    let note = |write: &redb::WriteTransaction, index: usize| {
        let subject = LogSubject::Read {
            account_id: account,
            peer_account_id: peer(index),
        };
        let mark = carrier_mark_in_write(write).unwrap();
        append_log_in_write(write, subject).unwrap();
        assert!(note_subject_in_write(write, mark, subject, 1_000 + index as u64).unwrap());
    };
    let write = store.database().begin_write().unwrap();
    for index in 0..=DM_SIBLING_CARRIER_MAX_INTENTS {
        note(&write, index);
    }
    write.commit().unwrap();

    let archive = store.message_archive();
    let kept = archive
        .carrier_intents(account, 0, DM_SIBLING_CARRIER_MAX_INTENTS)
        .unwrap();
    assert_eq!(kept.len(), DM_SIBLING_CARRIER_MAX_INTENTS);
    assert_eq!(kept[0].subject.peer_account_id(), peer(1));
    assert_eq!(
        kept[DM_SIBLING_CARRIER_MAX_INTENTS - 1]
            .subject
            .peer_account_id(),
        peer(DM_SIBLING_CARRIER_MAX_INTENTS)
    );
    assert_eq!(
        revisions(&kept),
        (2..=DM_SIBLING_CARRIER_MAX_INTENTS as u32 + 1).collect::<Vec<_>>()
    );
    assert!(
        kept.windows(2)
            .all(|pair| pair[0].history_seq < pair[1].history_seq)
    );
    // Paged reads resume after a sequence.
    let page = archive
        .carrier_intents(account, kept[9].history_seq, 5)
        .unwrap();
    assert_eq!(page, kept[10..15]);
    assert!(
        archive
            .carrier_intents(AccountId::from_bytes([3; 32]), 0, 10)
            .unwrap()
            .is_empty()
    );
    for limit in [0, DM_SIBLING_CARRIER_MAX_INTENTS + 1] {
        assert!(matches!(
            archive.carrier_intents(account, 0, limit),
            Err(MessageArchiveStoreError::InvalidHistoryRequest)
        ));
    }

    let write = store.database().begin_write().unwrap();
    note(&write, DM_SIBLING_CARRIER_MAX_INTENTS + 1);
    write.commit().unwrap();
    let kept = archive
        .carrier_intents(account, 0, DM_SIBLING_CARRIER_MAX_INTENTS)
        .unwrap();
    assert_eq!(kept.len(), DM_SIBLING_CARRIER_MAX_INTENTS);
    assert_eq!(kept[0].subject.peer_account_id(), peer(2));
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::DM_SIBLING_CARRIER_ORDER)
            .unwrap()
            .len()
            .unwrap(),
        DM_SIBLING_CARRIER_MAX_INTENTS as u64
    );
    // One row per intent, and the carrier's key and counter row.
    assert_eq!(
        read.open_table(schema::DM_SIBLING_CARRIER)
            .unwrap()
            .len()
            .unwrap(),
        DM_SIBLING_CARRIER_MAX_INTENTS as u64 + 1
    );
}

/// A copy's delivery id is BLAKE3 keyed with the device's own random carrier key over the domain
/// tag and the subject's log encoding: the same for every intent of one subject and across a
/// reopen, different per subject, and different on another device for the same subject.
#[test]
fn carrier_delivery_id_is_stable_per_subject_and_differs_across_stores() {
    let fixture = Fixture::new();
    let directories = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let stores = directories
        .iter()
        .map(|directory| fixture.open(directory.path()))
        .collect::<Vec<_>>();
    let mut sent = Vec::new();
    for store in &stores {
        let first = fixture.text(store, "first", 1_000, true, 100);
        fixture.edit(store, first, 1_100, true, 110);
        fixture.edit(store, first, 1_200, true, 120);
        sent.push(first);
    }
    // The same entropy allocated the same DM on both devices.
    assert_eq!(sent[0], sent[1]);
    let carried = stores
        .iter()
        .map(|store| intents(store, &fixture))
        .collect::<Vec<_>>();
    assert_eq!(carried[0].len(), 2);
    assert_eq!(carried[0][0].subject, carried[1][0].subject);
    assert_eq!(carried[0][1].subject, carried[1][1].subject);
    assert_ne!(carried[0][0].delivery_id, carried[1][0].delivery_id);
    assert_ne!(carried[0][1].delivery_id, carried[1][1].delivery_id);
    assert_ne!(carried[0][0].delivery_id, carried[0][1].delivery_id);
    assert_ne!(carried[0][0].delivery_id, sent[0]);

    let key = {
        let read = stores[0].database().begin_read().unwrap();
        let carrier = read.open_table(schema::DM_SIBLING_CARRIER).unwrap();
        let meta = carrier.get([0_u8].as_slice()).unwrap().unwrap();
        <[u8; 32]>::try_from(&meta.value()[2..34]).unwrap()
    };
    for intent in &carried[0] {
        let mut hasher = blake3::Hasher::new_keyed(&key);
        hasher.update(b"hub.dm-sibling-copy.delivery.v1");
        hasher.update(&intent.subject.encode());
        assert_eq!(
            intent.delivery_id.as_bytes().as_slice(),
            &hasher.finalize().as_bytes()[..16]
        );
    }

    drop(stores);
    let reopened = Store::open(Some(directories[0].path())).unwrap();
    for intent in &carried[0] {
        assert_eq!(
            reopened
                .message_archive()
                .carrier_delivery_id(&intent.subject)
                .unwrap(),
            Some(intent.delivery_id)
        );
    }
    let fresh = tempfile::tempdir().unwrap();
    let fresh = Store::open(Some(fresh.path())).unwrap();
    assert_eq!(
        fresh
            .message_archive()
            .carrier_delivery_id(&carried[0][0].subject)
            .unwrap(),
        None
    );
}

/// Schema 125 to 126 adds the two carrier tables, empty, in one step: a failed step leaves the
/// store at 125 with every row it held, the next open retries, and the first carried change
/// creates the carrier key and starts the revisions at 1.
#[test]
fn schema_125_store_migrates_to_126_with_empty_carrier_tables() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = fixture.open(directory.path());
    let incoming = fixture.copied_incoming(&store, 0x61, 1_000);
    let log = store.message_archive().history_log().unwrap();
    {
        let write = store.database().begin_write().unwrap();
        crate::schema_init::rewind_in_write(&write, 125);
        write.commit().unwrap();
    }
    drop(store);
    crate::schema_init::fail_next_migration();
    assert!(Store::open(Some(directory.path())).is_err());
    {
        let database = redb::Database::open(directory.path().join("hub.redb")).unwrap();
        let read = database.begin_read().unwrap();
        assert!(
            read.list_tables()
                .unwrap()
                .all(|table| !table.name().starts_with("dm_sibling_carrier"))
        );
    }

    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), 126);
    assert_eq!(crate::CURRENT_SCHEMA_VERSION, 126);
    {
        let read = store.database().begin_read().unwrap();
        for table in [schema::DM_SIBLING_CARRIER, schema::DM_SIBLING_CARRIER_ORDER] {
            assert!(read.open_table(table).unwrap().is_empty().unwrap());
        }
    }
    assert_eq!(store.message_archive().history_log().unwrap(), log);
    assert!(
        store
            .message_archive()
            .page(fixture.account, fixture.peer, None, 10)
            .unwrap()
            .messages
            .iter()
            .any(|message| message.archive_seq() == incoming)
    );
    assert!(intents(&store, &fixture).is_empty());
    fixture.text(&store, "after the upgrade", 1_100, true, 100);
    assert_eq!(revisions(&intents(&store, &fixture)), vec![1]);
}

/// Intents are durable: after a restart the same intents come back in order, still carry their
/// entries, and the revisions continue.
#[test]
fn pending_intents_survive_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = fixture.open(directory.path());
    let first = fixture.text(&store, "first", 1_000, true, 100);
    fixture.react(&store, first, 1_100, true, 110);
    let incoming = fixture.copied_incoming(&store, 0x61, 1_200);
    fixture.read(&store, incoming, NOW, true);
    let before = intents(&store, &fixture);
    assert_eq!(revisions(&before), vec![1, 2, 3]);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(intents(&store, &fixture), before);
    for intent in &before {
        assert!(
            store
                .message_archive()
                .carrier_entry_at(intent, NOW)
                .unwrap()
                .is_some()
        );
    }
    fixture.text(&store, "second", 1_300, true, 120);
    assert_eq!(revisions(&intents(&store, &fixture)), vec![1, 2, 3, 4]);
}

fn manifest(account_id: AccountId, device: &DeviceKeyBundle) -> DeviceManifest {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([2; 32]),
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([2; 32]),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

/// The local account's view: the peer accepted, with the peer's governance closure merged.
fn install_accepted_checkpoint(store: &Store, fixture: &Fixture) {
    let peer_frontier = store
        .peer_governance()
        .merge_verified_closure(fixture.account, fixture.peer, &fixture.peer_governance)
        .unwrap();
    let descriptor = SyncDocumentDescriptor::relationship(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.account,
        peer_account: fixture.peer,
        generation: 1,
    });
    let provenance = |marker: u8, event_account, author_manifest_id| RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: RelationshipEventId::from_bytes([marker; 32]),
        event_account,
        author_manifest_id,
        governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
        freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
    };
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id: fixture.account,
        manifest: fixture.manifest.clone(),
        source_heads: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        profile: None,
        contacts: ContactViews::new(vec![ContactView {
            version: WireVersion::new(),
            peer_account: fixture.peer,
            state: ContactState::ACCEPTED,
            request_id: Some(FriendRequestId::from_bytes([50; 16])),
            requested: Some(provenance(
                51,
                fixture.peer,
                fixture.peer_manifest.manifest_id,
            )),
            accepted: Some(provenance(
                52,
                fixture.account,
                fixture.manifest.manifest_id,
            )),
            private_policy_operation_id: None,
        }])
        .unwrap(),
        space_directory: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
    };
    let checkpoint = AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id: fixture.account,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: fixture.account,
            governance_heads: AccountGovernanceHeads::new(Vec::new()).unwrap(),
            source_heads: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            quarantine: RelationshipQuarantineFrontier::empty(fixture.account).unwrap(),
            documents: AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
                document_id: descriptor.derive_document_id().unwrap(),
                descriptor,
                revision: 1,
                heads: SyncHeads::new(Vec::new()).unwrap(),
            }])
            .unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(vec![peer_frontier]).unwrap(),
        },
        snapshot: AccountViewSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        },
    };
    checkpoint.validate_integrity().unwrap();
    crate::account_view::put_trusted_checkpoint_for_test(store, &checkpoint);
}
