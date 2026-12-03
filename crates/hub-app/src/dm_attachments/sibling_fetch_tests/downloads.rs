use super::*;
use crate::downloads::{DownloadTarget, remove_download};
use hub_store::{
    ContentLeaseKind, ContentLeaseToken, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
};

pub(super) async fn received(
    peer: &Device,
    sender: &Device,
    delivery: DeliveryId,
    file: &DirectMessageAttachment,
) {
    let target = DownloadTarget::Dm(sender.account, delivery, file.content_id);
    let expected = intent(file);
    let available = || direct_message_attachment_is_local(&peer.app, file);
    assert!(available());
    assert_eq!(
        remove_download(
            &peer.app,
            &peer.device,
            &peer.blobs,
            target,
            &expected,
            true,
            || false
        )
        .await,
        Err("download_changed")
    );
    let mut changed = expected.clone();
    changed.expected_metadata.file_name.push('!');
    assert!(
        remove_download(
            &peer.app,
            &peer.device,
            &peer.blobs,
            target,
            &changed,
            true,
            || true
        )
        .await
        .is_err()
    );
    assert!(available());
    let lease = ContentLeaseToken::from_bytes([0xD1; 16]);
    peer.app
        .store()
        .content_pins()
        .acquire_lease(
            file.content_id,
            file.ciphertext_blob_hash,
            file.ciphertext_bytes,
            lease,
            ContentLeaseKind::Serve,
            now_ms(),
            60_000,
        )
        .unwrap();
    assert_eq!(
        remove_download(
            &peer.app,
            &peer.device,
            &peer.blobs,
            target,
            &expected,
            true,
            || true
        )
        .await,
        Err("download_held")
    );
    assert!(available());
    peer.app
        .store()
        .content_pins()
        .release_lease(file.content_id, lease, now_ms())
        .unwrap();
    let key = PhysicalBlobKey::from_bytes(*file.ciphertext_blob_hash.as_bytes());
    let own = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::Content(ContentId::from_bytes([0xD2; 32])),
    };
    peer.app
        .store()
        .physical_blobs()
        .add_owner(key, file.ciphertext_bytes, own.clone(), now_ms())
        .unwrap();
    assert_eq!(
        remove_download(
            &peer.app,
            &peer.device,
            &peer.blobs,
            target,
            &expected,
            true,
            || true
        )
        .await,
        Err("download_held")
    );
    assert!(available());
    peer.app
        .store()
        .physical_blobs()
        .remove_owner(key, file.ciphertext_bytes, &own, now_ms())
        .unwrap();
    let archive = peer
        .app
        .store()
        .message_archive()
        .message(peer.account, delivery)
        .unwrap();
    remove_download(
        &peer.app,
        &peer.device,
        &peer.blobs,
        target,
        &expected,
        true,
        || true,
    )
    .await
    .unwrap();
    assert!(!available());
    assert!(pin_reasons(peer, file).is_empty());
    assert!(
        peer.app
            .store()
            .message_archive()
            .message(peer.account, delivery)
            .unwrap()
            .is_some()
    );
    assert!(archive.is_some());
    remove_download(
        &peer.app,
        &peer.device,
        &peer.blobs,
        target,
        &expected,
        true,
        || true,
    )
    .await
    .unwrap();
    assert!(!available());
    assert!(direct_message_attachment_is_local(&sender.app, file));
    fetch(peer, sender.account, delivery, file).await.unwrap();
    assert!(available());
    assert_eq!(
        exported(peer, sender.account, delivery, file).await,
        exported(sender, peer.account, delivery, file).await
    );
}

pub(super) async fn own(
    holder: &Device,
    peer: AccountId,
    delivery: DeliveryId,
    file: &DirectMessageAttachment,
) {
    let before = pin_reasons(holder, file);
    let result = remove_download(
        &holder.app,
        &holder.device,
        &holder.blobs,
        DownloadTarget::Dm(peer, delivery, file.content_id),
        &intent(file),
        false,
        || true,
    )
    .await;
    assert_eq!(result, Err("download_sent_by_you"));
    assert_eq!(pin_reasons(holder, file), before);
    assert!(direct_message_attachment_is_local(&holder.app, file));
}

pub(super) async fn remove_before_restart(
    holder: &Device,
    peer: AccountId,
    delivery: DeliveryId,
    file: &DirectMessageAttachment,
) {
    remove_download(
        &holder.app,
        &holder.device,
        &holder.blobs,
        DownloadTarget::Dm(peer, delivery, file.content_id),
        &intent(file),
        true,
        || true,
    )
    .await
    .unwrap();
    assert!(!direct_message_attachment_is_local(&holder.app, file));
}
