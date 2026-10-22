//! A Space mirror fetching the readable files it does not hold (`super::super::mirror_files`),
//! driven through the real cached mirror runtime on one owner account. The runtime's blob store
//! starts empty, so every file the owner sent is one this device does not hold; a stand-in
//! source "fetches" it from the owner's own store, the holder, the way the account's scoped
//! attachment fetch would, so a pass's discovery, order, budget, retries, disk floor, priority
//! and custody are exercised without a network. The real fetch path over real Iroh is
//! `crate::scoped_attachment_fetch_tests`'s mirror test.

use std::{
    collections::BTreeSet,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::ids::ContentId;
use hub_store::{PhysicalBlobKey, PhysicalBlobOwnerKind, VolumeSpace};

use super::*;
use crate::scoped_attachment_fetch::ForegroundFetches;
use crate::scoped_room::{
    CachedMirrorRuntime, MirrorFetchConfig, MirrorFetchFailure, MirrorFetchFuture,
    MirrorFileRequest, MirrorFileSource, MirrorFiles,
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
            Ok(())
        })
    }
}

/// A fixture owner whose runtime store starts empty, with `files` sent newest last.
struct MirrorFixture {
    owner: TestAccount,
    room: RoomId,
    references: Vec<ScopedMessageAttachmentReference>,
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
                    owner.staging_dir(),
                    base + 100 + index as u64,
                )
                .await
                .unwrap();
            references.push(message_reference(&owner, room, channel, sent.operation_id));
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
            references,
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

    fn spawn(&self, source: &Arc<HolderCopy>) -> CachedMirrorRuntime {
        let free = Arc::clone(&self.free_bytes);
        CachedMirrorRuntime::spawn(
            Arc::clone(&self.owner.app),
            self.owner
                .unlocked
                .duplicate()
                .unwrap()
                .into_shared_signing_device(),
            self.mirror_blobs.clone(),
            Some(MirrorFiles {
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
                },
            }),
        )
        .unwrap()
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
        self.owner
            .app
            .scoped_rooms()
            .mirror_status(self.room)
            .unwrap()
            .held_bytes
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
    // The floor of a 100 GiB volume is 5 GiB; resuming takes 6 GiB.
    fixture.free_bytes.store(GIB, Ordering::Release);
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
    fixture
        .free_bytes
        .store(5 * GIB + GIB / 2, Ordering::Release);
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
    fixture.free_bytes.store(7 * GIB, Ordering::Release);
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
