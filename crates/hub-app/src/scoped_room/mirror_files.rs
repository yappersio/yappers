//! A Space mirror's fetch of the readable files it does not hold yet, for the cached mirror
//! runtime (`cached_mirror_runtime`), which finds them while it pages the Space's attachment
//! references and keeps each one it fetched as mirror custody at once.
//!
//! - **One path.** Each file comes through the account's ordinary scoped attachment fetch
//!   ([`MirrorFileSource`], `crate::AccountAttachmentFetcher` in production): the same holder
//!   order, verification and permits as a download a person asks for.
//! - **Last in line.** One mirror fetch at a time per account, never while a fetch a person asked
//!   for runs ([`crate::scoped_attachment_fetch::ForegroundFetches`]): one starting drops the
//!   mirror's, whose verified ranges stay for its next try. The mirror's fetches together stay
//!   within [`MIRROR_FETCH_BYTES_PER_SECOND`].
//! - **Holders offline.** A file no holder served waits in a bounded retry set, each failure
//!   doubling its wait up to a cap; a full set takes no new file until one leaves it.
//! - **Disk floor.** No fetch starts while the data volume has less than
//!   max([`DISK_FLOOR_BYTES`], [`DISK_FLOOR_PERCENT`] % of it) free, and fetching resumes only
//!   at [`DISK_RESUME_MARGIN_BYTES`] above that. Each pause counts one notice
//!   ([`ScopedRoomUseCases::mirror_disk_pauses`]).
//! - **Storage limit.** A Space may have a limit ([`ScopedRoomUseCases::set_mirror_limits`]):
//!   no fetch starts that would take the bytes it holds, the maintained counter, past it.
//!   Nothing held is deleted; the pass stops there and passes again once the limit changes.
//! - **Off.** The job's stop token, a mirror that is no longer [`ScopedRoomUseCases::is_mirrored`]
//!   and the runtime's shutdown each end a fetch in flight.
use super::{ScopedRoomError, ScopedRoomUseCases};
use crate::{HubApp, StateInvalidationScope, scoped_attachment_fetch::ForegroundFetches};
use hub_core::ids::{CiphertextBlobHash, ContentId, RoomChannelId, RoomId, RoomOperationId};
use hub_store::VolumeSpace;
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
    sync::Arc,
};
use tokio::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const GIB: u64 = 1024 * 1024 * 1024;
/// The free space below which a mirror fetches nothing, unless the volume's
/// [`DISK_FLOOR_PERCENT`] is more.
pub(crate) const DISK_FLOOR_BYTES: u64 = 5 * GIB;
pub(crate) const DISK_FLOOR_PERCENT: u64 = 5;
/// How far above the floor the free space must climb before a paused mirror fetches again.
pub(crate) const DISK_RESUME_MARGIN_BYTES: u64 = GIB;
/// The byte rate all of an account's mirror fetches together keep within.
pub(crate) const MIRROR_FETCH_BYTES_PER_SECOND: u64 = 4 * 1024 * 1024;
/// How many files whose holders were offline wait for a retry at once.
const RETRY_BOUND: usize = 256;
/// How often a fetch in flight checks that its Space is still mirrored.
const OFF_CHECK: Duration = Duration::from_secs(1);
/// At most this often a change of the bytes a mirror holds is told to the desktop.
const STATUS_INTERVAL: Duration = Duration::from_secs(1);

/// One readable file a mirror does not hold: its referencing message and origin, and the
/// binding the origin's signed publication names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MirrorFileRequest {
    pub(crate) room_id: RoomId,
    pub(crate) channel_id: RoomChannelId,
    pub(crate) create_operation_id: RoomOperationId,
    pub(crate) origin_operation_id: RoomOperationId,
    pub(crate) content_id: ContentId,
    pub(crate) ciphertext_blob_hash: CiphertextBlobHash,
    pub(crate) ciphertext_bytes: u64,
}

/// Why a mirror fetch ended without the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MirrorFetchFailure {
    /// No holder was connected, granted a permit or delivered it.
    HoldersOffline,
    /// Anything else: the reference changed, the store refused, the clock failed.
    Unavailable,
}

