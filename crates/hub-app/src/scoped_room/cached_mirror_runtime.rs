//! Account-owned, event-driven cached custody of a mirrored Space's files.
//! A pass pages the Space's attachment references; each readable file is kept
//! as mirror custody, and one whose bytes are not on this device is fetched
//! first (`mirror_files`), newest first within each page, then kept at once.
//! One actual job at a time; cancellation joins nonabortable blocking work and
//! ends a fetch in flight.
//! Activity only marks a Space dirty: a running pass is never cancelled by it,
//! and a Space passed recently waits out a cooldown, so a steady event stream
//! coalesces into bounded passes. Only a settings change cancels a job.
//! A pass goes on through plain admissions and stops only when one of its custody inputs
//! changes: a reference, a key or seal, governance, or the local account's authority. A
//! new epoch resumes the progress proven under the custody stamp still current, so a busy
//! Space is walked once rather than once per admission. Each promotion still proves its
//! candidate against exact current inputs; a proof that raced an admission is redone.
//! Q4 non-mirror latency and Bloom global-fallback availability remain open.
use super::{
    authoring, governance, index,
    mirror_custody_proof::{
        CachedMirrorProofError, CachedMirrorRepository, LocalCompleteCachedMirror,
        ReadableCachedMirror,
    },
    mirror_files::{Fetched, MirrorFetcher, MirrorFileRequest, MirrorFiles, StatusPulse},
};
use crate::HubApp;
use hub_core::{
    ids::{AccountId, CiphertextBlobHash, ContentId, RoomChannelId, RoomId, RoomOperationId},
    room_scope::derive_room_scope_id,
};
use hub_crypto::DeviceKeyBundle;
use hub_store::{
    MirrorBookkeepingError, MirrorContentBinding, MirrorCustodySourceSnapshot,
    MirrorInterestObservation, MirrorRoomProgress, MirrorSourceTarget,
    ScopedAttachmentReferenceCandidate, ScopedAttachmentReferenceCursor,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, TryLockError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::{
    sync::{Notify, broadcast::error::RecvError},
    task::JoinHandle,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
const PAGE: usize = 64;
const DIRTY_BOUND: usize = 512; // two bounded preference sets; overflow uses paged durable audit
/// How long a Space just passed waits before activity alone passes it again.
const COOLDOWN: Duration = Duration::from_secs(2);
/// Session memory of promoted candidates; beyond it the store check still skips.
const PROVEN_BOUND: usize = 16_384;
/// How many whole proofs one candidate gets while only plain admissions race them.
const CANDIDATE_ATTEMPTS: usize = 3;
/// The least time between two holder wakes of one mirrored Space: a busy Space's members
/// coming and going never make its waiting files fetch more often than this.
const HOLDER_WAKE_INTERVAL: Duration = Duration::from_secs(30);
/// The wait before a Space whose pass ended in an error is passed again; each later error
/// doubles it up to [`PASS_RETRY_LONGEST`]. A pass that completes, or a change of the Space,
/// starts it over.
const PASS_RETRY_FIRST: Duration = Duration::from_secs(30);
const PASS_RETRY_LONGEST: Duration = Duration::from_secs(30 * 60);
pub(super) struct MirrorJobControl {
    pub(super) cancelled: Arc<AtomicBool>,
    /// Cancelled with `cancelled`, for the job's awaits: a mirror fetch in flight.
    stop: CancellationToken,
    gate: Mutex<()>,
    enabled: bool,
    identity: (hub_core::ids::AccountId, hub_core::ids::DeviceId, u32),
    #[cfg(test)]
    pause: Mutex<Option<Arc<MirrorRuntimePause>>>,
}
impl MirrorJobControl {
    fn new(
        enabled: bool,
        identity: (hub_core::ids::AccountId, hub_core::ids::DeviceId, u32),
    ) -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            stop: CancellationToken::new(),
            gate: Mutex::new(()),
            enabled,
            identity,
            #[cfg(test)]
            pause: Mutex::new(None),
        }
    }
    fn cancel(&self) {
        let _gate = self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.cancelled.store(true, Ordering::Release);
        self.stop.cancel();
    }
    pub(super) fn admission<'a>(
        &'a self,
        app: &Arc<HubApp>,
        room: RoomId,
    ) -> Option<std::sync::MutexGuard<'a, ()>> {
        let gate = self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.cancelled.load(Ordering::Acquire)
            || !app.scoped_rooms().mirror_settings_ready()
            || app.scoped_rooms().mirror_settings_owner() != Some(self.identity)
            || app.scoped_rooms().is_mirrored(room) != self.enabled
        {
            return None;
        }
        let current = app.store().local_identity().ok().flatten().map(|identity| {
            (
                identity.account_id(),
                identity.device_id(),
                identity.device_generation(),
            )
        });
        if current != Some(self.identity) {
            return None;
        }
        Some(gate)
    }
}
#[derive(Default)]
struct Book {
    ready: bool,
    revision: u64,
    owner: Option<(hub_core::ids::AccountId, hub_core::ids::DeviceId, u32)>,
    configured: BTreeSet<RoomId>,
    dirty: BTreeSet<RoomId>,
    // Dirty by a settings change: passed at once, never held by a cooldown.
    urgent: BTreeSet<RoomId>,
    controls: BTreeMap<RoomId, Weak<MirrorJobControl>>,
    audit: bool,
    /// Each limited Space's storage limit in bytes (`mirror_files`); one absent is unlimited.
    limits: BTreeMap<RoomId, u64>,
    /// The mirrored Spaces whose fetching stopped at their limit.
    at_limit: BTreeSet<RoomId>,
    /// Each Space's file mode (`mirror_files`); one absent fetches every file.
    file_modes: BTreeMap<RoomId, super::MirrorFileMode>,
    /// The Spaces whose mirror the user freed: turning off removes their mirror custody
    /// rather than keeping it under normal eviction, until none is left.
    release: BTreeSet<RoomId>,
    /// Mirrored Spaces where a holder came back since the fetcher last looked: their files
    /// waiting for a retry are due at once (test 0.0.1 #211).
    holders_back: BTreeSet<RoomId>,
    /// When each mirrored Space's holder wake last counted, at most one per
    /// [`HOLDER_WAKE_INTERVAL`].
    holder_wakes: BTreeMap<RoomId, Instant>,
    /// The mirrored Spaces whose last pass ended in an error, waiting to be passed again.
    pass_retries: PassRetries,
    #[cfg(test)]
    pause: Option<Arc<MirrorRuntimePause>>,
}
/// One Space's wait after its pass ended in an error (see [`PassRetries`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PassRetry {
    wait: Duration,
    due: Instant,
    /// The Space was marked dirty for this due time already.
    woken: bool,
}
/// The waits of the Spaces whose pass ended in an error other than a changed source, at
/// most one per mirrored Space: the first wait doubles with each error that follows, up to
/// the longest, with no cap on the tries. A completed pass or a change of the Space removes
/// its wait, so the next error waits the first again.
#[derive(Debug)]
pub(super) struct PassRetries {
    entries: BTreeMap<RoomId, PassRetry>,
    first: Duration,
    longest: Duration,
}
impl Default for PassRetries {
    fn default() -> Self {
        Self::new(PASS_RETRY_FIRST, PASS_RETRY_LONGEST)
    }
}
impl PassRetries {
    pub(super) fn new(first: Duration, longest: Duration) -> Self {
        Self {
            entries: BTreeMap::new(),
            first,
            longest,
        }
    }
    /// `room`'s pass ended in an error at `now`: answers when it is passed again.
    pub(super) fn failed(&mut self, room: RoomId, now: Instant) -> Instant {
        let wait = self.entries.get(&room).map_or(self.first, |retry| {
            retry.wait.saturating_mul(2).min(self.longest)
        });
        let due = now + wait;
        self.entries.insert(
            room,
            PassRetry {
                wait,
                due,
                woken: false,
            },
        );
        due
    }
    /// `room`'s pass completed, or the Space changed (every Space for `None`).
    pub(super) fn reset(&mut self, room: Option<RoomId>) {
        match room {
            Some(room) => {
                self.entries.remove(&room);
            }
            None => self.entries.clear(),
        }
    }
    /// The Spaces due by `now` not woken for yet; each keeps its wait for its next error.
    pub(super) fn wake(&mut self, now: Instant) -> Vec<RoomId> {
        let mut rooms = Vec::new();
        for (room, retry) in &mut self.entries {
            if !retry.woken && retry.due <= now {
                retry.woken = true;
                rooms.push(*room);
            }
        }
        rooms
    }
    pub(super) fn next_wake(&self) -> Option<Instant> {
        self.entries
            .values()
            .filter(|retry| !retry.woken)
            .map(|retry| retry.due)
            .min()
    }
    fn retain(&mut self, mut keep: impl FnMut(RoomId) -> bool) {
        self.entries.retain(|room, _| keep(*room));
    }
}
#[derive(Default)]
pub(super) struct CachedMirrorBook {
    state: Mutex<Book>,
    wake: Notify,
    /// Mirror fetching waits for free space on the data volume (`mirror_files`).
    disk_paused: AtomicBool,
    /// How many times it began to wait since the app started.
    disk_pauses: AtomicU64,
    /// Test-only count of whole-attachment stream decrypts the runtime started.
    #[cfg(test)]
    stream_decrypts: std::sync::atomic::AtomicUsize,
    /// Test-only count of attachment reference pages passes read.
    #[cfg(test)]
    page_reads: std::sync::atomic::AtomicUsize,
    /// Test-only wait before each candidate a pass looks at, so paused time passes mid-pass.
    #[cfg(test)]
    step_delay: Mutex<Option<Duration>>,
    /// Test-only call with each pinned candidate's content, just before its promotion.
    #[cfg(test)]
    pin_hook: Mutex<Option<PinHook>>,
    /// Test-only: how many next passes end in an injected error at their start (`u64::MAX`:
    /// every one), and how many passes started.
    #[cfg(test)]
    failing_passes: AtomicU64,
    #[cfg(test)]
    pass_starts: AtomicU64,
}
#[cfg(test)]
pub(super) type PinHook = Arc<dyn Fn(ContentId) + Send + Sync>;
/// What the runtime does next.
enum Due {
    Room(RoomId),
    /// Every dirty Space is cooling down until this instant.
    At(Instant),
    Idle,
}
impl CachedMirrorBook {
    pub(super) fn configure(
        &self,
        owner: (hub_core::ids::AccountId, hub_core::ids::DeviceId, u32),
        revision: u64,
        rooms: BTreeSet<RoomId>,
    ) {
        let changed = {
            let mut book = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if revision < book.revision {
                return;
            }
            let owner_changed = book.owner != Some(owner);
            book.owner = Some(owner);
            book.revision = revision;
            if !book.ready {
                book.audit = true;
            }
            book.ready = true;
            // A mirror turned on again keeps what it holds; one turned off is no longer at
            // its limit.
            book.release.retain(|room| !rooms.contains(room));
            book.at_limit.retain(|room| rooms.contains(room));
            book.pass_retries.retain(|room| rooms.contains(&room));
            let changed: Vec<_> = if owner_changed {
                book.configured.union(&rooms).copied().collect()
            } else {
                book.configured
                    .symmetric_difference(&rooms)
                    .copied()
                    .collect()
            };
            book.configured = rooms;
            changed
        };
        for room in changed {
            self.enqueue(Some(room), true);
        }
        self.wake.notify_one(); // explicit empty hydration is also a wake
    }
    pub(super) fn disable(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ready = false;
        self.cancel_all();
        self.wake.notify_one();
    }
    /// Marks `room` (every Space for `None`) dirty: it changed, so a wait after an error
    /// starts over. Never cancels a running pass.
    pub(super) fn changed(&self, room: Option<RoomId>) {
        self.state().pass_retries.reset(room);
        self.enqueue(room, false);
    }
    /// Marks `room` (every Space for `None`) dirty for another look, the Space unchanged: a
    /// file or pass retry falling due, a holder back, an audit. Never cancels a running pass.
    pub(super) fn rewalk(&self, room: Option<RoomId>) {
        self.enqueue(room, false);
    }
    /// `room`'s pass ended in an error other than a changed source: it is passed again after
    /// its wait ([`PassRetries`]).
    fn pass_failed(&self, room: RoomId, now: Instant) -> Instant {
        self.state().pass_retries.failed(room, now)
    }
    fn pass_completed(&self, room: RoomId) {
        self.state().pass_retries.reset(Some(room));
    }
    /// Marks dirty each Space whose wait after an error is over; answers when the next ends.
    fn wake_pass_retries(&self, now: Instant) -> Option<Instant> {
        let (rooms, next) = {
            let mut book = self.state();
            let rooms = book.pass_retries.wake(now);
            (rooms, book.pass_retries.next_wake())
        };
        for room in rooms {
            self.rewalk(Some(room));
        }
        next
    }
    /// A settings change (`force`) cancels the Space's running job and skips its
    /// cooldown; anything else only marks it dirty for the next pass.
    fn enqueue(&self, room: Option<RoomId>, force: bool) {
        let controls = {
            let mut book = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let rooms: Vec<_> = room.map_or_else(
                || {
                    book.configured
                        .iter()
                        .chain(book.controls.keys())
                        .copied()
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect()
                },
                |room| vec![room],
            );
            let mut controls = Vec::new();
            for room in rooms {
                if !force
                    && !book.configured.contains(&room)
                    && book.controls.get(&room).and_then(Weak::upgrade).is_none()
                {
                    continue;
                }
                if force && let Some(control) = book.controls.get(&room).and_then(Weak::upgrade) {
                    controls.push(control);
                }
                if book.dirty.len() < DIRTY_BOUND || book.dirty.contains(&room) {
                    book.dirty.insert(room);
                    if force {
                        book.urgent.insert(room);
                    }
                } else {
                    book.audit = true;
                }
            }
            book.controls
                .retain(|_, control| control.strong_count() > 0);
            controls
        };
        // Never hold the registry across owner/DB work or an await.
        for control in controls {
            control.cancel();
        }
        self.wake.notify_one();
    }
    fn changed_except(&self, except: RoomId) {
        self.changed_where(|room| room != except);
    }
    /// Marks only the configured Spaces `affected` selects. The registry lock is
    /// released before `affected` runs.
    fn changed_where(&self, mut affected: impl FnMut(RoomId) -> bool) {
        let rooms: Vec<_> = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .configured
            .iter()
            .copied()
            .collect();
        for room in rooms {
            if affected(room) {
                self.changed(Some(room));
            }
        }
    }
    fn install(&self, room: RoomId, control: &Arc<MirrorJobControl>) {
        let mut book = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        #[cfg(test)]
        {
            *control.pause.lock().unwrap() = book.pause.take();
        }
        book.controls.insert(room, Arc::downgrade(control));
    }
    #[cfg(test)]
    pub(super) fn pause_next_job(&self, pause: Arc<MirrorRuntimePause>) {
        self.state.lock().unwrap().pause = Some(pause);
    }
    #[cfg(test)]
    pub(super) fn configured_for_test(&self) -> BTreeSet<RoomId> {
        self.state.lock().unwrap().configured.clone()
    }
    /// Whether this device mirrors `room` now: the book is configured and
    /// names it. A mirror also holds the Space's key bundles
    /// (`super::key_bundle_holders`).
    pub(super) fn mirrors(&self, room: RoomId) -> bool {
        let book = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        book.ready && book.configured.contains(&room)
    }
    fn ready(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ready
    }
    pub(super) fn disk_paused(&self) -> bool {
        self.disk_paused.load(Ordering::Acquire)
    }
    pub(super) fn disk_pauses(&self) -> u64 {
        self.disk_pauses.load(Ordering::Acquire)
    }
    /// Records whether mirror fetching waits for free space; `true` when that changed. Each
    /// new pause counts one notice.
    pub(super) fn set_disk_paused(&self, paused: bool) -> bool {
        let changed = self.disk_paused.swap(paused, Ordering::AcqRel) != paused;
        if changed && paused {
            self.disk_pauses.fetch_add(1, Ordering::AcqRel);
        }
        changed
    }
    fn state(&self) -> std::sync::MutexGuard<'_, Book> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Replaces every Space's storage limit. A Space whose limit changed is no longer at it
    /// and is passed again at once, as a settings change is.
    pub(super) fn set_limits(&self, limits: BTreeMap<RoomId, u64>) {
        let changed = {
            let mut book = self.state();
            let changed: Vec<RoomId> = book
                .limits
                .keys()
                .chain(limits.keys())
                .copied()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .filter(|room| book.limits.get(room) != limits.get(room))
                .collect();
            book.limits = limits;
            for room in &changed {
                book.at_limit.remove(room);
            }
            changed
        };
        for room in changed {
            if self.state().configured.contains(&room) {
                self.enqueue(Some(room), true);
            }
        }
    }
    /// Replaces every Space's file mode; a Space whose mode changed is passed again at once.
    pub(super) fn set_file_modes(&self, modes: BTreeMap<RoomId, super::MirrorFileMode>) {
        let changed = {
            let mut book = self.state();
            let changed: Vec<RoomId> = book
                .file_modes
                .keys()
                .chain(modes.keys())
                .copied()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .filter(|room| book.file_modes.get(room) != modes.get(room))
                .collect();
            book.file_modes = modes;
            changed
        };
        for room in changed {
            if self.state().configured.contains(&room) {
                self.enqueue(Some(room), true);
            }
        }
    }
    pub(super) fn file_mode(&self, room: RoomId) -> super::MirrorFileMode {
        self.state()
            .file_modes
            .get(&room)
            .copied()
            .unwrap_or(super::MirrorFileMode::All)
    }
    pub(super) fn limit(&self, room: RoomId) -> Option<u64> {
        self.state().limits.get(&room).copied()
    }
    pub(super) fn at_limit(&self, room: RoomId) -> bool {
        self.state().at_limit.contains(&room)
    }
    /// Records whether `room`'s fetching stopped at its limit; `true` when that changed.
    pub(super) fn set_at_limit(&self, room: RoomId, at_limit: bool) -> bool {
        let mut book = self.state();
        if at_limit {
            book.configured.contains(&room) && book.at_limit.insert(room)
        } else {
            book.at_limit.remove(&room)
        }
    }
    /// A holder came back in `room` -- a Space session with a member started, a member came
    /// online or announced a file: when this device mirrors it, the files its mirror waits to
    /// fetch are due at once and the Space is passed again, at most once per
    /// [`HOLDER_WAKE_INTERVAL`]. A few set reads, never a walk of the Space.
    pub(super) fn holder_back(&self, room: RoomId) {
        let now = Instant::now();
        {
            let mut book = self.state();
            if !book.configured.contains(&room)
                || book
                    .holder_wakes
                    .get(&room)
                    .is_some_and(|at| now.saturating_duration_since(*at) < HOLDER_WAKE_INTERVAL)
            {
                return;
            }
            let Book {
                configured,
                holder_wakes,
                ..
            } = &mut *book;
            holder_wakes.retain(|held, _| configured.contains(held));
            holder_wakes.insert(room, now);
            book.holders_back.insert(room);
        }
        self.rewalk(Some(room));
    }
    /// The mirrored Spaces where a holder came back since the last call.
    pub(super) fn take_holders_back(&self) -> BTreeSet<RoomId> {
        std::mem::take(&mut self.state().holders_back)
    }
    /// Notes that turning `room`'s mirror off frees what it holds (see [`Book::release`]).
    pub(super) fn release(&self, room: RoomId) {
        let mut book = self.state();
        if book.release.len() < DIRTY_BOUND || book.release.contains(&room) {
            book.release.insert(room);
        }
    }
    fn releases(&self, room: RoomId) -> bool {
        self.state().release.contains(&room)
    }
    fn released(&self, room: RoomId) {
        self.state().release.remove(&room);
    }
    #[cfg(test)]
    pub(super) fn stream_decrypts_for_test(&self) -> usize {
        self.stream_decrypts.load(Ordering::Relaxed)
    }
    #[cfg(test)]
    pub(super) fn page_reads_for_test(&self) -> usize {
        self.page_reads.load(Ordering::Relaxed)
    }
    #[cfg(test)]
    pub(super) fn set_step_delay_for_test(&self, delay: Option<Duration>) {
        *self.step_delay.lock().unwrap() = delay;
    }
    #[cfg(test)]
    pub(super) fn set_pin_hook_for_test(&self, hook: Option<PinHook>) {
        *self.pin_hook.lock().unwrap() = hook;
    }
    /// The next `count` passes end in an error at their start (`u64::MAX`: every one).
    #[cfg(test)]
    pub(super) fn fail_passes_for_test(&self, count: u64) {
        self.failing_passes.store(count, Ordering::Release);
    }
    #[cfg(test)]
    pub(super) fn pass_starts_for_test(&self) -> u64 {
        self.pass_starts.load(Ordering::Acquire)
    }
    #[cfg(test)]
    pub(super) fn set_pass_retry_for_test(&self, first: Duration, longest: Duration) {
        self.state().pass_retries = PassRetries::new(first, longest);
    }
    /// The first dirty Space that is urgent or not cooling down. Visits at most
    /// `DIRTY_BOUND` rows.
    fn next(&self, now: Instant, cooling: &BTreeMap<RoomId, Instant>) -> Due {
        let mut book = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut wait: Option<Instant> = None;
        let mut chosen = None;
        for room in &book.dirty {
            match cooling.get(room) {
                Some(until) if *until > now && !book.urgent.contains(room) => {
                    wait = Some(wait.map_or(*until, |wait| wait.min(*until)));
                }
                _ => {
                    chosen = Some(*room);
                    break;
                }
            }
        }
        match chosen {
            Some(room) => {
                book.dirty.remove(&room);
                book.urgent.remove(&room);
                Due::Room(room)
            }
            None => wait.map_or(Due::Idle, Due::At),
        }
    }
    fn audit(&self) -> bool {
        let mut book = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut book.audit)
    }
    fn cancel_all(&self) {
        let controls: Vec<_> = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .controls
            .values()
            .filter_map(Weak::upgrade)
            .collect();
        for control in controls {
            control.cancel();
        }
    }
}
pub(crate) struct CachedMirrorRuntime {
    cancel: CancellationToken,
    join: Option<JoinHandle<()>>,
    book: Arc<CachedMirrorBook>,
    // Kept alive until actual child/job joins; Store holds only a Weak.
    _observer: Arc<dyn Fn(Option<RoomId>) + Send + Sync>,
}
impl CachedMirrorRuntime {
    /// `files` fetches the readable files the device does not hold; without it a pass keeps
    /// only what is already here.
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        device: Arc<DeviceKeyBundle>,
        blobs: hub_net::FilesystemBlobStore,
        files: Option<MirrorFiles>,
    ) -> Option<Self> {
        let book = app.scoped_room_runtime.cached_mirrors();
        let identity = app.store().local_identity().ok().flatten()?;
        let runtime_identity = (
            identity.account_id(),
            device.device_id(),
            device.generation(),
        );
        if (
            identity.account_id(),
            identity.device_id(),
            identity.device_generation(),
        ) != runtime_identity
        {
            return None;
        }
        if let Some((owner, revision, rooms)) = app
            .scoped_rooms()
            .mirror_settings_snapshot()
            .filter(|(owner, _, _)| *owner == runtime_identity)
        {
            book.configure(owner, revision, rooms);
        } else {
            book.disable();
        }
        let wake_book = Arc::downgrade(&book);
        let observer: Arc<dyn Fn(Option<RoomId>) + Send + Sync> = Arc::new(move |room| {
            if let Some(book) = wake_book.upgrade() {
                book.changed(room);
            }
        });
        if !app.store().register_mirror_source_observer(&observer) {
            return None;
        }
        let cancel = CancellationToken::new();
        let mut events = app.scoped_room_runtime.runtime_events().subscribe();
        // A local membership change commits in its Space, which already wakes
        // that Space through `events` and the source observer.
        let mut authorities = app.scoped_room_runtime.authority_changes().subscribe();
        let repository = Arc::new(CachedMirrorRepository::for_account_runtime(&app, blobs));
        let task_cancel = cancel.clone();
        let task_book = Arc::clone(&book);
        let observer_owner = Arc::clone(&observer);
        let join = tokio::spawn(async move {
            // Drop(runtime) requests cancellation but must not release the
            // sole-job registration until this actual task/job has finished.
            let _observer_owner = observer_owner;
            let mut completed: BTreeMap<RoomId, CompletedPass> = BTreeMap::new();
            let mut cooling: BTreeMap<RoomId, Instant> = BTreeMap::new();
            let mut proven = Proven::default();
            let mut fetcher = files.map(MirrorFetcher::new);
            let mut pulse = StatusPulse::default();
            // Background pages recover old OFF work; Store open stays O(1).
            if task_book.ready() {
                audit_disabled(&app, &task_book, &task_cancel, runtime_identity).await;
            }
            for room in app.scoped_rooms().mirrored_spaces() {
                task_book.changed(Some(room));
            }
            loop {
                if task_cancel.is_cancelled() {
                    break;
                }
                if !task_book.ready() {
                    tokio::select! { _=task_cancel.cancelled()=>break,_=task_book.wake.notified()=>{} }
                    continue;
                }
                if task_book.audit() {
                    audit_disabled(&app, &task_book, &task_cancel, runtime_identity).await;
                    task_book.rewalk(None);
                }
                let now = Instant::now();
                if let Some(fetcher) = fetcher.as_mut() {
                    fetcher.wake(&app, now);
                }
                let retry_wake = task_book.wake_pass_retries(now);
                cooling.retain(|_, until| *until > now);
                let wait = match task_book.next(now, &cooling) {
                    Due::Room(room) => {
                        completed.remove(&room);
                        let enabled = app.scoped_rooms().is_mirrored(room);
                        let control = Arc::new(MirrorJobControl::new(enabled, runtime_identity));
                        task_book.install(room, &control);
                        let outcome = {
                            let job = run_pass(
                                Arc::clone(&app),
                                Arc::clone(&repository),
                                Arc::clone(&device),
                                room,
                                Arc::clone(&control),
                                &mut proven,
                                fetcher.as_mut(),
                                &mut pulse,
                            );
                            tokio::pin!(job);
                            // Activity during the pass only marks Spaces dirty.
                            loop {
                                tokio::select! {
                                    result = &mut job => break result,
                                    _ = task_cancel.cancelled() => {
                                        control.cancel();
                                        break job.await;
                                    }
                                    event = events.recv() => handle_event(&task_book, event),
                                    event = authorities.recv() => {
                                        handle_authority(&app, &task_book, event)
                                    }
                                    _ = task_book.wake.notified() => {}
                                }
                            }
                        };
                        match &outcome {
                            Ok(Some(_)) => task_book.pass_completed(room),
                            // A changed source wakes the Space again itself.
                            Err(PassError::Source(MirrorBookkeepingError::SourceChanged))
                            | Ok(None) => {}
                            Err(error) => {
                                let now = Instant::now();
                                let due = task_book.pass_failed(room, now);
                                tracing::info!(
                                    ?room,
                                    ?error,
                                    retry_in = ?due.saturating_duration_since(now),
                                    "mirror pass ended early; passed again later"
                                );
                            }
                        }
                        cooling.insert(room, Instant::now() + COOLDOWN);
                        pulse.flush(&app);
                        if !enabled {
                            proven.forget(room);
                            if let Some(fetcher) = fetcher.as_mut() {
                                fetcher.forget(room);
                            }
                        }
                        if let Ok(Some(pass)) = outcome {
                            if enabled {
                                completed.insert(room, pass);
                            } else {
                                cleanup_pass(&app, &pass).await;
                            }
                            // Each completion is a coalesced retry for last interests
                            // conservatively retained while another room was pending.
                            completed.retain(|room, _| app.scoped_rooms().is_mirrored(*room));
                            for pass in completed.values() {
                                cleanup_pass(&app, pass).await;
                            }
                            audit_disabled(&app, &task_book, &task_cancel, runtime_identity).await;
                        }
                        if task_book.audit() {
                            audit_disabled(&app, &task_book, &task_cancel, runtime_identity).await;
                            task_book.rewalk(None);
                        }
                        continue;
                    }
                    Due::At(until) => Some(until),
                    Due::Idle => None,
                };
                let fetch_wake = fetcher.as_ref().and_then(MirrorFetcher::next_wake);
                let wait = [wait, fetch_wake, retry_wake].into_iter().flatten().min();
                let cooled = async move {
                    match wait {
                        Some(until) => tokio::time::sleep_until(until).await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    _ = task_cancel.cancelled() => break,
                    event = events.recv() => handle_event(&task_book, event),
                    event = authorities.recv() => handle_authority(&app, &task_book, event),
                    _ = task_book.wake.notified() => {}
                    _ = cooled => {}
                }
            }
            task_book.cancel_all();
        });
        Some(Self {
            cancel,
            join: Some(join),
            book,
            _observer: observer,
        })
    }
    pub(crate) async fn shutdown(mut self) -> Result<(), tokio::task::JoinError> {
        self.book.cancel_all();
        self.cancel.cancel();
        if let Some(join) = self.join.take() {
            join.await
        } else {
            Ok(())
        }
    }
}
impl Drop for CachedMirrorRuntime {
    fn drop(&mut self) {
        self.book.cancel_all();
        self.cancel.cancel();
    }
}

