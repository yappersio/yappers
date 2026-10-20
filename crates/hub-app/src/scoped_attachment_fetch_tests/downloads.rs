use super::*;
use crate::downloads::{DownloadTarget, remove_download};
use hub_store::{PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind};

pub(super) async fn check(
    owner: &RealIrohOwner,
    member: &RealIrohMember,
    room: RoomId,
    channel: RoomChannelId,
    message: RoomOperationId,
    file: &ScopedMessageAttachmentReference,
    expected_bytes: &[u8],
) {
    let target = DownloadTarget::Space(room, channel, message, file.origin_operation_id);
    let intent = crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(file));
    assert_eq!(
        remove_download(
            &owner.app,
            &owner.device,
            &owner.blobs,
            target,
            &intent,
            || true
        )
        .await,
        Err("download_sent_by_you")
    );
    assert_eq!(
        remove_download(
            &member.app,
            &member.device,
            &member.blobs,
            target,
            &intent,
            || false
        )
        .await,
        Err("download_changed")
    );
    let mut changed = intent.clone();
    changed.expected_metadata.plaintext_bytes += 1;
    assert!(
        remove_download(
            &member.app,
            &member.device,
            &member.blobs,
            target,
            &changed,
            || true
        )
        .await
        .is_err()
    );
    let operation = member.app.begin_content_operation().unwrap();
    assert_eq!(
        remove_download(
            &member.app,
            &member.device,
            &member.blobs,
            target,
            &intent,
            || true
        )
        .await,
        Err("download_held")
    );
    drop(operation);
    let key = PhysicalBlobKey::from_bytes(*file.ciphertext_blob_hash.as_bytes());
    let mirror = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(file.content_id),
    };
    member
        .app
        .store()
        .physical_blobs()
        .add_owner(key, file.ciphertext_bytes, mirror.clone(), test_now_ms())
        .unwrap();
    assert_eq!(
        remove_download(
            &member.app,
            &member.device,
            &member.blobs,
            target,
            &intent,
            || true
        )
        .await,
        Err("download_held")
    );
    assert_eq!(
        message_attachment(&member.app, &member.device, room, channel, message)
            .unwrap()
            .state,
        ScopedAttachmentState::Available
    );
    member
        .app
        .store()
        .physical_blobs()
        .remove_owner(key, file.ciphertext_bytes, &mirror, test_now_ms())
        .unwrap();
    remove_download(
        &member.app,
        &member.device,
        &member.blobs,
        target,
        &intent,
        || true,
    )
    .await
    .unwrap();
    assert_eq!(
        message_attachment(&member.app, &member.device, room, channel, message)
            .unwrap()
            .state,
        ScopedAttachmentState::NotDownloaded
    );
    remove_download(
        &member.app,
        &member.device,
        &member.blobs,
        target,
        &intent,
        || true,
    )
    .await
    .unwrap();
    assert_eq!(
        message_attachment(&owner.app, &owner.device, room, channel, message)
            .unwrap()
            .state,
        ScopedAttachmentState::Available
    );
    let guards = ScopedAttachmentFetchGuards::default();
    with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&member.app),
        &member.endpoint,
        &member.blobs,
        &member.sessions,
        &guards,
        &member.device,
        room,
        channel,
        message,
        file.origin_operation_id,
        &intent,
    ))
    .await
    .unwrap();
    assert_eq!(
        message_attachment(&member.app, &member.device, room, channel, message)
            .unwrap()
            .state,
        ScopedAttachmentState::Available
    );
    let exported = tempfile::tempdir().unwrap();
    let path = exported.path().join("downloaded-again.bin");
    with_timeout(member.app.scoped_rooms().export_scoped_attachment(
        &member.device,
        &member.blobs,
        room,
        channel,
        file.origin_operation_id,
        &path,
    ))
    .await
    .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), expected_bytes);
}