pub(crate) type MirrorFetchFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), MirrorFetchFailure>> + Send + 'a>>;

/// Where a mirror's files come from: the account's scoped attachment fetch.
pub(crate) trait MirrorFileSource: Send + Sync {
    /// Fetches `request`'s ciphertext into the account's blob store and records its custody;
    /// `Ok` also when it is already held.
    fn fetch(&self, request: MirrorFileRequest) -> MirrorFetchFuture<'_>;
}

/// What the free-space probe reads: the data volume of the app it is given.
pub(crate) type VolumeProbe = Arc<dyn Fn(&HubApp) -> Option<VolumeSpace> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct MirrorFetchConfig {
    pub(crate) bytes_per_second: u64,
    /// The wait after a file's first failed fetch; each later failure doubles it.
    pub(crate) retry_first: Duration,
    pub(crate) retry_longest: Duration,
    /// How often a paused mirror looks at the free space again.
    pub(crate) disk_recheck: Duration,
    pub(crate) volume: VolumeProbe,
}

impl MirrorFetchConfig {
    pub(crate) fn production() -> Self {
        Self {
            bytes_per_second: MIRROR_FETCH_BYTES_PER_SECOND,
            retry_first: Duration::from_secs(30),
            retry_longest: Duration::from_secs(30 * 60),
            disk_recheck: Duration::from_secs(60),
            volume: Arc::new(|app: &HubApp| app.store().data_volume_space()),
        }
    }
}

/// What a cached mirror runtime fetches with (see the module doc).
pub(crate) struct MirrorFiles {
    pub(crate) source: Arc<dyn MirrorFileSource>,
    pub(crate) foreground: Arc<ForegroundFetches>,
    pub(crate) config: MirrorFetchConfig,
}

/// How one [`MirrorFetcher::fetch`] ended.
pub(super) enum Fetched {
    /// The file is held now.
    Got,
    /// Not now: it waits for a retry, the disk is nearly full, or it failed.
    Skipped,
    /// The Space's storage limit leaves no room for it: the pass fetches nothing more.
    AtLimit,
    /// The job is cancelled or the Space is no longer mirrored.
    Stop,
}

/// Whether a mirror fetches nothing now, from whether it was paused already: below the floor
/// pauses, and only the floor and its margin resume. An unknown volume never pauses.
pub(crate) fn disk_short(space: Option<VolumeSpace>, paused: bool) -> bool {
    let Some(space) = space else {
        return false;
    };
    let floor = DISK_FLOOR_BYTES.max(space.total_bytes / 100 * DISK_FLOOR_PERCENT);
    let needed = if paused {
        floor.saturating_add(DISK_RESUME_MARGIN_BYTES)
    } else {
        floor
    };
    space.free_bytes < needed
}

struct Retry {
    failures: u32,
    due: Instant,
    /// The runtime was already woken for this due time.
    woken: bool,
}

/// The files whose last fetch failed, by Space and content, at most [`RETRY_BOUND`].
#[derive(Default)]
pub(crate) struct RetrySet(BTreeMap<(RoomId, ContentId), Retry>);

impl RetrySet {
    /// Whether `key` may be fetched now: it is due, or new while there is room for it.
    pub(crate) fn admits(&self, key: (RoomId, ContentId), now: Instant) -> bool {
        match self.0.get(&key) {
            Some(retry) => retry.due <= now,
            None => self.0.len() < RETRY_BOUND,
        }
    }

    pub(crate) fn failed(
        &mut self,
        key: (RoomId, ContentId),
        now: Instant,
        first: Duration,
        longest: Duration,
    ) {
        let failures = self.0.get(&key).map_or(0, |retry| retry.failures);
        if failures == 0 && self.0.len() >= RETRY_BOUND {
            return;
        }
        let failures = failures.saturating_add(1);
        let wait = first
            .saturating_mul(1 << (failures - 1).min(16))
            .min(longest);
        self.0.insert(
            key,
            Retry {
                failures,
                due: now + wait,
                woken: false,
            },
        );
    }

    pub(crate) fn settled(&mut self, key: (RoomId, ContentId)) {
        self.0.remove(&key);
    }

