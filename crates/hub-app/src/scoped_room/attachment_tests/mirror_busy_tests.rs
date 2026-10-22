//! A Space mirror in a busy Space, driven through the real cached mirror runtime on one owner
//! account. Plain messages land while a pass walks, and the pass goes on rather than walking
//! again from the start. A governance, key epoch or reference change mid-pass still restarts
//! it, and the proof made before that change is never promoted.

use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use hub_store::{MirrorRoomProgress, PhysicalBlobKey, PhysicalBlobOwnerKind};

use super::*;
use crate::scoped_room::cached_mirror_runtime::MirrorRuntimePause;

/// Readable files in the busy Space.
const FILES: usize = 300;
/// The reference page a pass reads at a time.
const PAGE: usize = 64;

fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// Polls `condition` every 50 ms until it holds; `guard` is a hang guard only.
async fn wait_for(guard: Duration, mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(guard, async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the mirror runtime reaches the expected state");
}

fn progress(owner: &TestAccount, room: RoomId) -> MirrorRoomProgress {
    owner.app.store().mirror_room_progress(room).unwrap()
}

fn interest_count(owner: &TestAccount, room: RoomId) -> usize {
    let mut after = None;
    let mut count = 0;
    loop {
        let page = owner
            .app
            .store()
            .mirror_interest_page(room, after, 64)
            .unwrap();
        count += page.interests.len();
        if !page.has_more {
            return count;
        }
        after = page.after;
    }
}

fn mirror_owned(owner: &TestAccount, reference: &ScopedMessageAttachmentReference) -> bool {
    let blob = PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes());
    owner
        .app
        .store()
        .physical_blobs()
        .owners(blob, 10)
        .unwrap()
        .iter()
        .any(|owner| {
            owner.kind == PhysicalBlobOwnerKind::ScopedAttachmentMirror(reference.content_id)
        })
}

/// Sends `count` one-file messages from `first_ms` on and derives their references.
async fn send_files(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    count: usize,
    first_ms: u64,
) -> Vec<(RoomOperationId, ScopedMessageAttachmentReference)> {
    let mut sent = Vec::new();
    for index in 0..count {
        let message = owner
            .app
            .scoped_rooms()
            .send_with_attachments(
                owner.device(),
                &owner.blobs,
                room,
                channel,
                "busy",
                vec![outgoing_attachment(
                    owner.staging_dir(),
                    &format!("busy-{index}.txt"),
                    "text/plain",
                    &(index as u32).to_be_bytes(),
                )],
                owner.staging_dir(),
                first_ms + index as u64,
            )
            .await
            .unwrap();
        let reference = message_reference(owner, room, channel, message.operation_id);
        sent.push((message.operation_id, reference));
    }
    while !owner
        .app
        .scoped_rooms()
        .run_decrypt_chunk(owner.device(), room)
        .unwrap()
        .emptied
    {}
    sent
}

/// A plain message every 100 ms of paused time throughout a walk of `FILES` references: the
/// pass never walks again from the start, the mirror ends holding every file, and passes woken
/// after the walk finished read no page at all.
#[tokio::test(start_paused = true)]
async fn a_busy_space_is_walked_once_and_its_mirror_holds_every_file() {
    let owner = TestAccount::create("mirror-busy-space").await;
    let base = test_now_ms() - 600_000;
    let (room, channel) = setup_owned_channel(&owner, base);
    let sent = send_files(&owner, room, channel, FILES, base + 100).await;
    let book = owner.app.scoped_room_runtime.cached_mirrors();
    // A pass looks at about fourteen candidates between two plain messages.
    book.set_step_delay_for_test(Some(Duration::from_millis(7)));
    let runtime = spawn_cached_runtime(&owner);
    let admitted = Arc::new(AtomicUsize::new(0));
    let stop = tokio_util::sync::CancellationToken::new();
    let chatter = {
        let app = Arc::clone(&owner.app);
        let device = owner
            .unlocked
            .duplicate()
            .unwrap()
            .into_shared_signing_device();
        let admitted = Arc::clone(&admitted);
        let stop = stop.clone();
        tokio::spawn(async move {
            let mut last = 0;
            while !stop.is_cancelled() {
                tokio::time::sleep(Duration::from_millis(100)).await;
                last = test_now_ms().max(last + 1);
                app.scoped_rooms()
                    .send_text(&device, room, channel, "chatter", last)
                    .unwrap();
                admitted.fetch_add(1, Ordering::AcqRel);
            }
        })
    };
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(BTreeSet::from([room]));
    let guard = Duration::from_secs(3_600);
    wait_for(guard, || {
        let progress = progress(&owner, room);
        progress.enabled && progress.complete
    })
    .await;
    let walked = book.page_reads_for_test();
    let during = admitted.load(Ordering::Acquire);
    let finished = progress(&owner, room);
    // The chatter goes on across several cooldowns; each pass it wakes resumes finished.
    tokio::time::sleep(Duration::from_secs(10)).await;
    wait_for(guard, || {
        let progress = progress(&owner, room);
        progress.complete && progress.epoch > finished.epoch
    })
    .await;
    stop.cancel();
    chatter.await.unwrap();
    runtime.shutdown().await.unwrap();
    book.set_step_delay_for_test(None);
    assert!(
        during >= 10,
        "only {during} plain messages landed during the walk"
    );
    // One walk reads the file pages and one page of each other, empty, channel; one more
    // read is slack for a page read again after a rare abort.
    let pages = FILES.div_ceil(PAGE);
    let channels = governance::state(&owner.app, room)
        .unwrap()
        .channels()
        .count();
    assert!(
        walked <= pages + channels,
        "{walked} page reads for {pages} pages in {channels} channels: the walk restarted"
    );
    assert_eq!(
        book.page_reads_for_test(),
        walked,
        "a finished walk is not walked again"
    );
    assert_eq!(interest_count(&owner, room), FILES);
    assert!(
        sent.iter()
            .all(|(_, reference)| mirror_owned(&owner, reference))
    );
}

