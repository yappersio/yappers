use super::*;
use hub_core::ids::CiphertextBlobHash;
use hub_net::{CheckedCiphertext, CiphertextInventory};
use hub_store::{ContentPinAuditCursor, ContentPinRecord, ContentPinTransition};
use std::time::Duration;

const CONCURRENCY: usize = 8;
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
#[derive(Default)]
pub(super) struct PageState {
    inventory: Option<CiphertextInventory>,
    dirty_pin: Option<ContentId>,
    dirty_blob: Option<CiphertextBlobHash>,
}
pub(super) struct Page {
    pub(super) report: ContentPinReconciliationReport,
    pub(super) more: bool,
    pub(super) deferred: bool,
}
async fn check(
    blobs: FilesystemBlobStore,
    hash: CiphertextBlobHash,
) -> Result<CheckedCiphertext, ContentPinReconciliationError> {
    tokio::time::timeout(STATUS_TIMEOUT, blobs.checked_ciphertext(hash))
        .await
        .map_err(|_| ContentPinReconciliationError::StatusTimeout)?
        .map_err(Into::into)
}
fn current_verified(
    app: &HubApp,
    pin: ContentPin,
    now: u64,
) -> Result<bool, hub_store::ContentPinStoreError> {
    let Some(record) = app.store().content_pins().get(pin.content_id)? else {
        return Ok(false);
    };
    Ok(record.hash == pin.hash
        && record.has_live_reference(now)
        && app.store().content_pins().content_pin_verified(&record)?)
}
pub(super) async fn run_page(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now: u64,
    state: &mut PageState,
) -> Result<Page, ContentPinReconciliationError> {
    let mut page = Page {
        report: Default::default(),
        more: false,
        deferred: false,
    };
    // Interrupted collection owns a durable claim and refuses new file admission until
    // its bounded recovery completes. Messaging and unrelated files do not wait for it.
    let recovery = crate::recover_content_gc_claims(app, blobs, now).await?;
    page.report.unrepaired += recovery.failures.len();
    page.deferred |= !recovery.failures.is_empty();
    // P6-S4: the files deleted messages referenced leave this device's custody; the
    // first page after a start reads every room.
    if let Err(error) =
        crate::scoped_room::attachment_release::release_deleted_attachments(app, now).await
    {
        tracing::warn!(?error, "deleted attachment release deferred");
        page.report.unrepaired += 1;
    }
    // 2026-11-30 review: own uploads of replaced Space images whose
    // replacement has settled since leave this device's custody.
    crate::run_store_work(|| crate::scoped_room::release_settled_image_uploads(app, now));
    let (pins, next) = blobs.dirty_content_pin_page(state.dirty_pin).await?;
    state.dirty_pin = next;
    for pin in pins {
        if !blobs
            .acknowledge_verified_pin(pin, || {
                crate::run_store_work(|| current_verified(app, pin, now))
            })
            .await?
        {
            crate::run_store_work(|| {
                app.store()
                    .content_pins()
                    .enqueue_content_pin_check(pin.content_id, pin.hash)
            })?;
        }
    }
    let jobs = crate::run_store_work(|| app.store().content_pins().pending_pin_transitions())?;
    let mut entries = Vec::new();
    for job in &jobs {
        entries.push((
            job.clone(),
            crate::run_store_work(|| app.store().content_pins().get(job.content_id))?,
        ));
    }
    for group in entries.chunks(CONCURRENCY) {
        let mut tasks = tokio::task::JoinSet::new();
        for (job, record) in group.iter().cloned() {
            let hash = record.as_ref().map_or(job.hash, |record| record.hash);
            let blobs = blobs.clone();
            tasks.spawn(async move { (job, record, check(blobs, hash).await) });
        }
        while let Some(result) = tasks.join_next().await {
            let (job, record, checked) =
                result.map_err(|_| ContentPinReconciliationError::Worker)?;
            match checked {
                Ok(checked) => {
                    match apply_pin(app, blobs, now, &job, record.as_ref(), &checked, &mut page)
                        .await
                    {
                        Ok(()) => {}
                        Err(error) => {
                            tracing::warn!(?error, "pin consistency repair deferred");
                            page.report.unrepaired += 1;
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(?error, "pin status check deferred");
                    page.report.unrepaired += 1;
                }
            }
        }
    }
    if let Some(last) = jobs.last() {
        crate::run_store_work(|| {
            app.store()
                .content_pins()
                .advance_pin_transition_cursor(last.content_id)
        })?;
    }

    // Unowned/failed imports have a hash journal too. Already registered physical hashes
    // need no status call, whether a DM, scoped file or grace-bound orphan owns them.
    let (hashes, next) = blobs.dirty_blob_page(state.dirty_blob).await?;
    state.dirty_blob = next;
    for group in hashes.chunks(CONCURRENCY) {
        let mut tasks = tokio::task::JoinSet::new();
        for hash in group.iter().copied() {
            if blobs
                .download_lease(hash)
                .await?
                .is_some_and(|(_, until)| until > now)
            {
                page.deferred = true;
                continue;
            }
            if crate::run_store_work(|| {
                app.store()
                    .physical_blobs()
                    .get(PhysicalBlobKey::from_bytes(*hash.as_bytes()))
            })?
            .is_some()
            {
                blobs.acknowledge_blob_transition(hash).await?;
                continue;
            }
            let blobs = blobs.clone();
            tasks.spawn(async move { (hash, check(blobs, hash).await) });
        }
        while let Some(result) = tasks.join_next().await {
            let (hash, checked) = result.map_err(|_| ContentPinReconciliationError::Worker)?;
            match checked {
                Ok(checked) => {
                    let _operation = app.acquire_physical_blob_operation().await;
                    match admit_checked(app, hash, &checked, now) {
                        Ok(count) => {
                            page.report.admitted_unowned_blobs += count;
                            if matches!(checked.status(), CiphertextBlobStatus::Partial { .. })
                                && checked.expired_partial_bytes(now).is_none()
                            {
                                page.deferred = true;
                            } else {
                                blobs.acknowledge_blob_transition(hash).await?;
                            }
                        }
                        Err(error) => {
                            tracing::warn!(?error, "unowned blob admission deferred");
                            page.report.unrepaired += 1;
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(?error, "unowned blob check deferred");
                    page.report.unrepaired += 1;
                }
            }
        }
    }
    let scoped = crate::scoped_room::repair_scoped_pins_page(app, blobs)
        .await
        .map_err(|_| ContentPinReconciliationError::Worker)?;
    page.report.repinned += scoped.repaired;
    page.report.unrepaired += scoped.failed;
    advance_audit(app, blobs, now, state).await?;
    page.more = !crate::run_store_work(|| app.store().physical_blobs().claims(1))?.is_empty()
        || crate::run_store_work(|| app.store().content_pins().reconciliation_pending())?
        || !blobs.dirty_content_pin_page(None).await?.0.is_empty()
        || !blobs.dirty_blob_page(None).await?.0.is_empty();
    Ok(page)
}

async fn apply_pin(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now: u64,
    job: &ContentPinTransition,
    record: Option<&ContentPinRecord>,
    checked: &CheckedCiphertext,
    page: &mut Page,
) -> Result<(), ContentPinReconciliationError> {
    let _operation = app.acquire_physical_blob_operation().await;
    if !crate::run_store_work(|| app.store().content_pins().transition_is_current(job))? {
        return Ok(());
    }
    let current = crate::run_store_work(|| app.store().content_pins().get(job.content_id))?;
    if current.as_ref().map(|record| record.revision) != record.map(|record| record.revision) {
        return Ok(());
    }
    let pin = blobs.content_pin(job.content_id).await?;
    page.report.scanned_pins += usize::from(pin.is_some());
    let live = record.is_some_and(|record| record.has_live_reference(now));
    // F7: a condemned hash has no blob behind its pin, whatever its stored bytes say.
    let mut condemned = false;
    if live && let Some(record) = record {
        if validate_pinned_blob_status(record.content_id, record.ciphertext_bytes, checked.status())
            .is_ok()
        {
            if pin
                != Some(ContentPin {
                    content_id: record.content_id,
                    hash: record.hash,
                })
            {
                if let Some(pin) = pin {
                    blobs.remove_content_pin_if_hash(pin).await?;
                }
                match blobs
                    .restore_content_pin(record.content_id, record.hash)
                    .await
                {
                    Ok(()) => page.report.repinned += 1,
                    // The hash stays condemned, so no blob stands behind this pin. Drop the
                    // pin below rather than failing the page.
                    Err(hub_net::BlobStoreError::CorruptStoredBlob(_)) => condemned = true,
                    Err(error) => return Err(error.into()),
                }
            }
            if !condemned {
                if blobs
                    .confirm_checked_content_pin(
                        ContentPin {
                            content_id: record.content_id,
                            hash: record.hash,
                        },
                        record.ciphertext_bytes,
                        checked,
                        || {
                            crate::run_store_work(|| {
                                app.store().content_pins().confirm_content_pin(
                                    record.content_id,
                                    record.revision,
                                    record.hash,
                                    record.ciphertext_bytes,
                                    now,
                                )
                            })
                        },
                    )
                    .await?
                {
                    page.report.retained_pins += 1;
                }
                return Ok(());
            }
        }
        // Incomplete data can become complete during a fetch. Recheck under the operation
        // barrier, then mutate only while no process content operation is active.
        if !matches!(checked.status(), CiphertextBlobStatus::Complete { .. })
            && validate_pinned_blob_status(
                record.content_id,
                record.ciphertext_bytes,
                blobs.ciphertext_status(record.hash).await?,
            )
            .is_ok()
        {
            page.deferred = true;
            return Ok(());
        }
    }
    let cleared = app.content_lifecycle.when_idle(|| {
        crate::run_store_work(|| {
            app.store()
                .content_pins()
                .clear_unbacked_pin_if_current(job, now, !live && !condemned)
        })
    });
    match cleared {
        Some(Ok(true)) => {}
        Some(Ok(false)) => return Ok(()),
        Some(Err(error)) => return Err(error.into()),
        None => {
            page.deferred = true;
            return Ok(());
        }
    }
    if live {
        page.report.dropped_unbacked += 1;
    }
    let hash = record.map_or(job.hash, |record| record.hash);
    if !condemned {
        page.report.admitted_unowned_blobs += admit_checked(app, hash, checked, now)?;
    }
    if let Some(pin) = pin
        && blobs.remove_content_pin_if_hash(pin).await?
    {
        page.report.removed_orphans += 1;
    }
    let revision = crate::run_store_work(|| app.store().content_pins().get(job.content_id))?
        .map(|record| record.revision);
    blobs
        .confirm_absent_content_pin(job.content_id, || {
            crate::run_store_work(|| {
                app.store()
                    .content_pins()
                    .confirm_content_pin_absent(job.content_id, revision, now)
            })
        })
        .await?;
    Ok(())
}
fn admit_checked(
    app: &HubApp,
    hash: CiphertextBlobHash,
    checked: &CheckedCiphertext,
    now: u64,
) -> Result<usize, ContentPinReconciliationError> {
    let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
    if crate::run_store_work(|| app.store().physical_blobs().get(key))?.is_some() {
        return Ok(0);
    }
    let bytes = match checked.status() {
        CiphertextBlobStatus::Complete { size } => Some(size),
        _ => checked.expired_partial_bytes(now),
    };
    if let Some(size) = bytes
        && size > 0
    {
        crate::run_store_work(|| app.store().physical_blobs().admit_unowned(key, size, now))?;
        return Ok(1);
    }
    Ok(0)
}
async fn advance_audit(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now: u64,
    state: &mut PageState,
) -> Result<(), ContentPinReconciliationError> {
    let Some(job) =
        crate::run_store_work(|| app.store().content_pins().content_pin_audit_cursor())?
    else {
        state.inventory = None;
        return Ok(());
    };
    let next = match job.phase {
        0 => {
            let after = (!job.cursor.is_empty())
                .then(|| ContentId::from_bytes(job.cursor.as_slice().try_into().unwrap()));
            let (records, next) =
                crate::run_store_work(|| app.store().content_pins().page(after, 64))?;
            for record in records {
                if !crate::run_store_work(|| {
                    app.store().content_pins().content_pin_verified(&record)
                })? {
                    crate::run_store_work(|| {
                        app.store()
                            .content_pins()
                            .enqueue_content_pin_check(record.content_id, record.hash)
                    })?;
                }
            }
            Some(match next {
                Some(next) => ContentPinAuditCursor {
                    phase: 0,
                    cursor: next.as_bytes().to_vec(),
                },
                None => ContentPinAuditCursor {
                    phase: 1,
                    cursor: Vec::new(),
                },
            })
        }
        1 => {
            let after = (!job.cursor.is_empty())
                .then(|| ContentId::from_bytes(job.cursor.as_slice().try_into().unwrap()));
            let (pins, next) = blobs.content_pin_page(after).await?;
            for pin in pins {
                if !crate::run_store_work(|| current_verified(app, pin, now))? {
                    crate::run_store_work(|| {
                        app.store()
                            .content_pins()
                            .enqueue_content_pin_check(pin.content_id, pin.hash)
                    })?;
                }
            }
            Some(match next {
                Some(next) => ContentPinAuditCursor {
                    phase: 1,
                    cursor: next.as_bytes().to_vec(),
                },
                None => ContentPinAuditCursor {
                    phase: 2,
                    cursor: Vec::new(),
                },
            })
        }
        2 => {
            if state.inventory.is_none() {
                state.inventory = Some(blobs.ciphertext_inventory().await?);
            }
            let hashes = state.inventory.as_mut().unwrap().page().await?;
            if hashes.is_empty() {
                state.inventory = None;
                Some(ContentPinAuditCursor {
                    phase: 3,
                    cursor: Vec::new(),
                })
            } else {
                // The pinned FsStore 0.103 implementation streams its redb hash table in
                // key order (store/fs/meta.rs::list_blobs_impl). On restart, skip its old
                // prefix a bounded page at a time; never recreate the stream per page.
                for hash in hashes.iter().filter(|hash| {
                    job.cursor.is_empty() || hash.as_bytes().as_slice() > job.cursor.as_slice()
                }) {
                    if crate::run_store_work(|| {
                        app.store()
                            .physical_blobs()
                            .get(PhysicalBlobKey::from_bytes(*hash.as_bytes()))
                    })?
                    .is_none()
                    {
                        blobs.record_blob_transition(*hash).await?;
                    }
                }
                let last = hashes.last().unwrap().as_bytes().to_vec();
                Some(ContentPinAuditCursor {
                    phase: 2,
                    cursor: job.cursor.clone().max(last),
                })
            }
        }
        3 => {
            let after = (!job.cursor.is_empty())
                .then(|| PhysicalBlobKey::from_bytes(job.cursor.as_slice().try_into().unwrap()));
            let page = crate::run_store_work(|| {
                app.store()
                    .physical_blobs()
                    .custody_page(after, SCOPED_CUSTODY_AUDIT_PAGE)
            })?;
            let Some(last) = page.last().map(|custody| custody.record.key) else {
                return finish_audit(app, &job, None);
            };
            if !release_unbacked_scoped_owners(app, blobs, &page, now).await? {
                // A content operation is under way: this page is checked again later.
                return Ok(());
            }
            Some(ContentPinAuditCursor {
                phase: 3,
                cursor: last.as_bytes().to_vec(),
            })
        }
        _ => return Err(hub_store::ContentPinStoreError::InvalidRecord.into()),
    };
    finish_audit(app, &job, next)
}

fn finish_audit(
    app: &HubApp,
    job: &ContentPinAuditCursor,
    next: Option<ContentPinAuditCursor>,
) -> Result<(), ContentPinReconciliationError> {
    crate::run_store_work(|| {
        app.store()
            .content_pins()
            .advance_content_pin_audit(job, next.as_ref())
    })?;
    Ok(())
}

/// Held blobs one audit page of the Space custody walk reads.
const SCOPED_CUSTODY_AUDIT_PAGE: usize = 64;

/// SD-1: a Space file (an own upload, a fetched copy or a mirror) whose ciphertext is not in
/// the blob store (the store was replaced, or its bytes were lost) is no longer held: its
/// owners go, so it reads as not available and is fetched again from the members who hold
/// it. Only owners of a blob the store reports Missing go, and only while no content operation
/// is under way (a fetch or upload adds its owner after its bytes landed). Answers `false` when
/// an operation was under way and nothing changed.
async fn release_unbacked_scoped_owners(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    page: &[hub_store::PhysicalBlobCustody],
    now: u64,
) -> Result<bool, ContentPinReconciliationError> {
    let mut removals = Vec::new();
    for custody in page {
        let owners: Vec<_> = custody
            .owners
            .iter()
            .filter(|kind| {
                matches!(
                    kind,
                    hub_store::PhysicalBlobOwnerKind::ScopedAttachment(_)
                        | hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy(_)
                        | hub_store::PhysicalBlobOwnerKind::ScopedAttachmentMirror(_)
                )
            })
            .map(|kind| hub_store::PhysicalBlobOwner { kind: kind.clone() })
            .collect();
        if owners.is_empty() {
            continue;
        }
        let hash = CiphertextBlobHash::from_bytes(*custody.record.key.as_bytes());
        if blobs.ciphertext_status(hash).await? != CiphertextBlobStatus::Missing {
            continue;
        }
        removals.push(hub_store::PhysicalBlobOwnerRemoval {
            key: custody.record.key,
            exact_bytes: custody.record.exact_bytes,
            owners,
            now_ms: now,
        });
    }
    if removals.is_empty() {
        return Ok(true);
    }
    match app.content_lifecycle.when_idle(|| {
        crate::run_store_work(|| app.store().physical_blobs().remove_owners(&removals))
    }) {
        Some(result) => {
            result?;
            tracing::warn!(
                files = removals.len(),
                "Space files with no bytes behind are no longer marked held"
            );
            Ok(true)
        }
        None => Ok(false),
    }
}