    fn forget(&mut self, room: RoomId) {
        self.0.retain(|(held, _), _| *held != room);
    }

    /// The Spaces with a retry due by `now` not woken for yet.
    fn wake(&mut self, now: Instant) -> BTreeSet<RoomId> {
        let mut rooms = BTreeSet::new();
        for ((room, _), retry) in &mut self.0 {
            if !retry.woken && retry.due <= now {
                retry.woken = true;
                rooms.insert(*room);
            }
        }
        rooms
    }

    fn next_wake(&self) -> Option<Instant> {
        self.0
            .values()
            .filter(|retry| !retry.woken)
            .map(|retry| retry.due)
            .min()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// The runtime task's own fetch state (see the module doc).
pub(super) struct MirrorFetcher {
    files: MirrorFiles,
    retries: RetrySet,
    /// When the byte budget lets the next fetch start.
    next_start: Instant,
    /// While paused for the disk: when to look at the free space again.
    disk_recheck_at: Option<Instant>,
}

impl MirrorFetcher {
    pub(super) fn new(files: MirrorFiles) -> Self {
        Self {
            files,
            retries: RetrySet::default(),
            next_start: Instant::now(),
            disk_recheck_at: None,
        }
    }

    /// Fetches `request` unless it waits for a retry or the disk is nearly full, after every
    /// fetch a person asked for and within the byte budget.
    pub(super) async fn fetch(
        &mut self,
        app: &Arc<HubApp>,
        request: MirrorFileRequest,
        stop: &CancellationToken,
    ) -> Fetched {
        let key = (request.room_id, request.content_id);
        let book = app.scoped_room_runtime.cached_mirrors();
        if let Some(limit) = book.limit(request.room_id) {
            // One maintained counter row, never a walk of what the Space holds.
            let Ok(held) = app.store().mirror_room_held_bytes(request.room_id) else {
                return Fetched::Skipped;
            };
            if held.saturating_add(request.ciphertext_bytes) > limit {
                if book.set_at_limit(request.room_id, true) {
                    publish_mirror_change(app);
                }
                return Fetched::AtLimit;
            }
        }
        let now = Instant::now();
        // Paused for the disk, only the next recheck (`Self::wake`) reads the free space.
        if !self.retries.admits(key, now) || self.disk_recheck_at.is_some_and(|at| at > now) {
            return Fetched::Skipped;
        }
        let foreground = Arc::clone(&self.files.foreground);
        let source = Arc::clone(&self.files.source);
        loop {
            if !self.disk_allows(app) {
                return Fetched::Skipped;
            }
            let start = self.next_start;
            tokio::select! {
                () = stop.cancelled() => return Fetched::Stop,
                () = mirror_off(app, request.room_id) => return Fetched::Stop,
                () = async {
                    foreground.until(false).await;
                    tokio::time::sleep_until(start).await;
                } => {}
            }
            let outcome = tokio::select! {
                biased;
                () = stop.cancelled() => return Fetched::Stop,
                () = mirror_off(app, request.room_id) => return Fetched::Stop,
                // A person's fetch goes first; the ranges already here stay.
                () = foreground.until(true) => None,
                result = source.fetch(request) => Some(result),
            };
            let Some(result) = outcome else {
                continue;
            };
            let now = Instant::now();
            return match result {
                Ok(()) => {
                    if book.set_at_limit(request.room_id, false) {
                        publish_mirror_change(app);
                    }
                    self.retries.settled(key);
                    self.next_start = now.max(start) + self.pace(request.ciphertext_bytes);
                    Fetched::Got
                }
                Err(failure) => {
                    tracing::debug!(
                        room = ?request.room_id,
                        content = ?request.content_id,
                        ?failure,
                        "mirror fetch failed; retried later"
                    );
                    let config = &self.files.config;
                    self.retries
                        .failed(key, now, config.retry_first, config.retry_longest);
                    Fetched::Skipped
                }
            };
        }
    }

    /// `content` is held in `room` now, however it got here: no retry is left for it.
    pub(super) fn settled(&mut self, room: RoomId, content: ContentId) {
        self.retries.settled((room, content));
    }

    pub(super) fn forget(&mut self, room: RoomId) {
        self.retries.forget(room);
    }

    /// Marks dirty each Space with a retry due and, once the free space is back, every Space.
    pub(super) fn wake(&mut self, app: &Arc<HubApp>, now: Instant) {
        let book = app.scoped_room_runtime.cached_mirrors();
        if self.disk_recheck_at.is_some_and(|at| at <= now) {
            self.disk_recheck_at = None;
            if self.disk_allows(app) {
                book.changed(None);
            }
        }
        for room in self.retries.wake(now) {
            book.changed(Some(room));
        }
    }

    /// When [`Self::wake`] has work next.
    pub(super) fn next_wake(&self) -> Option<Instant> {
        match (self.disk_recheck_at, self.retries.next_wake()) {
            (Some(disk), Some(retry)) => Some(disk.min(retry)),
            (disk, retry) => disk.or(retry),
        }
    }

    fn pace(&self, bytes: u64) -> Duration {
        bytes
            .saturating_mul(1_000)
            .checked_div(self.files.config.bytes_per_second)
            .map_or(Duration::ZERO, Duration::from_millis)
    }

    /// Reads the free space and pauses or resumes; `true` when a fetch may start.
    fn disk_allows(&mut self, app: &Arc<HubApp>) -> bool {
        let book = app.scoped_room_runtime.cached_mirrors();
        let short = disk_short((self.files.config.volume)(app.as_ref()), book.disk_paused());
        if book.set_disk_paused(short) {
            publish_mirror_change(app);
        }
        self.disk_recheck_at = short.then(|| Instant::now() + self.files.config.disk_recheck);
        !short
    }
}

/// Returns once `room` is no longer mirrored here.
async fn mirror_off(app: &Arc<HubApp>, room: RoomId) {
    let mut tick = tokio::time::interval(OFF_CHECK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if !app.scoped_rooms().is_mirrored(room) {
            return;
        }
    }
}

/// Tells the desktop the mirror status changed ([`StateInvalidationScope::Mirror`]).
pub(super) fn publish_mirror_change(app: &HubApp) {
    if let Ok(Some(identity)) = app.store().local_identity() {
        let _ =
            app.publish_state_invalidation(identity.account_id(), [StateInvalidationScope::Mirror]);
    }
}

/// At most one [`publish_mirror_change`] per [`STATUS_INTERVAL`] for bytes a mirror newly
/// holds; [`Self::flush`] tells what is left.
#[derive(Default)]
pub(super) struct StatusPulse {
    last: Option<Instant>,
    pending: bool,
}

impl StatusPulse {
    pub(super) fn held_changed(&mut self, app: &HubApp) {
        let now = Instant::now();
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < STATUS_INTERVAL)
        {
            self.pending = true;
            return;
        }
        self.last = Some(now);
        self.pending = false;
        publish_mirror_change(app);
    }

    pub(super) fn flush(&mut self, app: &HubApp) {
        if std::mem::take(&mut self.pending) {
            self.last = Some(Instant::now());
            publish_mirror_change(app);
        }
    }
}

/// What this device keeps as the mirror of one Space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMirrorStatus {
    /// The bytes held as this Space's mirror custody.
    pub held_bytes: u64,
    /// Fetching is paused because the data volume is nearly full.
    pub paused_for_disk: bool,
    /// The Space's storage limit; `None` is unlimited.
    pub limit_bytes: Option<u64>,
    /// No new file is fetched: what it holds reached the limit, or the next file would cross it.
    pub at_limit: bool,
}