fn handle_event(
    book: &CachedMirrorBook,
    event: Result<super::registry::ScopedRuntimeEvent, RecvError>,
) {
    use super::registry::ScopedRuntimeEvent as E;
    match event {
        Ok(E::Room(room) | E::Activity(room)) => book.changed(Some(room)),
        Err(RecvError::Lagged(_)) => book.changed(None),
        _ => {}
    }
}

/// An account's authority matters only to the mirrored Spaces it ever joined.
/// A Space whose governance cannot be read is conservatively marked.
fn handle_authority(app: &HubApp, book: &CachedMirrorBook, event: Result<AccountId, RecvError>) {
    match event {
        Ok(account) => book.changed_where(|room| {
            governance::state(app, room).map_or(true, |state| state.has_joined(account))
        }),
        Err(RecvError::Lagged(_)) => book.changed(None),
        Err(RecvError::Closed) => {}
    }
}

type ProvenKey = (RoomId, RoomOperationId, RoomOperationId);

/// Candidates (room, origin, create) this session already promoted, by exact
/// binding. An entry only skips work while the store still holds that exact
/// interest; it never proves anything.
#[derive(Default)]
struct Proven(BTreeMap<ProvenKey, MirrorContentBinding>);
impl Proven {
    fn get(&self, key: &ProvenKey) -> Option<MirrorContentBinding> {
        self.0.get(key).copied()
    }
    fn insert(&mut self, key: ProvenKey, binding: MirrorContentBinding) {
        if self.0.len() < PROVEN_BOUND || self.0.contains_key(&key) {
            self.0.insert(key, binding);
        }
    }
    fn remove(&mut self, key: &ProvenKey) {
        self.0.remove(key);
    }
    fn forget(&mut self, room: RoomId) {
        self.0.retain(|(held, _, _), _| *held != room);
    }
}

