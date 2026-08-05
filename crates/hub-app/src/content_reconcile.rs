use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{CiphertextBlobHash, ContentId, RoomBrandingId},
    room_metadata::RoomAvatarContentRef,
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{CiphertextBlobStatus, FilesystemBlobStore, MAX_CONTENT_PINS};
use hub_store::{
    MAX_ROOM_BRANDING_RECONCILIATION_PAGE, PhysicalBlobKey, RoomBrandingReconciliationEntry,
    RoomBrandingStoreError,
};

use crate::HubApp;

const MAX_BRANDING_SNAPSHOT_RESTARTS: usize = 4;
const MAX_BRANDING_RELEASE_ID_ATTEMPTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentPinReconciliationReport {
    pub scanned_pins: usize,
    pub retained_pins: usize,
    pub removed_orphans: usize,
    pub scanned_branding_pins: usize,
    pub retained_branding_pins: usize,
    pub removed_branding_orphans: usize,
    pub abandoned_branding_preparations: usize,
    pub completed_branding_releases: usize,
    pub admitted_unowned_blobs: usize,
}

pub async fn reconcile_content_pins(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
) -> Result<ContentPinReconciliationReport, ContentPinReconciliationError> {
    let _operation = app.acquire_physical_blob_operation().await;
    // Production avatar authoring holds this same permit continuously from
    // import through prepare, room-core commit, or explicit abort. A visible
    // Prepared entry therefore has no active writer while reconciliation owns
    // it; there is intentionally no TTL heuristic here.
    let abandoned_branding_preparations = abandon_prepared_branding(app, now_ms)?;
    app.store().content_gc().refresh_eligibility(now_ms)?;
    let pins = blobs.list_content_pins().await?;
    let branding_pins = blobs.list_room_branding_pins().await?;
    let records = app.store().content_pins().list()?;
    let branding = branding_snapshot(app)?;
    let attachment_owners = app
        .store()
        .physical_blobs()
        .space_attachment_owner_bindings(hub_store::MAX_PHYSICAL_BLOB_OWNERS)?;
    let durable_keys = records
        .iter()
        .map(|record| PhysicalBlobKey::from_bytes(*record.hash.as_bytes()))
        .chain(
            branding
                .iter()
                .map(|entry| PhysicalBlobKey::from_bytes(*entry.binding.blob_hash.as_bytes())),
        )
        .chain(attachment_owners.iter().map(|(key, _, _)| *key))
        .collect::<BTreeSet<_>>();
    let pinned_records = records
        .iter()
        .filter(|record| record.has_live_reference(now_ms))
        .collect::<Vec<_>>();
    if pinned_records.len() > MAX_CONTENT_PINS {
        return Err(ContentPinReconciliationError::PinQuotaExceeded);
    }
    let mut pins_by_content = pins
        .iter()
        .copied()
        .map(|pin| (pin.content_id, pin))
        .collect::<BTreeMap<_, _>>();
    if pins_by_content.len() != pins.len() {
        return Err(ContentPinReconciliationError::DuplicatePin);
    }
    let mut pins_by_branding = branding_pins
        .iter()
        .copied()
        .map(|pin| (pin.branding_id, pin))
        .collect::<BTreeMap<_, _>>();
    if pins_by_branding.len() != branding_pins.len() {
        return Err(ContentPinReconciliationError::DuplicateBrandingPin);
    }

    for record in &pinned_records {
        let content_id = record.content_id;
        let pin = pins_by_content
            .remove(&content_id)
            .ok_or(ContentPinReconciliationError::MissingPin(content_id))?;
        if pin.hash != record.hash {
            return Err(ContentPinReconciliationError::PinHashMismatch(content_id));
        }
        validate_pinned_blob_status(
            content_id,
            record.ciphertext_bytes,
            blobs.ciphertext_status(pin.hash).await?,
        )?;
    }

    let mut retained_branding_pins = 0_usize;
    let mut missing_branding_references = Vec::new();
    for entry in branding.iter().filter(|entry| entry.tag_required) {
        let reference = branding_reference(entry);
        match pins_by_branding.remove(&entry.branding_id) {
            Some(pin) if pin.hash != entry.binding.blob_hash => {
                return Err(ContentPinReconciliationError::BrandingPinHashMismatch(
                    entry.branding_id,
                ));
            }
            Some(_) => {}
            None => missing_branding_references.push(reference),
        }
        retained_branding_pins = retained_branding_pins
            .checked_add(1)
            .ok_or(ContentPinReconciliationError::PinQuotaExceeded)?;
    }

    let mut admitted_keys = BTreeSet::new();
    let mut removed_orphans = 0_usize;
    for pin in pins_by_content.into_values() {
        admit_complete_unowned(
            app,
            PhysicalBlobKey::from_bytes(*pin.hash.as_bytes()),
            blobs.ciphertext_status(pin.hash).await?,
            &durable_keys,
            &mut admitted_keys,
            now_ms,
        )?;
        if blobs.remove_content_pin_if_hash(pin).await? {
            removed_orphans = removed_orphans
                .checked_add(1)
                .ok_or(ContentPinReconciliationError::PinQuotaExceeded)?;
        }
    }
    let mut removed_branding_orphans = 0_usize;
    for pin in pins_by_branding.into_values() {
        admit_complete_unowned(
            app,
            PhysicalBlobKey::from_bytes(*pin.hash.as_bytes()),
            blobs
                .ciphertext_status(CiphertextBlobHash::from_bytes(*pin.hash.as_bytes()))
                .await?,
            &durable_keys,
            &mut admitted_keys,
            now_ms,
        )?;
        if blobs.remove_room_branding_pin_if_hash(pin).await? {
            removed_branding_orphans = removed_branding_orphans
                .checked_add(1)
                .ok_or(ContentPinReconciliationError::PinQuotaExceeded)?;
        }
    }
    for reference in &missing_branding_references {
        blobs.ensure_room_branding_pin(reference).await?;
    }
    for hash in blobs.list_ciphertext_hashes().await? {
        admit_complete_unowned(
            app,
            PhysicalBlobKey::from_bytes(*hash.as_bytes()),
            blobs.ciphertext_status(hash).await?,
            &durable_keys,
            &mut admitted_keys,
            now_ms,
        )?;
    }
    let mut completed_branding_releases = 0_usize;
    for entry in &branding {
        let mut revision = entry.revision;
        for intent in &entry.pending_releases {
            let (record, _) = app.store().room_branding().complete_release(
                entry.branding_id,
                revision,
                intent.intent_id,
                now_ms.max(intent.requested_at_ms),
            )?;
            revision = record.revision;
            completed_branding_releases = completed_branding_releases
                .checked_add(1)
                .ok_or(ContentPinReconciliationError::PinQuotaExceeded)?;
        }
    }
    Ok(ContentPinReconciliationReport {
        scanned_pins: pins.len(),
        retained_pins: pinned_records.len(),
        removed_orphans,
        scanned_branding_pins: branding_pins.len(),
        retained_branding_pins,
        removed_branding_orphans,
        abandoned_branding_preparations,
        completed_branding_releases,
        admitted_unowned_blobs: admitted_keys.len(),
    })
}

