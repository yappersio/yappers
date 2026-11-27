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
//!   doubling its wait up to a cap. A holder coming back in its Space -- a session starting, a
//!   member coming online or announcing a file -- makes the Space's waiting files due at once
//!   (`CachedMirrorBook::holder_back`, test 0.0.1 #211). A wait due a whole capped wait ago that no pass came back
//!   for leaves the set (its reference is gone). A full set still takes a new file in place of
//!   one of a Space holding more than its share, or of one whose holders stayed away through
//!   the capped wait ([`RetrySet::admits`]), so failures never shut new files out for good.
//! - **Who got it.** A fetch that finds the file already held ([`MirrorFetched::AlreadyHeld`]),
//!   most often by a download a person asked for while the mirror's fetch gave way, leaves that
//!   download's copy owner in place; only bytes this fetch brought in become the mirror's.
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
pub(super) const RETRY_BOUND: usize = 256;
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

/// How a mirror fetch that ended with the file held got it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MirrorFetched {
    /// This fetch brought the bytes in: the copy owner it recorded becomes the mirror's.
    Acquired,
    /// The file was held already, by whatever fetched it first: its owner stays beside the
    /// mirror's.
    AlreadyHeld,
}

pub(crate) type MirrorFetchFuture<'a> =
    Pin<Box<dyn Future<Output = Result<MirrorFetched, MirrorFetchFailure>> + Send + 'a>>;

/// Where a mirror's files come from: the account's scoped attachment fetch.
pub(crate) trait MirrorFileSource: Send + Sync {
    /// Fetches `request`'s ciphertext into the account's blob store and records its custody,
    /// or finds it already held.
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
    /// Multi-account Seeder: the download every seeder shares, and its pause; `None` for the
    /// open account.
    pub(crate) seeder: Option<Arc<crate::SeederBudget>>,
}

impl MirrorFetchConfig {
    pub(crate) fn production() -> Self {
        Self {
            bytes_per_second: MIRROR_FETCH_BYTES_PER_SECOND,
            retry_first: Duration::from_secs(30),
            retry_longest: Duration::from_secs(30 * 60),
            disk_recheck: Duration::from_secs(60),
            volume: Arc::new(|app: &HubApp| app.store().data_volume_space()),
            seeder: None,
        }
    }

    /// The same fetches within `budget`, the budget every seeder shares.
    #[must_use]
    pub(crate) fn with_seeder_budget(mut self, budget: Arc<crate::SeederBudget>) -> Self {
        self.seeder = Some(budget);
        self
    }
}

/// Which files a mirrored Space's mirror fetches; its message history is kept in every mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MirrorFileMode {
    /// Every readable file, within the storage limit.
    All,
    /// Only files sent within the last `max_age_ms`.
    Recent { max_age_ms: u64 },
    /// No files: history only.
    None,
}

