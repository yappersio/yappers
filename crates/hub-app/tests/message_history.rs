use std::{collections::BTreeSet, sync::Arc};

#[path = "support/content_friend.rs"]
mod content_friend;
#[path = "support/device_authorization.rs"]
mod device_authorization;
mod support;

use hub_app::{
    ConversationAttachment, ConversationMessage, ConversationReply, ConversationReplyState,
    DirectMessageAttachmentError, DirectMessageOutgoingAttachment, DirectMessageSharedItem,
    FriendPacketAuthoringError, FriendPacketIngress, HubApp, MessageHistoryError,
    PacketRetryAuthorityError, SharedContentKind, export_direct_message_attachment,
    preview_direct_message_attachment, release_direct_message_attachments,
    stage_direct_message_attachments,
};
use hub_core::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    content::ContentFileName,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_REPLY_CONTENT_TYPE,
        DirectMessageAttachment, DirectMessageAttachments, DirectMessageAttachmentsText,
        DirectMessageContentKey, DirectMessageReply, DirectMessageText,
    },
    friend::FriendPacketBody,
    governance::GovernanceRefs,
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, IrohEndpointId, MailboxInboxId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    LocalMessageDirection, PacketMetadata, RootSigningKey, VaultPassword, VaultRecord,
    VaultRecordKind, decrypt_packet, encrypt_packet,
};
use hub_net::FilesystemBlobStore;
use hub_store::{
    InitialIdentity, MESSAGE_ARCHIVE_CONTENT_TYPE, MessageArchiveStoreError, OutboxState,
    ParkedUnknownCategory, SourceSelector, VaultKey,
};
use hub_viewbase::{HistoricalPacketAuthorError, validate_complete_governance};
use iroh::SecretKey;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const SECOND_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const THIRD_MNEMONIC: &str =
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";

struct PatternEntropy(u8);

struct FailOnThirdEntropy {
    calls: usize,
}

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

impl EntropySource for FailOnThirdEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.calls += 1;
        if self.calls == 3 {
            return Err(EntropyError::Unavailable);
        }
        destination.fill(u8::try_from(self.calls).unwrap());
        Ok(())
    }
}

struct LocalAccount {
    root: RootSigningKey,
    device: Arc<DeviceKeyBundle>,
    manifest: hub_core::manifest::DeviceManifest,
    authorization: hub_core::governance::GovernanceEnvelope,
    endpoint_secret: SecretKey,
}

impl LocalAccount {
    fn new_with(mnemonic: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap());
        let endpoint_secret = SecretKey::from_bytes(&[marker.wrapping_add(20); 32]);
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes()),
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        Self {
            root,
            device,
            manifest,
            authorization,
            endpoint_secret,
        }
    }

    fn install(&self, app: &HubApp) {
        let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
        let password = VaultPassword::new("message-history-test");
        let mut entropy = PatternEntropy(80);
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            self.root.account_id(),
            &self.device,
            &IrohEndpointSecret::from_bytes([30; 32]),
            &password,
            &mut entropy,
        )
        .unwrap();
        app.store()
            .install_initial_identity(
                &InitialIdentity::new(root_vault, device_vault, self.authorization.clone())
                    .unwrap(),
            )
            .unwrap();
        app.rebuild_account_view(self.root.account_id()).unwrap();
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    local: LocalAccount,
    peer: LocalAccount,
}

impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let local = LocalAccount::new_with(MNEMONIC, 10);
        local.install(&app);
        let peer = content_friend::establish_accepted_peer_account(&app, &local).await;
        Self {
            _directory: directory,
            app,
            local,
            peer,
        }
    }

    fn local_account_id(&self) -> AccountId {
        self.local.root.account_id()
    }

    fn peer_account_id(&self) -> AccountId {
        self.peer.root.account_id()
    }

    fn send_outgoing(&self, text: &[u8], now_ms: u64, entropy: u8) {
        self.send_outgoing_as(MESSAGE_ARCHIVE_CONTENT_TYPE, text, now_ms, entropy);
    }

    fn send_outgoing_as(&self, content_type: &str, payload: &[u8], now_ms: u64, entropy: u8) {
        self.app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&self.local.device),
                proof_bytes(&self.local),
                self.peer_account_id(),
                ContentType::new(content_type.to_owned()).unwrap(),
                payload,
                now_ms,
                &mut PatternEntropy(entropy),
            )
            .unwrap();
    }

    async fn receive_incoming(&self, text: &[u8], marker: u8, now_ms: u64) {
        self.receive_from(
            &self.peer,
            MESSAGE_ARCHIVE_CONTENT_TYPE,
            text,
            marker,
            now_ms,
        )
        .await;
    }

    async fn receive_from(
        &self,
        sender: &LocalAccount,
        content_type: &str,
        payload: &[u8],
        marker: u8,
        now_ms: u64,
    ) -> hub_core::ids::PacketId {
        let packet = encrypt_packet(
            &sender.device,
            &sender.manifest,
            &self.local.manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                delivery_revision: 0,
                packet_seq: u64::from(marker),
                created_at_ms: now_ms,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(content_type.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            payload,
            &mut PatternEntropy(marker.wrapping_add(40)),
        )
        .unwrap();
        let packet_id = packet.packet_id;
        let (authority, authority_plan) = content_friend::packet_authority(sender, &packet);
        let body = FriendPacketBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority,
            packet,
        };
        let evidence = content_friend::finalize_authority(&body.authority, &authority_plan);
        let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
        FriendPacketIngress::with_clock(
            Arc::clone(&self.app),
            Arc::clone(&self.local.device),
            proof_bytes(&self.local),
            receive_time,
        )
        .unwrap()
        .receive_with_finalized_authority(live.peer(), body, &evidence)
        .unwrap();
        packet_id
    }
}

