//! Explicit local custody removal; immutable messages and remote copies are retained.
use crate::{AttachmentFetchIntent, HubApp};
use hub_core::ids::{AccountId, ContentId, DeliveryId, RoomChannelId, RoomId, RoomOperationId};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection};
use hub_net::{ContentPin, FilesystemBlobStore, ScopedAttachmentPin};
use hub_store::{ContentPinReason, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadTarget {
    Dm(AccountId, DeliveryId, ContentId),
    Space(RoomId, RoomChannelId, RoomOperationId, RoomOperationId),
}

const CHANGED: &str = "download_changed";
const HELD: &str = "download_held";
fn unavailable(error: impl std::fmt::Debug) -> &'static str {
    tracing::warn!(?error, "local download removal could not finish");
    "download_unavailable"
}

/// Revalidate under the content barrier after waiting; new fetches cannot race the exact unpin.
pub async fn remove_download(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    blobs: &FilesystemBlobStore,
    target: DownloadTarget,
    intent: &AttachmentFetchIntent,
    current: impl Fn() -> bool + Sync,
) -> Result<(), &'static str> {
    let _operation = app.acquire_physical_blob_operation().await;
    let (local, content_id, hash) = crate::run_store_work(|| {
        app.content_lifecycle
            .when_idle(|| {
                if !current() {
                    return Err(CHANGED);
                }
                let identity = app
                    .store()
                    .local_identity()
                    .map_err(unavailable)?
                    .ok_or(CHANGED)?;
                if identity.device_id() != device.device_id()
                    || identity.device_generation() != device.generation()
                {
                    return Err(CHANGED);
                }
                let local = identity.account_id();
                let (content_id, hash, bytes, owner) = match target {
                    DownloadTarget::Dm(peer, delivery, content) => {
                        let resolved = crate::dm_attachments::resolve_attachment(
                            app, device, local, peer, delivery, content,
                        )
                        .map_err(unavailable)?;
                        if resolved.direction != LocalMessageDirection::Incoming {
                            return Err("download_sent_by_you");
                        }
                        crate::preflight_direct_message_attachment_fetch(
                            app, device, local, peer, delivery, content, intent,
                        )
                        .map_err(unavailable)?;
                        let file = resolved.attachment;
                        (
                            content,
                            file.ciphertext_blob_hash,
                            file.ciphertext_bytes,
                            PhysicalBlobOwnerKind::Content(content),
                        )
                    }
                    DownloadTarget::Space(room, channel, message, origin) => {
                        let file = crate::scoped_attachment_fetch::resolve_reviewed_reference(
                            app, device, room, channel, message, origin, intent,
                        )
                        .map_err(unavailable)?;
                        if file.origin_account_id.ok_or(CHANGED)? == local {
                            return Err("download_sent_by_you");
                        }
                        if app.scoped_rooms().is_mirrored(room) {
                            return Err(HELD);
                        }
                        (
                            file.content_id,
                            file.ciphertext_blob_hash,
                            file.ciphertext_bytes,
                            PhysicalBlobOwnerKind::ScopedAttachmentCopy(file.content_id),
                        )
                    }
                };
                let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
                let owners = app
                    .store()
                    .physical_blobs()
                    .owners(key, hub_store::MAX_PHYSICAL_BLOB_OWNERS)
                    .map_err(unavailable)?;
                // A shared hash, upload or mirror must not remain serveable after a reported removal.
                if owners.iter().any(|entry| entry.kind != owner) {
                    return Err(HELD);
                }
                let now = hub_core::time::unix_now_ms().map_err(unavailable)?;
                match target {
                    DownloadTarget::Dm(..) => {
                        let pins = app.store().content_pins();
                        if !pins
                            .list_active_leases(content_id)
                            .map_err(unavailable)?
                            .is_empty()
                        {
                            return Err(HELD);
                        }
                        if let Some(record) = pins.get(content_id).map_err(unavailable)? {
                            let incoming = crate::dm_attachments::pin_owner(
                                LocalMessageDirection::Incoming,
                                content_id,
                            );
                            if record.hash != hash || record.ciphertext_bytes != bytes {
                                return Err(CHANGED);
                            }
                            if record.references.iter().any(|r| {
                                r.owner_id != incoming || r.reason != ContentPinReason::ReceivedCopy
                            }) {
                                return Err(HELD);
                            }
                            for reference in &record.references {
                                pins.remove_reference(
                                    content_id,
                                    reference,
                                    now.max(record.last_used_at_ms),
                                )
                                .map_err(unavailable)?;
                            }
                        }
                    }
                    DownloadTarget::Space(..) => {
                        app.store()
                            .physical_blobs()
                            .remove_owner(key, bytes, &PhysicalBlobOwner { kind: owner }, now)
                            .map_err(unavailable)?;
                    }
                }
                Ok((local, content_id, hash))
            })
            .ok_or(HELD)?
    })?;
    match target {
        DownloadTarget::Dm(peer_account_id, ..) => {
            let _ = app.publish_state_invalidation(
                local,
                [crate::StateInvalidationScope::Conversation { peer_account_id }],
            );
        }
        DownloadTarget::Space(room, channel, ..) => {
            crate::scoped_attachment_fetch::wake_projection(app, room, channel)
        }
    }
    // The existing lease-aware GC reclaims ciphertext after its grace period.
    match target {
        DownloadTarget::Dm(..) => blobs
            .remove_content_pin_if_hash(ContentPin { content_id, hash })
            .await
            .map_err(unavailable)?,
        DownloadTarget::Space(..) => blobs
            .remove_scoped_attachment_pin_if_hash(ScopedAttachmentPin { content_id, hash })
            .await
            .map_err(unavailable)?,
    };
    Ok(())
}
