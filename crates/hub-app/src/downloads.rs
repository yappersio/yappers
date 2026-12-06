//! Explicit local custody removal; immutable messages and remote copies are retained.
use crate::{AttachmentFetchIntent, HubApp};
use hub_core::ids::{
    AccountId, CiphertextBlobHash, ContentId, DeliveryId, RoomChannelId, RoomId, RoomOperationId,
};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection};
use hub_net::{ContentPin, FilesystemBlobStore, ScopedAttachmentPin};
use hub_store::{
    ContentPinReason, PhysicalBlobCustody, PhysicalBlobKey, PhysicalBlobOwner,
    PhysicalBlobOwnerKind, PhysicalBlobOwnerRemoval, PhysicalBlobRecord,
};
use std::collections::BTreeSet;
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
    allow_last_copy: bool,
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
                let (content_id, hash, bytes, owner, direction) = match target {
                    DownloadTarget::Dm(peer, delivery, content) => {
                        let resolved = crate::dm_attachments::resolve_attachment(
                            app, device, local, peer, delivery, content,
                        )
                        .map_err(unavailable)?;
                        if !allow_last_copy {
                            return Err("download_last_copy");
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
                            Some(resolved.direction),
                        )
                    }
                    DownloadTarget::Space(room, channel, message, origin) => {
                        let file = crate::scoped_attachment_fetch::resolve_reviewed_reference(
                            app, device, room, channel, message, origin, intent,
                        )
                        .map_err(unavailable)?;
                        let own = file.origin_account_id.ok_or(CHANGED)? == local;
                        if own && !allow_last_copy {
                            return Err("download_sent_by_you");
                        }
                        if app.scoped_rooms().is_mirrored(room) {
                            return Err(HELD);
                        }
                        (
                            file.content_id,
                            file.ciphertext_blob_hash,
                            file.ciphertext_bytes,
                            if own {
                                PhysicalBlobOwnerKind::ScopedAttachment(file.content_id)
                            } else {
                                PhysicalBlobOwnerKind::ScopedAttachmentCopy(file.content_id)
                            },
                            None,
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
                            let direction = direction.ok_or(CHANGED)?;
                            let owner_id = crate::dm_attachments::pin_owner(direction, content_id);
                            let reason = match direction {
                                LocalMessageDirection::Incoming => ContentPinReason::ReceivedCopy,
                                LocalMessageDirection::Outgoing => {
                                    ContentPinReason::OutgoingTransfer
                                }
                            };
                            if record.hash != hash || record.ciphertext_bytes != bytes {
                                return Err(CHANGED);
                            }
                            if record
                                .references
                                .iter()
                                .any(|r| r.owner_id != owner_id || r.reason != reason)
                            {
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

/// The held blobs one store read of the content cache covers.
const CACHE_PAGE: usize = 256;

/// What clearing the content cache would remove now: see [`clear_content_cache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentCacheUsage {
    pub removable_count: u64,
    pub removable_bytes: u64,
}

/// What [`clear_content_cache`] did. `kept_count` counts the cached files it
/// had to keep: another owner holds them, a mirrored Space keeps them, or
/// their removal failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentCacheCleared {
    pub removed_count: u64,
    pub removed_bytes: u64,
    pub kept_count: u64,
    /// Of `kept_count`: held by another owner too (an own upload, a mirror's copy, a DM file).
    pub kept_other_owner: u64,
    /// Of `kept_count`: a mirrored Space is interested in the file.
    pub kept_mirrored: u64,
    /// Of `kept_count`: removal was tried and failed.
    pub kept_failed: u64,
}

/// How the content cache holds one blob.
enum CacheHolding {
    /// Copies of other people's Space files nothing else keeps: the content
    /// ids of their copy owners.
    Removable(Vec<ContentId>),
    /// A copy something else keeps too.
    Kept(KeptReason),
}

/// Why [`CacheHolding::Kept`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeptReason {
    /// Another owner holds the blob.
    OtherOwner,
    /// A mirrored Space is interested in the file.
    Mirrored,
}

/// The cache is the copies of other people's Space files
/// (`PhysicalBlobOwnerKind::ScopedAttachmentCopy`). A blob another owner holds
/// as well -- an own upload, a mirror, a DM file sharing the hash -- or a file a
/// mirrored Space is interested in stays; `None` for a blob holding no copy.
fn cache_holding(
    app: &HubApp,
    mirrored: &BTreeSet<RoomId>,
    custody: &PhysicalBlobCustody,
) -> Result<Option<CacheHolding>, &'static str> {
    let mut copies = Vec::new();
    let mut kept = None;
    for owner in &custody.owners {
        match owner {
            PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id) => copies.push(*content_id),
            _ => kept = Some(KeptReason::OtherOwner),
        }
    }
    if copies.is_empty() {
        return Ok(None);
    }
    for room in mirrored {
        for content_id in &copies {
            if app
                .store()
                .mirror_interest_observation(*room, *content_id)
                .map_err(unavailable)?
                .is_some()
            {
                kept.get_or_insert(KeptReason::Mirrored);
            }
        }
    }
    Ok(Some(match kept {
        Some(reason) => CacheHolding::Kept(reason),
        None => CacheHolding::Removable(copies),
    }))
}

