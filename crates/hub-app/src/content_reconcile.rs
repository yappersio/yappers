use crate::HubApp;
use hub_core::ids::ContentId;
use hub_net::{CiphertextBlobStatus, ContentPin, FilesystemBlobStore};
use hub_store::PhysicalBlobKey;
use std::sync::{Arc, Weak};
use tokio_util::sync::CancellationToken;
mod worker;
/// F7: how often the worker retries condemned-hash collection while rows remain.
const CONDEMNED_COLLECTION_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentPinReconciliationReport {
    pub scanned_pins: usize,
    pub retained_pins: usize,
    pub removed_orphans: usize,
    pub admitted_unowned_blobs: usize,
    /// SW-22: durable pins whose blob-store pin was missing or named another
    /// blob while their own blob was complete: pinned again.
    pub repinned: usize,
    /// SW-22: durable pins whose blob was missing, partial or of another
    /// size: their references dropped, so the content shows as not held and
    /// a fetch can bring it back.
    pub dropped_unbacked: usize,
    /// Repairs that failed; the pass goes on and the next start tries again.
    pub unrepaired: usize,
}

/// Explicit repair: drains the same cursor-based pages as the background worker, yielding
/// between pages. Startup does not call this full-pass convenience API.
pub async fn reconcile_content_pins(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
) -> Result<ContentPinReconciliationReport, ContentPinReconciliationError> {
    let _owner = app.content_reconciliation_owner.lock().await;
    crate::run_store_work(|| app.store().content_pins().request_content_pin_audit())?;
    let mut state = worker::PageState::default();
    let mut total = ContentPinReconciliationReport::default();
    loop {
        let page = worker::run_page(app, blobs, now_ms, &mut state).await?;
        total.add(page.report);
        if !page.more || page.report.unrepaired > 0 || page.deferred {
            break;
        }
        tokio::task::yield_now().await;
    }
    Ok(total)
}
impl ContentPinReconciliationReport {
    fn add(&mut self, other: Self) {
        self.scanned_pins += other.scanned_pins;
        self.retained_pins += other.retained_pins;
        self.removed_orphans += other.removed_orphans;
        self.admitted_unowned_blobs += other.admitted_unowned_blobs;
        self.repinned += other.repinned;
        self.dropped_unbacked += other.dropped_unbacked;
        self.unrepaired += other.unrepaired;
    }
}
struct PinObserver(Weak<HubApp>);
impl std::fmt::Debug for PinObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApplicationPinJournal")
    }
}
impl hub_net::ContentPinMutationObserver for PinObserver {
    fn will_change(&self, pin: ContentPin) -> Result<(), String> {
        let app = self
            .0
            .upgrade()
            .ok_or_else(|| "content storage owner ended".to_owned())?;
        crate::run_store_work(|| {
            app.store()
                .content_pins()
                .record_blob_pin_transition(pin.content_id, pin.hash)
        })
        .map_err(|error| error.to_string())?;
        app.content_reconciliation_wake.notify_one();
        Ok(())
    }
    fn will_change_scoped(&self, pin: hub_net::ScopedAttachmentPin) -> Result<(), String> {
        let app = self
            .0
            .upgrade()
            .ok_or_else(|| "content owner ended".to_owned())?;
        crate::run_store_work(|| {
            app.store()
                .content_pins()
                .record_scoped_pin_transition(pin.content_id, pin.hash)
        })
        .map_err(|e| e.to_string())?;
        app.content_reconciliation_wake.notify_one();
        Ok(())
    }
    fn scoped_changed(
        &self,
        pin: hub_net::ScopedAttachmentPin,
        size: Option<u64>,
    ) -> Result<(), String> {
        let app = self
            .0
            .upgrade()
            .ok_or_else(|| "content owner ended".to_owned())?;
        crate::run_store_work(|| {
            app.store()
                .content_pins()
                .record_scoped_pin_result(pin.content_id, pin.hash, size)
        })
        .map_err(|e| e.to_string())
    }
}
pub(crate) fn observe_pin_changes(app: &Arc<HubApp>, blobs: &FilesystemBlobStore) {
    blobs.observe_content_pin_mutations(Arc::new(PinObserver(Arc::downgrade(app))));
}
/// D8: requests the durable DM pin repair marker once, at start. Returns the local account
/// whose pages remain, or `None` when there is no identity.
async fn request_dm_pin_repair_at_start(
    app: &Arc<HubApp>,
) -> Result<Option<hub_core::ids::AccountId>, ContentPinReconciliationError> {
    let Some(identity) = app
        .store()
        .local_identity()
        .map_err(|_| ContentPinReconciliationError::Worker)?
    else {
        return Ok(None);
    };
    let account = identity.account_id();
    let app = Arc::clone(app);
    tokio::task::spawn_blocking(move || {
        app.store()
            .content_pins()
            .request_dm_pin_repair(account)
            .map_err(|_| ContentPinReconciliationError::Worker)
    })
    .await
    .map_err(|_| ContentPinReconciliationError::Worker)??;
    Ok(Some(account))
}

