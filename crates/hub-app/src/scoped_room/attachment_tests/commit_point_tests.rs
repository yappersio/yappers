//! Where an attachment send commits (audit BE-04): what the message itself
//! can refuse is checked before any attachment origin is signed, so a refused
//! send publishes nothing and owns nothing.

use hub_core::{
    bounded::LimitError,
    channel_message_payload::{CHANNEL_MESSAGE_ATTACHMENT_REFS, CHANNEL_MESSAGE_TEXT_BYTES},
    channel_publication::ChannelPublicationKind,
    ids::{RoomChannelId, RoomId},
};

use std::sync::Arc;

use hub_core::ids::CiphertextBlobHash;
use hub_net::{FilesystemBlobStore, ScopedAttachmentPin};
use hub_store::PhysicalBlobOwnerKind;

use super::{
    HubApp, ScopedMessagePageRequest, ScopedRoomError, TestAccount, authoring, outgoing_attachment,
    owner_writer_scope, setup_owned_channel,
};
use crate::ScopedAttachmentPinRepair;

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
        Err(ScopedRoomError::Limit(LimitError::Characters { actual, limit }))
            if *actual == hub_core::limits::MESSAGE_TEXT_CHARS + 1
                    && *limit == hub_core::limits::MESSAGE_TEXT_CHARS
    )
}

/// BE-04: a caption one UTF-8 byte over the bound -- since the freeze bounds,
/// one character over 4,000 -- is refused with nothing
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
    // Four-byte characters keep both within the 4,000-character bound.
    let exact = crate::scoped_room::test_support::text_of_bytes("", CHANNEL_MESSAGE_TEXT_BYTES);
    assert_eq!(exact.len(), CHANNEL_MESSAGE_TEXT_BYTES);
    let over = crate::scoped_room::test_support::text_of_bytes("", CHANNEL_MESSAGE_TEXT_BYTES + 1);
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
            let result = scoped.commit_staged_attachments(
                owner.device(),
                &mut staged,
                &over,
                &[],
                None,
                now + 1,
            );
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

/// BE-03: a pin that cannot be named after the message committed does not
/// turn the send into a failure. The caller gets the committed message's
/// identity, the channel holds it once, and its origin stays owned. A repair
/// pass that fails the same way stays asked for; after a restart the first
/// pass names the pin from the durable owner, authoring nothing, and the
/// pass after it has nothing left to do.
#[tokio::test]
async fn a_pin_failure_after_the_commit_returns_the_message_and_a_restart_repairs_its_pin() {
    let owner = TestAccount::create("be03-post-commit-pin").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let files = tempfile::tempdir().unwrap();
    let file = outgoing_attachment(
        files.path(),
        "kept.bin",
        "application/octet-stream",
        &[0x33; 2048],
    );
    let scoped = owner.app.scoped_rooms();

    let fault = super::super::attachment_authoring::fail_pin_installs();
    let sent = scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "committed before its pin",
            vec![file],
            owner.staging_dir(),
            2_000,
        )
        .await
        .expect("a committed message is sent even when its pin is not named yet");
    drop(fault);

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
    assert_eq!(page.messages.len(), 1, "{page:?}");
    assert_eq!(page.messages[0].create_operation_id, sent.operation_id);
    assert_eq!(attachment_origins(&owner, room, channel), 1);
    assert_eq!(
        owner.app.store().physical_blobs().custody().unwrap().len(),
        1,
        "the committed origin stays owned"
    );
    assert_eq!(pinned_blobs(&owner).await, 0, "its pin is not named yet");

    let fault = super::super::attachment_authoring::fail_pin_installs();
    assert_eq!(
        scoped
            .repair_scoped_attachment_pins(&owner.blobs)
            .await
            .unwrap(),
        ScopedAttachmentPinRepair {
            repaired: 0,
            missing: 0,
            failed: 1,
        }
    );
    drop(fault);

    let held = owner.app.store().physical_blobs().custody().unwrap();
    let [held] = held.as_slice() else {
        panic!("one own upload: {held:?}");
    };
    let [PhysicalBlobOwnerKind::ScopedAttachment(content_id)] = held.owners.as_slice() else {
        panic!("an own upload owner: {held:?}");
    };
    let pin = ScopedAttachmentPin {
        content_id: *content_id,
        hash: CiphertextBlobHash::from_bytes(*held.record.key.as_bytes()),
    };
    let exact_bytes = held.record.exact_bytes;
    let writer = owner_writer_scope(&owner, room, channel);
    let operations = authoring::fetch_scope_operations(owner.app.store(), writer)
        .unwrap()
        .len();

    // Restart: the app and the blob store open again from what is on disk.
    drop(scoped);
    let TestAccount {
        _dir: directory,
        app,
        unlocked,
        blobs,
        ..
    } = owner;
    unlocked.lock();
    drop(app);
    blobs.shutdown().await.unwrap();
    drop(blobs);
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    assert!(
        blobs
            .acquire_verified_scoped_attachment_lease(pin, exact_bytes)
            .await
            .is_err(),
        "the pin is still missing after the restart"
    );
    let scoped = app.scoped_rooms();
    assert_eq!(
        scoped.repair_scoped_attachment_pins(&blobs).await.unwrap(),
        ScopedAttachmentPinRepair {
            repaired: 1,
            missing: 0,
            failed: 0,
        }
    );
    blobs
        .acquire_verified_scoped_attachment_lease(pin, exact_bytes)
        .await
        .expect("the repaired pin names the committed origin's ciphertext");
    assert_eq!(
        authoring::fetch_scope_operations(app.store(), writer)
            .unwrap()
            .len(),
        operations,
        "the repair authors nothing"
    );
    assert_eq!(
        scoped.repair_scoped_attachment_pins(&blobs).await.unwrap(),
        ScopedAttachmentPinRepair::default(),
        "a pass nobody asked for reads nothing"
    );
}