/// A governance change (a new channel) or a key epoch rotation while a candidate's proof waits
/// for its promotion: the promotion is refused, the next epoch begins from the start, and the
/// only interest ever recorded is one proven again after the change.
#[tokio::test]
async fn a_governance_or_key_epoch_change_mid_pass_restarts_it_and_promotes_nothing_stale() {
    for rotate in [false, true] {
        let owner = TestAccount::create("mirror-busy-governance").await;
        let base = test_now_ms() - 600_000;
        let (room, channel) = setup_owned_channel(&owner, base);
        let (_, reference) = send_files(&owner, room, channel, 1, base + 100)
            .await
            .remove(0);
        let pause = Arc::new(MirrorRuntimePause::new());
        owner
            .app
            .scoped_room_runtime
            .cached_mirrors()
            .pause_next_job(Arc::clone(&pause));
        let runtime = spawn_cached_runtime(&owner);
        owner
            .app
            .scoped_rooms()
            .set_mirrored_spaces(BTreeSet::from([room]));
        tokio::time::timeout(Duration::from_secs(60), pause.entered())
            .await
            .unwrap();
        let paused = progress(&owner, room);
        if rotate {
            rotate_channel_epoch(&owner, room, channel, base + 1_000);
        } else {
            owner
                .app
                .scoped_rooms()
                .create_channel(owner.device(), room, "second", base + 1_000)
                .unwrap();
        }
        pause.release();
        let guard = Duration::from_secs(60);
        wait_for(guard, || progress(&owner, room).epoch > paused.epoch).await;
        if !rotate {
            wait_for(guard, || {
                let progress = progress(&owner, room);
                progress.enabled && progress.complete
            })
            .await;
        }
        runtime.shutdown().await.unwrap();
        let held = owner
            .app
            .store()
            .mirror_interest_observation(room, reference.content_id)
            .unwrap();
        assert!(
            held.is_none_or(|held| held.epoch > paused.epoch),
            "rotate {rotate}: promoted on the proof made before the change"
        );
        assert_eq!(held.is_some(), mirror_owned(&owner, &reference));
        if !rotate {
            assert!(held.is_some(), "proven again under the new governance");
        }
    }
}

/// The message is deleted while its file's proof waits for its promotion: the promotion is
/// refused, the restarted walk finds no reference, and nothing is kept as mirror custody.
#[tokio::test]
async fn a_reference_deleted_mid_pass_is_not_kept_as_mirror_custody() {
    let owner = TestAccount::create("mirror-busy-deleted").await;
    let base = test_now_ms() - 600_000;
    let (room, channel) = setup_owned_channel(&owner, base);
    let (create, reference) = send_files(&owner, room, channel, 1, base + 100)
        .await
        .remove(0);
    let pause = Arc::new(MirrorRuntimePause::new());
    owner
        .app
        .scoped_room_runtime
        .cached_mirrors()
        .pause_next_job(Arc::clone(&pause));
    let runtime = spawn_cached_runtime(&owner);
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(BTreeSet::from([room]));
    tokio::time::timeout(Duration::from_secs(60), pause.entered())
        .await
        .unwrap();
    let paused = progress(&owner, room);
    owner
        .app
        .scoped_rooms()
        .delete_message(owner.device(), room, channel, create, base + 1_000)
        .unwrap();
    pause.release();
    wait_for(Duration::from_secs(60), || {
        let progress = progress(&owner, room);
        progress.enabled && progress.complete && progress.epoch > paused.epoch
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert_eq!(
        owner
            .app
            .store()
            .mirror_interest_observation(room, reference.content_id)
            .unwrap(),
        None
    );
    assert!(!mirror_owned(&owner, &reference));
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .mirror_status(room)
            .unwrap()
            .held_bytes,
        0
    );
}