/// One candidate's off-owner outcome.
enum Candidate {
    /// Not readable here now, or a proven history denial: nothing to keep.
    Skip,
    /// The store already holds this exact interest: nothing to decrypt again.
    Held(MirrorContentBinding),
    /// Readable, with no local custody of its bytes.
    Missing {
        binding: MirrorContentBinding,
        created_at_ms: u64,
    },
    Readable {
        readable: Box<ReadableCachedMirror>,
        observed: Option<MirrorInterestObservation>,
        binding: MirrorContentBinding,
        created_at_ms: u64,
    },
}

struct CompletedPass {
    room: RoomId,
    epoch: u64,
    source: MirrorCustodySourceSnapshot,
    control: Arc<MirrorJobControl>,
    // Immutable held actor for enabled passes only. OFF cleanup needs no ACL.
    state: Option<Arc<hub_room::GovernanceState>>,
}
type PassError = CachedMirrorProofError;
fn now_ms() -> Result<u64, PassError> {
    super::session_runtime::current_time_ms().ok_or(PassError::Unavailable)
}
/// A capture of `room`'s pass-wide inputs for no real candidate: what a pass compares custody
/// stamps with and hands its progress writers.
fn room_source(app: &Arc<HubApp>, room: RoomId) -> Result<MirrorCustodySourceSnapshot, PassError> {
    let target = MirrorSourceTarget {
        room_id: room,
        channel_id: RoomChannelId::from_bytes([1; 32]),
        local_account_id: app.scoped_rooms().local_account_id()?,
        create_operation_id: RoomOperationId::from_bytes([1; 32]),
        origin_operation_id: RoomOperationId::from_bytes([2; 32]),
    };
    Ok(app
        .store()
        .capture_mirror_custody_source(target, dummy_binding(), &[])?)
}
/// A fresh [`room_source`] while the pass that began at `start` still runs under the same
/// custody stamp in its `epoch`; `SourceChanged` once a custody input changed or the epoch
/// ended. Plain admissions in between change neither.
fn custody_current(
    app: &Arc<HubApp>,
    room: RoomId,
    epoch: u64,
    start: &MirrorCustodySourceSnapshot,
) -> Result<MirrorCustodySourceSnapshot, PassError> {
    let fresh = room_source(app, room)?;
    let progress = app.store().mirror_room_progress(room)?;
    if !start.same_custody(&fresh) || progress.epoch != epoch || !progress.enabled {
        return Err(MirrorBookkeepingError::SourceChanged.into());
    }
    Ok(fresh)
}
fn dummy_binding() -> MirrorContentBinding {
    MirrorContentBinding {
        content_id: ContentId::from_bytes([1; 32]),
        blob: hub_store::PhysicalBlobKey::from_bytes([2; 32]),
        exact_bytes: 1,
    }
}
fn begin_epoch(
    app: &Arc<HubApp>,
    room: RoomId,
    control: &MirrorJobControl,
) -> Result<Option<(MirrorRoomProgress, MirrorCustodySourceSnapshot)>, PassError> {
    let rooms = app.scoped_rooms();
    let owner = rooms.room_owner(room)?;
    let held = owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(_gate) = control.admission(app, room) else {
        return Ok(None);
    };
    let progress = app.store().mirror_room_progress(room)?;
    // An old cursor is trusted only with the custody stamp it was proven under, current now;
    // the store's writer decides. Anything else begins from the start.
    let resumable = if control.enabled && progress.epoch != 0 {
        room_source(app, room).ok()
    } else {
        None
    };
    let next = match &resumable {
        Some(source) => app
            .store()
            .resume_mirror_epoch(room, progress.epoch, source)?,
        None => app
            .store()
            .begin_mirror_epoch(room, progress.epoch, control.enabled)?,
    };
    let revision = app
        .store()
        .room_scoped_revision(room)
        .map_err(super::ScopedRoomError::from)?;
    let initialized = app
        .store()
        .bootstrap_cached_mirror_fences(room, &next, revision)?
        || progress.epoch == 0;
    // A resumed epoch starts from the very capture its writer found current with the proven
    // stamp; any other start is captured now, its fences in place.
    let start = match resumable {
        Some(source) if next.cursor.is_some() || next.complete => Ok(source),
        _ => room_source(app, room),
    };
    drop(_gate);
    drop(held);
    if initialized {
        app.scoped_room_runtime
            .cached_mirrors()
            .changed_except(room);
    }
    Ok(Some((next, start?)))
}
/// Begins the epoch after `epoch` of an enabled `room` from the start, dropping its proof.
fn restart_epoch(
    app: &Arc<HubApp>,
    room: RoomId,
    epoch: u64,
    control: &MirrorJobControl,
) -> Result<Option<MirrorRoomProgress>, PassError> {
    let owner = app.scoped_rooms().room_owner(room)?;
    let _held = owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(_gate) = control.admission(app, room) else {
        return Ok(None);
    };
    Ok(Some(app.store().begin_mirror_epoch(room, epoch, true)?))
}
/// The governance actor now, while its custody stamp is still `start`'s: captured under the
/// owner, so no admission lands between the capture and the actor read. With it, whether the
/// actor holds a record waiting for its clock.
fn captured_state(
    app: &Arc<HubApp>,
    room: RoomId,
    start: MirrorCustodySourceSnapshot,
) -> Result<Option<(Arc<hub_room::GovernanceState>, bool)>, PassError> {
    let owner = app.scoped_rooms().room_owner(room)?;
    let held = owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let source = room_source(app, room)?;
    if !start.same_custody(&source) {
        return Ok(None);
    }
    Ok(governance::mirror_actor_read_held(app, &held, source)?
        .map(|actor| (Arc::clone(actor.state()), actor.holds_future_dated())))
}
async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, PassError> + Send + 'static,
) -> Result<T, PassError> {
    // The sole account job drives this await to completion after cancellation.
    tokio::task::spawn_blocking(job)
        .await
        .map_err(|_| PassError::Unavailable)?
}
#[allow(clippy::too_many_arguments)]
async fn run_pass(
    app: Arc<HubApp>,
    repository: Arc<CachedMirrorRepository>,
    device: Arc<DeviceKeyBundle>,
    room: RoomId,
    control: Arc<MirrorJobControl>,
    proven: &mut Proven,
    mut files: Option<&mut MirrorFetcher>,
    pulse: &mut StatusPulse,
) -> Result<Option<CompletedPass>, PassError> {
    #[cfg(test)]
    {
        let book = app.scoped_room_runtime.cached_mirrors();
        book.pass_starts.fetch_add(1, Ordering::AcqRel);
        let failing = book.failing_passes.load(Ordering::Acquire);
        if failing > 0 {
            if failing != u64::MAX {
                book.failing_passes.fetch_sub(1, Ordering::AcqRel);
            }
            return Err(PassError::Unavailable);
        }
    }
    let app_begin = Arc::clone(&app);
    let ctl = Arc::clone(&control);
    let Some((progress, initial)) = blocking(move || begin_epoch(&app_begin, room, &ctl)).await?
    else {
        return Ok(None);
    };
    if !control.enabled {
        return Ok(Some(CompletedPass {
            room,
            epoch: progress.epoch,
            source: initial,
            control,
            state: None,
        }));
    }
    let app_capture = Arc::clone(&app);
    let source = initial.clone();
    let mut state = blocking(move || captured_state(&app_capture, room, source)).await?;
    if state.is_none() {
        let app_load = Arc::clone(&app);
        if !blocking(move || {
            governance::prepare_mirror_actor_detached(&app_load, room).map_err(PassError::from)
        })
        .await?
        {
            return Ok(None);
        }
        let app_capture = Arc::clone(&app);
        let source = initial.clone();
        state = blocking(move || captured_state(&app_capture, room, source)).await?;
    }
    let Some((state, future_dated)) = state else {
        return Ok(None);
    };
    // Carried progress holds skips judged before governance began waiting on its clock; with
    // a record waiting now, every reference is judged again from the start.
    let progress = if future_dated && (progress.cursor.is_some() || progress.complete) {
        let app_restart = Arc::clone(&app);
        let ctl = Arc::clone(&control);
        let epoch = progress.epoch;
        let Some(restarted) =
            blocking(move || restart_epoch(&app_restart, room, epoch, &ctl)).await?
        else {
            return Ok(None);
        };
        restarted
    } else {
        progress
    };
    // Only the actor's channel directory is enumerated, off-owner, never content history.
    let topic_state = Arc::clone(&state);
    let topics = blocking(move || {
        let mut topics = topic_state
            .channels()
            .map(|(channel, _)| {
                derive_room_scope_id(&authoring::channel_scope(room, channel))
                    .map(|topic| (topic, channel))
                    .map_err(super::ScopedRoomError::from)
            })
            .collect::<Result<Vec<_>, _>>()?;
        topics.sort_by_key(|(topic, _)| *topic);
        Ok(topics)
    })
    .await?;
    let pass = CompletedPass {
        room,
        epoch: progress.epoch,
        source: initial,
        control,
        state: Some(Arc::clone(&state)),
    };
    // The old epoch finished under the custody stamp still current: nothing to walk.
    if progress.complete {
        return Ok(Some(pass));
    }
    let inputs = PassInputs {
        app: &app,
        repository: &repository,
        device: &device,
        state: &state,
        pass: &pass,
    };
    // Resumed progress: topics sort in cursor order, so the walk goes on where it stopped.
    let mut cursor = progress.cursor;
    // A readable file left unheld: progress past it proves nothing a later epoch may trust.
    // So does every skip while governance waits for its clock: a verdict may change with the
    // clock alone, no store write moving the custody stamp.
    let mut gap = future_dated;
    // M10: references added at or before the resumed cursor since its prefix was proven are
    // judged first; nothing else before the cursor changed.
    let mut at_limit = false;
    if !progress.rejudge.is_empty() {
        custody_current(&app, room, pass.epoch, &pass.source)?;
        for added in &progress.rejudge {
            let Some(&(_, channel)) = topics.iter().find(|(topic, _)| *topic == added.topic())
            else {
                continue;
            };
            match keep_candidates(
                &inputs,
                proven,
                files.as_deref_mut(),
                pulse,
                channel,
                &[added.candidate()],
            )
            .await?
            {
                Walked::On { gaps } => gap |= gaps,
                // At its limit the pass ends guarded where its resumed prefix stands.
                Walked::AtLimit => {
                    gap = true;
                    at_limit = true;
                    break;
                }
                Walked::Stop => return Ok(None),
            }
        }
    }
    let topics = if at_limit { Vec::new() } else { topics };
    // At its storage limit the walk stops where it is and the pass finishes guarded, like any
    // gap: the next pass resumes at the proven prefix, at most a page before the file that did
    // not fit, rather than walking the whole Space again.
    'walk: for (topic, channel) in topics {
        let mut after = match cursor {
            Some(at) if at.topic() > topic => continue,
            Some(at) if at.topic() == topic => Some(at),
            _ => None,
        };
        loop {
            if pass.control.cancelled.load(Ordering::Acquire) {
                return Ok(None);
            }
            custody_current(&app, room, pass.epoch, &pass.source)?;
            let app_page = Arc::clone(&app);
            let page = blocking(move || {
                app_page
                    .store()
                    .scoped_attachment_reference_page(topic, after, PAGE)
                    .map_err(|_| PassError::Unavailable)
            })
            .await?;
            #[cfg(test)]
            app.scoped_room_runtime
                .cached_mirrors()
                .page_reads
                .fetch_add(1, Ordering::Relaxed);
            match keep_candidates(
                &inputs,
                proven,
                files.as_deref_mut(),
                pulse,
                channel,
                &page.candidates,
            )
            .await?
            {
                Walked::On { gaps } => gap |= gaps,
                Walked::AtLimit => {
                    gap = true;
                    break 'walk;
                }
                Walked::Stop => return Ok(None),
            }
            let next = page
                .resume_after
                .unwrap_or_else(|| ScopedAttachmentReferenceCursor::empty_topic(topic));
            // A resumed topic with nothing past its cursor leaves the cursor where it is.
            if cursor != Some(next) {
                let app_commit = Arc::clone(&app);
                let ctl = Arc::clone(&pass.control);
                let start = pass.source.clone();
                let epoch = pass.epoch;
                let expected = cursor;
                let proven_pages = !gap;
                if !blocking(move || {
                    let owner = app_commit.scoped_rooms().room_owner(room)?;
                    let held = owner
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let Some(_gate) = ctl.admission(&app_commit, room) else {
                        return Ok(false);
                    };
                    // Exact inputs now, under the owner, for the exact guard in the writer.
                    let source = custody_current(&app_commit, room, epoch, &start)?;
                    let store = app_commit.store();
                    if proven_pages {
                        store.advance_cached_mirror_progress_proven(
                            room, epoch, expected, next, &source,
                        )?;
                    } else {
                        store.advance_cached_mirror_progress_guarded(
                            room, epoch, expected, next, &source,
                        )?;
                    }
                    drop(held);
                    Ok(true)
                })
                .await?
                {
                    return Ok(None);
                }
                cursor = Some(next);
            }
            after = page.resume_after;
            if !page.has_more {
                break;
            }
        }
    }
    let app_finish = Arc::clone(&app);
    let ctl = Arc::clone(&pass.control);
    let start = pass.source.clone();
    let actor = Arc::clone(&state);
    let epoch = pass.epoch;
    let proven_pass = !gap;
    if !blocking(move || {
        let owner = app_finish.scoped_rooms().room_owner(room)?;
        let held = owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(_gate) = ctl.admission(&app_finish, room) else {
            return Ok(false);
        };
        let source = custody_current(&app_finish, room, epoch, &start)?;
        if !governance::mirror_actor_read_held(&app_finish, &held, source.clone())?
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current.state(), &actor))
        {
            return Ok(false);
        }
        let store = app_finish.store();
        if proven_pass {
            store.finish_mirror_reconcile_proven(room, epoch, cursor, &source)?;
        } else {
            store.finish_mirror_reconcile_guarded(room, epoch, cursor, &source)?;
        }
        Ok(true)
    })
    .await?
    {
        return Ok(None);
    }
    Ok(Some(pass))
}