#[tokio::test]
async fn delete_draft_cancels_own_pending_dm_only() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing(b"pending outgoing", 2_800, 100);
    fixture
        .receive_incoming(b"received incoming", 41, 2_900)
        .await;
    let local = fixture.local_account_id();
    let peer = fixture.peer_account_id();
    let pending = fixture
        .app
        .store()
        .outbox()
        .pending_due_for_route(u64::MAX, local, peer, 100)
        .unwrap();
    let outgoing = pending
        .iter()
        .find(|delivery| delivery.envelope.content_type.as_str() == MESSAGE_ARCHIVE_CONTENT_TYPE)
        .unwrap()
        .envelope
        .delivery_id;
    let history = fixture.app.message_history();
    assert!(matches!(
        history
            .delete_draft(local, AccountId::from_bytes([0xfd; 32]), outgoing)
            .await,
        Err(hub_app::MessageHistoryError::ChangeTargetUnavailable)
    ));
    assert!(matches!(
        history
            .delete_draft(local, peer, DeliveryId::from_bytes([41; 16]))
            .await,
        Err(hub_app::MessageHistoryError::ChangeTargetUnavailable)
    ));
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(outgoing)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Pending
    );
    let draft = history.delete_draft(local, peer, outgoing).await.unwrap();
    assert_eq!(
        draft.content_type.as_str(),
        hub_core::direct_message::DIRECT_MESSAGE_DELETE_CONTENT_TYPE
    );
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(outgoing)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Cancelled
    );
}

#[tokio::test]
async fn page_decrypts_outgoing_and_incoming_in_newest_first_pages() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing(b"old outgoing", 2_800, 100);
    fixture
        .receive_incoming(b"middle incoming", 41, 2_900)
        .await;
    fixture.send_outgoing(b"new outgoing", 3_000, 110);

    let first = fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            None,
            2,
        )
        .unwrap();
    assert_eq!(
        first
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>(),
        ["new outgoing", "middle incoming"]
    );
    assert_eq!(first.messages[0].direction, LocalMessageDirection::Outgoing);
    assert_eq!(first.messages[1].direction, LocalMessageDirection::Incoming);
    assert!(first.next_before.is_some());

    let second = fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            first.next_before.as_deref(),
            2,
        )
        .unwrap();
    assert_eq!(second.messages.len(), 1);
    assert_eq!(second.messages[0].text, "old outgoing");
    assert_eq!(
        second.messages[0].direction,
        LocalMessageDirection::Outgoing
    );
    assert_eq!(second.next_before, None);
}

/// Code review app-sync-dm #4: a DM this device cannot open shows as unreadable in its page;
/// the readable ones around it still open.
#[tokio::test]
async fn an_unreadable_dm_is_a_placeholder_and_the_page_still_opens() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing(b"before", 2_800, 100);
    let other_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(77)).unwrap();
    fixture
        .app
        .store()
        .message_archive()
        .admit_copied(
            &other_device,
            fixture.local_account_id(),
            hub_store::CopiedArchiveMessage {
                sibling_device_id: other_device.device_id(),
                sibling_device_generation: 1,
                peer_account_id: fixture.peer_account_id(),
                direction: LocalMessageDirection::Outgoing,
                delivery_id: DeliveryId::from_bytes([77; 16]),
                packet_id: hub_core::ids::PacketId::from_bytes([77; 32]),
                created_at_ms: 2_900,
                content_type: MESSAGE_ARCHIVE_CONTENT_TYPE,
                body: b"sealed for another device",
            },
            2_900,
            &mut PatternEntropy(78),
        )
        .unwrap();
    fixture.send_outgoing(b"after", 3_000, 110);
    let messages = conversation(&fixture);
    assert_eq!(
        messages
            .iter()
            .map(|message| (message.text.as_str(), message.unreadable))
            .collect::<Vec<_>>(),
        [("after", false), ("", true), ("before", false)]
    );
}

/// Test round 1, T20: every DM of the conversation, newest first.
fn conversation(fixture: &Fixture) -> Vec<ConversationMessage> {
    fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            None,
            50,
        )
        .unwrap()
        .messages
}

fn reply_body(reply_to: DeliveryId, text: &str) -> Vec<u8> {
    encode_canonical_body(&DirectMessageReply {
        version: WireVersion::new(),
        reply_to,
        text: DirectMessageText::new(text.to_owned()).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

#[tokio::test]
async fn replies_resolve_their_target_and_mention_only_the_answered_author() {
    let fixture = Fixture::new().await;
    let lunch = DeliveryId::from_bytes([61; 16]);
    fixture
        .receive_incoming(b"lunch?\nat noon", 61, 2_800)
        .await;
    let draft = fixture
        .app
        .message_history()
        .direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "on my way",
            Some(lunch),
        )
        .unwrap();
    assert_eq!(
        draft.content_type.as_str(),
        DIRECT_MESSAGE_REPLY_CONTENT_TYPE
    );
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, 2_900, 140);

    let messages = conversation(&fixture);
    assert_eq!(messages[0].text, "on my way");
    assert_eq!(
        messages[0].reply_to,
        Some(ConversationReply {
            delivery_id: lunch,
            state: ConversationReplyState::Available {
                author_account_id: fixture.peer_account_id(),
                excerpt: "lunch?".to_owned(),
                mentions_reader: false,
            },
        })
    );
    assert_eq!(messages[1].reply_to, None);
    let on_my_way = messages[0].delivery_id;

    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_REPLY_CONTENT_TYPE,
            &reply_body(on_my_way, "see you"),
            62,
            3_000,
        )
        .await;
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_REPLY_CONTENT_TYPE,
            &reply_body(DeliveryId::from_bytes([0x77; 16]), "about that"),
            63,
            3_100,
        )
        .await;

    let messages = conversation(&fixture);
    assert_eq!(
        messages[0].reply_to,
        Some(ConversationReply {
            delivery_id: DeliveryId::from_bytes([0x77; 16]),
            state: ConversationReplyState::Missing,
        })
    );
    assert_eq!(messages[1].text, "see you");
    assert_eq!(
        messages[1].reply_to,
        Some(ConversationReply {
            delivery_id: on_my_way,
            state: ConversationReplyState::Available {
                author_account_id: fixture.local_account_id(),
                excerpt: "on my way".to_owned(),
                mentions_reader: true,
            },
        })
    );
}

