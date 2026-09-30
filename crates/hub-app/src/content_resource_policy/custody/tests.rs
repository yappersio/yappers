//! Test round 1, T38: what the contribution settings keep, count and release.

use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_store::{
    ContentPinOwnerId, ContentPinReason, ContentPinReference, ContentResourcePolicy,
    PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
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

fn set_limits(app: &HubApp, max_disk_bytes: u64, max_content_count: u32, retention_ms: u64) {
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
            retention_ms,
            ..ContentResourcePolicy::default()
        },
    )
    .unwrap();
}

#[test]
fn usage_counts_space_and_dm_copies_apart_from_own_uploads() {
    let (_directory, app) = open();
    hold_scoped(&app, 1, 100, false, HOUR_MS);
    hold_scoped(&app, 2, 200, true, HOUR_MS);
    hold_dm_file(&app, 3, 300, ContentPinReason::OutgoingTransfer, HOUR_MS);
    hold_dm_file(&app, 4, 400, ContentPinReason::ReceivedCopy, HOUR_MS);

    let usage = usage(&app, 1).unwrap();
    assert_eq!(usage.ciphertext_bytes, 500);
    assert_eq!(usage.content_count, 2);
    assert_eq!(usage.own_ciphertext_bytes, 500);
    assert_eq!(usage.own_content_count, 2);
    assert_eq!(usage.active_serves, 1);
}

#[tokio::test]
async fn the_least_recently_used_copies_go_first_and_own_uploads_never() {
    let (_directory, app) = open();
    set_limits(&app, 250, 10, 0);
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

    set_limits(&app, 0, 10, 0);
    let report = enforce_content_custody(&app, 10 * HOUR_MS).await.unwrap();
    assert_eq!((report.released_count, report.released_bytes), (2, 200));
    assert!(
        !held(&app, 2) && !held(&app, 3),
        "a limit of 0 keeps no copy"
    );
    let received = app
        .store()
        .content_pins()
        .get(ContentId::from_bytes([2; 32]))
        .unwrap()
        .unwrap();
    assert!(
        !received.has_live_reference(10 * HOUR_MS),
        "a received DM file shows as not downloaded once released"
    );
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
    set_limits(&app, u64::from(u32::MAX), 1, 0);
    hold_scoped(&app, 1, 10, false, HOUR_MS);
    hold_scoped(&app, 2, 10, false, 2 * HOUR_MS);
    hold_scoped(&app, 3, 10, true, HOUR_MS);

    let report = enforce_content_custody(&app, 10 * HOUR_MS).await.unwrap();
    assert_eq!(report.released_count, 1);
    assert!(!held(&app, 1) && held(&app, 2) && held(&app, 3));
}

#[tokio::test]
async fn retention_releases_copies_unused_for_longer_and_zero_never_by_age() {
    let (_directory, app) = open();
    set_limits(&app, u64::from(u32::MAX), 10, 0);
    hold_scoped(&app, 1, 10, false, HOUR_MS);
    hold_scoped(&app, 2, 10, false, 5 * HOUR_MS);
    hold_scoped(&app, 3, 10, true, HOUR_MS);

    let report = enforce_content_custody(&app, 100 * HOUR_MS).await.unwrap();
    assert_eq!(
        report.released_count, 0,
        "a retention of 0 releases nothing by age"
    );

    set_limits(&app, u64::from(u32::MAX), 10, 90 * HOUR_MS);
    let report = enforce_content_custody(&app, 94 * HOUR_MS).await.unwrap();
    assert_eq!(report.released_count, 1);
    assert!(
        !held(&app, 1),
        "unused for 93 hours, past a 90-hour retention"
    );
    assert!(held(&app, 2), "unused for 89 hours");
    assert!(held(&app, 3), "own uploads have no retention");
}

#[tokio::test]
async fn a_copy_used_in_the_last_hour_is_kept_and_opening_one_counts_as_use() {
    let (_directory, app) = open();
    set_limits(&app, 0, 10, 0);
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
    assert_eq!(report.released_count, 0, "both were used within the hour");

    let report = enforce_content_custody(&app, 32 * HOUR_MS / 10)
        .await
        .unwrap();
    assert_eq!(report.released_count, 1);
    assert!(
        !held(&app, 2),
        "the copy not opened since its download goes first"
    );
    assert!(held(&app, 1), "the opened copy is still within its hour");
}