/// What one pass reads every candidate with.
struct PassInputs<'a> {
    app: &'a Arc<HubApp>,
    repository: &'a Arc<CachedMirrorRepository>,
    device: &'a Arc<DeviceKeyBundle>,
    state: &'a Arc<hub_room::GovernanceState>,
    pass: &'a CompletedPass,
}

/// One candidate's outcome in a pass.
enum Kept {
    /// Nothing to keep: not readable here now, or a proven history denial.
    Skip,
    /// Held as mirror custody; `promoted` when this pass made it so.
    Held { content: ContentId, promoted: bool },
    /// Readable here, but its bytes are not on this device.
    Missing {
        created_at_ms: u64,
        binding: MirrorContentBinding,
    },
    /// The pass ends: cancelled, or a promotion or prior retention was refused.
    Stop,
    /// Not kept after every attempt: raced each time, or not provable here now. The walk goes
    /// on past it, as past any gap.
    Gap,
}

/// [`keep_candidate`], proven again from the start while only plain admissions raced its proof,
/// at most [`CANDIDATE_ATTEMPTS`] times. Each attempt is a whole new proof against exact current
/// inputs, so a stale one is never promoted; only the verified byte stream of a raced attempt
/// is kept for the next one, which needs no second decrypt. A change of the pass's custody
/// inputs, or its end, stops the attempts and returns the last outcome. Once the attempts run
/// out, a refused promotion or an unprovable candidate is a [`Kept::Gap`] and the walk goes on;
/// a racing source still ends the pass, which resumes at its proven prefix.
/// How [`keep_candidates`] left a run of candidates.
enum Walked {
    /// Done with them; `gaps` when a readable file among them is left unheld.
    On { gaps: bool },
    /// The Space's storage limit leaves no room for the next file.
    AtLimit,
    /// Cancelled, or a candidate's custody moved: the pass ends.
    Stop,
}

