//! Test round 1, T38: what the contribution settings keep, count and release.

use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_store::{
    ContentPinOwnerId, ContentPinReason, ContentPinReference, ContentResourcePolicy,
    PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobOwnerRemoval,
};

use super::{enforce_content_custody, usage};
use crate::{HubApp, replace_content_resource_policy};

const HOUR_MS: u64 = 60 * 60 * 1_000;

fn open() -> (tempfile::TempDir, HubApp) {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    (directory, app)
}

fn key(byte: u8) -> PhysicalBlobKey {
    PhysicalBlobKey::from_bytes([byte; 32])
}

/// A Space attachment this device holds: the local account's own upload, or
/// a copy of another account's.
fn hold_scoped(app: &HubApp, byte: u8, bytes: u64, own: bool, used_at_ms: u64) {
    let content_id = ContentId::from_bytes([byte; 32]);
    let kind = if own {
        PhysicalBlobOwnerKind::ScopedAttachment(content_id)
    } else {
        PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id)
    };
    app.store()
        .physical_blobs()
        .add_owner(key(byte), bytes, PhysicalBlobOwner { kind }, used_at_ms)
        .unwrap();
}

/// A DM file this device holds: one it sent, or one it received.
fn hold_dm_file(app: &HubApp, byte: u8, bytes: u64, reason: ContentPinReason, used_at_ms: u64) {
    app.store()
        .content_pins()
        .add_reference(
            ContentId::from_bytes([byte; 32]),
            CiphertextBlobHash::from_bytes([byte; 32]),
            bytes,
            ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([byte; 16]),
                reason,
                created_at_ms: used_at_ms,
                expires_at_ms: None,
                retain_until_ms: used_at_ms,
            },
            used_at_ms,
        )
        .unwrap();
}

fn held(app: &HubApp, byte: u8) -> bool {
    app.store().physical_blobs().is_held(key(byte)).unwrap()
}

fn set_limits(app: &HubApp, max_disk_bytes: u64, max_content_count: u32) {
    let revision = app
        .store()
        .content_resource_policy()
        .get()
        .unwrap()
        .revision;
    replace_content_resource_policy(
        app,
        revision,
        ContentResourcePolicy {
            max_disk_bytes,
            max_content_count,
            ..ContentResourcePolicy::default()
        },
    )
    .unwrap();
}

#[test]
fn usage_counts_space_copies_apart_from_own_uploads_and_dm_files() {
    let (_directory, app) = open();
    hold_scoped(&app, 1, 100, false, HOUR_MS);
    hold_scoped(&app, 2, 200, true, HOUR_MS);
    hold_dm_file(&app, 3, 300, ContentPinReason::OutgoingTransfer, HOUR_MS);
    hold_dm_file(&app, 4, 400, ContentPinReason::ReceivedCopy, HOUR_MS);

    let usage = usage(&app, 1).unwrap();
    assert_eq!(usage.ciphertext_bytes, 100);
    assert_eq!(usage.content_count, 1);
    assert_eq!(usage.own_ciphertext_bytes, 500);
    assert_eq!(usage.own_content_count, 2);
    assert_eq!(
        (
            usage.received_ciphertext_bytes,
            usage.received_content_count
        ),
        (400, 1)
    );
    assert_eq!(usage.active_serves, 1);
}

/// A received DM file stays protected: its sender may be gone, so it
/// could never be fetched again. No limit releases it.
#[tokio::test]
async fn a_received_dm_file_is_never_released() {
    let (_directory, app) = open();
    set_limits(&app, 0, 0);
    hold_dm_file(&app, 1, 100, ContentPinReason::ReceivedCopy, HOUR_MS);
    hold_dm_file(&app, 2, 100, ContentPinReason::Reseed, HOUR_MS);

    let report = enforce_content_custody(&app, 100 * HOUR_MS).await.unwrap();
    assert_eq!(report.released_count, 0);
    assert!(held(&app, 1) && held(&app, 2));
    let usage = usage(&app, 0).unwrap();
    assert_eq!(
        (
            usage.content_count,
            usage.own_content_count,
            usage.received_content_count
        ),
        (0, 1, 1)
    );
}