fn abandon_prepared_branding(
    app: &HubApp,
    now_ms: u64,
) -> Result<usize, ContentPinReconciliationError> {
    let snapshot = branding_snapshot(app)?;
    let mut entropy = OsEntropy;
    let mut abandoned = 0_usize;
    for entry in snapshot {
        let mut revision = entry.revision;
        for (preparation_id, updated_at_ms) in entry.prepared {
            let requested_at_ms = now_ms.max(updated_at_ms);
            let record = schedule_abandoned_preparation_release(
                app,
                entry.branding_id,
                revision,
                preparation_id,
                requested_at_ms,
                &mut entropy,
            )?;
            revision = record.revision;
            abandoned = abandoned
                .checked_add(1)
                .ok_or(ContentPinReconciliationError::PinQuotaExceeded)?;
        }
    }
    Ok(abandoned)
}

fn schedule_abandoned_preparation_release(
    app: &HubApp,
    branding_id: RoomBrandingId,
    expected_revision: u64,
    preparation_id: hub_store::RoomBrandingPreparationId,
    requested_at_ms: u64,
    entropy: &mut OsEntropy,
) -> Result<hub_store::RoomBrandingRecord, ContentPinReconciliationError> {
    for _ in 0..MAX_BRANDING_RELEASE_ID_ATTEMPTS {
        let mut bytes = [0_u8; 16];
        entropy.fill(&mut bytes)?;
        if bytes.iter().all(|byte| *byte == 0) {
            continue;
        }
        match app.store().room_branding().schedule_preparation_release(
            branding_id,
            expected_revision,
            preparation_id,
            hub_store::RoomBrandingReleaseIntentId::from_bytes(bytes),
            requested_at_ms,
        ) {
            Ok((record, _)) => return Ok(record),
            Err(RoomBrandingStoreError::IdempotencyConflict) => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(ContentPinReconciliationError::BrandingReleaseIdUnavailable)
}

fn branding_snapshot(
    app: &HubApp,
) -> Result<Vec<RoomBrandingReconciliationEntry>, ContentPinReconciliationError> {
    for _ in 0..MAX_BRANDING_SNAPSHOT_RESTARTS {
        let mut entries = Vec::new();
        let mut cursor = None;
        loop {
            match app
                .store()
                .room_branding()
                .reconciliation_page(cursor, MAX_ROOM_BRANDING_RECONCILIATION_PAGE)
            {
                Ok(page) => {
                    entries.extend(page.entries);
                    let Some(next) = page.next_cursor else {
                        return Ok(entries);
                    };
                    cursor = Some(next);
                }
                Err(RoomBrandingStoreError::StaleReconciliationCursor) => break,
                Err(error) => return Err(error.into()),
            }
        }
    }
    Err(ContentPinReconciliationError::BrandingSnapshotBusy)
}

fn branding_reference(entry: &RoomBrandingReconciliationEntry) -> RoomAvatarContentRef {
    RoomAvatarContentRef {
        version: WireVersion::new(),
        branding_id: entry.binding.branding_id,
        blob_hash: entry.binding.blob_hash,
        encoded_bytes: entry.binding.encoded_bytes,
        media_type: entry.binding.media_type,
        pixel_width: entry.binding.pixel_width,
        pixel_height: entry.binding.pixel_height,
    }
}

fn admit_complete_unowned(
    app: &HubApp,
    key: PhysicalBlobKey,
    status: CiphertextBlobStatus,
    durable_keys: &BTreeSet<PhysicalBlobKey>,
    admitted_keys: &mut BTreeSet<PhysicalBlobKey>,
    now_ms: u64,
) -> Result<(), ContentPinReconciliationError> {
    if durable_keys.contains(&key) || admitted_keys.contains(&key) {
        return Ok(());
    }
    if let CiphertextBlobStatus::Complete { size } = status {
        app.store()
            .physical_blobs()
            .admit_unowned(key, size, now_ms)?;
        admitted_keys.insert(key);
    }
    Ok(())
}

fn validate_pinned_blob_status(
    content_id: ContentId,
    expected_size: u64,
    status: CiphertextBlobStatus,
) -> Result<(), ContentPinReconciliationError> {
    match status {
        CiphertextBlobStatus::Complete { size } if size == expected_size => Ok(()),
        CiphertextBlobStatus::Complete { .. } => Err(
            ContentPinReconciliationError::PinnedBlobSizeMismatch(content_id),
        ),
        CiphertextBlobStatus::Missing | CiphertextBlobStatus::Partial { .. } => Err(
            ContentPinReconciliationError::PinnedBlobIncomplete(content_id),
        ),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentPinReconciliationError {
    #[error("system clock is unavailable for content reconciliation")]
    ClockUnavailable,
    #[error("content pin count exceeds local reconciliation quota")]
    PinQuotaExceeded,
    #[error("content pin list contains a duplicate content id")]
    DuplicatePin,
    #[error("room branding pin list contains a duplicate branding id")]
    DuplicateBrandingPin,
    #[error("room branding reconciliation snapshot kept changing")]
    BrandingSnapshotBusy,
    #[error("could not allocate a room branding release id")]
    BrandingReleaseIdUnavailable,
    #[error("durable pinned content has no Iroh pin: {0:?}")]
    MissingPin(ContentId),
    #[error("durable content and Iroh pin hashes disagree: {0:?}")]
    PinHashMismatch(ContentId),
    #[error("durable pin references missing or partial Iroh ciphertext: {0:?}")]
    PinnedBlobIncomplete(ContentId),
    #[error("durable pin and complete Iroh ciphertext size disagree: {0:?}")]
    PinnedBlobSizeMismatch(ContentId),
    #[error("durable room branding and Iroh pin hashes disagree: {0:?}")]
    BrandingPinHashMismatch(RoomBrandingId),
    #[error(transparent)]
    BlobStore(#[from] hub_net::BlobStoreError),
    #[error(transparent)]
    ContentPin(#[from] hub_store::ContentPinStoreError),
    #[error(transparent)]
    RoomBranding(#[from] hub_store::RoomBrandingStoreError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    PhysicalBlob(#[from] hub_store::PhysicalBlobStoreError),
    #[error(transparent)]
    ContentGc(#[from] crate::ContentGcError),
    #[error(transparent)]
    SpaceAttachment(#[from] crate::SpaceAttachmentReconciliationError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_net::RoomBrandingPin;
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

    fn promote_branding(
        app: &HubApp,
        reference: RoomAvatarContentRef,
        preparation_id: hub_store::RoomBrandingPreparationId,
        room_id: hub_core::ids::RoomId,
        prepared_at_ms: u64,
        promoted_at_ms: u64,
    ) -> hub_store::RoomBrandingPinOwner {
        let (record, _) = app
            .store()
            .room_branding()
            .prepare(
                None,
                preparation_id,
                reference.clone().into(),
                prepared_at_ms,
            )
            .unwrap();
        let owner = hub_store::RoomBrandingPinOwner {
            room_id,
            accepted_room_revision: promoted_at_ms,
            promoted_at_ms,
        };
        app.store()
            .room_branding()
            .promote(
                reference.branding_id,
                record.revision,
                preparation_id,
                owner,
                promoted_at_ms,
            )
            .unwrap();
        owner
    }

    #[tokio::test]
    async fn promoted_branding_repairs_missing_exact_tag_from_complete_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("branding-repair-blobs"))
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(test_png()).unwrap();
        let reference = avatar.reference().clone();
        blobs.import_pinned_room_branding(&avatar).await.unwrap();
        assert!(
            blobs
                .remove_room_branding_pin_if_hash(RoomBrandingPin {
                    branding_id: reference.branding_id,
                    hash: reference.blob_hash,
                })
                .await
                .unwrap()
        );
        let app = HubApp::open(Some(&directory.path().join("branding-repair-app"))).unwrap();
        promote_branding(
            &app,
            reference.clone(),
            hub_store::RoomBrandingPreparationId::from_bytes([31; 16]),
            hub_core::ids::RoomId::from_bytes([32; 32]),
            1,
            2,
        );

        let report = reconcile_content_pins(&app, &blobs, 3).await.unwrap();

        assert_eq!(report.retained_branding_pins, 1);
        assert_eq!(report.abandoned_branding_preparations, 0);
        assert_eq!(
            blobs.list_room_branding_pins().await.unwrap(),
            [RoomBrandingPin {
                branding_id: reference.branding_id,
                hash: reference.blob_hash,
            }]
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn branding_snapshot_reconciles_across_store_pages() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("branding-pages-blobs"))
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(test_png()).unwrap();
        let base_reference = avatar.reference().clone();
        blobs.import_pinned_room_branding(&avatar).await.unwrap();
        let app = HubApp::open(Some(&directory.path().join("branding-pages-app"))).unwrap();
        let record_count = MAX_ROOM_BRANDING_RECONCILIATION_PAGE + 1;

        for index in 0..record_count {
            let index_bytes = u16::try_from(index + 1).unwrap().to_be_bytes();
            let mut branding_id = [0_u8; 32];
            branding_id[..2].copy_from_slice(&index_bytes);
            let mut preparation_id = [0_u8; 16];
            preparation_id[..2].copy_from_slice(&index_bytes);
            let mut reference = base_reference.clone();
            reference.branding_id = RoomBrandingId::from_bytes(branding_id);
            blobs.ensure_room_branding_pin(&reference).await.unwrap();
            promote_branding(
                &app,
                reference,
                hub_store::RoomBrandingPreparationId::from_bytes(preparation_id),
                hub_core::ids::RoomId::from_bytes(branding_id),
                1,
                2,
            );
        }

        let report = reconcile_content_pins(&app, &blobs, 2).await.unwrap();

        assert_eq!(report.retained_branding_pins, record_count);
        assert_eq!(
            blobs.list_room_branding_pins().await.unwrap().len(),
            record_count
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn required_branding_rejects_conflicting_exact_tag() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("branding-conflict-blobs"))
            .await
            .unwrap();
        let pinned = hub_net::validate_room_avatar(test_png_with_pixel(0)).unwrap();
        let pinned_reference = pinned.reference().clone();
        blobs.import_pinned_room_branding(&pinned).await.unwrap();
        let expected = hub_net::validate_room_avatar(test_png_with_pixel(1)).unwrap();
        let mut expected_reference = expected.reference().clone();
        expected_reference.branding_id = pinned_reference.branding_id;
        let app = HubApp::open(Some(&directory.path().join("branding-conflict-app"))).unwrap();
        promote_branding(
            &app,
            expected_reference,
            hub_store::RoomBrandingPreparationId::from_bytes([43; 16]),
            hub_core::ids::RoomId::from_bytes([44; 32]),
            1,
            2,
        );

        assert!(matches!(
            reconcile_content_pins(&app, &blobs, 2).await,
            Err(ContentPinReconciliationError::BrandingPinHashMismatch(id))
                if id == pinned_reference.branding_id
        ));
        assert_eq!(
            blobs.list_room_branding_pins().await.unwrap(),
            [RoomBrandingPin {
                branding_id: pinned_reference.branding_id,
                hash: pinned_reference.blob_hash,
            }]
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn required_branding_without_complete_bytes_fails_closed() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("branding-missing-blobs"))
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(test_png()).unwrap();
        let reference = avatar.reference().clone();
        let app = HubApp::open(Some(&directory.path().join("branding-missing-app"))).unwrap();
        promote_branding(
            &app,
            reference.clone(),
            hub_store::RoomBrandingPreparationId::from_bytes([44; 16]),
            hub_core::ids::RoomId::from_bytes([45; 32]),
            1,
            2,
        );

        assert!(matches!(
            reconcile_content_pins(&app, &blobs, 2).await,
            Err(ContentPinReconciliationError::BlobStore(
                hub_net::BlobStoreError::IncompleteRoomBranding
            ))
        ));
        assert!(blobs.list_room_branding_pins().await.unwrap().is_empty());
        assert_eq!(
            app.store()
                .room_branding()
                .get(reference.branding_id)
                .unwrap()
                .unwrap()
                .pin_owners
                .len(),
            1
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn orphan_branding_capacity_is_freed_before_missing_tag_repair() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("branding-capacity-blobs"))
            .await
            .unwrap();
        let orphan = hub_net::validate_room_avatar(test_png_with_pixel(1)).unwrap();
        blobs.import_pinned_room_branding(&orphan).await.unwrap();
        let required = hub_net::validate_room_avatar(test_png_with_pixel(2)).unwrap();
        let required_reference = required.reference().clone();
        let app = HubApp::open(Some(&directory.path().join("branding-capacity-app"))).unwrap();
        promote_branding(
            &app,
            required_reference,
            hub_store::RoomBrandingPreparationId::from_bytes([49; 16]),
            hub_core::ids::RoomId::from_bytes([50; 32]),
            1,
            2,
        );

        assert!(matches!(
            reconcile_content_pins(&app, &blobs, 2).await,
            Err(ContentPinReconciliationError::BlobStore(
                hub_net::BlobStoreError::IncompleteRoomBranding
            ))
        ));
        assert!(
            blobs.list_room_branding_pins().await.unwrap().is_empty(),
            "snapshot-proven orphan must free namespace capacity before repair"
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn abandoned_preparation_schedules_releases_and_removes_its_exact_tag() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("abandoned-branding-blobs"))
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(test_png()).unwrap();
        let reference = avatar.reference().clone();
        blobs.import_pinned_room_branding(&avatar).await.unwrap();
        let app = HubApp::open(Some(&directory.path().join("abandoned-branding-app"))).unwrap();
        app.store()
            .room_branding()
            .prepare(
                None,
                hub_store::RoomBrandingPreparationId::from_bytes([50; 16]),
                reference.clone().into(),
                9,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 2).await.unwrap();

        assert_eq!(report.abandoned_branding_preparations, 1);
        assert_eq!(report.removed_branding_orphans, 1);
        assert_eq!(report.completed_branding_releases, 1);
        assert!(blobs.list_room_branding_pins().await.unwrap().is_empty());
        let record = app
            .store()
            .room_branding()
            .get(reference.branding_id)
            .unwrap()
            .unwrap();
        assert!(record.pin_owners.is_empty());
        assert_eq!(record.release_intents.len(), 1);
        assert_eq!(record.release_intents[0].requested_at_ms, 9);
        assert_eq!(record.release_intents[0].completed_at_ms, Some(9));
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn abandoned_preparations_restart_once_and_chain_record_revisions() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("abandoned-replay-blobs"))
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(test_png()).unwrap();
        let reference = avatar.reference().clone();
        blobs.import_pinned_room_branding(&avatar).await.unwrap();
        let app_path = directory.path().join("abandoned-replay-app");
        let app = HubApp::open(Some(&app_path)).unwrap();
        let first = hub_store::RoomBrandingPreparationId::from_bytes([51; 16]);
        let (record, _) = app
            .store()
            .room_branding()
            .prepare(None, first, reference.clone().into(), 3)
            .unwrap();
        app.store()
            .room_branding()
            .prepare(
                Some(record.revision),
                hub_store::RoomBrandingPreparationId::from_bytes([52; 16]),
                reference.clone().into(),
                7,
            )
            .unwrap();
        drop(app);
        let restarted = HubApp::open(Some(&app_path)).unwrap();

        let report = reconcile_content_pins(&restarted, &blobs, 4).await.unwrap();

        assert_eq!(report.abandoned_branding_preparations, 2);
        assert_eq!(report.completed_branding_releases, 2);
        let record = restarted
            .store()
            .room_branding()
            .get(reference.branding_id)
            .unwrap()
            .unwrap();
        assert_eq!(record.release_intents.len(), 2);
        assert_ne!(
            record.release_intents[0].intent_id,
            record.release_intents[1].intent_id
        );
        assert!(
            record.release_intents.iter().all(|intent| intent
                .intent_id
                .as_bytes()
                .iter()
                .any(|byte| *byte != 0))
        );
        assert!(
            record
                .release_intents
                .iter()
                .any(|intent| intent.requested_at_ms == 4)
        );
        assert!(
            record
                .release_intents
                .iter()
                .any(|intent| intent.requested_at_ms == 7)
        );

        let replay = reconcile_content_pins(&restarted, &blobs, 8).await.unwrap();

        assert_eq!(replay.abandoned_branding_preparations, 0);
        assert_eq!(replay.completed_branding_releases, 0);
        assert!(blobs.list_room_branding_pins().await.unwrap().is_empty());
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn release_pending_branding_removes_tag_before_completing_intent() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("branding-release-blobs"))
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(test_png()).unwrap();
        let reference = avatar.reference().clone();
        blobs.import_pinned_room_branding(&avatar).await.unwrap();
        let app = HubApp::open(Some(&directory.path().join("branding-release-app"))).unwrap();
        let preparation = hub_store::RoomBrandingPreparationId::from_bytes([32; 16]);
        app.store()
            .room_branding()
            .prepare(None, preparation, reference.clone().into(), 1)
            .unwrap();
        let owner = hub_store::RoomBrandingPinOwner {
            room_id: hub_core::ids::RoomId::from_bytes([33; 32]),
            accepted_room_revision: 2,
            promoted_at_ms: 2,
        };
        app.store()
            .room_branding()
            .promote(reference.branding_id, 1, preparation, owner, 2)
            .unwrap();
        app.store()
            .room_branding()
            .schedule_pin_owner_release(
                reference.branding_id,
                2,
                &owner,
                hub_store::RoomBrandingReleaseIntentId::from_bytes([34; 16]),
                3,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 4).await.unwrap();

        assert_eq!(report.removed_branding_orphans, 1);
        assert_eq!(report.completed_branding_releases, 1);
        assert!(blobs.list_room_branding_pins().await.unwrap().is_empty());
        assert!(
            app.store()
                .room_branding()
                .pending_releases(1)
                .unwrap()
                .is_empty()
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn removed_tag_completes_multiple_pending_releases_idempotently() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("branding-replay-blobs"))
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(test_png()).unwrap();
        let reference = avatar.reference().clone();
        blobs.import_pinned_room_branding(&avatar).await.unwrap();
        let app = HubApp::open(Some(&directory.path().join("branding-replay-app"))).unwrap();
        let first_preparation = hub_store::RoomBrandingPreparationId::from_bytes([45; 16]);
        let (record, _) = app
            .store()
            .room_branding()
            .prepare(None, first_preparation, reference.clone().into(), 1)
            .unwrap();
        let second_preparation = hub_store::RoomBrandingPreparationId::from_bytes([46; 16]);
        let (record, _) = app
            .store()
            .room_branding()
            .prepare(
                Some(record.revision),
                second_preparation,
                reference.clone().into(),
                2,
            )
            .unwrap();
        let (record, _) = app
            .store()
            .room_branding()
            .schedule_preparation_release(
                reference.branding_id,
                record.revision,
                first_preparation,
                hub_store::RoomBrandingReleaseIntentId::from_bytes([47; 16]),
                3,
            )
            .unwrap();
        app.store()
            .room_branding()
            .schedule_preparation_release(
                reference.branding_id,
                record.revision,
                second_preparation,
                hub_store::RoomBrandingReleaseIntentId::from_bytes([48; 16]),
                4,
            )
            .unwrap();
        assert!(
            blobs
                .remove_room_branding_pin_if_hash(RoomBrandingPin {
                    branding_id: reference.branding_id,
                    hash: reference.blob_hash,
                })
                .await
                .unwrap()
        );

        let report = reconcile_content_pins(&app, &blobs, 5).await.unwrap();

        assert_eq!(report.removed_branding_orphans, 0);
        assert_eq!(report.completed_branding_releases, 2);
        assert!(
            app.store()
                .room_branding()
                .pending_releases(2)
                .unwrap()
                .is_empty()
        );
        let replay = reconcile_content_pins(&app, &blobs, 6).await.unwrap();
        assert_eq!(replay.completed_branding_releases, 0);
        assert!(blobs.list_room_branding_pins().await.unwrap().is_empty());
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn displaced_branding_owner_release_keeps_tag_for_other_live_owner() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("shared-owner-blobs"))
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(test_png()).unwrap();
        let reference = avatar.reference().clone();
        blobs.import_pinned_room_branding(&avatar).await.unwrap();
        let app = HubApp::open(Some(&directory.path().join("shared-owner-app"))).unwrap();
        let first_preparation = hub_store::RoomBrandingPreparationId::from_bytes([38; 16]);
        let (record, _) = app
            .store()
            .room_branding()
            .prepare(None, first_preparation, reference.clone().into(), 1)
            .unwrap();
        let first_owner = hub_store::RoomBrandingPinOwner {
            room_id: hub_core::ids::RoomId::from_bytes([39; 32]),
            accepted_room_revision: 2,
            promoted_at_ms: 2,
        };
        let (record, _) = app
            .store()
            .room_branding()
            .promote(
                reference.branding_id,
                record.revision,
                first_preparation,
                first_owner,
                2,
            )
            .unwrap();
        let second_preparation = hub_store::RoomBrandingPreparationId::from_bytes([40; 16]);
        let (record, _) = app
            .store()
            .room_branding()
            .prepare(
                Some(record.revision),
                second_preparation,
                reference.clone().into(),
                3,
            )
            .unwrap();
        let second_owner = hub_store::RoomBrandingPinOwner {
            room_id: hub_core::ids::RoomId::from_bytes([41; 32]),
            accepted_room_revision: 3,
            promoted_at_ms: 4,
        };
        let (record, _) = app
            .store()
            .room_branding()
            .promote(
                reference.branding_id,
                record.revision,
                second_preparation,
                second_owner,
                4,
            )
            .unwrap();
        app.store()
            .room_branding()
            .schedule_pin_owner_release(
                reference.branding_id,
                record.revision,
                &first_owner,
                hub_store::RoomBrandingReleaseIntentId::from_bytes([42; 16]),
                5,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 6).await.unwrap();

        assert_eq!(report.retained_branding_pins, 1);
        assert_eq!(report.removed_branding_orphans, 0);
        assert_eq!(report.completed_branding_releases, 1);
        assert_eq!(blobs.list_room_branding_pins().await.unwrap().len(), 1);
        let record = app
            .store()
            .room_branding()
            .get(reference.branding_id)
            .unwrap()
            .unwrap();
        assert_eq!(record.pin_owners, [second_owner]);
        assert!(
            app.store()
                .room_branding()
                .pending_releases(1)
                .unwrap()
                .is_empty()
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn interrupted_branding_import_never_becomes_content_quarantine() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("branding-orphan-blobs"))
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(test_png()).unwrap();
        let reference = avatar.reference().clone();
        blobs.import_pinned_room_branding(&avatar).await.unwrap();
        let app = HubApp::open(Some(&directory.path().join("branding-orphan-app"))).unwrap();

        let report = reconcile_content_pins(&app, &blobs, 5).await.unwrap();

        assert_eq!(report.removed_branding_orphans, 1);
        assert_eq!(report.admitted_unowned_blobs, 1);
        assert!(app.store().content_pins().list().unwrap().is_empty());
        assert!(
            app.store()
                .physical_blobs()
                .get(PhysicalBlobKey::from_bytes(*reference.blob_hash.as_bytes()))
                .unwrap()
                .unwrap()
                .eligible_after_ms
                .is_some()
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn shared_content_and_branding_hash_retains_both_namespaces_once() {
        let directory = tempfile::tempdir().unwrap();
        let encoded = test_png();
        let source = directory.path().join("shared.png");
        std::fs::write(&source, &encoded).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("shared-blobs"))
            .await
            .unwrap();
        let content_id = ContentId::from_bytes([35; 32]);
        let content = blobs
            .import_pinned_ciphertext(&source, content_id)
            .await
            .unwrap();
        let avatar = hub_net::validate_room_avatar(encoded).unwrap();
        let reference = avatar.reference().clone();
        blobs.import_pinned_room_branding(&avatar).await.unwrap();
        assert_eq!(
            content.hash.as_bytes(),
            reference.blob_hash.as_bytes(),
            "same bytes must share one physical hash"
        );
        let app = HubApp::open(Some(&directory.path().join("shared-app"))).unwrap();
        app.store()
            .content_pins()
            .add_reference(
                content_id,
                content.hash,
                content.ciphertext_size,
                hub_store::ContentPinReference {
                    owner_id: hub_store::ContentPinOwnerId::from_bytes([36; 16]),
                    reason: hub_store::ContentPinReason::User,
                    created_at_ms: 1,
                    expires_at_ms: None,
                    retain_until_ms: 1,
                },
                1,
            )
            .unwrap();
        promote_branding(
            &app,
            reference.clone(),
            hub_store::RoomBrandingPreparationId::from_bytes([37; 16]),
            hub_core::ids::RoomId::from_bytes([38; 32]),
            1,
            2,
        );

        let report = reconcile_content_pins(&app, &blobs, 3).await.unwrap();

        assert_eq!(report.retained_pins, 1);
        assert_eq!(report.retained_branding_pins, 1);
        assert_eq!(report.removed_orphans, 0);
        assert_eq!(report.removed_branding_orphans, 0);
        assert_eq!(report.admitted_unowned_blobs, 0);
        assert_eq!(blobs.list_content_pins().await.unwrap().len(), 1);
        assert_eq!(blobs.list_room_branding_pins().await.unwrap().len(), 1);
        assert!(
            app.store()
                .physical_blobs()
                .get(PhysicalBlobKey::from_bytes(*content.hash.as_bytes()))
                .unwrap()
                .is_some()
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn expired_reference_does_not_authorize_persistent_tag() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("ciphertext.bin");
        std::fs::write(&source, [7_u8; 32]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
            .await
            .unwrap();
        let content_id = ContentId::from_bytes([8; 32]);
        let stored = blobs
            .import_pinned_ciphertext(&source, content_id)
            .await
            .unwrap();
        let app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
        app.store()
            .content_pins()
            .add_reference(
                content_id,
                stored.hash,
                stored.ciphertext_size,
                hub_store::ContentPinReference {
                    owner_id: hub_store::ContentPinOwnerId::from_bytes([9; 16]),
                    reason: hub_store::ContentPinReason::User,
                    created_at_ms: 1,
                    expires_at_ms: Some(2),
                    retain_until_ms: 1,
                },
                1,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 2).await.unwrap();

        assert_eq!(report.retained_pins, 0);
        assert_eq!(report.removed_orphans, 1);
        let pin = app.store().content_pins().get(content_id).unwrap().unwrap();
        assert!(pin.references.is_empty());
        assert!(pin.eligible_after_ms.is_some());
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn orphan_tag_becomes_durable_grace_bound_gc_candidate() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("orphan.bin");
        std::fs::write(&source, [10_u8; 32]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("orphan-blobs"))
            .await
            .unwrap();
        let original_id = ContentId::from_bytes([11; 32]);
        let stored = blobs
            .import_pinned_ciphertext(&source, original_id)
            .await
            .unwrap();
        let app = HubApp::open(Some(&directory.path().join("orphan-app"))).unwrap();

        let report = reconcile_content_pins(&app, &blobs, 100).await.unwrap();

        assert_eq!(report.removed_orphans, 1);
        assert!(app.store().content_pins().list().unwrap().is_empty());
        let physical = app
            .store()
            .physical_blobs()
            .get(PhysicalBlobKey::from_bytes(*stored.hash.as_bytes()))
            .unwrap()
            .unwrap();
        let eligible_at_ms = physical.eligible_after_ms.unwrap();
        crate::collect_next_content_gc(&app, &blobs, eligible_at_ms)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            blobs.ciphertext_status(stored.hash).await.unwrap(),
            CiphertextBlobStatus::Missing
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn untagged_blob_becomes_durable_grace_bound_gc_candidate() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("untagged.bin");
        std::fs::write(&source, [12_u8; 32]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("untagged-blobs"))
            .await
            .unwrap();
        let original_id = ContentId::from_bytes([13; 32]);
        let stored = blobs
            .import_pinned_ciphertext(&source, original_id)
            .await
            .unwrap();
        assert!(blobs.unpin(original_id).await.unwrap());
        let app = HubApp::open(Some(&directory.path().join("untagged-app"))).unwrap();

        let report = reconcile_content_pins(&app, &blobs, 200).await.unwrap();

        assert_eq!(report.scanned_pins, 0);
        assert!(app.store().content_pins().list().unwrap().is_empty());
        let physical = app
            .store()
            .physical_blobs()
            .get(PhysicalBlobKey::from_bytes(*stored.hash.as_bytes()))
            .unwrap()
            .unwrap();
        assert_eq!(
            physical.eligible_after_ms,
            Some(200 + hub_store::PHYSICAL_BLOB_GC_GRACE_MS)
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn alias_tag_does_not_duplicate_hash_ownership() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("alias.bin");
        std::fs::write(&source, [18_u8; 32]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("alias-blobs"))
            .await
            .unwrap();
        let owned_id = ContentId::from_bytes([19; 32]);
        let alias_id = ContentId::from_bytes([20; 32]);
        let owned = blobs
            .import_pinned_ciphertext(&source, owned_id)
            .await
            .unwrap();
        let alias = blobs
            .import_pinned_ciphertext(&source, alias_id)
            .await
            .unwrap();
        assert_eq!(alias.hash, owned.hash);
        let app = HubApp::open(Some(&directory.path().join("alias-app"))).unwrap();
        app.store()
            .content_pins()
            .add_reference(
                owned_id,
                owned.hash,
                owned.ciphertext_size,
                hub_store::ContentPinReference {
                    owner_id: hub_store::ContentPinOwnerId::from_bytes([21; 16]),
                    reason: hub_store::ContentPinReason::User,
                    created_at_ms: 1,
                    expires_at_ms: None,
                    retain_until_ms: 1,
                },
                1,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 200).await.unwrap();

        assert_eq!(report.removed_orphans, 1);
        assert_eq!(app.store().content_pins().list().unwrap().len(), 1);
        assert_eq!(blobs.list_content_pins().await.unwrap().len(), 1);
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn saturated_quarantine_defers_untracked_blob_without_blocking_startup() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(&directory.path().join("saturated-app"))).unwrap();
        for index in 1..=hub_store::CONTENT_QUARANTINE_RECORD_RESERVE as u16 {
            let mut content_bytes = [0_u8; 32];
            content_bytes[..2].copy_from_slice(&index.to_le_bytes());
            let mut hash_bytes = [0_u8; 32];
            hash_bytes[..2].copy_from_slice(&index.to_be_bytes());
            app.store()
                .content_pins()
                .quarantine_orphan(
                    ContentId::from_bytes(content_bytes),
                    CiphertextBlobHash::from_bytes(hash_bytes),
                    1,
                    200,
                )
                .unwrap();
        }
        let blobs = FilesystemBlobStore::load(directory.path().join("saturated-blobs"))
            .await
            .unwrap();
        let source = directory.path().join("deferred.bin");
        std::fs::write(&source, [22_u8; 32]).unwrap();
        let deferred_id = ContentId::from_bytes([23; 32]);
        let deferred = blobs
            .import_pinned_ciphertext(&source, deferred_id)
            .await
            .unwrap();
        assert!(blobs.unpin(deferred_id).await.unwrap());

        reconcile_content_pins(&app, &blobs, 200).await.unwrap();

        assert_eq!(
            app.store().content_pins().list().unwrap().len(),
            hub_store::CONTENT_QUARANTINE_RECORD_RESERVE
        );
        assert_eq!(
            blobs.ciphertext_status(deferred.hash).await.unwrap(),
            CiphertextBlobStatus::Complete { size: 32 }
        );
        blobs.shutdown().await.unwrap();
    }

    #[test]
    fn durable_pin_requires_complete_exact_size_blob() {
        let content_id = ContentId::from_bytes([7; 32]);
        assert!(
            validate_pinned_blob_status(
                content_id,
                10,
                CiphertextBlobStatus::Complete { size: 10 }
            )
            .is_ok()
        );
        assert!(matches!(
            validate_pinned_blob_status(
                content_id,
                10,
                CiphertextBlobStatus::Complete { size: 9 }
            ),
            Err(ContentPinReconciliationError::PinnedBlobSizeMismatch(id)) if id == content_id
        ));
        for status in [
            CiphertextBlobStatus::Missing,
            CiphertextBlobStatus::Partial { size: Some(10) },
        ] {
            assert!(matches!(
                validate_pinned_blob_status(content_id, 10, status),
                Err(ContentPinReconciliationError::PinnedBlobIncomplete(id)) if id == content_id
            ));
        }
    }

    fn test_png() -> Vec<u8> {
        test_png_with_pixel(0)
    }

    fn test_png_with_pixel(pixel: u8) -> Vec<u8> {
        let mut encoded = Vec::new();
        PngEncoder::new(&mut encoded)
            .write_image(&[pixel; 24], 2, 3, ExtendedColorType::Rgba8)
            .unwrap();
        encoded
    }
}
