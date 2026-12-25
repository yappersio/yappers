//! Message history attachments contracts through current real application gates.
use super::*;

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
            2_700,
            None,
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
            2_700,
            None,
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
        2_700,
        None,
    )
    .await
    .unwrap();
    let content_id = staged[0].content_id;
    assert!(matches!(
        history.direct_message_with_attachments(
            local,
            peer,
            &"t".repeat(hub_core::direct_message::DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES + 1),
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
        .receive_incoming("and https://b.example", 92, 2_950)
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
        wait: None,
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
        wait: None,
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
            hub_store::dm_id_fixtures::bound_id(fixture.peer_account_id(), 92),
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

/// A 1 x 1 RGBA PNG.
const STICKER_PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 96, 248, 95, 15, 0, 2,
    135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

/// Review M4: a sticker DM is one WebP with the marker; it opens as a sticker
/// whose checked bytes read back, and the next send of the same sticker in
/// the conversation reuses this account's own copy.
#[tokio::test]
async fn a_sticker_dm_is_sent_shown_checked_and_reused() {
    let fixture = Fixture::new().await;
    let local = fixture.local_account_id();
    let peer = fixture.peer_account_id();
    let directory = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let sticker = hub_app::import_sticker(&STICKER_PNG, "wave").unwrap();
    let marker = hub_core::sticker::StickerMarker {
        title: sticker.title.clone(),
        width: sticker.width,
        height: sticker.height,
        sticker_id: sticker.sticker_id,
        pack_item: None,
        ext: Default::default(),
    };
    let first = hub_app::stage_direct_message_sticker(
        &fixture.app,
        &blobs,
        &fixture.local.device,
        local,
        peer,
        sticker.bytes.clone(),
        2_700,
    )
    .await
    .unwrap();
    assert!(!first.reused);
    let draft = fixture
        .app
        .message_history()
        .direct_message_sticker(local, peer, first.attachment.clone(), marker, None)
        .unwrap();
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, 2_800, 150);
    let messages = conversation(&fixture);
    let shown = messages[0].sticker.as_ref().expect("the DM is a sticker");
    assert_eq!(shown.sticker_id, sticker.sticker_id);
    assert_eq!(shown.title, "wave");
    assert_eq!(
        hub_app::direct_message_sticker_bytes(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            peer,
            messages[0].delivery_id,
        )
        .await
        .unwrap(),
        sticker.bytes
    );

    let second = hub_app::stage_direct_message_sticker(
        &fixture.app,
        &blobs,
        &fixture.local.device,
        local,
        peer,
        sticker.bytes.clone(),
        2_900,
    )
    .await
    .unwrap();
    assert!(second.reused, "the conversation's own copy is reused");
    assert_eq!(second.attachment.content_id, first.attachment.content_id);

    // What a fetch needs before the bytes read: the one file, as its DM
    // declares it, and whether this device holds it.
    let attachment = || {
        hub_app::direct_message_sticker_attachment(
            &fixture.app,
            &fixture.local.device,
            local,
            peer,
            messages[0].delivery_id,
        )
        .unwrap()
    };
    let held = attachment();
    assert_eq!(held.content_id, first.attachment.content_id);
    assert_eq!(
        held.expected.plaintext_bytes,
        first.attachment.plaintext_bytes
    );
    assert_eq!(held.expected.file_name, first.attachment.file_name.as_str());
    assert_eq!(
        held.expected.media_type,
        first.attachment.media_type.as_str()
    );
    assert!(held.held);
    release_direct_message_attachments(
        &fixture.app,
        std::slice::from_ref(&first.attachment),
        3_100,
    );
    assert!(!attachment().held, "a released copy is no longer held");
    assert_eq!(
        hub_app::direct_message_sticker_bytes(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            peer,
            messages[0].delivery_id,
        )
        .await
        .unwrap(),
        sticker.bytes,
        "the shared sticker store still renders a sticker whose file was released"
    );
}

/// The path at which this account's canonical sticker `id` is kept.
fn sticker_file_path(app: &HubApp, id: &[u8; 32]) -> std::path::PathBuf {
    let name = id
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    app.store()
        .data_dir()
        .join(hub_app::STICKER_DIRECTORY)
        .join(format!("{name}.webp"))
}

fn stored_sticker_files(app: &HubApp) -> usize {
    std::fs::read_dir(app.store().data_dir().join(hub_app::STICKER_DIRECTORY))
        .map(|entries| entries.count())
        .unwrap_or(0)
}

fn sticker_dm_body(
    sticker: &hub_app::ImportedSticker,
    attachment: DirectMessageAttachment,
) -> Vec<u8> {
    encode_canonical_body(&DirectMessageAttachments {
        version: WireVersion::new(),
        id_salt: hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        reply_to: None,
        text: DirectMessageAttachmentsText::new(String::new()).unwrap(),
        attachments: BoundedVec::new(vec![attachment]).unwrap(),
        ext: hub_core::direct_message::DirectMessageAttachmentsExt {
            sticker: Some(hub_core::sticker::StickerMarker {
                title: sticker.title.clone(),
                width: sticker.width,
                height: sticker.height,
                sticker_id: sticker.sticker_id,
                pack_item: None,
                ext: Default::default(),
            }),
            ..Default::default()
        },
    })
    .unwrap()
}

fn incoming_sticker_attachment(
    sender: &LocalAccount,
    sticker: &hub_app::ImportedSticker,
) -> DirectMessageAttachment {
    DirectMessageAttachment {
        content_id: ContentId::from_bytes([0x71; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0x72; 32]),
        ciphertext_bytes: 400,
        plaintext_bytes: sticker.bytes.len() as u64,
        content_key: DirectMessageContentKey::from_bytes([0x73; 32]),
        file_name: ContentFileName::new("sticker.webp".to_owned()).unwrap(),
        media_type: ContentType::new("image/webp".to_owned()).unwrap(),
        provider_device_id: sender.device.device_id(),
        provider_device_generation: sender.device.generation(),
        ext: Default::default(),
    }
}

fn newest_delivery(app: &HubApp, local: AccountId, peer: AccountId) -> DeliveryId {
    app.store()
        .message_archive()
        .page(local, peer, None, 10)
        .unwrap()
        .messages
        .first()
        .expect("the conversation has a newest message")
        .delivery_id()
}

/// A receiver that already has the sticker from an installed pack renders it
/// without reading or fetching the message's attachment.
#[tokio::test]
async fn a_receiver_with_the_pack_installed_renders_without_an_attachment_fetch() {
    let fixture = Fixture::new().await;
    let local = fixture.local_account_id();
    let peer = fixture.peer_account_id();
    let sticker = hub_app::import_sticker(&STICKER_PNG, "wave").unwrap();
    hub_app::StickerPackFolders::of(&fixture.app)
        .write_sticker(&sticker.bytes)
        .unwrap();
    let body = sticker_dm_body(
        &sticker,
        incoming_sticker_attachment(&fixture.peer, &sticker),
    );
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &body,
            0x31,
            2_700,
        )
        .await;
    let delivery = newest_delivery(&fixture.app, local, peer);
    let directory = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    assert_eq!(
        hub_app::direct_message_sticker_bytes(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            peer,
            delivery,
        )
        .await
        .unwrap(),
        sticker.bytes,
    );
}

/// A file at the sticker's address that is not its bytes is ignored; the
/// checked attachment is read and replaces the bad file.
#[tokio::test]
async fn a_mismatching_local_sticker_file_is_ignored_and_repaired_from_the_attachment() {
    let fixture = Fixture::new().await;
    let local = fixture.local_account_id();
    let peer = fixture.peer_account_id();
    let directory = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let sticker = hub_app::import_sticker(&STICKER_PNG, "wave").unwrap();
    let staged = hub_app::stage_direct_message_sticker(
        &fixture.app,
        &blobs,
        &fixture.local.device,
        local,
        peer,
        sticker.bytes.clone(),
        2_700,
    )
    .await
    .unwrap();
    let marker = hub_core::sticker::StickerMarker {
        title: sticker.title.clone(),
        width: sticker.width,
        height: sticker.height,
        sticker_id: sticker.sticker_id,
        pack_item: None,
        ext: Default::default(),
    };
    let path = sticker_file_path(&fixture.app, &sticker.sticker_id);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"not the canonical sticker").unwrap();
    assert!(
        hub_app::StickerPackFolders::of(&fixture.app)
            .sticker(
                &sticker.sticker_id,
                hub_core::sticker::STICKER_MAX_BYTES as usize
            )
            .is_none(),
        "a mismatching file is no local sticker"
    );
    let draft = fixture
        .app
        .message_history()
        .direct_message_sticker(local, peer, staged.attachment.clone(), marker, None)
        .unwrap();
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, 2_800, 150);
    let delivery = newest_delivery(&fixture.app, local, peer);
    assert_eq!(
        hub_app::direct_message_sticker_bytes(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            peer,
            delivery,
        )
        .await
        .unwrap(),
        sticker.bytes,
    );
    assert_eq!(
        hub_app::StickerPackFolders::of(&fixture.app)
            .sticker(
                &sticker.sticker_id,
                hub_core::sticker::STICKER_MAX_BYTES as usize
            )
            .unwrap(),
        sticker.bytes,
        "the checked attachment replaces the mismatching file"
    );
}

