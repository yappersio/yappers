//! A Space mirror fetching the readable files it does not hold (`super::super::mirror_files`),
//! driven through the real cached mirror runtime on one owner account. The runtime's blob store
//! starts empty, so every file the owner sent is one this device does not hold; a stand-in
//! source "fetches" it from the owner's own store, the holder, the way the account's scoped
//! attachment fetch would, so a pass's discovery, order, budget, retries, disk floor, priority
//! and custody are exercised without a network. The real fetch path over real Iroh is
//! `crate::scoped_attachment_fetch_tests`'s mirror test; a file already held is answered as
//! that fetch answers it (`AlreadyAvailable`, through `crate::account_attachment_fetcher`'s
//! own mapping). The storage limit and freeing a mirror turned off are proven here too.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::ids::ContentId;
use hub_store::{PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind, VolumeSpace};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::account_attachment_fetcher::mirror_fetched;
use crate::scoped_attachment_fetch::ForegroundFetches;
use crate::scoped_room::mirror_files::{Fetched, MirrorFetcher, RETRY_BOUND};
use crate::scoped_room::{
    CachedMirrorRuntime, MirrorFetchConfig, MirrorFetchFailure, MirrorFetchFuture, MirrorFetched,
    MirrorFileMode, MirrorFileRequest, MirrorFileSource, MirrorFiles,
};

const GIB: u64 = 1024 * 1024 * 1024;

fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// Polls a cheap condition (atomics, one store row) until it holds; a hang guard only.
async fn wait_until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the mirror runtime reaches the expected state");
}

/// The stand-in holder: copies the ciphertext the owner's store holds into the mirror's store.
struct HolderCopy {
    holder: FilesystemBlobStore,
    target: FilesystemBlobStore,
    staging: tempfile::TempDir,
    online: AtomicBool,
    /// While set, a fetch waits here until it is dropped.
    gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
    started: AtomicUsize,
    finished: AtomicUsize,
    /// Fetches dropped before they ended.
    abandoned: AtomicUsize,
    order: Mutex<Vec<ContentId>>,
}

impl HolderCopy {
    fn new(holder: &FilesystemBlobStore, target: &FilesystemBlobStore) -> Arc<Self> {
        Arc::new(Self {
            holder: holder.clone(),
            target: target.clone(),
            staging: tempfile::tempdir().unwrap(),
            online: AtomicBool::new(true),
            gate: Mutex::new(None),
            started: AtomicUsize::new(0),
            finished: AtomicUsize::new(0),
            abandoned: AtomicUsize::new(0),
            order: Mutex::new(Vec::new()),
        })
    }

    fn started(&self) -> usize {
        self.started.load(Ordering::Acquire)
    }

    fn finished(&self) -> usize {
        self.finished.load(Ordering::Acquire)
    }
}

/// Counts a fetch dropped before it ended.
struct Unfinished<'a>(&'a AtomicUsize, bool);

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if !self.1 {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }
}

impl MirrorFileSource for HolderCopy {
    fn fetch(&self, request: MirrorFileRequest) -> MirrorFetchFuture<'_> {
        Box::pin(async move {
            let attempt = self.started.fetch_add(1, Ordering::AcqRel);
            let mut unfinished = Unfinished(&self.abandoned, false);
            let gate = self.gate.lock().unwrap().clone();
            if let Some(gate) = gate {
                gate.notified().await;
            }
            unfinished.1 = true;
            // Held already, as a download a person asked for may have left it: the account's
            // fetch answers `AlreadyAvailable` before it asks any holder.
            if matches!(
                self.target
                    .prepare_space_blob_fetch(
                        request.ciphertext_blob_hash,
                        request.ciphertext_bytes
                    )
                    .await
                    .map_err(|_| MirrorFetchFailure::Unavailable)?,
                hub_net::SpaceBlobFetchPreparation::Local(_)
            ) {
                return mirror_fetched(Err(ScopedAttachmentFetchError::AlreadyAvailable));
            }
            if !self.online.load(Ordering::Acquire) {
                return Err(MirrorFetchFailure::HoldersOffline);
            }
            let path = self.staging.path().join(format!("fetch-{attempt}.bin"));
            self.holder
                .export_ciphertext(request.ciphertext_blob_hash, &path)
                .await
                .map_err(|_| MirrorFetchFailure::Unavailable)?;
            self.target
                .import_pinned_scoped_attachment_ciphertext(
                    &path,
                    request.content_id,
                    request.ciphertext_blob_hash,
                    request.ciphertext_bytes,
                )
                .await
                .map_err(|_| MirrorFetchFailure::Unavailable)?;
            self.order.lock().unwrap().push(request.content_id);
            self.finished.fetch_add(1, Ordering::AcqRel);
            Ok(MirrorFetched::Acquired)
        })
    }
}