#[tokio::test]
async fn the_least_recently_used_copies_go_first_and_own_uploads_never() {
    let (_directory, app) = open();
    set_limits(&app, 150, 10);
    hold_scoped(&app, 1, 100, false, HOUR_MS);
    hold_dm_file(&app, 2, 100, ContentPinReason::ReceivedCopy, 2 * HOUR_MS);
    hold_scoped(&app, 3, 100, false, 3 * HOUR_MS);
    hold_scoped(&app, 4, 1_000, true, HOUR_MS / 2);
    hold_dm_file(
        &app,
        5,
        1_000,
        ContentPinReason::OutgoingTransfer,
        HOUR_MS / 2,
    );

    let report = enforce_content_custody(&app, 10 * HOUR_MS).await.unwrap();
    assert_eq!((report.released_count, report.released_bytes), (1, 100));
    assert!(!held(&app, 1), "the least recently used copy is released");
    assert!(held(&app, 2) && held(&app, 3));
    assert!(
        held(&app, 4) && held(&app, 5),
        "own uploads stay over the limit"
    );

    set_limits(&app, 0, 10);
    let report = enforce_content_custody(&app, 10 * HOUR_MS).await.unwrap();
    assert_eq!((report.released_count, report.released_bytes), (1, 100));
    assert!(!held(&app, 3), "a limit of 0 keeps no copy");
    assert!(held(&app, 2), "a received DM file is never released");
    assert!(held(&app, 4) && held(&app, 5));
    let usage = usage(&app, 0).unwrap();
    assert_eq!((usage.ciphertext_bytes, usage.content_count), (0, 0));
    assert_eq!(
        (usage.own_ciphertext_bytes, usage.own_content_count),
        (2_000, 2)
    );
}

#[tokio::test]
async fn the_content_limit_counts_copies_only() {
    let (_directory, app) = open();
    set_limits(&app, u64::from(u32::MAX), 1);
    hold_scoped(&app, 1, 10, false, HOUR_MS);
    hold_scoped(&app, 2, 10, false, 2 * HOUR_MS);
    hold_scoped(&app, 3, 10, true, HOUR_MS);

    let report = enforce_content_custody(&app, 10 * HOUR_MS).await.unwrap();
    assert_eq!(report.released_count, 1);
    assert!(!held(&app, 1) && held(&app, 2) && held(&app, 3));
}

/// Decision, 2026-10-24: copies are a cache bounded by size alone. A copy
/// unused for years stays while the copies fit the limits.
#[tokio::test]
async fn copies_have_no_age_limit() {
    let (_directory, app) = open();
    set_limits(&app, 20, 2);
    hold_scoped(&app, 1, 10, false, HOUR_MS);
    hold_scoped(&app, 2, 10, false, 2 * HOUR_MS);
    let years = 5 * 365 * 24 * HOUR_MS;

    let report = enforce_content_custody(&app, years).await.unwrap();
    assert_eq!(report, super::ContentCustodyReport::default());
    assert!(held(&app, 1) && held(&app, 2));

    // Past the limit, the least recently used goes, and only it.
    hold_scoped(&app, 3, 10, false, 3 * HOUR_MS);
    let report = enforce_content_custody(&app, years).await.unwrap();
    assert_eq!((report.released_count, report.released_bytes), (1, 10));
    assert!(!held(&app, 1) && held(&app, 2) && held(&app, 3));
}