impl ScopedRoomUseCases {
    /// What this device keeps as `room_id`'s mirror: one maintained counter read, never a walk.
    pub fn mirror_status(&self, room_id: RoomId) -> Result<ScopedMirrorStatus, ScopedRoomError> {
        let held_bytes = self
            .app
            .store()
            .mirror_room_held_bytes(room_id)
            .map_err(|error| match error {
                hub_store::MirrorBookkeepingError::Store(error) => ScopedRoomError::Store(error),
                _ => ScopedRoomError::Store(hub_store::StoreError::Corrupt(
                    "mirror held bytes are unreadable",
                )),
            })?;
        let book = self.app.scoped_room_runtime.cached_mirrors();
        let limit_bytes = book.limit(room_id);
        Ok(ScopedMirrorStatus {
            held_bytes,
            paused_for_disk: book.disk_paused(),
            limit_bytes,
            at_limit: book.at_limit(room_id)
                || limit_bytes.is_some_and(|limit| held_bytes >= limit),
        })
    }

    /// Device-local storage limits of mirrored Spaces, in bytes; a Space left out is unlimited
    /// (the disk floor still applies). Replaces every earlier limit. A Space whose limit
    /// changed is passed again at once: raising it resumes fetching, lowering it below what is
    /// held only stops new fetches.
    pub fn set_mirror_limits(&self, limits: BTreeMap<RoomId, u64>) {
        self.app
            .scoped_room_runtime
            .cached_mirrors()
            .set_limits(limits);
        publish_mirror_change(&self.app);
    }

