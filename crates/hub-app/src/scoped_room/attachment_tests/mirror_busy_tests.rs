//! A Space mirror in a busy Space, driven through the real cached mirror runtime on one owner
//! account. Plain messages land while a pass walks, here or in another Space, and the pass goes
//! on rather than walking again from the start. A governance, key epoch or reference change
//! mid-pass still restarts it, and the proof made before that change is never promoted. A
//! file whose promotion keeps being refused, or that is not provable here, is a gap the walk
//! goes past, and a walk made while governance waits for its clock is never carried.

use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use hub_store::{MirrorRoomProgress, PhysicalBlobKey, PhysicalBlobOwnerKind};

use super::*;
use crate::scoped_room::cached_mirror_runtime::{MirrorRuntimePause, PinHook};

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

/// Polls `condition` every 50 ms until it holds; `guard` is a hang guard only, in real time.
/// Paused time jumps from timer to timer whenever this runtime idles, as it does while the blob
/// store answers a pin from its own runtime, so the paused time a walk takes grows with how
/// loaded the machine is: a paused guard would fail a healthy walk on a busy machine.
async fn wait_for(guard: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + guard;
    while !condition() {
        assert!(
            std::time::Instant::now() < deadline,
            "the mirror runtime reaches the expected state"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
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
/// after the walk finished read no page at all. Paused time also runs on while a pin waits for
/// the blob store, so messages land between a proof and its promotion: the refused promotion
/// is retried with the stream already verified, never decrypted twice.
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
    // Real time (see `wait_for`); a red run stops well before ten minutes.
    let guard = Duration::from_secs(120);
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
    assert_eq!(
        book.stream_decrypts_for_test(),
        FILES,
        "a raced promotion reuses its verified stream"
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

/// A hook that admits a plain message in `room` from its own device whenever `admits` says so,
/// given the pinned content and how many pins came before it.
fn admitting_hook(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    admits: impl Fn(ContentId, usize) -> bool + Send + Sync + 'static,
) -> (PinHook, Arc<AtomicUsize>) {
    let app = Arc::clone(&owner.app);
    let device = owner
        .unlocked
        .duplicate()
        .unwrap()
        .into_shared_signing_device();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let last = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let hook: PinHook = Arc::new(move |content| {
        let call = seen.fetch_add(1, Ordering::AcqRel);
        if admits(content, call) {
            let at = test_now_ms().max(last.load(Ordering::Acquire) + 1);
            last.store(at, Ordering::Release);
            app.scoped_rooms()
                .send_text(&device, room, channel, "raced", at)
                .unwrap();
        }
    });
    (hook, calls)
}

/// Plain messages and new channels every 100 ms of paused time in another, never mirrored,
/// Space throughout the walk: they move nothing the mirrored Space's custody rests on, so its
/// walk neither restarts nor runs again, and its mirror holds every file.
#[tokio::test(start_paused = true)]
async fn chatter_in_another_space_neither_restarts_nor_rewalks_a_mirrored_one() {
    const SMALL: usize = 130;
    let owner = TestAccount::create("mirror-busy-other-space").await;
    let base = test_now_ms() - 600_000;
    let (room, channel) = setup_owned_channel(&owner, base);
    let sent = send_files(&owner, room, channel, SMALL, base + 100).await;
    let (other, other_channel) = setup_owned_channel(&owner, base + 1_000);
    let book = owner.app.scoped_room_runtime.cached_mirrors();
    book.set_step_delay_for_test(Some(Duration::from_millis(7)));
    let runtime = spawn_cached_runtime(&owner);
    let stop = tokio_util::sync::CancellationToken::new();
    let chatter = {
        let app = Arc::clone(&owner.app);
        let device = owner
            .unlocked
            .duplicate()
            .unwrap()
            .into_shared_signing_device();
        let stop = stop.clone();
        tokio::spawn(async move {
            let mut last = 0;
            let mut tick = 0;
            while !stop.is_cancelled() {
                tokio::time::sleep(Duration::from_millis(100)).await;
                last = test_now_ms().max(last + 1);
                tick += 1;
                let rooms = app.scoped_rooms();
                if tick % 10 == 0 {
                    rooms
                        .create_channel(&device, other, &format!("side {tick}"), last)
                        .unwrap();
                } else {
                    rooms
                        .send_text(&device, other, other_channel, "elsewhere", last)
                        .unwrap();
                }
            }
        })
    };
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(BTreeSet::from([room]));
    let guard = Duration::from_secs(120);
    wait_for(guard, || {
        let progress = progress(&owner, room);
        progress.enabled && progress.complete
    })
    .await;
    let walked = book.page_reads_for_test();
    let finished = progress(&owner, room);
    // Passes of the mirrored Space go on while the other one chatters; each resumes finished.
    for _ in 0..3 {
        owner
            .app
            .scoped_room_runtime
            .notify_cached_mirror_changed(room);
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    wait_for(guard, || {
        let progress = progress(&owner, room);
        progress.complete && progress.epoch > finished.epoch
    })
    .await;
    stop.cancel();
    chatter.await.unwrap();
    runtime.shutdown().await.unwrap();
    book.set_step_delay_for_test(None);
    let pages = SMALL.div_ceil(PAGE);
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
    assert!(
        sent.iter()
            .all(|(_, reference)| mirror_owned(&owner, reference))
    );
}

/// A plain message lands between the first file's proof and its promotion twice: each refused
/// promotion is retried under a fresh proof with the stream already verified, so the file is
/// held after one decrypt, as are the files after it.
#[tokio::test]
async fn a_raced_promotion_reuses_its_verified_stream_and_holds_the_file() {
    let owner = TestAccount::create("mirror-busy-reused-pin").await;
    let base = test_now_ms() - 600_000;
    let (room, channel) = setup_owned_channel(&owner, base);
    let sent = send_files(&owner, room, channel, 3, base + 100).await;
    let book = owner.app.scoped_room_runtime.cached_mirrors();
    let decrypts = book.stream_decrypts_for_test();
    let (hook, calls) = admitting_hook(&owner, room, channel, |_, call| call < 2);
    book.set_pin_hook_for_test(Some(hook));
    let runtime = spawn_cached_runtime(&owner);
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(BTreeSet::from([room]));
    wait_for(Duration::from_secs(60), || {
        sent.iter()
            .all(|(_, reference)| mirror_owned(&owner, reference))
    })
    .await;
    runtime.shutdown().await.unwrap();
    book.set_pin_hook_for_test(None);
    assert!(
        calls.load(Ordering::Acquire) >= 5,
        "the first file was promoted on its third attempt"
    );
    assert_eq!(
        book.stream_decrypts_for_test() - decrypts,
        sent.len(),
        "each file is decrypted once, however often its promotion was refused"
    );
    assert_eq!(interest_count(&owner, room), sent.len());
}

/// A plain message lands between the first file's proof and its promotion on every attempt:
/// once the attempts run out the file is a gap, and the walk goes on to hold the files after
/// it.
#[tokio::test]
async fn a_candidate_raced_on_every_attempt_is_a_gap_and_the_walk_goes_on() {
    let owner = TestAccount::create("mirror-busy-raced-gap").await;
    let base = test_now_ms() - 600_000;
    let (room, channel) = setup_owned_channel(&owner, base);
    let sent = send_files(&owner, room, channel, 3, base + 100).await;
    let victim = Arc::new(std::sync::Mutex::new(None));
    let first = Arc::clone(&victim);
    let (hook, _) = admitting_hook(&owner, room, channel, move |content, _| {
        *first.lock().unwrap().get_or_insert(content) == content
    });
    let book = owner.app.scoped_room_runtime.cached_mirrors();
    book.set_pin_hook_for_test(Some(hook));
    let runtime = spawn_cached_runtime(&owner);
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(BTreeSet::from([room]));
    wait_for(Duration::from_secs(60), || {
        let progress = progress(&owner, room);
        let Some(chosen) = *victim.lock().unwrap() else {
            return false;
        };
        progress.enabled
            && progress.complete
            && sent
                .iter()
                .filter(|(_, reference)| reference.content_id != chosen)
                .all(|(_, reference)| mirror_owned(&owner, reference))
    })
    .await;
    runtime.shutdown().await.unwrap();
    book.set_pin_hook_for_test(None);
    let chosen = victim.lock().unwrap().expect("a file was pinned");
    assert!(
        sent.iter()
            .filter(|(_, reference)| reference.content_id == chosen)
            .all(|(_, reference)| !mirror_owned(&owner, reference)),
        "every promotion of it was refused"
    );
    assert_eq!(interest_count(&owner, room), sent.len() - 1);
}

/// A reference row naming no stored message is never provable here: it is a gap, and the
/// files after it are still mirrored.
#[tokio::test]
async fn an_unreadable_reference_is_a_gap_and_later_files_are_still_mirrored() {
    let owner = TestAccount::create("mirror-busy-unreadable").await;
    let base = test_now_ms() - 600_000;
    let (room, channel) = setup_owned_channel(&owner, base);
    let sent = send_files(&owner, room, channel, 2, base + 100).await;
    // Origin and create all zero: the first row of the channel's references.
    let topic = index::channel_topic(room, channel).unwrap();
    let mut unreadable = hub_store::RoomScopedIndexDelta::for_room(room);
    unreadable.put(
        hub_store::RoomScopedIndexTable::AttachmentRefs,
        &hub_store::attachment_refs_key(
            topic,
            RoomOperationId::from_bytes([0; 32]),
            RoomOperationId::from_bytes([0; 32]),
        ),
        &[],
    );
    owner
        .app
        .store()
        .commit_room_scoped_index(&unreadable)
        .unwrap();
    let runtime = spawn_cached_runtime(&owner);
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(BTreeSet::from([room]));
    wait_for(Duration::from_secs(60), || {
        let progress = progress(&owner, room);
        progress.enabled
            && progress.complete
            && sent
                .iter()
                .all(|(_, reference)| mirror_owned(&owner, reference))
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert_eq!(interest_count(&owner, room), sent.len());
}

/// The Space and its first channel stay valid under a clock set behind, so its owner may mirror
/// it, but a second channel, and the files sent in it, are dated past that clock's future-dated
/// bound: governance waits for the clock, and the first walk finds none of those files. The
/// clock then catches up with no store write at all, which no custody stamp sees: a walk made
/// while governance waited proved nothing, so the next pass walks again and holds every file.
#[tokio::test]
async fn a_walk_while_governance_waits_for_the_clock_is_not_carried() {
    const BASE_MS: u64 = 100_000_000;
    const LATER_MS: u64 = BASE_MS + 4 * hub_room::FUTURE_DATED_MS;
    let owner = TestAccount::create("mirror-busy-future-dated").await;
    let (room, _) = setup_owned_channel(&owner, BASE_MS);
    let rooms = owner.app.scoped_rooms();
    let later = rooms
        .create_channel(owner.device(), room, "later", LATER_MS)
        .unwrap();
    rooms
        .ensure_writer_lane(owner.device(), room, later, LATER_MS + 10)
        .unwrap();
    let sent = send_files(&owner, room, later, 3, LATER_MS + 100).await;
    // The Space's genesis and the owner's standing are within the bound; the second channel is
    // not.
    governance::set_admission_clock(&owner.app, BASE_MS + 60_000);
    governance::reload(&owner.app, room);
    assert!(
        rooms.may_mirror(room).unwrap(),
        "the owner may mirror while the second channel waits"
    );
    let runtime = spawn_cached_runtime(&owner);
    rooms.set_mirrored_spaces(BTreeSet::from([room]));
    let guard = Duration::from_secs(60);
    wait_for(guard, || {
        let progress = progress(&owner, room);
        progress.enabled && progress.complete
    })
    .await;
    assert_eq!(
        interest_count(&owner, room),
        0,
        "nothing in the waiting channel is readable yet"
    );
    governance::set_admission_clock(&owner.app, LATER_MS + 10_000_000);
    governance::reload(&owner.app, room);
    owner
        .app
        .scoped_room_runtime
        .notify_cached_mirror_changed(room);
    wait_for(guard, || {
        sent.iter()
            .all(|(_, reference)| mirror_owned(&owner, reference))
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert_eq!(interest_count(&owner, room), sent.len());
}