/// Decision, 2026-10-24: the uploader keeps their own files and a mirror keeps
/// everything, past every limit and any age.
#[tokio::test]
async fn own_uploads_and_mirrored_files_outlast_every_cache_limit() {
    let (_directory, app) = open();
    set_limits(&app, 0, 0);
    hold_scoped(&app, 1, 1_000, true, HOUR_MS);
    app.store()
        .physical_blobs()
        .add_owner(
            key(2),
            1_000,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(ContentId::from_bytes([2; 32])),
            },
            HOUR_MS,
        )
        .unwrap();
    hold_scoped(&app, 3, 10, false, HOUR_MS);

    let report = enforce_content_custody(&app, 10 * 365 * 24 * HOUR_MS)
        .await
        .unwrap();
    assert_eq!((report.released_count, report.released_bytes), (1, 10));
    assert!(held(&app, 1), "the uploader keeps their own file");
    assert!(held(&app, 2), "a mirrored Space keeps everything");
    assert!(!held(&app, 3));
    let usage = usage(&app, 0).unwrap();
    assert_eq!(
        (
            usage.content_count,
            usage.own_content_count,
            usage.received_content_count
        ),
        (0, 2, 0)
    );
}

/// review R4-A-01: releases commit in batches, and every planned copy goes.
#[tokio::test]
async fn releases_more_copies_than_one_batch_holds() {
    let (_directory, app) = open();
    let copies = super::RELEASE_BATCH + 44;
    for index in 0..copies {
        let mut bytes = [0_u8; 32];
        bytes[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
        app.store()
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes(bytes),
                10,
                PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(ContentId::from_bytes(bytes)),
                },
                HOUR_MS + index as u64,
            )
            .unwrap();
    }
    set_limits(&app, 10 * 4, 10_000);

    let report = enforce_content_custody(&app, 10 * HOUR_MS).await.unwrap();
    assert_eq!(report.released_count as usize, copies - 4);
    assert_eq!(report.deferred_count, 0);
    assert_eq!(usage(&app, 0).unwrap().content_count, 4);
}

/// review R4-A-01: a batch of owner removals commits whole or not at all; an
/// owner already gone, or a blob no longer recorded, is nothing to remove.
#[test]
fn a_batch_of_owner_removals_commits_whole_or_not_at_all() {
    let (_directory, app) = open();
    hold_scoped(&app, 1, 10, false, HOUR_MS);
    hold_scoped(&app, 2, 10, false, HOUR_MS);
    let removal = |byte: u8, exact_bytes: u64| PhysicalBlobOwnerRemoval {
        key: key(byte),
        exact_bytes,
        owners: vec![PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(ContentId::from_bytes([byte; 32])),
        }],
        now_ms: HOUR_MS,
    };
    let physical_blobs = app.store().physical_blobs();

    assert!(
        physical_blobs
            .remove_owners(&[removal(1, 10), removal(2, 11)])
            .is_err()
    );
    assert!(
        held(&app, 1) && held(&app, 2),
        "a refused batch commits nothing"
    );
    physical_blobs
        .remove_owners(&[removal(1, 10), removal(2, 10), removal(9, 10)])
        .unwrap();
    assert!(!held(&app, 1) && !held(&app, 2));
    physical_blobs.remove_owners(&[removal(1, 10)]).unwrap();
}

#[tokio::test]
async fn hard_quota_evicts_recent_copies_in_last_use_order() {
    let (_directory, app) = open();
    set_limits(&app, 10, 10);
    hold_scoped(&app, 1, 10, false, HOUR_MS);
    hold_scoped(&app, 2, 10, false, 2 * HOUR_MS);
    assert!(
        app.store()
            .physical_blobs()
            .touch(key(1), 5 * HOUR_MS / 2)
            .unwrap()
    );

    let report = enforce_content_custody(&app, 29 * HOUR_MS / 10)
        .await
        .unwrap();
    assert_eq!(report.released_count, 1);
    assert!(
        !held(&app, 2),
        "the copy not opened since its download goes first"
    );
    assert!(held(&app, 1), "the copy opened since goes last");
}

