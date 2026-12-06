use super::*;
use crate::downloads::{
    ContentCacheCleared, ContentCacheUsage, DownloadTarget, clear_content_cache,
    content_cache_usage, remove_download,
};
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
            false,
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
            true,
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
            true,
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
            true,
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
            true,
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
        true,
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
        true,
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
    check_clear_content_cache(owner, member, room, channel, message, file).await;
}

/// Clearing the cache removes the member's copy alone: never the uploader's
/// own file, nor a copy another owner keeps too.
async fn check_clear_content_cache(
    owner: &RealIrohOwner,
    member: &RealIrohMember,
    room: RoomId,
    channel: RoomChannelId,
    message: RoomOperationId,
    file: &ScopedMessageAttachmentReference,
) {
    let state = |side: &Arc<HubApp>, device: &DeviceKeyBundle| {
        message_attachment(side, device, room, channel, message)
            .unwrap()
            .state
    };
    let usage = content_cache_usage(&member.app).unwrap();
    assert!(usage.removable_count >= 1);
    assert!(usage.removable_bytes >= file.ciphertext_bytes);

    let key = PhysicalBlobKey::from_bytes(*file.ciphertext_blob_hash.as_bytes());
    let mirror = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(file.content_id),
    };
    let physical_blobs = member.app.store().physical_blobs();
    physical_blobs
        .add_owner(key, file.ciphertext_bytes, mirror.clone(), test_now_ms())
        .unwrap();
    let held = content_cache_usage(&member.app).unwrap();
    assert_eq!(held.removable_count, usage.removable_count - 1);
    assert_eq!(
        held.removable_bytes,
        usage.removable_bytes - file.ciphertext_bytes
    );
    let cleared = clear_content_cache(&member.app, &member.blobs, || true)
        .await
        .unwrap();
    assert_eq!(cleared.removed_count, held.removable_count);
    assert_eq!(cleared.kept_count, 1, "a copy a mirror keeps too stays");
    assert_eq!(
        cleared.kept_other_owner, 1,
        "kept because another owner holds it"
    );
    assert_eq!(cleared.kept_mirrored + cleared.kept_failed, 0);
    assert_eq!(
        state(&member.app, &member.device),
        ScopedAttachmentState::Available
    );
    physical_blobs
        .remove_owner(key, file.ciphertext_bytes, &mirror, test_now_ms())
        .unwrap();

    assert_eq!(
        clear_content_cache(&member.app, &member.blobs, || false).await,
        Err("download_changed")
    );
    let operation = member.app.begin_content_operation().unwrap();
    assert_eq!(
        clear_content_cache(&member.app, &member.blobs, || true).await,
        Err("download_held")
    );
    drop(operation);
    let cleared = clear_content_cache(&member.app, &member.blobs, || true)
        .await
        .unwrap();
    assert_eq!(
        cleared,
        ContentCacheCleared {
            removed_count: 1,
            removed_bytes: file.ciphertext_bytes,
            kept_count: 0,
            kept_other_owner: 0,
            kept_mirrored: 0,
            kept_failed: 0,
        }
    );
    assert_eq!(
        state(&member.app, &member.device),
        ScopedAttachmentState::NotDownloaded
    );
    assert_eq!(
        content_cache_usage(&member.app).unwrap(),
        ContentCacheUsage::default()
    );

    let own = content_cache_usage(&owner.app).unwrap();
    let cleared = clear_content_cache(&owner.app, &owner.blobs, || true)
        .await
        .unwrap();
    assert_eq!(cleared.removed_count, own.removable_count);
    assert_eq!(
        state(&owner.app, &owner.device),
        ScopedAttachmentState::Available,
        "an own upload is never cache"
    );
}
