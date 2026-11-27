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
    assert!(matches!(
        hub_app::direct_message_sticker_bytes(
            &fixture.app,
            &fixture.local.device,
            &blobs,
            local,
            peer,
            messages[0].delivery_id,
        )
        .await,
        Err(DirectMessageAttachmentError::NotDownloaded)
    ));
}