#[tokio::test]
async fn direct_message_frames_plain_text_unchanged_and_refuses_another_conversation() {
    let fixture = Fixture::new().await;
    let history = fixture.app.message_history();
    let plain = history
        .direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "plain",
            None,
        )
        .unwrap();
    assert_eq!(plain.content_type.as_str(), MESSAGE_ARCHIVE_CONTENT_TYPE);
    assert_eq!(plain.payload, b"plain");

    let other = content_friend::establish_accepted_peer_account_with(
        &fixture.app,
        &fixture.local,
        THIRD_MNEMONIC,
        120,
        51,
    )
    .await;
    fixture
        .receive_from(&other, MESSAGE_ARCHIVE_CONTENT_TYPE, b"away", 71, 2_800)
        .await;
    assert!(matches!(
        history.direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "wrong place",
            Some(DeliveryId::from_bytes([71; 16])),
        ),
        Err(MessageHistoryError::ReplyTargetOutsideConversation)
    ));
    let unheld = history
        .direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "kept",
            Some(DeliveryId::from_bytes([0x44; 16])),
        )
        .unwrap();
    assert_eq!(
        unheld.payload,
        reply_body(DeliveryId::from_bytes([0x44; 16]), "kept")
    );
}

/// P-FORWARD-COMPAT D9: a DM of a content type this build does not know is
/// receipted, never refused, and parked; one of a visible kind shows a
/// placeholder row, another type stays silent, and neither reaches the
/// archive.
#[tokio::test]
async fn an_unknown_dm_type_is_receipted_parked_and_shown_only_when_visible() {
    let fixture = Fixture::new().await;
    let visible = "application/vnd.hub.direct-message.poll.v1";
    fixture
        .receive_from(&fixture.peer, visible, b"a newer kind", 73, 2_900)
        .await;
    fixture
        .receive_from(
            &fixture.peer,
            "application/vnd.hub.sticker.v1",
            b"silent",
            74,
            3_000,
        )
        .await;

    let placeholders = fixture
        .app
        .message_history()
        .placeholders(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(placeholders.len(), 1, "only the visible kind shows");
    assert_eq!(placeholders[0].content_type, visible);
    assert_eq!(
        placeholders[0].delivery_id,
        DeliveryId::from_bytes([73; 16])
    );
    assert_eq!(placeholders[0].created_at_ms, 2_900);
    let parked = fixture
        .app
        .store()
        .parked_unknown(
            ParkedUnknownCategory::DirectMessageContent,
            fixture.peer_account_id(),
        )
        .unwrap();
    assert_eq!(parked.len(), 2, "both are kept for a newer build");
    assert!(
        parked
            .iter()
            .all(|row| row.format_level == hub_core::FORMAT_LEVEL)
    );
    for row in &parked {
        let packet_id = hub_core::ids::PacketId::from_bytes(row.key.item);
        assert!(
            fixture
                .app
                .store()
                .inbox()
                .lookup_receipt(packet_id)
                .unwrap()
                .is_some(),
            "the sender's delivery completes"
        );
    }
    assert!(conversation(&fixture).is_empty(), "nothing is archived");
}

/// Test round 1, T29h: the files one incoming DM carries, which this device
/// has not downloaded.
fn picture_body(fixture: &Fixture) -> Vec<u8> {
    encode_canonical_body(&DirectMessageAttachments {
        version: WireVersion::new(),
        reply_to: None,
        text: DirectMessageAttachmentsText::new(String::new()).unwrap(),
        attachments: BoundedVec::new(vec![DirectMessageAttachment {
            content_id: ContentId::from_bytes([0x91; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0x92; 32]),
            ciphertext_bytes: 400,
            plaintext_bytes: 100,
            content_key: DirectMessageContentKey::from_bytes([0x93; 32]),
            file_name: ContentFileName::new("photo.png".to_owned()).unwrap(),
            media_type: ContentType::new("image/png".to_owned()).unwrap(),
            provider_device_id: fixture.peer.device.device_id(),
            provider_device_generation: fixture.peer.device.generation(),
        }])
        .unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

/// Test round 1, T29h and T23: a DM with a file is staged, framed and
/// archived with its file, which the sender reads back into memory and to a
/// new file but a recipient cannot before it downloads it; the conversation
/// lists its media, files and links newest first, a page at a time; and a
/// released file is no longer held.
#[tokio::test]
async fn attachments_dm_reads_its_files_and_lists_shared_content() {
    let fixture = Fixture::new().await;
    let history = fixture.app.message_history();
    let local = fixture.local_account_id();
    let peer = fixture.peer_account_id();
    let directory = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let note = directory.path().join("note.txt");
    std::fs::write(&note, b"hello from a DM file").unwrap();
    let outgoing = || {
        vec![DirectMessageOutgoingAttachment {
            source_path: note.clone(),
            file_name: ContentFileName::new("note.txt".to_owned()).unwrap(),
            media_type: ContentType::new("text/plain".to_owned()).unwrap(),
        }]
    };

    assert!(matches!(
        stage_direct_message_attachments(
            &fixture.app,
            &blobs,
            &fixture.local.device,
            local,
            peer,
            Vec::new(),
            directory.path(),
            2_700,
        )
        .await,
        Err(DirectMessageAttachmentError::InvalidSelection)
    ));
    assert!(matches!(
        stage_direct_message_attachments(
            &fixture.app,
            &blobs,
            &fixture.local.device,
            local,
            AccountId::from_bytes([0x55; 32]),
            outgoing(),
            directory.path(),
            2_700,
        )
        .await,
        Err(DirectMessageAttachmentError::ContactUnavailable)
    ));
    let staged = stage_direct_message_attachments(
        &fixture.app,
        &blobs,
        &fixture.local.device,
        local,
        peer,
        outgoing(),
        directory.path(),
        2_700,
    )
    .await
    .unwrap();
    let content_id = staged[0].content_id;
    assert!(matches!(
        history.direct_message_with_attachments(
            local,
            peer,
            &"t".repeat(8 * 1024 + 1),
            None,
            staged.clone(),
        ),
        Err(MessageHistoryError::Limit(_))
    ));
    // A caption within its bytes but past 4,000 characters is refused too.
    assert!(matches!(
        history.direct_message_with_attachments(
            local,
            peer,
            &"t".repeat(hub_core::limits::MESSAGE_TEXT_CHARS + 1),
            None,
            staged.clone(),
        ),
        Err(MessageHistoryError::Limit(
            hub_core::bounded::LimitError::Characters { .. }
        ))
    ));
    let draft = history
        .direct_message_with_attachments(
            local,
            peer,
            "notes at https://a.example/notes.",
            None,
            staged.clone(),
        )
        .unwrap();
    assert_eq!(
        draft.content_type.as_str(),
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
    );
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, 2_800, 150);
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &picture_body(&fixture),
            91,
            2_900,
        )
        .await;
    fixture
        .receive_incoming(b"and https://b.example", 92, 2_950)
        .await;

    let messages = conversation(&fixture);
    assert_eq!(messages.len(), 3);
    assert!(messages[0].attachments.is_empty());
    assert_eq!(messages[1].text, "");
    let picture = ConversationAttachment {
        content_id: ContentId::from_bytes([0x91; 32]),
        file_name: "photo.png".to_owned(),
        media_type: "image/png".to_owned(),
        plaintext_bytes: 100,
        available: false,
    };
    assert_eq!(
        messages[1].attachments.as_slice(),
        std::slice::from_ref(&picture)
    );
    let sent = &messages[2];
    assert_eq!(sent.text, "notes at https://a.example/notes.");
    let note_attachment = ConversationAttachment {
        content_id,
        file_name: "note.txt".to_owned(),
        media_type: "text/plain".to_owned(),
        plaintext_bytes: 20,
        available: true,
    };
    assert_eq!(
        sent.attachments.as_slice(),
        std::slice::from_ref(&note_attachment)
    );

    let preview = |delivery_id, content_id, max_bytes| {
        preview_direct_message_attachment(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            peer,
            delivery_id,
            content_id,
            max_bytes,
        )
    };
    assert_eq!(
        preview(sent.delivery_id, content_id, 1024).await.unwrap(),
        b"hello from a DM file"
    );
    assert!(matches!(
        preview(sent.delivery_id, content_id, 4).await,
        Err(DirectMessageAttachmentError::PreviewTooLarge { max_bytes: 4 })
    ));
    assert!(matches!(
        preview(messages[1].delivery_id, picture.content_id, 1024).await,
        Err(DirectMessageAttachmentError::NotDownloaded)
    ));
    assert!(matches!(
        preview(sent.delivery_id, picture.content_id, 1024).await,
        Err(DirectMessageAttachmentError::AttachmentNotFound)
    ));
    assert!(matches!(
        preview(DeliveryId::from_bytes([0x66; 16]), content_id, 1024).await,
        Err(DirectMessageAttachmentError::MessageNotFound)
    ));

    let destination = directory.path().join("saved.txt");
    let export = || {
        export_direct_message_attachment(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            peer,
            sent.delivery_id,
            content_id,
            &destination,
        )
    };
    let exported = export().await.unwrap();
    assert_eq!(exported.file_bytes, 20);
    assert_eq!(
        std::fs::read(&destination).unwrap(),
        b"hello from a DM file"
    );
    assert!(matches!(
        export().await,
        Err(DirectMessageAttachmentError::Io(_))
    ));

    let shared = |kind, before: Option<&str>, limit| {
        history
            .shared_content(&fixture.local.device, local, peer, kind, before, limit)
            .unwrap()
    };
    let newest_link = shared(SharedContentKind::Links, None, 1);
    assert_eq!(
        newest_link
            .entries
            .iter()
            .map(|entry| (entry.delivery_id, entry.item.clone()))
            .collect::<Vec<_>>(),
        [(
            DeliveryId::from_bytes([92; 16]),
            DirectMessageSharedItem::Link("https://b.example".to_owned())
        )]
    );
    let older_link = shared(
        SharedContentKind::Links,
        newest_link.next_before.as_deref(),
        1,
    );
    assert_eq!(
        older_link
            .entries
            .iter()
            .map(|entry| entry.item.clone())
            .collect::<Vec<_>>(),
        [DirectMessageSharedItem::Link(
            "https://a.example/notes".to_owned()
        )]
    );
    assert_eq!(older_link.next_before, None);
    let media = shared(SharedContentKind::Media, None, 10);
    assert_eq!(
        media
            .entries
            .iter()
            .map(|entry| entry.item.clone())
            .collect::<Vec<_>>(),
        [DirectMessageSharedItem::Attachment(picture)]
    );
    let files = shared(SharedContentKind::Files, None, 10);
    assert_eq!(files.entries.len(), 1);
    assert_eq!(files.entries[0].delivery_id, sent.delivery_id);
    assert_eq!(
        files.entries[0].item,
        DirectMessageSharedItem::Attachment(note_attachment)
    );
    assert!(matches!(
        history.shared_content(
            &fixture.local.device,
            local,
            peer,
            SharedContentKind::Files,
            None,
            0
        ),
        Err(MessageHistoryError::InvalidPage)
    ));

    release_direct_message_attachments(&fixture.app, &staged, 3_100);
    assert!(!conversation(&fixture)[2].attachments[0].available);
    assert!(matches!(
        preview(sent.delivery_id, content_id, 1024).await,
        Err(DirectMessageAttachmentError::NotDownloaded)
    ));
    blobs.shutdown().await.unwrap();
}

#[tokio::test]
async fn page_around_holds_the_named_message_with_newer_ones_above_it() {
    let fixture = Fixture::new().await;
    for marker in 81..=85_u8 {
        let text = format!("m{marker}");
        fixture
            .receive_incoming(text.as_bytes(), marker, 2_000 + u64::from(marker))
            .await;
    }
    let history = fixture.app.message_history();
    let texts = |messages: &[ConversationMessage]| {
        messages
            .iter()
            .map(|message| message.text.clone())
            .collect::<Vec<_>>()
    };

    let around = history
        .page_around(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            DeliveryId::from_bytes([82; 16]),
            2,
        )
        .unwrap()
        .unwrap();
    assert_eq!(texts(&around.page.messages), ["m83", "m82"]);
    assert!(around.has_newer);

    let newest = history
        .page_around(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            DeliveryId::from_bytes([85; 16]),
            4,
        )
        .unwrap()
        .unwrap();
    assert_eq!(texts(&newest.page.messages), ["m85", "m84", "m83", "m82"]);
    assert!(!newest.has_newer);

    assert!(
        history
            .page_around(
                &fixture.local.device,
                fixture.local_account_id(),
                fixture.peer_account_id(),
                DeliveryId::from_bytes([0x66; 16]),
                4,
            )
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn page_rejects_a_different_local_device() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing(b"device-bound message", 2_800, 120);
    let wrong_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(121)).unwrap();

    let result = fixture.app.message_history().page(
        &wrong_device,
        fixture.local_account_id(),
        fixture.peer_account_id(),
        None,
        10,
    );
    assert!(matches!(
        result,
        Err(MessageHistoryError::Store(
            MessageArchiveStoreError::WrongDevice
        ))
    ));
}

#[tokio::test]
async fn read_cursor_accepts_only_incoming_and_never_moves_back() {
    let fixture = Fixture::new().await;
    fixture.receive_incoming(b"first incoming", 51, 2_800).await;
    fixture.send_outgoing(b"outgoing", 2_900, 130);
    fixture
        .receive_incoming(b"second incoming", 52, 3_000)
        .await;
    let page = fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            None,
            10,
        )
        .unwrap();
    let first_incoming = page
        .messages
        .iter()
        .find(|message| message.text == "first incoming")
        .unwrap()
        .archive_seq;
    let outgoing = page
        .messages
        .iter()
        .find(|message| message.text == "outgoing")
        .unwrap()
        .archive_seq;
    let second_incoming = page.messages[0].archive_seq;

    assert!(matches!(
        fixture.app.message_history().mark_read_through(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            outgoing,
        ),
        Err(MessageHistoryError::Store(
            MessageArchiveStoreError::InvalidCursor
        ))
    ));
    assert_eq!(
        fixture
            .app
            .message_history()
            .mark_read_through(
                fixture.local_account_id(),
                fixture.peer_account_id(),
                second_incoming,
            )
            .unwrap(),
        second_incoming
    );
    assert_eq!(
        fixture
            .app
            .message_history()
            .mark_read_through(
                fixture.local_account_id(),
                fixture.peer_account_id(),
                first_incoming,
            )
            .unwrap(),
        second_incoming
    );
}

#[tokio::test]
async fn clear_removes_conversation_rows_and_usage() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing(b"outgoing", 2_800, 140);
    fixture.receive_incoming(b"incoming", 61, 2_900).await;

    let usage = fixture
        .app
        .message_history()
        .usage(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(usage.conversation_messages, 2);
    assert!(usage.conversation_encoded_bytes > 0);
    assert_eq!(
        fixture
            .app
            .message_history()
            .clear_conversation(fixture.local_account_id(), fixture.peer_account_id())
            .unwrap(),
        2
    );
    let cleared = fixture
        .app
        .message_history()
        .usage(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(cleared.conversation_messages, 0);
    assert_eq!(cleared.conversation_encoded_bytes, 0);
    assert_eq!(cleared.total_messages, 0);
    assert_eq!(cleared.total_encoded_bytes, 0);
}

fn pending_identity_set(app: &HubApp) -> BTreeSet<([u8; 16], u32, [u8; 32])> {
    app.store()
        .outbox()
        .pending_due(u64::MAX, 100)
        .unwrap()
        .into_iter()
        .map(|delivery| {
            (
                *delivery.envelope.delivery_id.as_bytes(),
                delivery.envelope.delivery_revision,
                *delivery.envelope.packet_id.as_bytes(),
            )
        })
        .collect()
}

fn archive_identity_set(
    app: &HubApp,
    account_id: AccountId,
    peer_account_id: AccountId,
) -> BTreeSet<([u8; 16], [u8; 32], u8)> {
    app.store()
        .message_archive()
        .page(account_id, peer_account_id, None, 100)
        .unwrap()
        .messages
        .into_iter()
        .map(|message| {
            (
                *message.delivery_id().as_bytes(),
                *message.packet_id().as_bytes(),
                message.direction() as u8,
            )
        })
        .collect()
}

#[tokio::test]
async fn later_retry_proof_failure_preserves_queued_text_across_revoke_and_restart() {
    let Fixture {
        _directory: directory,
        app,
        local,
        peer,
    } = Fixture::new().await;
    let account_id = local.root.account_id();
    let peer_account_id = peer.root.account_id();
    let device_d2 = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(181)).unwrap());
    let authority = device_authorization::authorize_retained_device(&app, &local.root, &device_d2);
    app.rebuild_account(account_id, &[]).unwrap();
    app.rebuild_account_view(account_id).unwrap();
    let sender_manifest = authority.manifest().clone();
    let d2_source = SourceSelector {
        account_id,
        device_id: device_d2.device_id(),
        device_generation: device_d2.generation(),
    };
    assert_eq!(app.store().local_sources().head(d2_source).unwrap(), None);
    let pending_before = pending_identity_set(&app);
    let archive_before = archive_identity_set(&app, account_id, peer_account_id);
    let text = b"queued before later retry proof failure";

    let delivery: hub_store::OutboxDelivery = app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&device_d2),
            authority.clone(),
            peer_account_id,
            ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            text,
            3_400,
            &mut PatternEntropy(182),
        )
        .unwrap();
    assert_eq!(delivery.state, OutboxState::Pending);
    assert_eq!(delivery.envelope.from_account, account_id);
    assert_eq!(delivery.envelope.to_account, peer_account_id);
    assert_eq!(delivery.envelope.from_device, device_d2.device_id());
    // Packet outbox/archive acceptance is not an account source-chain write.
    // This newly authorized D2 has no activity publication descriptor, so the
    // best-effort activity projection cannot create a source operation.
    assert_eq!(app.store().local_sources().head(d2_source).unwrap(), None);
    assert_eq!(
        decrypt_packet(
            &peer.device,
            &peer.manifest,
            &sender_manifest,
            &delivery.envelope,
        )
        .unwrap(),
        text
    );
    let mut expected_pending = pending_before.clone();
    assert!(expected_pending.insert((
        *delivery.envelope.delivery_id.as_bytes(),
        delivery.envelope.delivery_revision,
        *delivery.envelope.packet_id.as_bytes(),
    )));
    let mut expected_archive = archive_before.clone();
    assert!(expected_archive.insert((
        *delivery.envelope.delivery_id.as_bytes(),
        *delivery.envelope.packet_id.as_bytes(),
        LocalMessageDirection::Outgoing as u8,
    )));
    assert_eq!(pending_identity_set(&app), expected_pending);
    assert_eq!(
        archive_identity_set(&app, account_id, peer_account_id),
        expected_archive
    );
    let page = app
        .message_history()
        .page(&device_d2, account_id, peer_account_id, None, 100)
        .unwrap();
    assert_eq!(
        page.messages
            .iter()
            .filter(|message| message.delivery_id == delivery.envelope.delivery_id)
            .count(),
        1
    );
    let queued_message = page
        .messages
        .iter()
        .find(|message| message.delivery_id == delivery.envelope.delivery_id)
        .unwrap();
    assert_eq!(queued_message.text.as_bytes(), text);
    assert_eq!(queued_message.direction, LocalMessageDirection::Outgoing);

    let prepared = app
        .devices()
        .prepare_revoke(device_d2.device_id(), device_d2.generation())
        .unwrap();
    assert_eq!(prepared.frozen_seq(), 0);
    assert_eq!(prepared.frozen_head(), None);
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account_id, VaultRecordKind::Root),
            &VaultPassword::new("message-history-test"),
            0,
        )
        .unwrap();
    app.devices().commit_revoke(root, prepared).unwrap();
    let current = app.current_manifest_authority(account_id).unwrap();
    assert!(
        current
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == local.device.device_id()
                    && entry.device_generation == local.device.generation()
            })
    );
    assert!(matches!(
        app.prepare_packet_authority(&delivery.envelope, &device_d2),
        Err(PacketRetryAuthorityError::HistoricalAuthor(
            HistoricalPacketAuthorError::CurrentAuthorInactive
        ))
    ));
    assert_eq!(pending_identity_set(&app), expected_pending);
    assert_eq!(
        archive_identity_set(&app, account_id, peer_account_id),
        expected_archive
    );

    drop(page);
    drop(current);
    drop(authority);
    drop(app);
    let reopened = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    assert_eq!(pending_identity_set(&reopened), expected_pending);
    assert_eq!(
        reopened
            .store()
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap(),
        Some(delivery.clone())
    );
    assert_eq!(
        archive_identity_set(&reopened, account_id, peer_account_id),
        expected_archive
    );
    let reopened_page = reopened
        .message_history()
        .page(&device_d2, account_id, peer_account_id, None, 100)
        .unwrap();
    assert_eq!(
        reopened_page
            .messages
            .iter()
            .filter(|message| message.delivery_id == delivery.envelope.delivery_id)
            .count(),
        1
    );
    let reopened_message = reopened_page
        .messages
        .iter()
        .find(|message| message.delivery_id == delivery.envelope.delivery_id)
        .unwrap();
    assert_eq!(reopened_message.text.as_bytes(), text);
    assert_eq!(reopened_message.packet_id, delivery.envelope.packet_id);
    assert_eq!(reopened_message.direction, LocalMessageDirection::Outgoing);
}