/// Counts what [`clear_content_cache`] would remove, one page of held blobs at
/// a time.
pub fn content_cache_usage(app: &Arc<HubApp>) -> Result<ContentCacheUsage, &'static str> {
    let mirrored = app.scoped_rooms().mirrored_spaces();
    crate::run_store_work(|| {
        let mut usage = ContentCacheUsage::default();
        let mut after = None;
        loop {
            let page = app
                .store()
                .physical_blobs()
                .custody_page(after, CACHE_PAGE)
                .map_err(unavailable)?;
            let Some(last) = page.last() else {
                return Ok(usage);
            };
            after = Some(last.record.key);
            for custody in &page {
                if let Some(CacheHolding::Removable(_)) = cache_holding(app, &mirrored, custody)? {
                    usage.removable_count += 1;
                    usage.removable_bytes = usage
                        .removable_bytes
                        .saturating_add(custody.record.exact_bytes);
                }
            }
        }
    })
}

/// Removes this device's copies of other people's Space files, never a DM
/// file, an own upload, a mirrored Space's file or a blob another owner
/// holds. Each page releases its copy owners under the content barrier, as
/// [`remove_download`] does, then drops their scoped pins; the collection
/// reclaims the bytes after its grace. The channels that showed a released
/// file as available are refreshed.
pub async fn clear_content_cache(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    current: impl Fn() -> bool + Sync,
) -> Result<ContentCacheCleared, &'static str> {
    let _operation = app.acquire_physical_blob_operation().await;
    let mirrored = app.scoped_rooms().mirrored_spaces();
    let mut cleared = ContentCacheCleared::default();
    let mut released = BTreeSet::new();
    let mut after = None;
    loop {
        let page = crate::run_store_work(|| {
            app.content_lifecycle
                .when_idle(|| clear_page(app, &mirrored, after, &current))
                .ok_or(HELD)?
        });
        // Copies released by earlier pages stay released: refresh their cards either way.
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                crate::content_resource_policy::refresh_released_cards(app, &released);
                return Err(error);
            }
        };
        let Some(next) = page.next else {
            break;
        };
        after = Some(next);
        cleared.kept_count += page.kept.total();
        cleared.kept_other_owner += page.kept.other_owner;
        cleared.kept_mirrored += page.kept.mirrored;
        cleared.kept_failed += page.kept.failed;
        for (record, copies) in page.removed {
            cleared.removed_count += 1;
            cleared.removed_bytes = cleared.removed_bytes.saturating_add(record.exact_bytes);
            released.insert(record.key);
            let hash = CiphertextBlobHash::from_bytes(*record.key.as_bytes());
            for content_id in copies {
                let pin = ScopedAttachmentPin { content_id, hash };
                if let Err(error) = blobs.remove_scoped_attachment_pin_if_hash(pin).await {
                    // The collection removes a pin its blob's claim names.
                    tracing::warn!(?error, "cleared cache copy kept its pin");
                }
            }
        }
    }
    crate::content_resource_policy::refresh_released_cards(app, &released);
    Ok(cleared)
}

/// One page of [`clear_content_cache`]: `next` is `None` once no held blob is
/// left after `after`.
struct ClearedPage {
    next: Option<PhysicalBlobKey>,
    removed: Vec<(PhysicalBlobRecord, Vec<ContentId>)>,
    kept: KeptCounts,
}

/// One page's kept blobs by reason.
#[derive(Default)]
struct KeptCounts {
    other_owner: u64,
    mirrored: u64,
    failed: u64,
}

impl KeptCounts {
    fn total(&self) -> u64 {
        self.other_owner + self.mirrored + self.failed
    }
}

fn clear_page(
    app: &Arc<HubApp>,
    mirrored: &BTreeSet<RoomId>,
    after: Option<PhysicalBlobKey>,
    current: &(impl Fn() -> bool + Sync),
) -> Result<ClearedPage, &'static str> {
    if !current() {
        return Err(CHANGED);
    }
    let page = app
        .store()
        .physical_blobs()
        .custody_page(after, CACHE_PAGE)
        .map_err(unavailable)?;
    let next = page.last().map(|custody| custody.record.key);
    let now = hub_core::time::unix_now_ms().map_err(unavailable)?;
    let mut planned = Vec::new();
    let mut kept = KeptCounts::default();
    for custody in page {
        match cache_holding(app, mirrored, &custody)? {
            None => {}
            Some(CacheHolding::Kept(KeptReason::OtherOwner)) => kept.other_owner += 1,
            Some(CacheHolding::Kept(KeptReason::Mirrored)) => kept.mirrored += 1,
            Some(CacheHolding::Removable(copies)) => planned.push((custody.record, copies)),
        }
    }
    let removals = planned
        .iter()
        .map(|(record, copies)| PhysicalBlobOwnerRemoval {
            key: record.key,
            exact_bytes: record.exact_bytes,
            owners: copies
                .iter()
                .map(|content_id| PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(*content_id),
                })
                .collect(),
            now_ms: now,
        })
        .collect::<Vec<_>>();
    let mut failed = BTreeSet::new();
    let released = crate::content_resource_policy::release_copies(app, &removals, &mut failed);
    kept.failed += failed.len() as u64;
    let removed = planned
        .into_iter()
        .filter(|(record, _)| released.contains(&record.key))
        .collect();
    Ok(ClearedPage {
        next,
        removed,
        kept,
    })
}