/// Keeps each of `candidates`, references of `channel`, as mirror custody: one already held
/// is kept, and one whose bytes are not here is fetched first (newest first), then kept.
async fn keep_candidates(
    inputs: &PassInputs<'_>,
    proven: &mut Proven,
    mut files: Option<&mut MirrorFetcher>,
    pulse: &mut StatusPulse,
    channel: RoomChannelId,
    candidates: &[ScopedAttachmentReferenceCandidate],
) -> Result<Walked, PassError> {
    let (app, pass) = (inputs.app, inputs.pass);
    let room = pass.room;
    let mut gaps = false;
    let mut missing = Vec::new();
    for candidate in candidates {
        if pass.control.cancelled.load(Ordering::Acquire) {
            return Ok(Walked::Stop);
        }
        #[cfg(test)]
        {
            let delay = *app
                .scoped_room_runtime
                .cached_mirrors()
                .step_delay
                .lock()
                .unwrap();
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
        }
        match keep_retrying(inputs, proven, channel, *candidate, false).await? {
            Kept::Skip => {}
            Kept::Held { content, promoted } => {
                if let Some(files) = files.as_deref_mut() {
                    files.settled(room, content);
                }
                if promoted {
                    pulse.held_changed(app);
                }
            }
            Kept::Missing {
                created_at_ms,
                binding,
            } => {
                // Without a fetcher nothing brings these bytes in this pass.
                gaps |= files.is_none();
                missing.push((created_at_ms, *candidate, binding));
            }
            Kept::Stop => return Ok(Walked::Stop),
            Kept::Gap => gaps = true,
        }
    }
    let Some(files) = files else {
        return Ok(Walked::On { gaps });
    };
    // The Space's file mode: message history is kept in every mode; only what is fetched
    // changes. A file left out by the mode is no gap.
    let mode = app.scoped_room_runtime.cached_mirrors().file_mode(room);
    let now_ms = hub_core::time::unix_now_ms_saturating();
    missing.retain(|(created_at_ms, _, _)| mode.fetches(*created_at_ms, now_ms));
    // Newest first; each file fetched is kept as mirror custody at once.
    missing.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, candidate, binding) in missing {
        let request = MirrorFileRequest {
            room_id: room,
            channel_id: channel,
            create_operation_id: candidate.create_operation_id,
            origin_operation_id: candidate.origin_operation_id,
            content_id: binding.content_id,
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes(*binding.blob.as_bytes()),
            ciphertext_bytes: binding.exact_bytes,
        };
        // Only bytes this fetch brought in hand their copy owner to the mirror; a file a
        // download got first keeps the download's.
        let acquired = match files.fetch(app, request, &pass.control.stop).await {
            Fetched::Got { acquired } => acquired,
            Fetched::Skipped => {
                // Waiting for a retry or for disk: a later pass walks to it again.
                gaps = true;
                continue;
            }
            Fetched::AtLimit => return Ok(Walked::AtLimit),
            Fetched::Stop => return Ok(Walked::Stop),
        };
        match keep_retrying(inputs, proven, channel, candidate, acquired).await? {
            Kept::Held { content, promoted } => {
                files.settled(room, content);
                if promoted {
                    pulse.held_changed(app);
                }
            }
            Kept::Stop => return Ok(Walked::Stop),
            // Fetched yet not keepable now: the next pass looks again.
            Kept::Skip | Kept::Missing { .. } | Kept::Gap => gaps = true,
        }
    }
    Ok(Walked::On { gaps })
}