#[tokio::test]
async fn zero_custody_limits_release_recent_copies_but_preserve_owned_uploads_and_pending() {
    use hub_store::{
        PhysicalBlobLeaseInput, PhysicalBlobLeaseKind, PhysicalBlobLeaseScope,
        PhysicalBlobLeaseToken,
    };

    for (disk, count) in [(0, 10), (1_000, 0)] {
        let (_directory, app) = open();
        set_limits(&app, disk, count);
        hold_scoped(&app, 1, 10, false, HOUR_MS);
        hold_dm_file(&app, 2, 20, ContentPinReason::ReceivedCopy, HOUR_MS);
        hold_scoped(&app, 3, 30, true, HOUR_MS);
        hold_dm_file(&app, 4, 40, ContentPinReason::OutgoingTransfer, HOUR_MS);
        hold_dm_file(&app, 5, 50, ContentPinReason::User, HOUR_MS);
        hold_scoped(&app, 6, 60, false, HOUR_MS);
        hold_scoped(&app, 6, 60, true, HOUR_MS);
        let pending = PhysicalBlobLeaseToken::from_bytes([7; 16]);
        app.store()
            .physical_blobs()
            .acquire_lease(PhysicalBlobLeaseInput {
                key: key(7),
                exact_bytes: 70,
                token: pending,
                scope: PhysicalBlobLeaseScope::ScopedAttachment(ContentId::from_bytes([7; 32])),
                kind: PhysicalBlobLeaseKind::Download,
                now_ms: HOUR_MS,
                ttl_ms: 60_000,
            })
            .unwrap();
        let report = enforce_content_custody(&app, HOUR_MS + 1).await.unwrap();
        assert_eq!((report.released_count, report.released_bytes), (1, 10));
        assert!(!held(&app, 1));
        for byte in 2..=7 {
            assert!(
                held(&app, byte),
                "DM files, own/mixed ownership or a pending lease must remain"
            );
        }
        let remaining = usage(&app, 0).unwrap();
        assert_eq!(
            (remaining.content_count, remaining.ciphertext_bytes),
            (0, 0)
        );
        assert_eq!(
            (remaining.own_content_count, remaining.own_ciphertext_bytes),
            (4, 180)
        );
        assert_eq!(
            (
                remaining.received_content_count,
                remaining.received_ciphertext_bytes
            ),
            (1, 20)
        );
        app.store()
            .physical_blobs()
            .release_lease(pending, HOUR_MS + 1)
            .unwrap();
    }
}

#[tokio::test]
async fn zero_custody_limits_do_not_invalidate_live_physical_or_content_leases() {
    use hub_store::{
        ContentLeaseKind, ContentLeaseToken, PhysicalBlobGcClaimToken, PhysicalBlobLeaseInput,
        PhysicalBlobLeaseKind, PhysicalBlobLeaseScope, PhysicalBlobLeaseToken,
        PhysicalBlobStoreError,
    };

    let (_directory, app) = open();
    set_limits(&app, 0, 0);
    hold_scoped(&app, 1, 10, false, HOUR_MS);
    hold_dm_file(&app, 2, 20, ContentPinReason::ReceivedCopy, HOUR_MS);
    let scoped_token = PhysicalBlobLeaseToken::from_bytes([1; 16]);
    app.store()
        .physical_blobs()
        .acquire_lease(PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 10,
            token: scoped_token,
            scope: PhysicalBlobLeaseScope::ScopedAttachment(ContentId::from_bytes([1; 32])),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: HOUR_MS,
            ttl_ms: 60_000,
        })
        .unwrap();
    let dm_token = ContentLeaseToken::from_bytes([2; 16]);
    app.store()
        .content_pins()
        .acquire_lease(
            ContentId::from_bytes([2; 32]),
            CiphertextBlobHash::from_bytes([2; 32]),
            20,
            dm_token,
            ContentLeaseKind::Serve,
            HOUR_MS,
            60_000,
        )
        .unwrap();
    let report = enforce_content_custody(&app, HOUR_MS + 1).await.unwrap();
    assert_eq!(report.released_count, 1);
    assert_eq!(usage(&app, 0).unwrap().content_count, 0);
    assert!(
        held(&app, 1) && held(&app, 2),
        "live leases still hold physical bytes"
    );
    let dm_leases = app
        .store()
        .content_pins()
        .list_active_leases(ContentId::from_bytes([2; 32]))
        .unwrap();
    assert_eq!(dm_leases.len(), 1);
    assert_eq!(dm_leases[0].token, dm_token);
    let renewed = app
        .store()
        .physical_blobs()
        .renew_lease(scoped_token, HOUR_MS + 2, 60_000)
        .unwrap();
    assert_eq!(renewed.0.token, scoped_token);
    for (byte, bytes) in [(1, 10), (2, 20)] {
        let record = app
            .store()
            .physical_blobs()
            .get(key(byte))
            .unwrap()
            .unwrap();
        assert!(matches!(
            app.store().physical_blobs().claim(
                key(byte),
                bytes,
                record.revision,
                PhysicalBlobGcClaimToken::from_bytes([byte; 16]),
                Vec::new(),
                HOUR_MS + 2,
            ),
            Err(PhysicalBlobStoreError::GcNotEligible)
        ));
    }
    app.store()
        .physical_blobs()
        .release_lease(scoped_token, HOUR_MS + 3)
        .unwrap();
    app.store()
        .content_pins()
        .release_lease(ContentId::from_bytes([2; 32]), dm_token, HOUR_MS + 3)
        .unwrap();
    assert!(!held(&app, 1), "an unleased copy becomes a GC candidate");
    assert!(held(&app, 2), "a received DM file stays");
}