/// One bounded DM pin repair page. It never requests the repair marker again; that would make
/// every page claim another one and the scan could never report done.
async fn repair_dm_pins_page(
    app: &Arc<HubApp>,
    account: hub_core::ids::AccountId,
) -> Result<bool, ContentPinReconciliationError> {
    let app = Arc::clone(app);
    tokio::task::spawn_blocking(move || {
        crate::dm_pin_reconciliation::repair_page(&app, account)
            .map_err(|_| ContentPinReconciliationError::Worker)
    })
    .await
    .map_err(|_| ContentPinReconciliationError::Worker)?
}

/// Owns background consistency work independently of whether the account network is enabled.
/// Dropping or shutting it down cancels the current bounded page and preserves its dirty rows.
pub struct ContentPinReconciliationRuntime {
    cancel: CancellationToken,
    join: Option<tokio::task::JoinHandle<()>>,
    degraded: Arc<std::sync::atomic::AtomicBool>,
}
impl ContentPinReconciliationRuntime {
    pub fn spawn(
        app: Arc<HubApp>,
        blobs: FilesystemBlobStore,
    ) -> Result<Self, ContentPinReconciliationError> {
        observe_pin_changes(&app, &blobs);
        crate::run_store_work(|| {
            app.store()
                .content_pins()
                .begin_reconciliation_session(blobs.was_clean_start())
        })?;
        let cancel = CancellationToken::new();
        let cancelled = cancel.clone();
        let degraded = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_degraded = Arc::clone(&degraded);
        let join = tokio::spawn(async move {
            // F7: condemned ciphertext is collected before the ordinary pages, then retried
            // every ten minutes while a condemned row remains.
            if let Err(error) = blobs.collect_condemned_blobs().await {
                tracing::warn!(
                    ?error,
                    "content store: condemned blobs stay for the next collection retry"
                );
            }
            let mut next_condemned_collection =
                tokio::time::Instant::now() + CONDEMNED_COLLECTION_INTERVAL;
            let mut state = worker::PageState::default();
            let mut dm_repair_account = match request_dm_pin_repair_at_start(&app).await {
                Ok(account) => account,
                Err(error) => {
                    tracing::warn!(?error, "DM pin repair scan deferred");
                    None
                }
            };
            let mut last_publish = tokio::time::Instant::now();
            let mut changed = false;
            loop {
                if cancelled.is_cancelled() {
                    return;
                }
                if tokio::time::Instant::now() >= next_condemned_collection {
                    next_condemned_collection =
                        tokio::time::Instant::now() + CONDEMNED_COLLECTION_INTERVAL;
                    match blobs.has_condemned_blobs().await {
                        Ok(true) => {
                            if let Err(error) = blobs.collect_condemned_blobs().await {
                                tracing::warn!(
                                    ?error,
                                    "content store: condemned blobs stay for the next collection retry"
                                );
                            }
                        }
                        Ok(false) => {}
                        Err(error) => {
                            tracing::warn!(
                                ?error,
                                "content store: condemned blob rows could not be read"
                            );
                        }
                    }
                }
                // D8: one bounded repair page per turn, so content reconciliation always runs
                // too. The request above already named the durable repair marker once.
                if let Some(account) = dm_repair_account {
                    match repair_dm_pins_page(&app, account).await {
                        Ok(more) => {
                            if !more {
                                dm_repair_account = None;
                            }
                        }
                        Err(error) => {
                            tracing::warn!(?error, "DM pin repair scan deferred");
                            dm_repair_account = None;
                        }
                    }
                }
                let dm_repair_more = dm_repair_account.is_some();
                // One bounded page of the Yapp data cleanup when a pass is due: at start, once
                // a day, and after a message stopped showing.
                let yapp_cleanup_more = crate::scoped_room::yapp_cleanup::run_due(
                    &app,
                    hub_core::time::unix_now_ms_saturating(),
                );
                let result = async {
                    let _owner = app.content_reconciliation_owner.lock().await;
                    let now = hub_core::time::unix_now_ms()
                        .map_err(|_| ContentPinReconciliationError::ClockUnavailable)?;
                    worker::run_page(&app, &blobs, now, &mut state).await
                };
                let page = tokio::select! { ()=cancelled.cancelled()=>return, page=result=>page };
                let (more, pause) = match page {
                    Ok(page) => {
                        changed |= page.report.retained_pins
                            + page.report.removed_orphans
                            + page.report.dropped_unbacked
                            > 0;
                        if page.report.unrepaired > 0 {
                            tracing::warn!(
                                unrepaired = page.report.unrepaired,
                                "content pin consistency page deferred"
                            );
                        }
                        if page.report.unrepaired > 0 {
                            worker_degraded.store(true, std::sync::atomic::Ordering::Release);
                        } else if !page.more {
                            worker_degraded.store(false, std::sync::atomic::Ordering::Release);
                        }
                        (page.more, page.deferred || page.report.unrepaired > 0)
                    }
                    Err(error) => {
                        worker_degraded.store(true, std::sync::atomic::Ordering::Release);
                        tracing::warn!(?error, "content pin consistency page failed");
                        (true, true)
                    }
                };
                if changed
                    && (!more || last_publish.elapsed() >= std::time::Duration::from_millis(500))
                {
                    if let Ok(Some(identity)) = app.store().local_identity() {
                        let _ = app.publish_state_invalidation(
                            identity.account_id(),
                            [
                                crate::StateInvalidationScope::DmHistory,
                                crate::StateInvalidationScope::Activity,
                            ],
                        );
                    }
                    changed = false;
                    last_publish = tokio::time::Instant::now();
                }
                let delay = if (more || dm_repair_more || yapp_cleanup_more) && !pause {
                    std::time::Duration::from_millis(1)
                } else {
                    std::time::Duration::from_secs(1)
                };
                tokio::select! { ()=cancelled.cancelled()=>return, ()=app.content_reconciliation_wake.notified()=>{}, ()=tokio::time::sleep(delay)=>{} }
            }
        });
        Ok(Self {
            cancel,
            join: Some(join),
            degraded,
        })
    }
    pub fn degraded(&self) -> bool {
        self.degraded.load(std::sync::atomic::Ordering::Acquire)
    }

