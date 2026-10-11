//! Where an attachment send commits (audit BE-04): what the message itself
//! can refuse is checked before any attachment origin is signed, so a refused
//! send publishes nothing and owns nothing.

use hub_core::{
    bounded::LimitError,
    channel_message_payload::{CHANNEL_MESSAGE_ATTACHMENT_REFS, CHANNEL_MESSAGE_TEXT_BYTES},
    channel_publication::ChannelPublicationKind,
    ids::{RoomChannelId, RoomId},
};

use super::{
    ScopedMessagePageRequest, ScopedRoomError, TestAccount, authoring, outgoing_attachment,
    owner_writer_scope, setup_owned_channel,
};

/// The `ATTACHMENT` origins `owner` published in its writer lane of `channel`.
fn attachment_origins(owner: &TestAccount, room: RoomId, channel: RoomChannelId) -> usize {
    let writer = owner_writer_scope(owner, room, channel);
    authoring::fetch_scope_operations(owner.app.store(), writer)
        .unwrap()
        .iter()
        .filter_map(|operation| {
            hub_core::channel_publication::decode_scoped_channel_publication(operation).ok()
        })
        .filter(|publication| publication.kind == ChannelPublicationKind::ATTACHMENT)
        .count()
}

/// The named pins over every ciphertext the blob store holds.
async fn pinned_blobs(owner: &TestAccount) -> usize {
    let mut pinned = 0;
    for hash in owner.blobs.list_ciphertext_hashes().await.unwrap() {
        let physical = hub_net::PhysicalBlobHash::from_bytes(*hash.as_bytes());
        pinned += owner
            .blobs
            .physical_pins_for_hash(physical)
            .await
            .unwrap()
            .len();
    }
    pinned
}

fn is_caption_bound(result: &Result<impl std::fmt::Debug, ScopedRoomError>) -> bool {
    matches!(
        result,
        Err(ScopedRoomError::Limit(LimitError::StringBytes { actual, limit }))
            if *actual == CHANNEL_MESSAGE_TEXT_BYTES + 1 && *limit == CHANNEL_MESSAGE_TEXT_BYTES
    )
}

/// BE-04: a caption one UTF-8 byte over the bound is refused with nothing
/// committed, for one attachment and for the most a message carries, at the
/// commit boundary (staged first) and through the one-call send; repeating
/// it leaves nothing behind either. A caption exactly at the bound, an empty
/// caption (an attachment-only message) and a message with neither are then
/// what they always were: the first two send, the last is refused.
#[tokio::test]
async fn an_oversized_caption_commits_nothing_and_bounded_or_empty_captions_still_send() {
    let owner = TestAccount::create("be04-caption-bound").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let files = tempfile::tempdir().unwrap();
    let scoped = owner.app.scoped_rooms();
    // "é" takes two UTF-8 bytes, so the bound (odd) needs one ASCII byte more.
    let exact = format!("{}x", "é".repeat(CHANNEL_MESSAGE_TEXT_BYTES / 2));
    assert_eq!(exact.len(), CHANNEL_MESSAGE_TEXT_BYTES);
    let over = "é".repeat(CHANNEL_MESSAGE_TEXT_BYTES / 2 + 1);
    assert_eq!(over.len(), CHANNEL_MESSAGE_TEXT_BYTES + 1);

    let mut now = 2_000;
    for count in [1, CHANNEL_MESSAGE_ATTACHMENT_REFS] {
        let attachments = (0..count)
            .map(|index| {
                outgoing_attachment(
                    files.path(),
                    &format!("file-{count}-{index}.bin"),
                    "application/octet-stream",
                    &[count as u8, index as u8, 0xA5, 0x5A],
                )
            })
            .collect::<Vec<_>>();
        for _attempt in 0..2 {
            now += 1_000;
            let mut staged = scoped
                .stage_attachments(
                    owner.device(),
                    &owner.blobs,
                    room,
                    channel,
                    attachments.clone(),
                    owner.staging_dir(),
                    now,
                )
                .await
                .unwrap();
            let result =
                scoped.commit_staged_attachments(owner.device(), &mut staged, &over, None, now + 1);
            assert!(is_caption_bound(&result), "{result:?}");
            scoped
                .finish_staged_attachments(&owner.blobs, staged)
                .await
                .unwrap();
            now += 1_000;
            let result = scoped
                .send_with_attachments(
                    owner.device(),
                    &owner.blobs,
                    room,
                    channel,
                    &over,
                    attachments.clone(),
                    owner.staging_dir(),
                    now,
                )
                .await;
            assert!(is_caption_bound(&result), "{result:?}");
            assert_eq!(
                attachment_origins(&owner, room, channel),
                0,
                "a refused caption publishes no attachment origin ({count} files)"
            );
            assert!(
                owner
                    .app
                    .store()
                    .physical_blobs()
                    .custody()
                    .unwrap()
                    .is_empty(),
                "a refused caption leaves no own upload owner ({count} files)"
            );
            assert_eq!(pinned_blobs(&owner).await, 0, "and names no pin");
        }
    }

    now += 1_000;
    let most = (0..CHANNEL_MESSAGE_ATTACHMENT_REFS)
        .map(|index| {
            outgoing_attachment(
                files.path(),
                &format!("kept-{index}.bin"),
                "application/octet-stream",
                &[0x11, index as u8],
            )
        })
        .collect::<Vec<_>>();
    let at_bound = scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            &exact,
            most,
            owner.staging_dir(),
            now,
        )
        .await
        .expect("a caption exactly at the bound sends with the most attachments");
    now += 1_000;
    let only = outgoing_attachment(
        files.path(),
        "only.bin",
        "application/octet-stream",
        b"attachment only",
    );
    let attachment_only = scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "",
            vec![only],
            owner.staging_dir(),
            now,
        )
        .await
        .expect("an empty caption is an attachment-only message");
    now += 1_000;
    let nothing = scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "",
            Vec::new(),
            owner.staging_dir(),
            now,
        )
        .await;
    assert!(nothing.is_err(), "neither text nor files: {nothing:?}");

    let page = scoped
        .messages(
            owner.device(),
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let created = page
        .messages
        .iter()
        .map(|message| message.create_operation_id)
        .collect::<Vec<_>>();
    assert_eq!(created.len(), 2, "{page:?}");
    assert!(created.contains(&at_bound.operation_id));
    assert!(created.contains(&attachment_only.operation_id));
    assert_eq!(
        attachment_origins(&owner, room, channel),
        CHANNEL_MESSAGE_ATTACHMENT_REFS + 1
    );
    assert_eq!(
        owner.app.store().physical_blobs().custody().unwrap().len(),
        CHANNEL_MESSAGE_ATTACHMENT_REFS + 1
    );
    assert_eq!(
        pinned_blobs(&owner).await,
        CHANNEL_MESSAGE_ATTACHMENT_REFS + 1
    );
}