#[tokio::test]
async fn preview_and_enforcement_apply_hard_quota_before_recent_use() {
    let (_directory, app) = open();
    hold_scoped(&app, 1, 10, false, HOUR_MS);
    hold_scoped(&app, 2, 20, false, HOUR_MS + 1);
    hold_scoped(&app, 3, 30, true, HOUR_MS);
    let current = app.store().content_resource_policy().get().unwrap();
    let draft = ContentResourcePolicy {
        max_disk_bytes: 0,
        max_content_count: 0,
        ..current.policy
    };
    let preview = super::preview_content_custody(&app, current.revision, draft)
        .await
        .unwrap();
    assert_eq!((preview.release_count, preview.release_bytes), (2, 30));
    assert_eq!((preview.remaining_count, preview.remaining_bytes), (0, 0));
    assert!(held(&app, 1) && held(&app, 2) && held(&app, 3));
    replace_content_resource_policy(&app, current.revision, draft).unwrap();
    let actual = enforce_content_custody(&app, HOUR_MS + 2).await.unwrap();
    assert_eq!(
        (actual.released_count, actual.released_bytes),
        (preview.release_count, preview.release_bytes)
    );
    assert!(held(&app, 3));
}

#[tokio::test]
async fn dry_run_counts_physical_copies_once_preserves_all_rows_and_matches_enforcement() {
    let (_directory, app) = open();
    hold_scoped(&app, 1, 100, false, HOUR_MS);
    // A second owner of the same physical ciphertext must not double the estimate.
    app.store()
        .physical_blobs()
        .add_owner(
            key(1),
            100,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(ContentId::from_bytes([11; 32])),
            },
            HOUR_MS,
        )
        .unwrap();
    hold_scoped(&app, 2, 200, false, HOUR_MS);
    hold_scoped(&app, 2, 200, true, HOUR_MS); // any own owner protects the entire blob
    hold_dm_file(&app, 3, 300, ContentPinReason::ReceivedCopy, HOUR_MS);
    hold_dm_file(&app, 4, 400, ContentPinReason::User, HOUR_MS);
    hold_scoped(&app, 5, 500, false, 10 * HOUR_MS); // a hard quota also releases this recent copy
    app.store()
        .physical_blobs()
        .add_owner(
            key(6),
            600,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::Content(ContentId::from_bytes([6; 32])),
            },
            HOUR_MS,
        )
        .unwrap();
    let before = app.store().physical_blobs().custody().unwrap();
    let pins = app.store().content_pins().list().unwrap();
    let policy = app.store().content_resource_policy().get().unwrap();
    let draft = ContentResourcePolicy {
        max_disk_bytes: 0,
        max_content_count: 0,
        ..policy.policy
    };
    let preview = super::preview_content_custody(&app, policy.revision, draft)
        .await
        .unwrap();
    assert_eq!(
        (
            preview.release_count,
            preview.release_bytes,
            preview.remaining_count,
            preview.remaining_bytes
        ),
        (2, 600, 0, 0)
    );
    assert_eq!(app.store().physical_blobs().custody().unwrap(), before);
    assert_eq!(app.store().content_pins().list().unwrap(), pins);
    assert_eq!(app.store().content_resource_policy().get().unwrap(), policy);
    replace_content_resource_policy(&app, policy.revision, draft).unwrap();
    let actual = enforce_content_custody(&app, 10 * HOUR_MS).await.unwrap();
    assert_eq!(
        (actual.released_count, actual.released_bytes),
        (preview.release_count, preview.release_bytes)
    );
    assert!(held(&app, 2) && held(&app, 3) && held(&app, 4) && held(&app, 6));
    assert!(!held(&app, 5), "the recent copy cannot bypass a zero quota");
}