/// A fixture owner whose runtime store starts empty, with `files` sent newest last.
struct MirrorFixture {
    owner: TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    references: Vec<ScopedMessageAttachmentReference>,
    /// The message each of `references` was sent in.
    messages: Vec<RoomOperationId>,
    mirror_blobs: FilesystemBlobStore,
    _mirror_dir: tempfile::TempDir,
    foreground: Arc<ForegroundFetches>,
    /// What the free-space probe reports, of a 100 GiB volume.
    free_bytes: Arc<AtomicU64>,
}

impl MirrorFixture {
    async fn new(name: &str, files: usize) -> Self {
        let owner = TestAccount::create(name).await;
        let base = test_now_ms() - 60_000;
        let (room, channel) = setup_owned_channel(&owner, base);
        let mut references = Vec::new();
        let mut messages = Vec::new();
        for index in 0..files {
            let sent = owner
                .app
                .scoped_rooms()
                .send_with_attachments(
                    owner.device(),
                    &owner.blobs,
                    room,
                    channel,
                    "mirrored",
                    vec![outgoing_attachment(
                        owner.staging_dir(),
                        &format!("mirror-{index}.txt"),
                        "text/plain",
                        &[index as u8 + 1; 48],
                    )],
                    base + 100 + index as u64,
                )
                .await
                .unwrap();
            references.push(message_reference(&owner, room, channel, sent.operation_id));
            messages.push(sent.operation_id);
        }
        while !owner
            .app
            .scoped_rooms()
            .run_decrypt_chunk(owner.device(), room)
            .unwrap()
            .emptied
        {}
        let mirror_dir = tempfile::tempdir().unwrap();
        let mirror_blobs = FilesystemBlobStore::load(mirror_dir.path()).await.unwrap();
        Self {
            owner,
            room,
            channel,
            references,
            messages,
            mirror_blobs,
            _mirror_dir: mirror_dir,
            foreground: Arc::default(),
            free_bytes: Arc::new(AtomicU64::new(50 * GIB)),
        }
    }

    fn mirror(&self, on: bool) {
        let rooms = if on {
            BTreeSet::from([self.room])
        } else {
            BTreeSet::new()
        };
        self.owner.app.scoped_rooms().set_mirrored_spaces(rooms);
    }

    /// What the mirror fetches with: `source`, unpaced, with short retry and disk waits.
    fn files(&self, source: &Arc<HolderCopy>) -> MirrorFiles {
        let free = Arc::clone(&self.free_bytes);
        MirrorFiles {
            source: Arc::clone(source) as Arc<dyn MirrorFileSource>,
            foreground: Arc::clone(&self.foreground),
            config: MirrorFetchConfig {
                bytes_per_second: u64::MAX,
                retry_first: Duration::from_millis(50),
                retry_longest: Duration::from_millis(200),
                disk_recheck: Duration::from_millis(50),
                volume: Arc::new(move |_: &HubApp| {
                    Some(VolumeSpace {
                        free_bytes: free.load(Ordering::Acquire),
                        total_bytes: 100 * GIB,
                    })
                }),
                seeder: None,
            },
        }
    }

    fn spawn(&self, source: &Arc<HolderCopy>) -> CachedMirrorRuntime {
        CachedMirrorRuntime::spawn(
            Arc::clone(&self.owner.app),
            self.owner
                .unlocked
                .duplicate()
                .unwrap()
                .into_shared_signing_device(),
            self.mirror_blobs.clone(),
            Some(self.files(source)),
        )
        .unwrap()
    }

    /// The mirror's request for the file of `references[index]`.
    fn request(&self, index: usize) -> MirrorFileRequest {
        let reference = &self.references[index];
        MirrorFileRequest {
            room_id: self.room,
            channel_id: self.channel,
            create_operation_id: self.messages[index],
            origin_operation_id: reference.origin_operation_id,
            content_id: reference.content_id,
            ciphertext_blob_hash: reference.ciphertext_blob_hash,
            ciphertext_bytes: reference.ciphertext_bytes,
        }
    }

    fn mirror_owned(&self, reference: &ScopedMessageAttachmentReference) -> bool {
        let blob = PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes());
        self.owner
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

    fn all_mirror_owned(&self) -> bool {
        self.references
            .iter()
            .all(|reference| self.mirror_owned(reference))
    }

    async fn held_here(&self, reference: &ScopedMessageAttachmentReference) -> bool {
        matches!(
            self.mirror_blobs
                .prepare_space_blob_fetch(
                    reference.ciphertext_blob_hash,
                    reference.ciphertext_bytes
                )
                .await
                .unwrap(),
            hub_net::SpaceBlobFetchPreparation::Local(_)
        )
    }

    fn held_bytes(&self) -> u64 {
        self.status().held_bytes
    }

