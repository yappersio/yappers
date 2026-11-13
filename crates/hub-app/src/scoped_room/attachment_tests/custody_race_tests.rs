//! Test 0.0.1 #27: an attachment send owns its upload whatever content
//! reconciliation or the clock did between the stage's import and the
//! commit's owner.

use hub_store::PhysicalBlobOwnerKind;

use super::{TestAccount, outgoing_attachment, setup_owned_channel};

/// How many blobs `owner` holds as its own Space uploads.
fn own_uploads(owner: &TestAccount) -> usize {
    owner
        .app
        .store()
        .physical_blobs()
        .custody()
        .unwrap()
        .iter()
        .filter(|blob| {
            blob.owners
                .iter()
                .any(|kind| matches!(kind, PhysicalBlobOwnerKind::ScopedAttachment(_)))
        })
        .count()
}

/// Staging journals the imported ciphertext, which content reconciliation
/// records as an unowned orphan, under the physical-blob barrier and with its
/// own, later clock. The hook does that between the import and the stage's
/// own record whenever the barrier is free, as the worker does; the stage
/// holds the barrier there, so the worker waits and the send works. Without
/// the barrier the orphan lands first and the stage's record is refused as a
/// time regression, which the send reported as storage unavailable.
#[tokio::test]
async fn a_staged_attachment_waits_out_reconciliation() {
    let owner = TestAccount::create("t27-stage-race").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let file = outgoing_attachment(
        source_dir.path(),
        "race.txt",
        "text/plain",
        b"staged while reconciliation runs",
    );
    let (_hook, ran) = crate::custody_hook::reconciliation_admits_at(1_150);

    owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "",
            vec![file],
            owner.staging_dir(),
            1_100,
        )
        .await
        .expect("the attachment is sent");

    assert!(ran.get(), "the custody hook ran");
    assert_eq!(own_uploads(&owner), 1);
}

/// A commit whose clock reads earlier than the stage's, as after the clock
/// stepped back between the two, still owns its upload instead of refusing
/// it as a time regression.
#[tokio::test]
async fn a_commit_clocked_before_its_stage_owns_the_upload() {
    let owner = TestAccount::create("t27-commit-clock").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let file = outgoing_attachment(
        source_dir.path(),
        "stepped.txt",
        "text/plain",
        b"committed on a clock that stepped back",
    );

    let scoped = owner.app.scoped_rooms();
    let mut staged = scoped
        .stage_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            vec![file],
            owner.staging_dir(),
            1_100,
        )
        .await
        .unwrap();
    scoped
        .commit_staged_attachments(owner.device(), &mut staged, "", &[], None, 1_050)
        .expect("the staged attachment is committed");
    scoped
        .finish_staged_attachments(&owner.blobs, staged)
        .await
        .unwrap();

    assert_eq!(own_uploads(&owner), 1);
}