#[tokio::test]
async fn dry_run_validates_policy_revision_without_writing() {
    let (_directory, app) = open();
    hold_scoped(&app, 1, 100, false, HOUR_MS);
    let draft = ContentResourcePolicy {
        max_disk_bytes: 99,
        max_content_count: 1,
        ..ContentResourcePolicy::default()
    };
    assert_eq!(
        super::preview_content_custody(&app, 0, draft)
            .await
            .unwrap()
            .release_count,
        1
    );
    assert!(
        super::preview_content_custody(&app, 1, draft)
            .await
            .is_err()
    );
    let invalid = ContentResourcePolicy {
        max_disk_bytes: u64::MAX,
        ..draft
    };
    assert!(
        super::preview_content_custody(&app, 0, invalid)
            .await
            .is_err()
    );
    assert_eq!(
        app.store()
            .content_resource_policy()
            .get()
            .unwrap()
            .revision,
        0
    );
    assert!(held(&app, 1));
}

#[test]
fn shared_custody_decision_keeps_failed_release_in_usage_and_tries_later_candidates() {
    let (_directory, app) = open();
    for byte in 1..=3 {
        hold_scoped(&app, byte, 100, false, HOUR_MS);
    }
    let draft = ContentResourcePolicy {
        max_disk_bytes: 100,
        max_content_count: 1,
        ..ContentResourcePolicy::default()
    };
    let mut seen = Vec::new();
    let (report, bytes, count) =
        super::walk_copies(&super::copy_entries(&app).unwrap(), draft, |blob, _| {
            seen.push(blob.key);
            blob.key != key(1)
        })
        .unwrap();
    assert_eq!(seen, vec![key(1), key(2), key(3)]);
    assert_eq!(
        (report.released_count, report.deferred_count, bytes, count),
        (2, 1, 100, 1)
    );
    assert!(
        held(&app, 1) && held(&app, 2) && held(&app, 3),
        "callback-only planner never touches custody"
    );
}

#[tokio::test]
async fn dry_run_checks_policy_again_after_waiting_for_physical_custody() {
    use std::{future::Future, task::Poll};
    let (_directory, app) = open();
    hold_scoped(&app, 1, 100, false, HOUR_MS);
    let lock = app.acquire_physical_blob_operation().await;
    let draft = ContentResourcePolicy {
        max_disk_bytes: 0,
        ..ContentResourcePolicy::default()
    };
    let mut waiting = std::pin::pin!(super::preview_content_custody(&app, 0, draft));
    assert!(std::future::poll_fn(|cx| Poll::Ready(waiting.as_mut().poll(cx).is_pending())).await);
    replace_content_resource_policy(&app, 0, ContentResourcePolicy::default()).unwrap();
    drop(lock);
    assert!(waiting.await.is_err());
    assert!(held(&app, 1));
    assert_eq!(
        app.store()
            .content_resource_policy()
            .get()
            .unwrap()
            .revision,
        1
    );
}