async fn keep_retrying(
    inputs: &PassInputs<'_>,
    proven: &mut Proven,
    channel: RoomChannelId,
    candidate: ScopedAttachmentReferenceCandidate,
    fetched: bool,
) -> Result<Kept, PassError> {
    let pass = inputs.pass;
    let mut pinned = None;
    let mut attempt = 1;
    loop {
        let outcome =
            keep_candidate(inputs, proven, channel, candidate, &mut pinned, fetched).await;
        let raced = matches!(
            outcome,
            Ok(Kept::Stop)
                | Err(PassError::Unavailable)
                | Err(PassError::Source(MirrorBookkeepingError::SourceChanged))
        );
        if !raced
            || pass.control.cancelled.load(Ordering::Acquire)
            || custody_current(inputs.app, pass.room, pass.epoch, &pass.source).is_err()
        {
            return outcome;
        }
        if attempt == CANDIDATE_ATTEMPTS {
            return match outcome {
                Err(PassError::Source(MirrorBookkeepingError::SourceChanged)) => outcome,
                _ => Ok(Kept::Gap),
            };
        }
        attempt += 1;
    }
}

/// One attempt at `candidate`. `pinned` carries a raced attempt's verified stream to the next.
/// `fetched`: this pass fetched its bytes, so their copy owner becomes the mirror's.
async fn keep_candidate(
    inputs: &PassInputs<'_>,
    proven: &mut Proven,
    channel: RoomChannelId,
    candidate: ScopedAttachmentReferenceCandidate,
    pinned: &mut Option<LocalCompleteCachedMirror>,
    fetched: bool,
) -> Result<Kept, PassError> {
    let PassInputs {
        app,
        repository,
        device,
        state,
        pass,
    } = *inputs;
    let room = pass.room;
    let proven_key = (
        room,
        candidate.origin_operation_id,
        candidate.create_operation_id,
    );
    // Promoted earlier this session at this exact binding and still
    // held: no proof, decrypt or owner lock is needed again.
    if let Some(binding) = proven.get(&proven_key) {
        if app
            .store()
            .mirror_interest_observation(room, binding.content_id)?
            .is_some_and(|held| held.binding == binding)
        {
            return Ok(Kept::Held {
                content: binding.content_id,
                promoted: false,
            });
        }
        proven.remove(&proven_key);
    }
    let target = MirrorSourceTarget {
        channel_id: channel,
        create_operation_id: candidate.create_operation_id,
        origin_operation_id: candidate.origin_operation_id,
        ..pass.source.target()
    };
    let app_proof = Arc::clone(app);
    let repo = Arc::clone(repository);
    let key = Arc::clone(device);
    let actor = Arc::clone(state);
    let baseline = pass.source.clone();
    let ctl = Arc::clone(&pass.control);
    let epoch = pass.epoch;
    let classified = blocking(move || {
        let rooms = app_proof.scoped_rooms();
        // Explicit current channel access denial safely skips this topic's
        // hints; incomplete data/key/signature proof does NOT complete it.
        if actor
            .channel_lane_basis(channel, target.local_account_id)
            .is_none()
            || actor
                .channel_history(target.local_account_id, channel)
                .is_none()
        {
            return Ok(Candidate::Skip);
        }
        let source =
            app_proof
                .store()
                .capture_mirror_custody_source(target, dummy_binding(), &[])?;
        // The pass's classified context only; this candidate's own exact inputs are what
        // every later read and the promotion writer check.
        if !baseline.same_custody(&source) {
            return Err(MirrorBookkeepingError::SourceChanged.into());
        }
        let used = std::cell::Cell::new(source.evidence_bytes());
        let Some(selected) =
            rooms.mirror_message_selection(&source, epoch, Arc::clone(&actor), &used)?
        else {
            return Err(PassError::Unavailable);
        };
        let created_at_ms = selected.created_at_ms;
        if !actor
            .channel_history(target.local_account_id, channel)
            .expect("checked entitlement")
            .shows(created_at_ms)
        {
            prove_history_denial(&app_proof, &actor, &source, epoch, &selected, &used)?;
            return Ok(Candidate::Skip);
        }
        let Some(origin) =
            index::mirror_indexed_attachment(&app_proof, actor, &source, epoch, &used)?
        else {
            return Err(PassError::Unavailable);
        };
        let scope = derive_room_scope_id(&authoring::writer_scope(
            room,
            channel,
            origin.account_id,
            origin.membership_operation_id,
        ))
        .map_err(super::ScopedRoomError::from)?;
        let remaining = hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES
            .checked_sub(used.get())
            .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
        let Some((original, original_bytes)) =
            app_proof.store().mirror_key_grant_source_operation(
                &source,
                epoch,
                scope,
                target.origin_operation_id,
                remaining,
            )?
        else {
            return Err(PassError::Unavailable);
        };
        let publication =
            hub_core::channel_publication::decode_scoped_channel_publication(&original)
                .map_err(super::ScopedRoomError::from)?;
        let binding = MirrorContentBinding {
            content_id: publication.commitment.binding.content_id,
            blob: hub_store::PhysicalBlobKey::from_bytes(
                *publication
                    .commitment
                    .binding
                    .ciphertext_blob_hash
                    .as_bytes(),
            ),
            exact_bytes: publication.commitment.binding.ciphertext_bytes,
        };
        let budget = hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES
            .checked_sub(used.get())
            .and_then(|n| n.checked_sub(original_bytes))
            .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
        drop(original);
        drop(publication);
        drop(source);
        // An interest this device already promoted (it carries its
        // reference provenance) at this exact binding keeps the bytes:
        // proving and stream-decrypting it again would change nothing.
        let held = app_proof
            .store()
            .mirror_interest_reproof_input(room, binding.content_id)?;
        if let Some(held) = &held
            && held.target().is_some()
            && held.observation().binding == binding
        {
            return Ok(Candidate::Held(binding));
        }
        // No local custody of these bytes at all: a fetch comes first.
        if app_proof
            .store()
            .physical_blobs()
            .get(binding.blob)
            .map_err(MirrorBookkeepingError::from)?
            .is_none()
        {
            return Ok(Candidate::Missing {
                binding,
                created_at_ms,
            });
        }
        let observed = held.map(|held| held.observation());
        let readable = rooms.prove_readable_cached_mirror_with_budget(
            &repo,
            &key,
            target,
            binding,
            epoch,
            observed,
            &ctl.cancelled,
            budget,
        )?;
        match readable {
            Some(readable) => Ok(Candidate::Readable {
                readable: Box::new(readable),
                observed,
                binding,
                created_at_ms,
            }),
            None => Err(PassError::Unavailable),
        }
    })
    .await?;
    let (readable, observed, binding, created_at_ms) = match classified {
        Candidate::Skip => return Ok(Kept::Skip),
        Candidate::Held(binding) => {
            proven.insert(proven_key, binding);
            return Ok(Kept::Held {
                content: binding.content_id,
                promoted: false,
            });
        }
        Candidate::Missing {
            binding,
            created_at_ms,
        } => {
            return Ok(Kept::Missing {
                created_at_ms,
                binding,
            });
        }
        Candidate::Readable {
            readable,
            observed,
            binding,
            created_at_ms,
        } => (readable, observed, binding, created_at_ms),
    };
    // A raced attempt's stream, verified against the same binding, origin and key, needs no
    // second decrypt under this fresh proof.
    let reused = match pinned.take() {
        Some(earlier) => earlier.reproven(readable),
        None => Err(readable),
    };
    let local = match reused {
        Ok(local) => local,
        Err(readable) => {
            let readable = *readable;
            #[cfg(test)]
            app.scoped_room_runtime
                .cached_mirrors()
                .stream_decrypts
                .fetch_add(1, Ordering::Relaxed);
            let local = readable
                .pin_local(Arc::clone(&pass.control.cancelled))
                .await?;
            let Some(local) = local else {
                // A missing byte stream cannot retire prior good retention.
                return Ok(match observed {
                    Some(_) => Kept::Stop,
                    None => Kept::Missing {
                        created_at_ms,
                        binding,
                    },
                });
            };
            local
        }
    };
    #[cfg(test)]
    {
        let hook = app
            .scoped_room_runtime
            .cached_mirrors()
            .pin_hook
            .lock()
            .unwrap()
            .clone();
        if let Some(hook) = hook {
            hook(binding.content_id);
        }
        let pause = pass.control.pause.lock().unwrap().take();
        if let Some(pause) = pause {
            pause.entered.send_replace(true);
            pause.release.cancelled().await;
        }
    }
    let app_promote = Arc::clone(app);
    let ctl = Arc::clone(&pass.control);
    let (local, promoted) = blocking(move || {
        let promoted =
            now_ms().and_then(|now| local.promote_for_runtime(&app_promote, now, &ctl, fetched));
        Ok((local, promoted))
    })
    .await?;
    match promoted {
        Ok(true) => {}
        // Refused, most often by an admission since this proof: the verified stream waits for
        // the next attempt's fresh proof.
        Ok(false) | Err(PassError::Source(MirrorBookkeepingError::SourceChanged)) => {
            *pinned = Some(local);
            return Ok(Kept::Stop);
        }
        Err(error) => return Err(error),
    }
    proven.insert(proven_key, binding);
    Ok(Kept::Held {
        content: binding.content_id,
        promoted: true,
    })
}