    /// Frees what `room`'s mirror holds when it turns off next: the mirror owner of each file
    /// it kept is removed rather than handed to normal eviction, so a file no other owner holds
    /// is collected. A file the user downloaded or sent keeps its own owner and stays. Call it
    /// before the mirror turns off; turning it on again first cancels it.
    pub fn free_mirror_on_off(&self, room: RoomId) {
        self.app.scoped_room_runtime.cached_mirrors().release(room);
    }

    /// How many times a nearly full disk paused this device's mirror fetching since the app
    /// started: one notice each.
    pub fn mirror_disk_pauses(&self) -> u64 {
        self.app.scoped_room_runtime.cached_mirrors().disk_pauses()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space(free_gib: u64, total_gib: u64) -> Option<VolumeSpace> {
        Some(VolumeSpace {
            free_bytes: free_gib * GIB,
            total_bytes: total_gib * GIB,
        })
    }

    #[test]
    fn the_disk_floor_pauses_below_it_and_resumes_only_with_its_margin() {
        // 5 GiB floor on a small volume, 5 % on a large one.
        assert!(disk_short(space(4, 50), false));
        assert!(!disk_short(space(5, 50), false));
        assert!(disk_short(space(49, 1_000), false));
        assert!(!disk_short(space(50, 1_000), false));
        // Paused, the floor alone does not resume; the margin above it does.
        assert!(disk_short(space(5, 50), true));
        assert!(!disk_short(space(6, 50), true));
        assert!(disk_short(space(50, 1_000), true));
        assert!(!disk_short(space(51, 1_000), true));
        assert!(!disk_short(None, true));
    }

    #[test]
    fn the_retry_set_doubles_each_wait_up_to_its_cap_and_stays_bounded() {
        let mut retries = RetrySet::default();
        let now = Instant::now();
        let first = Duration::from_secs(1);
        let longest = Duration::from_secs(5);
        let key = (RoomId::from_bytes([1; 32]), ContentId::from_bytes([1; 32]));
        assert!(retries.admits(key, now));
        for wait in [1, 2, 4, 5, 5] {
            retries.failed(key, now, first, longest);
            let due = now + Duration::from_secs(wait);
            assert!(!retries.admits(key, due - Duration::from_millis(1)));
            assert!(retries.admits(key, due));
        }
        assert_eq!(retries.wake(now + longest), BTreeSet::from([key.0]));
        assert!(
            retries.wake(now + longest).is_empty(),
            "woken once per due time"
        );
        retries.settled(key);
        for index in 0..RETRY_BOUND + 8 {
            let mut content = [0; 32];
            content[..8].copy_from_slice(&(index as u64).to_be_bytes());
            retries.failed((key.0, ContentId::from_bytes(content)), now, first, longest);
        }
        assert_eq!(retries.len(), RETRY_BOUND);
        let new = (key.0, ContentId::from_bytes([0xff; 32]));
        assert!(
            !retries.admits(new, now + longest),
            "a full set takes no new file"
        );
        retries.forget(key.0);
        assert_eq!(retries.len(), 0);
        assert!(retries.admits(new, now));
    }
}