/// Decision 2026-10-24: files arriving over the cache limit are
/// released without a restart, by one pass however many arrived, and the
/// next pass waits at least the delay.
#[tokio::test(start_paused = true)]
async fn arrivals_over_the_limit_release_copies_in_one_pass() {
    use std::{sync::Arc, time::Duration};

    use crate::content_resource_policy::note_copy_arrived;

    use super::super::arrivals::ARRIVAL_PASS_DELAY;

    let (_directory, app) = open();
    let app = Arc::new(app);
    set_limits(&app, 250, 100);
    // The startup pass.
    enforce_content_custody(&app, HOUR_MS).await.unwrap();
    let mut passes = app.content_custody_arrivals.passes.subscribe();

    // Within the limit: no pass is scheduled.
    for byte in 1..=2 {
        hold_scoped(&app, byte, 100, false, u64::from(byte) * HOUR_MS);
        note_copy_arrived(&app, 100);
    }
    tokio::time::advance(ARRIVAL_PASS_DELAY * 2).await;
    tokio::task::yield_now().await;
    assert_eq!(*passes.borrow(), 0);

    // Four more arrive: one pass, a delay after the first that went over.
    for byte in 3..=6 {
        hold_scoped(&app, byte, 100, false, u64::from(byte) * HOUR_MS);
        note_copy_arrived(&app, 100);
    }
    tokio::time::advance(ARRIVAL_PASS_DELAY - Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(*passes.borrow(), 0);
    assert!((1..=6).all(|byte| held(&app, byte)));
    passes.wait_for(|count| *count == 1).await.unwrap();
    assert!((1..=4).all(|byte| !held(&app, byte)));
    assert!(
        held(&app, 5) && held(&app, 6),
        "the most recently used stay"
    );

    // The next arrival over the limit waits its own delay.
    for byte in 7..=8 {
        hold_scoped(&app, byte, 100, false, u64::from(byte) * HOUR_MS);
        note_copy_arrived(&app, 100);
    }
    tokio::time::advance(ARRIVAL_PASS_DELAY / 2).await;
    tokio::task::yield_now().await;
    assert_eq!(*passes.borrow(), 1);
    passes.wait_for(|count| *count == 2).await.unwrap();
    assert!(!held(&app, 5) && !held(&app, 6));
    assert!(held(&app, 7) && held(&app, 8));
    tokio::time::advance(ARRIVAL_PASS_DELAY * 4).await;
    tokio::task::yield_now().await;
    assert_eq!(*passes.borrow(), 2, "nothing over the limit, no pass");
}

#[test]
fn shared_content_references_count_once_and_own_upload_takes_precedence() {
    let (_directory, app) = open();
    hold_dm_file(&app, 1, 100, ContentPinReason::ReceivedCopy, HOUR_MS);
    for (owner, reason) in [
        (2, ContentPinReason::ReceivedCopy),
        (3, ContentPinReason::OutgoingTransfer),
    ] {
        app.store()
            .content_pins()
            .add_reference(
                ContentId::from_bytes([1; 32]),
                CiphertextBlobHash::from_bytes([1; 32]),
                100,
                ContentPinReference {
                    owner_id: ContentPinOwnerId::from_bytes([owner; 16]),
                    reason,
                    created_at_ms: HOUR_MS,
                    expires_at_ms: None,
                    retain_until_ms: HOUR_MS,
                },
                HOUR_MS,
            )
            .unwrap();
        let current = usage(&app, 0).unwrap();
        assert_eq!(current.ciphertext_bytes, 0);
        assert_eq!(
            (
                current.own_ciphertext_bytes,
                current.received_ciphertext_bytes
            ),
            if reason == ContentPinReason::OutgoingTransfer {
                (100, 0)
            } else {
                (0, 100)
            }
        );
        assert_eq!(
            current.own_content_count + current.received_content_count,
            1
        );
    }
}