#[tokio::test]
async fn later_retry_without_a_route_card_uses_current_authority_and_entropy_errors_are_effect_free()
 {
    let route_fixture = Fixture::new().await;
    route_fixture
        .app
        .store()
        .hub_cards()
        .remove_account(route_fixture.peer_account_id())
        .unwrap();
    let cardless = route_fixture
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&route_fixture.local.device),
            route_fixture
                .app
                .current_manifest_authority(route_fixture.local_account_id())
                .unwrap(),
            route_fixture.peer_account_id(),
            ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            b"current authority without route card",
            3_500,
            &mut PatternEntropy(191),
        )
        .unwrap();
    assert_eq!(
        cardless.envelope.recipient_manifest_id,
        route_fixture.peer.manifest.manifest_id
    );
    assert!(
        route_fixture
            .app
            .store()
            .hub_cards()
            .current(route_fixture.peer_account_id())
            .unwrap()
            .is_none()
    );
    assert!(pending_identity_set(&route_fixture.app).contains(&(
        *cardless.envelope.delivery_id.as_bytes(),
        cardless.envelope.delivery_revision,
        *cardless.envelope.packet_id.as_bytes(),
    )));
    assert!(
        archive_identity_set(
            &route_fixture.app,
            route_fixture.local_account_id(),
            route_fixture.peer_account_id(),
        )
        .contains(&(
            *cardless.envelope.delivery_id.as_bytes(),
            *cardless.envelope.packet_id.as_bytes(),
            LocalMessageDirection::Outgoing as u8,
        ))
    );

    let entropy_fixture = Fixture::new().await;
    let entropy_pending = pending_identity_set(&entropy_fixture.app);
    let entropy_archive = archive_identity_set(
        &entropy_fixture.app,
        entropy_fixture.local_account_id(),
        entropy_fixture.peer_account_id(),
    );
    let mut entropy = FailOnThirdEntropy { calls: 0 };
    let entropy_error = entropy_fixture
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&entropy_fixture.local.device),
            entropy_fixture
                .app
                .current_manifest_authority(entropy_fixture.local_account_id())
                .unwrap(),
            entropy_fixture.peer_account_id(),
            ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            b"entropy precommit failure",
            3_600,
            &mut entropy,
        )
        .unwrap_err();
    assert!(matches!(
        entropy_error,
        FriendPacketAuthoringError::Outbox(hub_store::OutboxStoreError::Crypto(
            CryptoError::EntropyUnavailable
        ))
    ));
    assert_eq!(entropy.calls, 3);
    assert_eq!(pending_identity_set(&entropy_fixture.app), entropy_pending);
    assert_eq!(
        archive_identity_set(
            &entropy_fixture.app,
            entropy_fixture.local_account_id(),
            entropy_fixture.peer_account_id(),
        ),
        entropy_archive
    );
}