impl MirrorFileMode {
    /// Whether a missing file sent at `created_at_ms` is fetched at `now_ms`.
    #[must_use]
    pub fn fetches(self, created_at_ms: u64, now_ms: u64) -> bool {
        match self {
            Self::All => true,
            Self::Recent { max_age_ms } => created_at_ms >= now_ms.saturating_sub(max_age_ms),
            Self::None => false,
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
    /// The file is held now; `acquired` when this fetch brought it in
    /// ([`MirrorFetched::Acquired`]).
    Got { acquired: bool },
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
    /// The wait reached the longest: the holders stayed away through every shorter one.
    capped: bool,
    /// The runtime was already woken for this due time.
    woken: bool,
}

/// The files whose last fetch failed, by Space and content, at most [`RETRY_BOUND`]; with the
/// first wait and the longest one it doubles up to.
pub(crate) struct RetrySet {
    entries: BTreeMap<(RoomId, ContentId), Retry>,
    first: Duration,
    longest: Duration,
}

impl RetrySet {
    pub(crate) fn new(first: Duration, longest: Duration) -> Self {
        Self {
            entries: BTreeMap::new(),
            first,
            longest,
        }
    }

    /// Whether `key` may be fetched now: it is due, or new while there is room for it or an
    /// entry it may take the place of ([`Self::victim`]).
    pub(crate) fn admits(&mut self, key: (RoomId, ContentId), now: Instant) -> bool {
        if let Some(retry) = self.entries.get(&key) {
            return retry.due <= now;
        }
        if self.entries.len() < RETRY_BOUND {
            return true;
        }
        self.age_out(now);
        self.entries.len() < RETRY_BOUND || self.victim(key.0).is_some()
    }

    pub(crate) fn failed(&mut self, key: (RoomId, ContentId), now: Instant) {
        let failures = self.entries.get(&key).map_or(0, |retry| retry.failures);
        if failures == 0 && self.entries.len() >= RETRY_BOUND {
            self.age_out(now);
            if self.entries.len() >= RETRY_BOUND {
                let Some(victim) = self.victim(key.0) else {
                    return;
                };
                self.entries.remove(&victim);
            }
        }
        let failures = failures.saturating_add(1);
        let wait = self.first.saturating_mul(1 << (failures - 1).min(16));
        self.entries.insert(
            key,
            Retry {
                failures,
                due: now + wait.min(self.longest),
                capped: wait >= self.longest,
                woken: false,
            },
        );
    }

    pub(crate) fn settled(&mut self, key: (RoomId, ContentId)) {
        self.entries.remove(&key);
    }

    /// A holder came back in `room`: each of its files waiting for a retry is due at `now`,
    /// its backoff kept for its next failure.
    pub(crate) fn due_now(&mut self, room: RoomId, now: Instant) {
        for ((held, _), retry) in &mut self.entries {
            if *held == room && retry.due > now {
                retry.due = now;
                retry.woken = false;
            }
        }
    }

    fn forget(&mut self, room: RoomId) {
        self.entries.retain(|(held, _), _| *held != room);
    }

    /// Drops each entry due a whole longest wait ago that no pass fetched again: its reference
    /// is gone (the message deleted or edited) or no pass reached it since. One still
    /// referenced comes back as new, its backoff from the start.
    fn age_out(&mut self, now: Instant) {
        let longest = self.longest;
        self.entries
            .retain(|_, retry| now.saturating_duration_since(retry.due) < longest);
    }

    /// The entry a new file of `room` takes the place of in a full set, if any: one of a Space
    /// holding more than `room` would once the new file came in, or one whose wait is capped;
    /// of those, from the Space holding the most, the most failed and latest due. Reads each
    /// of the at most [`RETRY_BOUND`] entries twice.
    fn victim(&self, room: RoomId) -> Option<(RoomId, ContentId)> {
        let mut held: BTreeMap<RoomId, usize> = BTreeMap::new();
        for (space, _) in self.entries.keys() {
            *held.entry(*space).or_default() += 1;
        }
        let newcomer = held.get(&room).copied().unwrap_or(0);
        self.entries
            .iter()
            .filter(|(key, retry)| retry.capped || held[&key.0] > newcomer + 1)
            .max_by_key(|(key, retry)| (held[&key.0], retry.failures, retry.due))
            .map(|(key, _)| *key)
    }

    /// The Spaces with a retry due by `now` not woken for yet.
    fn wake(&mut self, now: Instant) -> BTreeSet<RoomId> {
        self.age_out(now);
        let mut rooms = BTreeSet::new();
        for ((room, _), retry) in &mut self.entries {
            if !retry.woken && retry.due <= now {
                retry.woken = true;
                rooms.insert(*room);
            }
        }
        rooms
    }

    fn next_wake(&self) -> Option<Instant> {
        self.entries
            .values()
            .filter(|retry| !retry.woken)
            .map(|retry| retry.due)
            .min()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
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
        let retries = RetrySet::new(files.config.retry_first, files.config.retry_longest);
        Self {
            files,
            retries,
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
        let seeder = self.files.config.seeder.clone();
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
                    // Multi-account Seeder: after any pause, within the shared download.
                    if let Some(seeder) = &seeder {
                        seeder.wait_unpaused().await;
                        seeder.download().take(request.ciphertext_bytes).await;
                    }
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
                Ok(fetched) => {
                    if book.set_at_limit(request.room_id, false) {
                        publish_mirror_change(app);
                    }
                    self.retries.settled(key);
                    self.next_start = now.max(start) + self.pace(request.ciphertext_bytes);
                    Fetched::Got {
                        acquired: fetched == MirrorFetched::Acquired,
                    }
                }
                Err(failure) => {
                    tracing::debug!(
                        room = ?request.room_id,
                        content = ?request.content_id,
                        ?failure,
                        "mirror fetch failed; retried later"
                    );
                    self.retries.failed(key, now);
                    Fetched::Skipped
                }
            };
        }
    }

    #[cfg(test)]
    pub(super) fn retries_for_test(&mut self) -> &mut RetrySet {
        &mut self.retries
    }

    /// `content` is held in `room` now, however it got here: no retry is left for it.
    pub(super) fn settled(&mut self, room: RoomId, content: ContentId) {
        self.retries.settled((room, content));
    }

    pub(super) fn forget(&mut self, room: RoomId) {
        self.retries.forget(room);
    }

    /// Marks dirty each Space with a retry due and, once the free space is back, every Space.
    /// A Space where a holder came back has its waiting files due at once.
    pub(super) fn wake(&mut self, app: &Arc<HubApp>, now: Instant) {
        let book = app.scoped_room_runtime.cached_mirrors();
        for room in book.take_holders_back() {
            self.retries.due_now(room, now);
        }
        if self.disk_recheck_at.is_some_and(|at| at <= now) {
            self.disk_recheck_at = None;
            if self.disk_allows(app) {
                book.changed(None);
            }
        }
        for room in self.retries.wake(now) {
            book.rewalk(Some(room));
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

    /// Device-local file modes of mirrored Spaces (a headless server's `--files`); a Space
    /// left out fetches every file. Replaces every earlier mode. Message history is kept in
    /// every mode, and nothing already held is deleted.
    pub fn set_mirror_file_modes(&self, modes: BTreeMap<RoomId, MirrorFileMode>) {
        self.app
            .scoped_room_runtime
            .cached_mirrors()
            .set_file_modes(modes);
        publish_mirror_change(&self.app);
    }

    /// Frees what `room`'s mirror holds when it turns off next: the mirror owner of each file
    /// it kept is removed rather than handed to normal eviction, so a file no other owner holds
    /// is collected. A file the user downloaded or sent keeps its own owner and stays. Call it
    /// before the mirror turns off, and again at the next start while it may hold files (the
    /// choice lives in memory only); turning it on again first cancels it.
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

    #[test]
    fn file_modes_fetch_all_recent_or_nothing() {
        const DAY: u64 = 86_400_000;
        let now = 100 * DAY;
        assert!(MirrorFileMode::All.fetches(0, now));
        assert!(!MirrorFileMode::None.fetches(now, now));
        let recent = MirrorFileMode::Recent {
            max_age_ms: 30 * DAY,
        };
        assert!(recent.fetches(now - 30 * DAY, now));
        assert!(recent.fetches(now, now));
        assert!(!recent.fetches(now - 30 * DAY - 1, now));
        assert!(
            MirrorFileMode::Recent {
                max_age_ms: u64::MAX
            }
            .fetches(0, now)
        );
    }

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

    fn content(index: usize) -> ContentId {
        let mut content = [0; 32];
        content[..8].copy_from_slice(&(index as u64).to_be_bytes());
        ContentId::from_bytes(content)
    }

    #[test]
    fn the_retry_set_doubles_each_wait_up_to_its_cap_and_stays_bounded() {
        let first = Duration::from_secs(1);
        let longest = Duration::from_secs(5);
        let mut retries = RetrySet::new(first, longest);
        let now = Instant::now();
        let key = (RoomId::from_bytes([1; 32]), ContentId::from_bytes([1; 32]));
        assert!(retries.admits(key, now));
        for wait in [1, 2, 4, 5, 5] {
            retries.failed(key, now);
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
            retries.failed((key.0, content(index)), now);
        }
        assert_eq!(retries.len(), RETRY_BOUND);
        let new = (key.0, ContentId::from_bytes([0xff; 32]));
        assert!(
            !retries.admits(new, now + longest),
            "a full set of fresh failures of its own Space waits a new file of it"
        );
        retries.forget(key.0);
        assert_eq!(retries.len(), 0);
        assert!(retries.admits(new, now));
    }

    /// #211: a holder coming back in a Space makes its waiting files due at once, and only its
    /// own; the backoff stays for the next failure.
    #[test]
    fn a_holder_back_makes_its_spaces_waiting_files_due_at_once() {
        let mut retries = RetrySet::new(Duration::from_secs(30), Duration::from_secs(30 * 60));
        let now = Instant::now();
        let (room, other) = (RoomId::from_bytes([1; 32]), RoomId::from_bytes([2; 32]));
        let (mine, theirs) = ((room, content(1)), (other, content(2)));
        for _ in 0..3 {
            retries.failed(mine, now);
        }
        retries.failed(theirs, now);
        assert!(!retries.admits(mine, now));
        retries.due_now(room, now);
        assert!(retries.admits(mine, now));
        assert!(
            !retries.admits(theirs, now),
            "another Space's file still waits"
        );
        assert_eq!(retries.wake(now), BTreeSet::from([room]));
        retries.failed(mine, now);
        assert!(
            !retries.admits(mine, now + Duration::from_secs(8 * 30 - 1)),
            "its fourth failure waits its doubled backoff"
        );
        assert!(retries.admits(mine, now + Duration::from_secs(8 * 30)));
    }

    /// C1-03: 256 failures, stale or still failing, never shut a new file out: another Space's
    /// takes the place of one of the Space holding them all at once, its own Space's takes the
    /// place of one whose wait is capped, and entries no pass came back for age out. The set
    /// stays bounded throughout.
    #[test]
    fn a_full_retry_set_still_takes_new_files_and_ages_out_stale_ones() {
        let first = Duration::from_secs(1);
        let longest = Duration::from_secs(4);
        let mut retries = RetrySet::new(first, longest);
        let now = Instant::now();
        let stale = RoomId::from_bytes([1; 32]);
        let other = RoomId::from_bytes([2; 32]);
        for index in 0..RETRY_BOUND {
            retries.failed((stale, content(index)), now);
        }
        assert_eq!(retries.len(), RETRY_BOUND);

        // Another Space's new file goes at once, in place of one of the full Space's.
        let fresh = (other, ContentId::from_bytes([0xee; 32]));
        assert!(retries.admits(fresh, now));
        retries.failed(fresh, now);
        assert_eq!(retries.len(), RETRY_BOUND);
        assert!(!retries.admits(fresh, now), "it keeps its own backoff");
        assert!(retries.admits(fresh, now + first));

        // A new file of the full Space waits only until a wait there is capped.
        let own = (stale, ContentId::from_bytes([0xff; 32]));
        assert!(!retries.admits(own, now));
        let capped = (stale, content(0));
        retries.failed(capped, now);
        retries.failed(capped, now);
        assert!(retries.admits(own, now), "in place of the capped one");
        retries.failed(own, now);
        assert_eq!(retries.len(), RETRY_BOUND);
        assert!(
            !retries.admits(capped, now),
            "the capped one left the set and waits like any new file"
        );

        // Entries due a whole capped wait ago with no pass back for them leave on their own.
        let aging = now + first + longest;
        assert_eq!(
            retries.wake(aging - Duration::from_millis(1)),
            BTreeSet::from([stale, other])
        );
        assert_eq!(retries.len(), RETRY_BOUND);
        assert!(retries.wake(aging).is_empty());
        assert_eq!(retries.len(), 0, "the stale entries aged out");
        assert!(retries.admits(capped, aging));
    }
}