/// Two conversations that receive one sticker keep one plaintext copy, and
/// clearing one conversation leaves the other's sticker in place.
#[tokio::test]
async fn two_conversations_share_one_stored_sticker_and_clearing_one_keeps_it() {
    let fixture = Fixture::new().await;
    let local = fixture.local_account_id();
    let first_peer = fixture.peer_account_id();
    let second_peer = super::content_friend::establish_accepted_peer_account_with(
        &fixture.app,
        &fixture.local,
        super::THIRD_MNEMONIC,
        80,
        42,
    )
    .await;
    let directory = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let sticker = hub_app::import_sticker(&STICKER_PNG, "wave").unwrap();
    // Staging stands in for a download. Its claim holds the ciphertext
    // pin until the receiver has checked and stored the first copy.
    let staged = hub_app::stage_direct_message_sticker(
        &fixture.app,
        &blobs,
        &fixture.local.device,
        local,
        first_peer,
        sticker.bytes.clone(),
        2_700,
    )
    .await
    .unwrap();
    let mut first_attachment = staged.attachment.clone();
    first_attachment.provider_device_id = fixture.peer.device.device_id();
    first_attachment.provider_device_generation = fixture.peer.device.generation();
    let second_account = second_peer.root.account_id();
    let mut second_attachment = hub_app::stage_direct_message_sticker(
        &fixture.app,
        &blobs,
        &fixture.local.device,
        local,
        second_account,
        sticker.bytes.clone(),
        2_750,
    )
    .await
    .unwrap()
    .attachment;
    second_attachment.provider_device_id = second_peer.device.device_id();
    second_attachment.provider_device_generation = second_peer.device.generation();
    assert_ne!(
        first_attachment.content_id, second_attachment.content_id,
        "each conversation has its own encrypted copy"
    );
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &sticker_dm_body(&sticker, first_attachment),
            0x41,
            2_800,
        )
        .await;
    let first_delivery = newest_delivery(&fixture.app, local, first_peer);
    assert_eq!(
        hub_app::direct_message_sticker_bytes(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            first_peer,
            first_delivery,
        )
        .await
        .unwrap(),
        sticker.bytes,
    );
    // Neither conversation needs a live send claim to keep the shared copy.
    drop(staged);
    assert_eq!(stored_sticker_files(&fixture.app), 1);

    fixture
        .receive_from(
            &second_peer,
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &sticker_dm_body(&sticker, second_attachment),
            0x42,
            2_900,
        )
        .await;
    let second_delivery = newest_delivery(&fixture.app, local, second_account);
    assert_eq!(
        hub_app::direct_message_sticker_bytes(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            second_account,
            second_delivery,
        )
        .await
        .unwrap(),
        sticker.bytes,
        "the second conversation reads the one stored copy"
    );
    assert_eq!(stored_sticker_files(&fixture.app), 1);

    fixture
        .app
        .message_history()
        .clear_conversation(local, first_peer)
        .unwrap();
    assert_eq!(stored_sticker_files(&fixture.app), 1);
    assert_eq!(
        hub_app::direct_message_sticker_bytes(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            second_account,
            second_delivery,
        )
        .await
        .unwrap(),
        sticker.bytes,
        "clearing one chat keeps the sticker the other uses"
    );
}