    fn status(&self) -> crate::ScopedMirrorStatus {
        self.owner
            .app
            .scoped_rooms()
            .mirror_status(self.room)
            .unwrap()
    }

    /// The mirror's storage limit; `None` is unlimited.
    fn limit(&self, bytes: Option<u64>) {
        self.owner
            .app
            .scoped_rooms()
            .set_mirror_limits(bytes.map(|bytes| (self.room, bytes)).into_iter().collect());
    }

    fn owners(&self, reference: &ScopedMessageAttachmentReference) -> Vec<PhysicalBlobOwnerKind> {
        let blob = PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes());
        self.owner
            .app
            .store()
            .physical_blobs()
            .owners(blob, 10)
            .unwrap()
            .into_iter()
            .map(|owner| owner.kind)
            .collect()
    }

    /// Makes every file someone else's, as a member's device holds them: a copy, not an own
    /// upload. `downloaded` is also complete in the mirror's store, the way a file the user
    /// downloaded before mirroring is; the others the mirror fetches itself.
    async fn as_copies(&self, source: &HolderCopy, downloaded: &ScopedMessageAttachmentReference) {
        self.make_copies();
        self.download(source, downloaded).await;
    }

    /// Makes every file someone else's: a copy owner, not an own upload.
    fn make_copies(&self) {
        let blobs = self.owner.app.store().physical_blobs();
        let now = test_now_ms();
        for reference in &self.references {
            let blob = PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes());
            let copy = PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(reference.content_id),
            };
            let own = PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachment(reference.content_id),
            };
            blobs
                .add_owner(blob, reference.ciphertext_bytes, copy, now)
                .unwrap();
            blobs
                .remove_owner(blob, reference.ciphertext_bytes, &own, now)
                .unwrap();
        }
    }

    /// Puts `downloaded`'s bytes in the mirror's store, as a download the user asked for does;
    /// its copy owner is the one [`Self::make_copies`] recorded.
    async fn download(&self, source: &HolderCopy, downloaded: &ScopedMessageAttachmentReference) {
        let path = source.staging.path().join("downloaded.bin");
        source
            .holder
            .export_ciphertext(downloaded.ciphertext_blob_hash, &path)
            .await
            .unwrap();
        source
            .target
            .import_pinned_scoped_attachment_ciphertext(
                &path,
                downloaded.content_id,
                downloaded.ciphertext_blob_hash,
                downloaded.ciphertext_bytes,
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_mirror_fetches_every_readable_file_it_lacks_newest_first_into_mirror_custody() {
    let fixture = MirrorFixture::new("mirror-fetch-gains", 3).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| fixture.all_mirror_owned()).await;
    wait_cached_progress(&fixture.owner, fixture.room, |progress| {
        progress.enabled && progress.complete
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert_eq!(source.finished(), 3, "each file fetched once");
    let newest_first: Vec<_> = fixture
        .references
        .iter()
        .rev()
        .map(|reference| reference.content_id)
        .collect();
    assert_eq!(*source.order.lock().unwrap(), newest_first);
    for reference in &fixture.references {
        assert!(
            fixture.held_here(reference).await,
            "the bytes are on this device"
        );
    }
    assert_eq!(
        fixture.held_bytes(),
        fixture
            .references
            .iter()
            .map(|reference| reference.ciphertext_bytes)
            .sum::<u64>()
    );
}

/// A bot account (docs/bots.md, "Storage") downloads no file of a Space it does not mirror:
/// the runtime runs, files are there to fetch, and nothing is asked for.
#[tokio::test]
async fn a_space_that_is_not_mirrored_fetches_no_file() {
    let fixture = MirrorFixture::new("mirror-fetch-not-mirrored", 3).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    fixture.mirror(false);
    let runtime = fixture.spawn(&source);
    tokio::time::sleep(Duration::from_millis(500)).await;
    runtime.shutdown().await.unwrap();
    assert_eq!(source.started(), 0, "no fetch was asked for");
    assert_eq!(fixture.held_bytes(), 0);
    for reference in &fixture.references {
        assert!(!fixture.mirror_owned(reference));
    }
}

/// A mirror whose file mode is `None` (`bot mirror on --files none`) keeps history only: its
/// pass completes and fetches no file.
#[tokio::test]
async fn a_mirror_with_no_files_fetches_no_file() {
    let fixture = MirrorFixture::new("mirror-fetch-files-none", 3).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    fixture
        .owner
        .app
        .scoped_rooms()
        .set_mirror_file_modes(BTreeMap::from([(fixture.room, MirrorFileMode::None)]));
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_cached_progress(&fixture.owner, fixture.room, |progress| {
        progress.enabled && progress.complete
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert_eq!(source.started(), 0, "no fetch was asked for");
    assert_eq!(fixture.held_bytes(), 0);
}

#[tokio::test]
async fn turning_the_mirror_off_cancels_its_fetch_in_flight() {
    let fixture = MirrorFixture::new("mirror-fetch-off", 1).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    *source.gate.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| source.started() == 1).await;
    let before = fixture
        .owner
        .app
        .store()
        .mirror_room_progress(fixture.room)
        .unwrap();
    fixture.mirror(false);
    wait_cached_progress(&fixture.owner, fixture.room, |progress| {
        !progress.enabled && progress.epoch > before.epoch
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert_eq!(
        source.abandoned.load(Ordering::Acquire),
        1,
        "the fetch was dropped"
    );
    assert_eq!(source.finished(), 0);
    assert!(!fixture.mirror_owned(&fixture.references[0]));
    assert!(!fixture.held_here(&fixture.references[0]).await);
    assert_eq!(fixture.held_bytes(), 0);
}

#[tokio::test]
async fn a_restarted_mirror_resumes_without_fetching_again() {
    let fixture = MirrorFixture::new("mirror-fetch-restart", 2).await;
    let first = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    fixture.mirror(true);
    let runtime = fixture.spawn(&first);
    wait_until(|| fixture.all_mirror_owned()).await;
    wait_cached_progress(&fixture.owner, fixture.room, |progress| {
        progress.enabled && progress.complete
    })
    .await;
    runtime.shutdown().await.unwrap();
    let done = fixture
        .owner
        .app
        .store()
        .mirror_room_progress(fixture.room)
        .unwrap();
    let decrypts = fixture
        .owner
        .app
        .scoped_room_runtime
        .cached_mirrors()
        .stream_decrypts_for_test();
    let second = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let runtime = fixture.spawn(&second);
    wait_cached_progress(&fixture.owner, fixture.room, |progress| {
        progress.enabled && progress.complete && progress.epoch > done.epoch
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert_eq!(first.finished(), 2);
    assert_eq!(second.started(), 0, "nothing is fetched again");
    assert_eq!(
        fixture
            .owner
            .app
            .scoped_room_runtime
            .cached_mirrors()
            .stream_decrypts_for_test(),
        decrypts,
        "nothing held is decrypted again"
    );
    assert!(fixture.all_mirror_owned());
}

#[tokio::test]
async fn a_nearly_full_disk_pauses_mirror_fetching_with_one_notice_until_space_returns() {
    let fixture = MirrorFixture::new("mirror-fetch-disk", 1).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let book = fixture.owner.app.scoped_room_runtime.cached_mirrors();
    let pauses = book.disk_pauses();
    use crate::scoped_room::mirror_files::{DISK_FLOOR_BYTES, DISK_RESUME_MARGIN_BYTES};
    fixture
        .free_bytes
        .store(DISK_FLOOR_BYTES - 1, Ordering::Release);
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| book.disk_paused()).await;
    wait_cached_progress(&fixture.owner, fixture.room, |progress| {
        progress.enabled && progress.complete
    })
    .await;
    assert!(
        fixture
            .owner
            .app
            .scoped_rooms()
            .mirror_status(fixture.room)
            .unwrap()
            .paused_for_disk
    );
    // Above the floor but below its margin: still paused, still one notice.
    fixture.free_bytes.store(
        DISK_FLOOR_BYTES + DISK_RESUME_MARGIN_BYTES / 2,
        Ordering::Release,
    );
    for _ in 0..4 {
        fixture
            .owner
            .app
            .scoped_room_runtime
            .notify_cached_mirror_changed(fixture.room);
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert!(book.disk_paused());
    assert_eq!(source.started(), 0, "nothing is fetched while paused");
    assert_eq!(book.disk_pauses(), pauses + 1, "one notice for the pause");
    fixture.free_bytes.store(
        DISK_FLOOR_BYTES + DISK_RESUME_MARGIN_BYTES,
        Ordering::Release,
    );
    wait_until(|| fixture.all_mirror_owned()).await;
    runtime.shutdown().await.unwrap();
    assert!(!book.disk_paused());
    assert_eq!(book.disk_pauses(), pauses + 1, "resuming is no new notice");
    assert_eq!(source.finished(), 1);
}

#[tokio::test]
async fn a_file_whose_holders_are_offline_is_retried_later_until_one_returns() {
    let fixture = MirrorFixture::new("mirror-fetch-offline", 1).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    source.online.store(false, Ordering::Release);
    fixture.mirror(true);
    let started = tokio::time::Instant::now();
    let runtime = fixture.spawn(&source);
    wait_until(|| source.started() >= 2).await;
    // Each retry waits for its backoff and the Space's pass cooldown: no spin.
    let attempts = source.started();
    let passes = started.elapsed().as_millis() / 2_000 + 2;
    assert!(
        attempts as u128 <= passes,
        "{attempts} attempts in {:?}",
        started.elapsed()
    );
    assert!(!fixture.mirror_owned(&fixture.references[0]));
    source.online.store(true, Ordering::Release);
    wait_until(|| fixture.all_mirror_owned()).await;
    runtime.shutdown().await.unwrap();
    assert_eq!(source.finished(), 1);
    assert!(fixture.held_here(&fixture.references[0]).await);
}

#[tokio::test]
async fn a_fetch_a_person_asked_for_goes_before_a_mirror_fetch() {
    let fixture = MirrorFixture::new("mirror-fetch-priority", 2).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    // A person's download runs: the mirror starts nothing.
    let download = fixture.foreground.begin();
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(source.started(), 0);
    // A mirror fetch in flight gives way to a download that starts.
    let gate = Arc::new(tokio::sync::Notify::new());
    *source.gate.lock().unwrap() = Some(Arc::clone(&gate));
    drop(download);
    wait_until(|| source.started() == 1).await;
    let download = fixture.foreground.begin();
    wait_until(|| source.abandoned.load(Ordering::Acquire) == 1).await;
    *source.gate.lock().unwrap() = None;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        source.started(),
        1,
        "no mirror fetch while the download runs"
    );
    drop(download);
    wait_until(|| fixture.all_mirror_owned()).await;
    runtime.shutdown().await.unwrap();
    assert_eq!(source.finished(), 2);
}

/// At its limit a mirror starts no fetch that would cross it; raising the limit fetches the
/// next file at once, and unlimited the rest.
#[tokio::test]
async fn a_mirror_stops_at_its_limit_and_resumes_when_the_limit_is_raised_or_lifted() {
    let fixture = MirrorFixture::new("mirror-limit-resume", 3).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let [oldest, middle, newest] = [0, 1, 2].map(|index| &fixture.references[index]);
    fixture.limit(Some(newest.ciphertext_bytes));
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| fixture.mirror_owned(newest) && fixture.status().at_limit).await;
    assert_eq!(source.finished(), 1, "only the newest file fits");
    assert_eq!(fixture.held_bytes(), newest.ciphertext_bytes);
    assert_eq!(fixture.status().limit_bytes, Some(newest.ciphertext_bytes));
    assert!(!fixture.mirror_owned(middle) && !fixture.mirror_owned(oldest));

    fixture.limit(Some(newest.ciphertext_bytes + middle.ciphertext_bytes));
    wait_until(|| fixture.mirror_owned(middle) && fixture.status().at_limit).await;
    assert_eq!(source.finished(), 2);
    assert!(!fixture.mirror_owned(oldest));

    fixture.limit(None);
    wait_until(|| fixture.all_mirror_owned()).await;
    runtime.shutdown().await.unwrap();
    assert_eq!(source.finished(), 3);
    let status = fixture.status();
    assert_eq!(status.limit_bytes, None);
    assert!(!status.at_limit);
    assert_eq!(
        status.held_bytes,
        fixture
            .references
            .iter()
            .map(|reference| reference.ciphertext_bytes)
            .sum::<u64>()
    );
}

/// A limit lowered below what the mirror holds stops the fetch in flight and every new one,
/// and deletes nothing it holds.
#[tokio::test]
async fn lowering_a_limit_below_what_a_mirror_holds_stops_new_fetches_and_deletes_nothing() {
    let fixture = MirrorFixture::new("mirror-limit-lower", 3).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let newest = &fixture.references[2];
    fixture.limit(Some(newest.ciphertext_bytes));
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| fixture.mirror_owned(newest) && fixture.status().at_limit).await;
    // Lifted, the next fetch starts and waits in flight.
    *source.gate.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    fixture.limit(None);
    wait_until(|| source.started() == 2).await;
    fixture.limit(Some(1));
    wait_until(|| source.abandoned.load(Ordering::Acquire) == 1).await;
    *source.gate.lock().unwrap() = None;
    for _ in 0..3 {
        fixture
            .owner
            .app
            .scoped_room_runtime
            .notify_cached_mirror_changed(fixture.room);
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    wait_until(|| fixture.status().at_limit).await;
    runtime.shutdown().await.unwrap();
    assert_eq!(source.started(), 2, "no fetch starts below the limit");
    assert_eq!(source.finished(), 1);
    let status = fixture.status();
    assert_eq!(
        status.held_bytes, newest.ciphertext_bytes,
        "nothing held is dropped"
    );
    assert!(status.held_bytes > status.limit_bytes.unwrap());
    assert!(fixture.mirror_owned(newest));
    assert!(
        fixture.held_here(newest).await,
        "its bytes stay on this device"
    );
}

/// At its limit a mirror passes again only when something happens in the Space, each pass
/// reading at most a page or so from where the proven walk stopped: no busy loop, no rewalk.
#[tokio::test]
async fn at_its_limit_a_mirror_neither_spins_nor_rewalks_the_space() {
    let fixture = MirrorFixture::new("mirror-limit-quiet", 3).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let book = fixture.owner.app.scoped_room_runtime.cached_mirrors();
    fixture.limit(Some(fixture.references[2].ciphertext_bytes));
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| fixture.status().at_limit).await;
    wait_cached_progress(&fixture.owner, fixture.room, |progress| {
        progress.enabled && progress.complete
    })
    .await;
    // Past any pass already due, nothing happens without activity.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let quiet = book.page_reads_for_test();
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(
        book.page_reads_for_test(),
        quiet,
        "no pass without activity"
    );
    let activity = 2;
    for _ in 0..activity {
        fixture
            .owner
            .app
            .scoped_room_runtime
            .notify_cached_mirror_changed(fixture.room);
        tokio::time::sleep(Duration::from_millis(2_200)).await;
    }
    runtime.shutdown().await.unwrap();
    let reads = book.page_reads_for_test() - quiet;
    assert!(
        (1..=2 * activity).contains(&reads),
        "{reads} page reads for {activity} wakes"
    );
    assert_eq!(source.started(), 1, "nothing more is fetched at the limit");
}

/// Freeing a mirror turned off removes only what it alone held: a file it fetched goes to
/// the collector, a file the user downloaded keeps its own copy owner, and nothing is held.
#[tokio::test]
async fn freeing_a_mirror_turned_off_removes_only_what_it_alone_held() {
    let fixture = MirrorFixture::new("mirror-free", 2).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let [downloaded, fetched] = [0, 1].map(|index| &fixture.references[index]);
    fixture.as_copies(&source, downloaded).await;
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| fixture.all_mirror_owned()).await;
    assert_eq!(source.finished(), 1, "the downloaded file needs no fetch");
    assert!(
        fixture
            .owners(downloaded)
            .contains(&PhysicalBlobOwnerKind::ScopedAttachmentCopy(
                downloaded.content_id
            )),
        "the download keeps its own owner beside the mirror's"
    );
    assert_eq!(
        fixture.owners(fetched),
        vec![PhysicalBlobOwnerKind::ScopedAttachmentMirror(
            fetched.content_id
        )]
    );

    fixture
        .owner
        .app
        .scoped_rooms()
        .free_mirror_on_off(fixture.room);
    fixture.mirror(false);
    wait_until(|| fixture.held_bytes() == 0 && fixture.owners(fetched).is_empty()).await;
    runtime.shutdown().await.unwrap();
    assert_eq!(
        fixture.owners(downloaded),
        vec![PhysicalBlobOwnerKind::ScopedAttachmentCopy(
            downloaded.content_id
        )]
    );
    assert!(fixture.held_here(downloaded).await, "the download stays");
    let blob = PhysicalBlobKey::from_bytes(*fetched.ciphertext_blob_hash.as_bytes());
    assert!(
        fixture
            .owner
            .app
            .store()
            .physical_blobs()
            .get(blob)
            .unwrap()
            .is_none_or(|record| record.eligible_after_ms.is_some()),
        "the fetched file is due for collection"
    );
}

/// Turned off without freeing, a mirror's files stay under normal eviction as copies.
#[tokio::test]
async fn a_mirror_turned_off_without_freeing_keeps_its_files_as_evictable_copies() {
    let fixture = MirrorFixture::new("mirror-off-keep", 2).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let [downloaded, fetched] = [0, 1].map(|index| &fixture.references[index]);
    fixture.as_copies(&source, downloaded).await;
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| fixture.all_mirror_owned()).await;
    fixture.mirror(false);
    wait_until(|| {
        fixture.held_bytes() == 0
            && !fixture.mirror_owned(downloaded)
            && !fixture.mirror_owned(fetched)
    })
    .await;
    runtime.shutdown().await.unwrap();
    for reference in [downloaded, fetched] {
        assert_eq!(
            fixture.owners(reference),
            vec![PhysicalBlobOwnerKind::ScopedAttachmentCopy(
                reference.content_id
            )]
        );
        assert!(fixture.held_here(reference).await);
    }
}

/// C1-01: a download a person asks for while the mirror fetches the same file goes first and
/// lands; the mirror's fetch then resumes, finds the file held (the account fetch's real
/// `AlreadyAvailable`) and keeps it beside the download's own copy owner rather than taking it
/// over. Freeing the mirror turned off later removes only the mirror's owner: the download
/// stays.
#[tokio::test]
async fn a_download_that_overtook_a_mirror_fetch_keeps_its_own_owner_through_a_free() {
    let fixture = MirrorFixture::new("mirror-fetch-overtaken", 1).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let downloaded = &fixture.references[0];
    fixture.make_copies();
    *source.gate.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| source.started() == 1).await;
    // The person's download starts: the mirror's fetch gives way, and the download lands.
    let download = fixture.foreground.begin();
    wait_until(|| source.abandoned.load(Ordering::Acquire) == 1).await;
    *source.gate.lock().unwrap() = None;
    fixture.download(&source, downloaded).await;
    drop(download);
    wait_until(|| fixture.mirror_owned(downloaded)).await;
    assert_eq!(source.started(), 2, "the mirror's fetch resumed once");
    assert_eq!(source.finished(), 0, "and found the file held");
    assert!(
        fixture
            .owners(downloaded)
            .contains(&PhysicalBlobOwnerKind::ScopedAttachmentCopy(
                downloaded.content_id
            )),
        "the download keeps its own owner beside the mirror's"
    );

    fixture
        .owner
        .app
        .scoped_rooms()
        .free_mirror_on_off(fixture.room);
    fixture.mirror(false);
    wait_until(|| fixture.held_bytes() == 0 && !fixture.mirror_owned(downloaded)).await;
    runtime.shutdown().await.unwrap();
    assert_eq!(
        fixture.owners(downloaded),
        vec![PhysicalBlobOwnerKind::ScopedAttachmentCopy(
            downloaded.content_id
        )]
    );
    assert!(fixture.held_here(downloaded).await, "the download stays");
}

/// C1-03: a retry set full of failures no pass asks for again -- the files of messages since
/// deleted, here of another Space -- does not keep a newly available file out: it is fetched
/// at once, and the set stays bounded.
#[tokio::test]
async fn a_new_file_is_fetched_while_a_full_retry_set_of_stale_failures_waits() {
    let fixture = MirrorFixture::new("mirror-fetch-full-retries", 1).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    fixture.mirror(true);
    let mut fetcher = MirrorFetcher::new(fixture.files(&source));
    let gone = RoomId::from_bytes([0x5a; 32]);
    let now = tokio::time::Instant::now();
    for index in 0..RETRY_BOUND {
        let mut content = [0; 32];
        content[..8].copy_from_slice(&(index as u64).to_be_bytes());
        fetcher
            .retries_for_test()
            .failed((gone, ContentId::from_bytes(content)), now);
    }
    assert_eq!(fetcher.retries_for_test().len(), RETRY_BOUND);
    let fetched = fetcher
        .fetch(
            &fixture.owner.app,
            fixture.request(0),
            &CancellationToken::new(),
        )
        .await;
    assert!(matches!(fetched, Fetched::Got { acquired: true }));
    assert_eq!(source.finished(), 1);
    assert!(fixture.held_here(&fixture.references[0]).await);
    assert_eq!(fetcher.retries_for_test().len(), RETRY_BOUND);
}

/// C1-04: the user turned the mirror off with "free" and the app closed before the cleanup
/// ran. The next start notes the free again before its runtime starts, as the desktop does
/// from the free it kept on disk, and the runtime's first cleanup does it: what the mirror
/// alone held goes, a download keeps its own owner.
#[tokio::test]
async fn a_free_noted_again_after_a_restart_is_done_by_the_next_runtime() {
    let fixture = MirrorFixture::new("mirror-free-restart", 2).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let [downloaded, fetched] = [0, 1].map(|index| &fixture.references[index]);
    fixture.as_copies(&source, downloaded).await;
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    wait_until(|| fixture.all_mirror_owned()).await;
    runtime.shutdown().await.unwrap();

    let rooms = fixture.owner.app.scoped_rooms();
    rooms.free_mirror_on_off(fixture.room);
    fixture.mirror(false);
    let runtime = fixture.spawn(&source);
    wait_until(|| fixture.held_bytes() == 0 && fixture.owners(fetched).is_empty()).await;
    runtime.shutdown().await.unwrap();
    assert_eq!(
        fixture.owners(downloaded),
        vec![PhysicalBlobOwnerKind::ScopedAttachmentCopy(
            downloaded.content_id
        )]
    );
    assert!(fixture.held_here(downloaded).await, "the download stays");
}

/// A file sent after a finished pass, while the mirror ran or while it was stopped, is fetched:
/// the reference add moves the custody stamp, and the next pass judges it.
#[tokio::test]
async fn a_file_sent_after_a_finished_pass_is_fetched_running_or_restarted() {
    for restart in [false, true] {
        let fixture = MirrorFixture::new(&format!("mirror-fetch-later-{restart}"), 2).await;
        let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
        fixture.mirror(true);
        let mut runtime = Some(fixture.spawn(&source));
        wait_until(|| fixture.all_mirror_owned()).await;
        wait_cached_progress(&fixture.owner, fixture.room, |progress| {
            progress.enabled && progress.complete
        })
        .await;
        if restart {
            runtime.take().unwrap().shutdown().await.unwrap();
        }
        let sent = fixture
            .owner
            .app
            .scoped_rooms()
            .send_with_attachments(
                fixture.owner.device(),
                &fixture.owner.blobs,
                fixture.room,
                fixture.channel,
                "later",
                vec![outgoing_attachment(
                    fixture.owner.staging_dir(),
                    "later.txt",
                    "text/plain",
                    &[9; 48],
                )],
                test_now_ms(),
            )
            .await
            .unwrap();
        while !fixture
            .owner
            .app
            .scoped_rooms()
            .run_decrypt_chunk(fixture.owner.device(), fixture.room)
            .unwrap()
            .emptied
        {}
        let later = message_reference(
            &fixture.owner,
            fixture.room,
            fixture.channel,
            sent.operation_id,
        );
        let runtime = runtime.unwrap_or_else(|| fixture.spawn(&source));
        wait_until(|| fixture.mirror_owned(&later)).await;
        runtime.shutdown().await.unwrap();
        assert_eq!(
            source.finished(),
            3,
            "restart {restart}: the later file fetched"
        );
    }
}

/// A pass error's wait doubles from the first to the longest and stays there, with no cap on
/// the tries; a Space woken for its due time is not woken again; a completed pass or a change
/// starts the wait over.
#[test]
fn a_pass_error_waits_doubling_up_to_the_longest_and_a_reset_starts_it_over() {
    use crate::scoped_room::cached_mirror_runtime::PassRetries;
    let room = RoomId::from_bytes([3; 32]);
    let first = Duration::from_secs(30);
    let longest = Duration::from_secs(30 * 60);
    let mut retries = PassRetries::new(first, longest);
    let start = tokio::time::Instant::now();
    let mut now = start;
    let mut waits = Vec::new();
    for _ in 0..12 {
        let due = retries.failed(room, now);
        waits.push(due - now);
        assert_eq!(retries.next_wake(), Some(due));
        assert!(retries.wake(due - Duration::from_millis(1)).is_empty());
        assert_eq!(retries.wake(due), vec![room]);
        assert!(retries.wake(due).is_empty(), "woken once per due time");
        assert_eq!(retries.next_wake(), None);
        now = due;
    }
    let secs: Vec<u64> = waits.iter().map(Duration::as_secs).collect();
    assert_eq!(
        secs,
        [
            30, 60, 120, 240, 480, 960, 1800, 1800, 1800, 1800, 1800, 1800
        ]
    );
    retries.reset(Some(room));
    assert_eq!(retries.failed(room, now) - now, first);
    retries.reset(None);
    assert_eq!(retries.next_wake(), None);
}

/// A pass that keeps ending in an error is passed again on its doubling wait, never in a loop,
/// with nothing changing in the Space; once the error goes away the next retry fetches the file.
#[tokio::test]
async fn a_failed_pass_is_retried_with_backoff_and_then_fetches_the_file() {
    let fixture = MirrorFixture::new("mirror-fetch-pass-retry", 1).await;
    let source = HolderCopy::new(&fixture.owner.blobs, &fixture.mirror_blobs);
    let book = fixture.owner.app.scoped_room_runtime.cached_mirrors();
    book.set_pass_retry_for_test(Duration::from_millis(2_500), Duration::from_secs(5));
    book.fail_passes_for_test(u64::MAX);
    fixture.mirror(true);
    let runtime = fixture.spawn(&source);
    // The passes the setup's own changes start end within a cooldown; after that only the
    // retries pass the Space. Watch them, each start's time.
    wait_until(|| book.pass_starts_for_test() >= 1).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut seen = book.pass_starts_for_test();
    let mut starts = Vec::new();
    let watch = tokio::time::Instant::now();
    while watch.elapsed() < Duration::from_secs(16) {
        let now = book.pass_starts_for_test();
        if now != seen {
            assert_eq!(now, seen + 1, "one pass at a time, never a burst");
            starts.push(tokio::time::Instant::now());
            seen = now;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(source.started(), 0, "no failing pass fetched anything");
    // Waits of 2.5 s doubling to 5 s: three or four retries in 16 s, a loop would be dozens.
    assert!(
        (2..=4).contains(&starts.len()),
        "{} retries in 16 s",
        starts.len()
    );
    for pair in starts.windows(2) {
        let gap = pair[1] - pair[0];
        assert!(
            gap >= Duration::from_millis(4_500),
            "retries {gap:?} apart; the wait reached its longest"
        );
    }
    book.fail_passes_for_test(0);
    let before = book.pass_starts_for_test();
    wait_until(|| fixture.all_mirror_owned()).await;
    runtime.shutdown().await.unwrap();
    assert!(
        book.pass_starts_for_test() > before,
        "a retry passed the Space"
    );
    assert_eq!(source.finished(), 1, "the retry fetched the file");
}