async fn cleanup_pass(app: &Arc<HubApp>, pass: &CompletedPass) {
    // Exact selected-row/fence parity is NOT a complete content/decrypt
    // projection witness. An absent derived ref cannot authorize retirement.
    // Until that witness exists, preserve enabled prior-good interests here: a
    // file whose reference is gone leaves them through its P6-S4 release row
    // (`attachment_release`, M11). Explicit OFF remains local policy and
    // follows the guarded path below.
    if pass.state.is_some() {
        return;
    }
    // Freed by the user: each last interest's mirror owner goes, rather than to a copy.
    let book = app.scoped_room_runtime.cached_mirrors();
    let release = book.releases(pass.room);
    let mut after = None;
    loop {
        if pass.control.cancelled.load(Ordering::Acquire) {
            return;
        }
        let Ok(page) = app.store().mirror_interest_page(pass.room, after, PAGE) else {
            return;
        };
        for observed in &page.interests {
            if observed.epoch >= pass.epoch {
                continue;
            }
            let app = Arc::clone(app);
            let control = Arc::clone(&pass.control);
            let baseline = pass.source.clone();
            let state = pass.state.clone();
            let room = pass.room;
            let epoch = pass.epoch;
            let observed = *observed;
            let _ = blocking(move || {
                let target = baseline.target();
                let source =
                    app.store()
                        .capture_mirror_custody_source(target, observed.binding, &[])?;
                if !baseline.same_room_context(&source) {
                    return Err(MirrorBookkeepingError::SourceChanged.into());
                }
                let Some(record) = app
                    .store()
                    .physical_blobs()
                    .get(observed.binding.blob)
                    .map_err(MirrorBookkeepingError::from)?
                else {
                    return Err(PassError::Unavailable);
                };
                let owner = app.scoped_rooms().room_owner(room)?;
                let held = owner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let Some(_gate) = control.admission(&app, room) else {
                    return Ok(());
                };
                if let Some(state) = state
                    && !governance::mirror_actor_read_held(&app, &held, source.clone())?
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current.state(), &state))
                {
                    return Ok(());
                }
                let store = app.store();
                if release {
                    store.release_old_cached_mirror_interest_guarded(
                        room,
                        epoch,
                        observed,
                        &source,
                        record.revision,
                        now_ms()?,
                    )?;
                } else {
                    store.retire_old_cached_mirror_interest_guarded(
                        room,
                        epoch,
                        observed,
                        &source,
                        record.revision,
                        now_ms()?,
                    )?;
                }
                Ok(())
            })
            .await;
        }
        if !page.has_more {
            break;
        }
        after = page.after;
    }
    // Nothing is held any more: the free is done. Anything left waits for the next cleanup.
    if release
        && app
            .store()
            .mirror_room_held_bytes(pass.room)
            .is_ok_and(|held| held == 0)
    {
        book.released(pass.room);
        super::mirror_files::publish_mirror_change(app);
    }
}
async fn audit_disabled(
    app: &Arc<HubApp>,
    book: &Arc<CachedMirrorBook>,
    cancel: &CancellationToken,
    identity: (hub_core::ids::AccountId, hub_core::ids::DeviceId, u32),
) {
    // Fixed two phases, each paged: first remove every obsolete pending epoch,
    // then retire last candidates. Explicit empty hydration needs no later wake.
    for cleanup in [false, true] {
        let mut after = None;
        loop {
            if cancel.is_cancelled() || !book.ready() {
                return;
            }
            let Ok(page) = app.store().cached_mirror_progress_page(after.as_ref()) else {
                return;
            };
            for (room, progress) in page.rooms {
                if !app.scoped_rooms().is_mirrored(room) {
                    let control = Arc::new(MirrorJobControl::new(false, identity));
                    book.install(room, &control);
                    // Existing disabled epochs can be resumed for explicit OFF cleanup;
                    // an enabled durable row is first invalidated by a new OFF epoch.
                    let epoch = if progress.enabled {
                        let app_begin = Arc::clone(app);
                        let ctl = Arc::clone(&control);
                        match blocking(move || begin_epoch(&app_begin, room, &ctl)).await {
                            Ok(Some((next, _))) => next.epoch,
                            _ => continue,
                        }
                    } else {
                        progress.epoch
                    };
                    if !cleanup {
                        continue;
                    }
                    let Ok(source) = room_source(app, room) else {
                        continue;
                    };
                    let pass = CompletedPass {
                        room,
                        epoch,
                        source,
                        control,
                        state: None,
                    };
                    cleanup_pass(app, &pass).await;
                }
            }
            if !page.has_more {
                break;
            }
            after = page.after;
        }
    }
}