/// A re-send whose earlier copy is older than the newest three archive pages
/// still reuses that attachment instead of uploading a new one.
#[tokio::test]
async fn a_sticker_resend_beyond_three_archive_pages_reuses_its_attachment() {
    let fixture = Fixture::new().await;
    let local = fixture.local_account_id();
    let peer = fixture.peer_account_id();
    let directory = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let sticker = hub_app::import_sticker(&STICKER_PNG, "wave").unwrap();
    let source = directory.path().join("sticker.webp");
    std::fs::write(&source, &sticker.bytes).unwrap();
    let staged = stage_direct_message_attachments(
        &fixture.app,
        &blobs,
        &fixture.local.device,
        local,
        peer,
        vec![DirectMessageOutgoingAttachment {
            source_path: source,
            file_name: ContentFileName::new("sticker.webp".to_owned()).unwrap(),
            media_type: ContentType::new("image/webp".to_owned()).unwrap(),
        }],
        2_700,
        None,
    )
    .await
    .unwrap();
    let marker = hub_core::sticker::StickerMarker {
        title: sticker.title.clone(),
        width: sticker.width,
        height: sticker.height,
        sticker_id: sticker.sticker_id,
        pack_item: None,
        ext: Default::default(),
    };
    let draft = fixture
        .app
        .message_history()
        .direct_message_sticker(local, peer, staged[0].clone(), marker, None)
        .unwrap();
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, 2_800, 150);
    for index in 0..301_u16 {
        let mut salt = [0_u8; 16];
        salt[0] = 1;
        salt[1..3].copy_from_slice(&index.to_be_bytes());
        let payload = encode_canonical_body(&DirectMessage {
            version: WireVersion::new(),
            id_salt: salt,
            reply_to: None,
            text: DirectMessageText::new("later".to_owned()).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
        let delivery = hub_store::dm_id_fixtures::bound_id_with_salt(local, salt);
        let mut packet = [0_u8; 32];
        packet[0] = 1;
        packet[1..3].copy_from_slice(&index.to_be_bytes());
        let at = 2_900 + u64::from(index);
        fixture
            .app
            .store()
            .message_archive()
            .admit_copied(
                &fixture.local.device,
                local,
                hub_store::CopiedArchiveMessage {
                    sibling_device_id: fixture.local.device.device_id(),
                    sibling_device_generation: fixture.local.device.generation(),
                    peer_account_id: peer,
                    direction: LocalMessageDirection::Outgoing,
                    delivery_id: delivery,
                    packet_id: hub_core::ids::PacketId::from_bytes(packet),
                    created_at_ms: at,
                    content_type: DIRECT_MESSAGE_CONTENT_TYPE,
                    body: &payload,
                },
                at,
                &mut hub_crypto::OsEntropy,
            )
            .unwrap();
    }
    let resent = hub_app::stage_direct_message_sticker(
        &fixture.app,
        &blobs,
        &fixture.local.device,
        local,
        peer,
        sticker.bytes,
        4_000,
    )
    .await
    .unwrap();
    assert!(resent.reused, "the old sticker copy is found and reused");
    assert_eq!(resent.attachment.content_id, staged[0].content_id);
}