fn proof_bytes(account: &LocalAccount) -> ManifestProofBytes {
    ManifestProofBytes::new(
        encode_canonical_body(&ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: account.manifest.clone(),
            governance_operations: GovernanceProofOperations::new(vec![
                account.authorization.clone(),
            ])
            .unwrap(),
            checkpoint: None,
        })
        .unwrap(),
    )
    .unwrap()
}

fn receive_time() -> u64 {
    3_000
}

#[tokio::test]
async fn reactions_send_for_both_target_directions_receive_peer_receipts_and_open_two_actors() {
    use hub_core::{
        channel_reaction::ChannelReactionEmoji,
        direct_message::{DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessageReaction},
    };
    let fixture = Fixture::new().await;
    fixture.send_outgoing(b"outgoing", 2000, 91);
    fixture.receive_incoming(b"incoming", 80, 2100).await;
    let targets = conversation(&fixture)
        .iter()
        .map(|message| message.delivery_id)
        .collect::<Vec<_>>();
    assert_eq!(targets.len(), 2);
    for (i, target) in targets.iter().copied().enumerate() {
        let draft = fixture
            .app
            .message_history()
            .reaction_draft(
                &fixture.local.device,
                fixture.local_account_id(),
                fixture.peer_account_id(),
                target,
                "👍",
                true,
            )
            .unwrap();
        assert_eq!(
            draft.content_type.as_str(),
            DIRECT_MESSAGE_REACTION_CONTENT_TYPE
        );
        fixture.send_outgoing_as(
            draft.content_type.as_str(),
            &draft.payload,
            3000 + i as u64,
            101 + i as u8,
        );
        let body = DirectMessageReaction {
            version: WireVersion::new(),
            target,
            emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
            present: true,
            ext: Default::default(),
        };
        let packet_id = fixture
            .receive_from(
                &fixture.peer,
                DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
                &encode_canonical_body(&body).unwrap(),
                110 + i as u8,
                4000 + i as u64,
            )
            .await;
        assert!(
            fixture
                .app
                .store()
                .inbox()
                .lookup_receipt(packet_id)
                .unwrap()
                .is_some(),
            "a supported reaction persists its real peer receipt"
        );
    }
    let messages = conversation(&fixture);
    for message in &messages {
        assert_eq!(message.reactions.len(), 1);
        assert_eq!(message.reactions[0].emoji, "👍");
        let expected = BTreeSet::from([fixture.local_account_id(), fixture.peer_account_id()]);
        assert_eq!(
            message.reactions[0]
                .reactors
                .iter()
                .copied()
                .collect::<BTreeSet<_>>(),
            expected
        );
    }
    assert!(
        fixture
            .app
            .store()
            .parked_unknown(
                ParkedUnknownCategory::DirectMessageContent,
                fixture.peer_account_id()
            )
            .unwrap()
            .is_empty(),
        "supported reactions are not parked placeholders"
    );
    let target = targets[0];
    let remove = fixture
        .app
        .message_history()
        .reaction_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
            "👍",
            false,
        )
        .unwrap();
    fixture.send_outgoing_as(remove.content_type.as_str(), &remove.payload, 5000, 121);
    let opened = conversation(&fixture);
    assert_eq!(
        opened
            .iter()
            .find(|message| message.delivery_id == target)
            .unwrap()
            .reactions[0]
            .reactors,
        vec![fixture.peer_account_id()]
    );
    // A valid own event older than the retained removal is sent as a no-op.
    // It must not report that the still-visible target disappeared.
    let stale = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
        present: true,
        ext: Default::default(),
    };
    fixture.send_outgoing_as(
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
        &encode_canonical_body(&stale).unwrap(),
        2500,
        122,
    );
    let retained = conversation(&fixture);
    assert_eq!(
        retained
            .iter()
            .find(|message| message.delivery_id == target)
            .unwrap()
            .reactions[0]
            .reactors,
        vec![fixture.peer_account_id()]
    );
    assert!(matches!(
        fixture.app.message_history().reaction_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            AccountId::from_bytes([99; 32]),
            target,
            "👍",
            true
        ),
        Err(MessageHistoryError::ReactionTargetUnavailable)
    ));
}
#[tokio::test]
async fn reaction_sender_cap_is_atomic_even_when_raw_authoring_bypasses_draft() {
    use hub_core::{
        channel_reaction::ChannelReactionEmoji,
        direct_message::{DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessageReaction},
    };
    let fixture = Fixture::new().await;
    fixture.receive_incoming(b"target", 80, 2000).await;
    let target = DeliveryId::from_bytes([80; 16]);
    let emoji = [
        "😀", "😃", "😄", "😁", "😆", "😅", "😂", "🙂", "🙃", "😉", "😊", "😇", "🥰", "😍", "🤩",
        "😘", "😗", "😚", "😙", "🥲", "😋",
    ];
    for (i, emoji) in emoji[..20].iter().enumerate() {
        let draft = fixture
            .app
            .message_history()
            .reaction_draft(
                &fixture.local.device,
                fixture.local_account_id(),
                fixture.peer_account_id(),
                target,
                emoji,
                true,
            )
            .unwrap();
        fixture.send_outgoing_as(
            draft.content_type.as_str(),
            &draft.payload,
            3000 + i as u64,
            101 + i as u8,
        );
    }
    let before = pending_identity_set(&fixture.app);
    assert!(matches!(
        fixture.app.message_history().reaction_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
            emoji[20],
            true
        ),
        Err(MessageHistoryError::ReactionAtCapacity)
    ));
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emoji: ChannelReactionEmoji::new(emoji[20].to_owned()).unwrap(),
        present: true,
        ext: Default::default(),
    };
    assert!(
        fixture
            .app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&fixture.local.device),
                proof_bytes(&fixture.local),
                fixture.peer_account_id(),
                ContentType::new(DIRECT_MESSAGE_REACTION_CONTENT_TYPE.to_owned()).unwrap(),
                &encode_canonical_body(&body).unwrap(),
                4000,
                &mut PatternEntropy(131)
            )
            .is_err()
    );
    assert_eq!(
        pending_identity_set(&fixture.app),
        before,
        "refusal commits no outbox allocation or packet"
    );
    assert_eq!(conversation(&fixture)[0].reactions.len(), 20);
}