    pub async fn shutdown(mut self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        if let Some(join) = self.join.take() {
            join.await?;
        }
        Ok(())
    }
}
impl Drop for ContentPinReconciliationRuntime {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Called after a successful import/download while its process pin-operation guard is held.
pub(crate) async fn confirm_content_pin(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    content: ContentId,
    hash: hub_core::ids::CiphertextBlobHash,
    size: u64,
    now_ms: u64,
) -> Result<bool, hub_net::BlobStoreError> {
    let checked = blobs.checked_ciphertext(hash).await?;
    let record = crate::run_store_work(|| app.store().content_pins().get(content))
        .map_err(|_| hub_net::BlobStoreError::ContentPinChanged(content))?;
    let Some(record) = record else {
        return Ok(false);
    };
    blobs
        .confirm_checked_content_pin(
            ContentPin {
                content_id: content,
                hash,
            },
            size,
            &checked,
            || {
                crate::run_store_work(|| {
                    app.store().content_pins().confirm_content_pin(
                        content,
                        record.revision,
                        hash,
                        size,
                        now_ms,
                    )
                })
            },
        )
        .await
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
    #[error("content pin status worker failed")]
    Worker,
    #[error("content pin status check timed out")]
    StatusTimeout,
    #[error("system clock is unavailable for content reconciliation")]
    ClockUnavailable,
    #[error("content pin list contains a duplicate content id")]
    DuplicatePin,
    #[error("durable pin references missing or partial Iroh ciphertext: {0:?}")]
    PinnedBlobIncomplete(ContentId),
    #[error("durable pin and complete Iroh ciphertext size disagree: {0:?}")]
    PinnedBlobSizeMismatch(ContentId),
    #[error(transparent)]
    BlobStore(#[from] hub_net::BlobStoreError),
    #[error(transparent)]
    ContentPin(#[from] hub_store::ContentPinStoreError),
    #[error(transparent)]
    PhysicalBlob(#[from] hub_store::PhysicalBlobStoreError),
    #[error(transparent)]
    ContentGc(#[from] crate::ContentGcError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::ids::CiphertextBlobHash;

    #[tokio::test]
    async fn expired_unowned_partial_is_accounted_and_collected_after_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("payload");
        std::fs::write(&path, vec![17; 128 * 1024]).unwrap();
        let source = FilesystemBlobStore::load(directory.path().join("source"))
            .await
            .unwrap();
        let stored = source
            .import_pinned_ciphertext(&path, ContentId::from_bytes([233; 32]))
            .await
            .unwrap();
        let root = directory.path().join("partial");
        let blobs = FilesystemBlobStore::load(&root).await.unwrap();
        blobs
            .import_partial_for_test(&source, stored.hash, stored.ciphertext_size)
            .await
            .unwrap();
        assert!(matches!(
            blobs.ciphertext_status(stored.hash).await.unwrap(),
            CiphertextBlobStatus::Partial { .. }
        ));
        blobs.shutdown().await.unwrap();
        let blobs = FilesystemBlobStore::load(&root).await.unwrap();
        let app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
        let now = hub_core::time::unix_now_ms_saturating();
        reconcile_content_pins(&app, &blobs, now).await.unwrap();
        let key = PhysicalBlobKey::from_bytes(*stored.hash.as_bytes());
        assert!(
            app.store().physical_blobs().get(key).unwrap().is_none(),
            "live resume retains its journal lease"
        );
        blobs.expire_download_for_test(stored.hash).await.unwrap();
        reconcile_content_pins(&app, &blobs, now).await.unwrap();
        let record = app.store().physical_blobs().get(key).unwrap().unwrap();
        assert_eq!(record.exact_bytes, stored.ciphertext_size);
        crate::collect_next_content_gc(&app, &blobs, record.eligible_after_ms.unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            blobs.ciphertext_status(stored.hash).await.unwrap(),
            CiphertextBlobStatus::Missing
        );
        blobs.shutdown().await.unwrap();
        source.shutdown().await.unwrap();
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

    fn reference(owner: u8) -> hub_store::ContentPinReference {
        hub_store::ContentPinReference {
            owner_id: hub_store::ContentPinOwnerId::from_bytes([owner; 16]),
            reason: hub_store::ContentPinReason::User,
            created_at_ms: 1,
            expires_at_ms: None,
            retain_until_ms: 1,
        }
    }

    /// SW-22: a crash between the durable pin record and the blob store's own
    /// pin left the record alone. The blob is complete, so the pass pins it
    /// again instead of failing (which kept content storage, and with it the
    /// network, from starting on every restart).
    #[tokio::test]
    async fn a_durable_pin_without_its_blob_store_pin_is_pinned_again() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("lost-pin.bin");
        std::fs::write(&source, [30_u8; 64]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("lost-pin-blobs"))
            .await
            .unwrap();
        let content_id = ContentId::from_bytes([31; 32]);
        let stored = blobs
            .import_pinned_ciphertext(&source, content_id)
            .await
            .unwrap();
        let app = HubApp::open(Some(&directory.path().join("lost-pin-app"))).unwrap();
        app.store()
            .content_pins()
            .add_reference(
                content_id,
                stored.hash,
                stored.ciphertext_size,
                reference(32),
                1,
            )
            .unwrap();
        // The crash: the blob-store pin is gone, the blob is still complete.
        assert!(blobs.unpin(content_id).await.unwrap());

        let report = reconcile_content_pins(&app, &blobs, 100)
            .await
            .unwrap_or_else(|error| panic!("reconciliation stopped: {error:?}"));

        assert_eq!((report.repinned, report.dropped_unbacked), (1, 0));
        assert_eq!(report.retained_pins, 1);
        assert_eq!(
            blobs.list_content_pins().await.unwrap(),
            vec![ContentPin {
                content_id,
                hash: stored.hash
            }]
        );
        let record = app.store().content_pins().get(content_id).unwrap().unwrap();
        assert!(record.has_live_reference(100));
        // And the next pass finds nothing to repair.
        let again = reconcile_content_pins(&app, &blobs, 101).await.unwrap();
        assert_eq!((again.repinned, again.dropped_unbacked), (0, 0));
        blobs.shutdown().await.unwrap();
    }

    /// F7: a pin whose hash stays condemned has no blob behind it. Reconciliation skips it
    /// and goes on to keep what is healthy, without failing the page.
    #[tokio::test]
    async fn reconciliation_progresses_past_a_hash_that_stays_condemned() {
        fn data_file(directory: &std::path::Path) -> Option<std::path::PathBuf> {
            for entry in std::fs::read_dir(directory).ok()? {
                let path = entry.ok()?.path();
                if path.is_dir() {
                    if let Some(found) = data_file(&path) {
                        return Some(found);
                    }
                } else if path
                    .extension()
                    .is_some_and(|extension| extension == "data")
                {
                    return Some(path);
                }
            }
            None
        }

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("condemned-blobs");
        let source = directory.path().join("condemned.bin");
        std::fs::write(&source, vec![4_u8; 64 * 1024]).unwrap();
        let bad_id = ContentId::from_bytes([201; 32]);
        let app = HubApp::open(Some(&directory.path().join("condemned-app"))).unwrap();
        let blobs = FilesystemBlobStore::load(&root).await.unwrap();
        let bad = blobs
            .import_pinned_ciphertext(&source, bad_id)
            .await
            .unwrap();
        let data = data_file(&root).expect("the imported blob has a data file");
        blobs.close_unclean_for_test().await.unwrap();
        let mut bytes = std::fs::read(&data).unwrap();
        bytes[0] ^= 0xff;
        std::fs::write(&data, bytes).unwrap();

        let blobs = FilesystemBlobStore::load(&root).await.unwrap();
        app.store()
            .content_pins()
            .add_reference(bad_id, bad.hash, bad.ciphertext_size, reference(202), 1)
            .unwrap();
        let healthy_source = directory.path().join("healthy.bin");
        std::fs::write(&healthy_source, vec![5_u8; 64 * 1024]).unwrap();
        let healthy_id = ContentId::from_bytes([203; 32]);
        let healthy = blobs
            .import_pinned_ciphertext(&healthy_source, healthy_id)
            .await
            .unwrap();
        app.store()
            .content_pins()
            .add_reference(
                healthy_id,
                healthy.hash,
                healthy.ciphertext_size,
                reference(204),
                1,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 100)
            .await
            .unwrap_or_else(|error| panic!("reconciliation stopped: {error:?}"));

        assert_eq!(report.unrepaired, 0);
        assert_eq!(
            blobs.content_pin(healthy_id).await.unwrap(),
            Some(ContentPin {
                content_id: healthy_id,
                hash: healthy.hash
            })
        );
        assert!(
            app.store()
                .content_pins()
                .get(healthy_id)
                .unwrap()
                .unwrap()
                .has_live_reference(100)
        );
        blobs.shutdown().await.unwrap();
    }

    /// SW-22: a durable pin whose blob is gone (never imported, or a pin on a
    /// blob that is missing) cannot be repaired from this device: its
    /// references go, so the content shows as not held, and the pass goes on
    /// to keep what is healthy.
    #[tokio::test]
    async fn a_durable_pin_without_its_blob_is_dropped_and_the_rest_kept() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("unbacked-blobs"))
            .await
            .unwrap();
        let app = HubApp::open(Some(&directory.path().join("unbacked-app"))).unwrap();
        // A record whose blob never reached the blob store.
        let lost_id = ContentId::from_bytes([33; 32]);
        let lost_hash = CiphertextBlobHash::from_bytes([34; 32]);
        app.store()
            .content_pins()
            .add_reference(lost_id, lost_hash, 64, reference(35), 1)
            .unwrap();
        // A record whose blob-store pin names a blob that is not there.
        let dangling_id = ContentId::from_bytes([36; 32]);
        let dangling_hash = CiphertextBlobHash::from_bytes([37; 32]);
        app.store()
            .content_pins()
            .add_reference(dangling_id, dangling_hash, 64, reference(38), 1)
            .unwrap();
        blobs
            .restore_content_pin(dangling_id, dangling_hash)
            .await
            .unwrap();
        // And a healthy one.
        let source = directory.path().join("healthy.bin");
        std::fs::write(&source, [39_u8; 64]).unwrap();
        let healthy_id = ContentId::from_bytes([40; 32]);
        let healthy = blobs
            .import_pinned_ciphertext(&source, healthy_id)
            .await
            .unwrap();
        app.store()
            .content_pins()
            .add_reference(
                healthy_id,
                healthy.hash,
                healthy.ciphertext_size,
                reference(41),
                1,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 100)
            .await
            .unwrap_or_else(|error| panic!("reconciliation stopped: {error:?}"));

        assert_eq!((report.repinned, report.dropped_unbacked), (0, 2));
        assert_eq!(report.unrepaired, 0);
        for id in [lost_id, dangling_id] {
            let record = app.store().content_pins().get(id).unwrap().unwrap();
            assert!(!record.has_live_reference(100));
        }
        assert!(
            app.store()
                .content_pins()
                .get(healthy_id)
                .unwrap()
                .unwrap()
                .has_live_reference(100)
        );
        assert_eq!(
            blobs.list_content_pins().await.unwrap(),
            vec![ContentPin {
                content_id: healthy_id,
                hash: healthy.hash
            }]
        );
        let again = reconcile_content_pins(&app, &blobs, 101).await.unwrap();
        assert_eq!((again.repinned, again.dropped_unbacked), (0, 0));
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

    /// F1: the repair marker is requested once, every page makes progress, and the scan ends
    /// instead of re-requesting the marker and keeping the worker in `continue` forever.
    #[tokio::test]
    async fn the_dm_pin_repair_ends_and_reconciliation_runs() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("f1-dm-repair-ends");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let account = request_dm_pin_repair_at_start(&app)
            .await
            .unwrap()
            .expect("a created account has an identity");

        let mut pages = 0_u32;
        loop {
            pages += 1;
            assert!(pages < 1_000, "the repair scan must end");
            if !repair_dm_pins_page(&app, account).await.unwrap() {
                break;
            }
        }
        assert!(
            !repair_dm_pins_page(&app, account).await.unwrap(),
            "no page requests the repair marker again"
        );
    }
}

#[cfg(test)]
mod capacity_tests;