pub(super) fn lock_for_job(
    owner: &governance::RoomOwner,
    wait: bool,
) -> Option<governance::RoomLock<'_>> {
    if wait {
        Some(
            owner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    } else {
        match owner.try_lock() {
            Ok(held) => Some(held),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }
}

#[cfg(test)]
pub(super) struct MirrorRuntimePause {
    entered: tokio::sync::watch::Sender<bool>,
    release: CancellationToken,
}
#[cfg(test)]
impl MirrorRuntimePause {
    pub(super) fn new() -> Self {
        Self {
            entered: tokio::sync::watch::channel(false).0,
            release: CancellationToken::new(),
        }
    }
    pub(super) async fn entered(&self) {
        let mut rx = self.entered.subscribe();
        loop {
            let ready = *rx.borrow_and_update();
            if ready {
                return;
            }
            rx.changed().await.unwrap();
        }
    }
    pub(super) fn release(&self) {
        self.release.cancel();
    }
}

fn prove_history_denial(
    app: &Arc<HubApp>,
    state: &Arc<hub_room::GovernanceState>,
    source: &MirrorCustodySourceSnapshot,
    epoch: u64,
    selected: &index::MirrorMessageSelection,
    used: &std::cell::Cell<usize>,
) -> Result<(), PassError> {
    // Current N01 denial does not require an epoch key. It DOES require the
    // exact original signed create, its declared durable authority, and parity.
    let cap = hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES;
    let remaining = cap
        .checked_sub(used.get())
        .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
    let Some((create, bytes)) = app.store().mirror_key_grant_source_operation(
        source,
        epoch,
        selected.scope,
        selected.create,
        remaining,
    )?
    else {
        return Err(PassError::Unavailable);
    };
    let publication = hub_core::channel_publication::decode_scoped_channel_publication(&create)
        .map_err(super::ScopedRoomError::from)?;
    let target = source.target();
    if publication.kind != hub_core::channel_publication::ChannelPublicationKind::MESSAGE_CREATED
        || publication.commitment.identity.scope.room_id != target.room_id
        || publication.commitment.identity.scope.channel_id != Some(target.channel_id)
    {
        return Err(PassError::Unavailable);
    }
    let author = create.unsigned.id_body.author_account_id;
    let budget = remaining
        .checked_sub(bytes)
        .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
    let expanded = app.store().capture_mirror_custody_source_bounded(
        target,
        source.binding(),
        &[author],
        budget,
    )?;
    if !source.same_scoped_inputs(&expanded) {
        return Err(MirrorBookkeepingError::SourceChanged.into());
    }
    let rooms = app.scoped_rooms();
    let authority = if author == target.local_account_id {
        Some(rooms.local_account_authority(target.room_id)?)
    } else {
        rooms.durable_peer_account_authority(target.room_id, target.local_account_id, author)?
    };
    let Some(authority) = authority else {
        return Err(PassError::Unavailable);
    };
    let record = hub_core::room_scoped_support::RoomScopedSupportOperation {
        version: hub_core::wire::WireVersion::new(),
        scope: create.unsigned.id_body.scope,
        operation_id: create.unsigned.operation_id,
    };
    hub_room::verify_scoped_support_signature(&record, &create, &authority)
        .map_err(super::ScopedRoomError::from)?;
    app.store()
        .mirror_grant_source_is_current(&expanded, epoch)?;
    let owner = rooms.room_owner(target.room_id)?;
    let held = owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !governance::mirror_actor_read_held(app, &held, expanded)?
        .as_ref()
        .is_some_and(|actor| Arc::ptr_eq(actor.state(), state))
    {
        return Err(PassError::Unavailable);
    }
    Ok(())
}