#[tokio::test]
async fn reaction_wrong_payload_class_is_refused_before_receipt_or_archive_mutation() {
    use hub_core::{
        channel_reaction::ChannelReactionEmoji,
        direct_message::{DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessageReaction},
    };
    let fixture = Fixture::new().await;
    fixture.receive_incoming(b"target", 80, 2000).await;
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([80; 16]),
        emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
        present: true,
        ext: Default::default(),
    };
    let packet = encrypt_packet(
        &fixture.peer.device,
        &fixture.peer.manifest,
        &fixture.local.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([120; 16]),
            delivery_revision: 0,
            packet_seq: 120,
            created_at_ms: 3000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(DIRECT_MESSAGE_REACTION_CONTENT_TYPE.to_owned())
                .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::CONTENT_REF,
        },
        &encode_canonical_body(&body).unwrap(),
        &mut PatternEntropy(160),
    )
    .unwrap();
    let packet_id = packet.packet_id;
    let (authority, plan) = content_friend::packet_authority(&fixture.peer, &packet);
    let evidence = content_friend::finalize_authority(&authority, &plan);
    let wire = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority,
        packet,
    };
    let live = support::live_authenticated_peer(fixture.peer.endpoint_secret.clone()).await;
    let before = conversation(&fixture);
    assert!(matches!(
        FriendPacketIngress::with_clock(
            Arc::clone(&fixture.app),
            Arc::clone(&fixture.local.device),
            proof_bytes(&fixture.local),
            receive_time
        )
        .unwrap()
        .receive_with_finalized_authority(live.peer(), wire, &evidence),
        Err(hub_app::FriendPacketIngressError::Outer(
            hub_core::friend::FriendCarrierError::PacketRoleMismatch
        ))
    ));
    assert!(
        fixture
            .app
            .store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        fixture
            .app
            .store()
            .parked_unknown(
                ParkedUnknownCategory::DirectMessageContent,
                fixture.peer_account_id()
            )
            .unwrap()
            .is_empty()
    );
    assert!(conversation(&fixture) == before);
}
#[tokio::test]
async fn format_one_parked_reaction_replays_once_at_real_account_network_start() {
    use hub_core::{
        channel_reaction::ChannelReactionEmoji,
        direct_message::{DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessageReaction},
    };
    use redb::ReadableTable;
    let fixture = Fixture::new().await;
    fixture.receive_incoming(b"target", 80, 2000).await;
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target: DeliveryId::from_bytes([80; 16]),
        emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
        present: true,
        ext: Default::default(),
    };
    let payload = encode_canonical_body(&body).unwrap();
    let packet_id = fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
            &payload,
            119,
            3000,
        )
        .await;
    let packet = encrypt_packet(
        &fixture.peer.device,
        &fixture.peer.manifest,
        &fixture.local.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([119; 16]),
            delivery_revision: 0,
            packet_seq: 119,
            created_at_ms: 3000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(DIRECT_MESSAGE_REACTION_CONTENT_TYPE.to_owned())
                .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &payload,
        &mut PatternEntropy(159),
    )
    .unwrap();
    assert_eq!(packet.packet_id, packet_id);
    assert!(
        fixture
            .app
            .store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_some()
    );
    let database_path = fixture.app.store().database_path();
    let Fixture {
        _directory,
        app,
        local,
        peer,
    } = fixture;
    drop(app);
    // Persist the state an older build kept: the real encrypted, receipted
    // envelope, with no reaction materialization and format-level1.
    let database = redb::Database::open(database_path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut reactions = write
            .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
                "message_archive_reactions",
            ))
            .unwrap();
        let keys = reactions
            .iter()
            .unwrap()
            .map(|row| row.unwrap().0.value().to_vec())
            .collect::<Vec<_>>();
        for key in keys {
            reactions.remove(key.as_slice()).unwrap();
        }
        let mut log = write
            .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
                "message_archive_log",
            ))
            .unwrap();
        let keys = log
            .iter()
            .unwrap()
            .filter_map(|row| {
                let (key, value) = row.unwrap();
                ((key.value()[0] == 1 && value.value().first() == Some(&6))
                    || (key.value()[0] == 2 && key.value().get(1) == Some(&6)))
                .then(|| key.value().to_vec())
            })
            .collect::<Vec<_>>();
        for key in keys {
            log.remove(key.as_slice()).unwrap();
        }
        let mut key = vec![1];
        key.extend_from_slice(peer.root.account_id().as_bytes());
        key.extend_from_slice(&3000_u64.to_be_bytes());
        key.extend_from_slice(packet_id.as_bytes());
        let mut value = 1_u32.to_be_bytes().to_vec();
        value.extend_from_slice(&encode_canonical_body(&packet).unwrap());
        write
            .open_table(redb::TableDefinition::<&[u8], &[u8]>::new("parked_unknown"))
            .unwrap()
            .insert(key.as_slice(), value.as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);
    let app = Arc::new(HubApp::open(Some(_directory.path())).unwrap());
    app.unlock_app_password(VaultPassword::new("message-history-test"), 4000)
        .await
        .unwrap();
    let mailbox_dir = tempfile::tempdir().unwrap();
    let mailbox = hub_mailbox::MailboxService::start(
        hub_mailbox::MailboxServiceConfig::load_or_create(
            Some(mailbox_dir.path()),
            hub_net::EndpointMode::LocalOnly,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let route = hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
    let network = hub_app::AccountNetworkRuntime::start(
        Arc::clone(&app),
        hub_net::EndpointMode::LocalOnly,
        &route,
    )
    .await
    .unwrap();
    assert!(
        app.store()
            .parked_unknown(
                ParkedUnknownCategory::DirectMessageContent,
                peer.root.account_id()
            )
            .unwrap()
            .is_empty()
    );
    assert!(
        app.store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_some(),
        "the original receipt survives replay"
    );
    let page = app
        .message_history()
        .page(
            &local.device,
            local.root.account_id(),
            peer.root.account_id(),
            None,
            64,
        )
        .unwrap();
    let target = page
        .messages
        .iter()
        .find(|message| message.delivery_id == body.target)
        .unwrap();
    assert_eq!(target.reactions.len(), 1);
    assert_eq!(target.reactions[0].reactors, vec![peer.root.account_id()]);
    let head = app.store().message_archive().history_log().unwrap().1;
    network.shutdown().await.unwrap();
    let network = hub_app::AccountNetworkRuntime::start(
        Arc::clone(&app),
        hub_net::EndpointMode::LocalOnly,
        &route,
    )
    .await
    .unwrap();
    assert_eq!(
        app.store().message_archive().history_log().unwrap().1,
        head,
        "the same parked reaction is applied only once"
    );
    network.shutdown().await.unwrap();
    mailbox.shutdown().await.unwrap();
}
