//! Space file downloads that wait for a holder. A fetch -- one a person asked for or an
//! automatic one -- whose holders are offline, hold no copy or have a full permit book ends
//! without the file ([`waits_for_holder`]); instead of failing it waits in this app's
//! [`AttachmentRetryBook`] and is fetched again without anyone asking.
//!
//! - **Bounded.** At most [`RETRY_BOUND`] downloads wait at once. A further automatic one fails
//!   as it did before; a further one a person asked for takes the place of the automatic one that
//!   waited longest, which settles ([`WaitAdmission::Displaced`]). A person asking for a file that
//!   waits automatically makes its wait theirs. Each waits at most [`RETRY_MAX_AGE`] from its
//!   first failure, then gives up.
//! - **Backoff.** It is fetched again 15 s, 1 min and 5 min after its first, second and third
//!   failure, then every 15 min ([`retry_wait`]).
//! - **Early wake.** A holder appearing makes a waiting download due at once: a session peer
//!   announcing the file (`ObjectHave`, [`super::attachment_holders`]), and any device of the
//!   uploader, or of a mirror of its Space, coming online, even while another device of its
//!   account is online (the presence book's `holders`, [`holders_came_online`]). One whose retry
//!   runs then is due at once if that retry finds no holder, with no failure counted.
//! - **No stale ends.** Each wait has a generation of its own: a retry of a cancelled wait that
//!   ends late never touches a newer wait of the same file. A retry's fetch runs in a task of its
//!   own; one that panics, or a retry whose task ends without its outcome, leaves the download
//!   waiting for its next backoff ([`Attempt`]).
//! - **Last in line.** One retry runs at a time, never while a fetch a person asked for runs
//!   ([`ForegroundFetches`]); one starting drops the retry, whose verified ranges stay, and it
//!   runs again once they are done, its schedule unchanged. Among due retries the ones a person
//!   asked for go first.
//! - **Honest state.** A waiting download reads [`super::ScopedAttachmentState::Waiting`] in the
//!   projection. It settles -- fetched, given up, cancelled
//!   ([`ScopedRoomUseCases::cancel_attachment_wait`]) or refused for good -- with a projection
//!   wake, so the file reads `Available` or `NotDownloaded` again.
//! - **Memory only.** The book lives with the app (`super::registry::ScopedRoomRuntime`), so it
//!   outlives a network restart; an app restart forgets it, and the file reads `NotDownloaded`
//!   again. [`AttachmentRetryRuntime`], one per running network with content, works it off.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use hub_core::{
    ids::{AccountId, ContentId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_session::RoomScopedAttachmentPermitRefusal,
};
use tokio::{
    sync::Notify,
    task::JoinHandle,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

use hub_net::BlobStoreError;

use super::{
    ScopedAttachmentPermitRequestError, ScopedRoomUseCases, voice_presence::presence_now_ms,
};
use crate::{
    AttachmentFetchIntent, AttachmentFetchPhase, AttachmentFetchPurpose, HubApp,
    ScopedAttachmentFetchError, ScopedAttachmentTransferError,
    scoped_attachment_fetch::ForegroundFetches,
};

/// How many downloads wait for a holder at once.
pub(crate) const RETRY_BOUND: usize = 64;
/// How long a download waits for a holder, from its first failure, before it is given up.
pub(crate) const RETRY_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// The waits after a download's first, second and third failure.
const RETRY_WAITS: [Duration; 3] = [
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
];
/// The wait after every later failure.
const RETRY_STEADY: Duration = Duration::from_secs(15 * 60);

/// How long a download waits after its `failures`th failed fetch (see the module doc).
pub(crate) fn retry_wait(failures: u32) -> Duration {
    usize::try_from(failures.saturating_sub(1))
        .ok()
        .and_then(|index| RETRY_WAITS.get(index).copied())
        .unwrap_or(RETRY_STEADY)
}

/// Whether `error`, the end of a Space file fetch, is one a holder coming online may cure: no
/// holder connected, granted a permit or delivered it, or a network step ran out of time. A
/// refusal for no access or a deleted message, a peer that needs an update or lied about the
/// file, and every local fault (a full disk, the store, bytes that failed to verify) or
/// reference error stay errors.
pub(crate) fn waits_for_holder(error: &ScopedAttachmentFetchError) -> bool {
    use ScopedAttachmentFetchError as E;
    use ScopedAttachmentTransferError as T;
    match error {
        E::NoConnectedPeer => true,
        E::Stalled(phase) => matches!(
            phase,
            AttachmentFetchPhase::Connect | AttachmentFetchPhase::Transfer
        ),
        E::EveryPeerRefused(ScopedAttachmentPermitRequestError::Refused(reason)) => {
            *reason != RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE
                && *reason != RoomScopedAttachmentPermitRefusal::NOT_LIVE
        }
        E::EveryPeerRefused(_) => true,
        E::EveryTransferFailed(error) => matches!(
            error,
            T::Blob(BlobStoreError::IncompleteDownload | BlobStoreError::SpaceBlobFetchIdleTimeout)
                | T::Connect
                | T::Slow(_)
                | T::Endpoint(_)
        ),
        _ => false,
    }
}

/// One download waiting for a holder: what its fetch needs again.
#[derive(Clone, Debug)]
pub(crate) struct RetryRequest {
    pub(crate) room_id: RoomId,
    pub(crate) channel_id: RoomChannelId,
    pub(crate) create_operation_id: RoomOperationId,
    pub(crate) origin_operation_id: RoomOperationId,
    pub(crate) content_id: ContentId,
    /// The account that uploaded it: its coming online wakes the wait.
    pub(crate) uploader_account_id: Option<AccountId>,
    /// The intent the first fetch ran under; every retry runs under it.
    pub(crate) intent: AttachmentFetchIntent,
}

/// What [`AttachmentRetryBook::wait`] made of a download.
#[derive(Debug)]
pub(crate) enum WaitAdmission {
    /// It waits now, or waited already.
    Waits,
    /// It waits now in the place of this automatic download, the one that waited longest, which
    /// waits no more: its projection is read again.
    Displaced(Box<RetryRequest>),
    /// [`RETRY_BOUND`] wait already, and none of them is an automatic one it may displace.
    Refused,
}

impl WaitAdmission {
    pub(crate) fn waits(&self) -> bool {
        !matches!(self, Self::Refused)
    }
}

/// How one retry ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetryOutcome {
    /// The file is held now.
    Fetched,
    /// Its holders still could not serve it ([`waits_for_holder`]): it waits again.
    HoldersOffline,
    /// Anything else -- no access, the message deleted, a local fault: it waits no more.
    Failed,
}

pub(crate) type RetryFetchFuture<'a> = Pin<Box<dyn Future<Output = RetryOutcome> + Send + 'a>>;

/// Where retries fetch from: the account's scoped attachment fetch in production.
pub(crate) trait RetrySource: Send + Sync {
    /// Fetches `request`'s file again, as the account's fetch of it would.
    fn fetch(&self, request: RetryRequest) -> RetryFetchFuture<'_>;
    /// `request` waits no more: its channel's projection is read again.
    fn settled(&self, request: &RetryRequest);
}

/// What this device's waiting downloads did since the app started, for diagnostics and the bot
/// swarm's report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScopedAttachmentRetryStats {
    /// Downloads waiting for a holder now.
    pub waiting: u64,
    /// Downloads that began to wait.
    pub queued: u64,
    /// Downloads that failed because [`RETRY_BOUND`] were waiting already.
    pub refused_full: u64,
    /// Automatic waits given up for a download a person asked for, as [`RETRY_BOUND`] were
    /// waiting already.
    pub displaced: u64,
    /// Retries started, a dropped one included.
    pub attempts: u64,
    /// Waiting downloads a retry fetched.
    pub recovered: u64,
    /// Waiting downloads given up after [`RETRY_MAX_AGE`].
    pub gave_up: u64,
    /// Waiting downloads a retry ended for good (no access, the message deleted, a fault).
    pub failed: u64,
    /// Waiting downloads the person cancelled.
    pub cancelled: u64,
    /// Waits a holder appearing made due before their backoff ended.
    pub woken_early: u64,
}

struct Waiting {
    request: RetryRequest,
    failures: u32,
    /// When its first fetch failed.
    since: Instant,
    due: Instant,
    /// A retry of it runs now.
    running: bool,
    /// A holder appeared while its retry ran: it is due at once if that retry finds no holder.
    woken: bool,
    /// Tells this wait from an earlier one of the same file.
    generation: u64,
    /// Ends the retry in flight when the person cancels.
    cancel: CancellationToken,
}

#[derive(Default)]
struct RetryCounters {
    queued: AtomicU64,
    refused_full: AtomicU64,
    displaced: AtomicU64,
    attempts: AtomicU64,
    recovered: AtomicU64,
    gave_up: AtomicU64,
    failed: AtomicU64,
    cancelled: AtomicU64,
    woken_early: AtomicU64,
}

fn bump(counter: &AtomicU64, by: u64) {
    counter.fetch_add(by, Ordering::Relaxed);
}

/// This app's waiting downloads, by attachment origin (see the module doc).
#[derive(Default)]
pub(crate) struct AttachmentRetryBook {
    waiting: Mutex<BTreeMap<RoomOperationId, Waiting>>,
    /// Wakes the runtime when what is due next changed.
    wake: Notify,
    /// The next wait's generation.
    generations: AtomicU64,
    counters: RetryCounters,
}

impl AttachmentRetryBook {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<RoomOperationId, Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes `request`, whose fetch just failed waiting for a holder (see [`WaitAdmission`]).
    /// One that waited already keeps its schedule; a person asking for it makes it theirs.
    pub(crate) fn wait(&self, request: RetryRequest, now: Instant) -> WaitAdmission {
        let manual = request.intent.purpose == AttachmentFetchPurpose::Manual;
        let mut waiting = self.lock();
        if let Some(entry) = waiting.get_mut(&request.origin_operation_id) {
            if manual {
                entry.request.intent = request.intent;
            }
            return WaitAdmission::Waits;
        }
        let mut displaced = None;
        if waiting.len() >= RETRY_BOUND {
            let oldest = waiting
                .iter()
                .filter(|(_, entry)| {
                    !entry.running
                        && entry.request.intent.purpose == AttachmentFetchPurpose::Automatic
                })
                .min_by_key(|(_, entry)| entry.since)
                .map(|(origin, _)| *origin);
            match oldest {
                Some(origin) if manual => displaced = waiting.remove(&origin),
                _ => {
                    drop(waiting);
                    bump(&self.counters.refused_full, 1);
                    return WaitAdmission::Refused;
                }
            }
        }
        waiting.insert(
            request.origin_operation_id,
            Waiting {
                request,
                failures: 1,
                since: now,
                due: now + retry_wait(1),
                running: false,
                woken: false,
                generation: self.generations.fetch_add(1, Ordering::Relaxed),
                cancel: CancellationToken::new(),
            },
        );
        drop(waiting);
        bump(&self.counters.queued, 1);
        self.wake.notify_one();
        match displaced {
            Some(entry) => {
                entry.cancel.cancel();
                bump(&self.counters.displaced, 1);
                WaitAdmission::Displaced(Box::new(entry.request))
            }
            None => WaitAdmission::Waits,
        }
    }

    /// Whether the attachment `origin_operation_id` waits for a holder.
    pub(crate) fn is_waiting(&self, origin_operation_id: RoomOperationId) -> bool {
        self.lock().contains_key(&origin_operation_id)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// Ends the wait of `origin_operation_id` in `room_id`'s `channel_id`, and its retry in
    /// flight; the request it was, when it waited.
    pub(crate) fn cancel(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
    ) -> Option<RetryRequest> {
        let mut waiting = self.lock();
        let entry = waiting.get(&origin_operation_id)?;
        if entry.request.room_id != room_id || entry.request.channel_id != channel_id {
            return None;
        }
        let entry = waiting.remove(&origin_operation_id)?;
        drop(waiting);
        entry.cancel.cancel();
        bump(&self.counters.cancelled, 1);
        Some(entry.request)
    }

    /// Makes every waiting download `wakes` picks due at `now`, unless it is due already; how
    /// many it woke. One whose retry runs is due at once if that retry finds no holder.
    pub(crate) fn wake_where(&self, now: Instant, wakes: impl Fn(&RetryRequest) -> bool) -> usize {
        let mut woken = 0_usize;
        for entry in self.lock().values_mut() {
            if !(entry.running || entry.due > now) || !wakes(&entry.request) {
                continue;
            }
            if entry.running {
                entry.woken = true;
            } else {
                entry.due = now;
                woken += 1;
            }
        }
        if woken > 0 {
            bump(
                &self.counters.woken_early,
                u64::try_from(woken).unwrap_or(u64::MAX),
            );
            self.wake.notify_one();
        }
        woken
    }

    /// The Spaces a download waits in.
    pub(crate) fn rooms(&self) -> BTreeSet<RoomId> {
        self.lock()
            .values()
            .map(|entry| entry.request.room_id)
            .collect()
    }

    /// When the next retry is due, among those not running.
    fn next_due(&self) -> Option<Instant> {
        self.lock()
            .values()
            .filter(|entry| !entry.running)
            .map(|entry| entry.due)
            .min()
    }

    /// The due download to retry next, marked running: one a person asked for first, then the
    /// one due longest. Its wait's generation comes with it.
    fn take_due(&self, now: Instant) -> Option<(RetryRequest, CancellationToken, u64)> {
        let mut waiting = self.lock();
        let entry = waiting
            .values_mut()
            .filter(|entry| !entry.running && entry.due <= now)
            .min_by_key(|entry| {
                (
                    entry.request.intent.purpose != AttachmentFetchPurpose::Manual,
                    entry.due,
                )
            })?;
        entry.running = true;
        entry.woken = false;
        let taken = (
            entry.request.clone(),
            entry.cancel.clone(),
            entry.generation,
        );
        drop(waiting);
        bump(&self.counters.attempts, 1);
        Some(taken)
    }

    /// Records how the retry of `origin_operation_id`'s wait `generation` ended -- `None` when it
    /// was dropped before it did, which leaves it due as it was. The end of a retry of an earlier
    /// wait of the file, cancelled since, changes nothing. `true` when the download waits no
    /// more.
    fn finish(
        &self,
        origin_operation_id: RoomOperationId,
        generation: u64,
        outcome: Option<RetryOutcome>,
        now: Instant,
    ) -> bool {
        let mut waiting = self.lock();
        // Cancelled meanwhile: the cancel settled it.
        let Some(entry) = waiting
            .get_mut(&origin_operation_id)
            .filter(|entry| entry.generation == generation)
        else {
            return false;
        };
        entry.running = false;
        let woken = std::mem::take(&mut entry.woken);
        let counter = match outcome {
            None => return false,
            Some(RetryOutcome::Fetched) => &self.counters.recovered,
            Some(RetryOutcome::Failed) => &self.counters.failed,
            Some(RetryOutcome::HoldersOffline) => {
                if now.saturating_duration_since(entry.since) < RETRY_MAX_AGE {
                    if woken {
                        // A holder appeared while this retry ran: due at once, no failure.
                        entry.due = now;
                        drop(waiting);
                        bump(&self.counters.woken_early, 1);
                    } else {
                        entry.failures = entry.failures.saturating_add(1);
                        entry.due = now + retry_wait(entry.failures);
                    }
                    return false;
                }
                &self.counters.gave_up
            }
        };
        waiting.remove(&origin_operation_id);
        drop(waiting);
        bump(counter, 1);
        true
    }

    /// The retry of `origin_operation_id`'s wait `generation` ended without an outcome -- its
    /// fetch panicked, or its task ended mid-retry: it runs no more, and is fetched again after
    /// its next backoff.
    fn abandon(&self, origin_operation_id: RoomOperationId, generation: u64, now: Instant) {
        let mut waiting = self.lock();
        if let Some(entry) = waiting
            .get_mut(&origin_operation_id)
            .filter(|entry| entry.generation == generation && entry.running)
        {
            entry.running = false;
            entry.woken = false;
            entry.failures = entry.failures.saturating_add(1);
            entry.due = now + retry_wait(entry.failures);
        }
        drop(waiting);
        self.wake.notify_one();
    }

    pub(crate) fn stats(&self) -> ScopedAttachmentRetryStats {
        let waiting = u64::try_from(self.lock().len()).unwrap_or(u64::MAX);
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let counters = &self.counters;
        ScopedAttachmentRetryStats {
            waiting,
            queued: read(&counters.queued),
            refused_full: read(&counters.refused_full),
            displaced: read(&counters.displaced),
            attempts: read(&counters.attempts),
            recovered: read(&counters.recovered),
            gave_up: read(&counters.gave_up),
            failed: read(&counters.failed),
            cancelled: read(&counters.cancelled),
            woken_early: read(&counters.woken_early),
        }
    }
}

/// The task that works off an [`AttachmentRetryBook`] for one running network (see the module
/// doc); dropping or shutting it down ends the retry in flight, which stays due.
pub(crate) struct AttachmentRetryRuntime {
    stop: CancellationToken,
    join: Option<JoinHandle<()>>,
}

impl AttachmentRetryRuntime {
    pub(crate) fn spawn(
        book: Arc<AttachmentRetryBook>,
        source: Arc<dyn RetrySource>,
        foreground: Arc<ForegroundFetches>,
    ) -> Self {
        let stop = CancellationToken::new();
        let join = tokio::spawn(run_retries(book, source, foreground, stop.clone()));
        Self {
            stop,
            join: Some(join),
        }
    }

    pub(crate) async fn shutdown(mut self) -> Result<(), tokio::task::JoinError> {
        self.stop.cancel();
        match self.join.take() {
            Some(join) => join.await,
            None => Ok(()),
        }
    }
}

impl Drop for AttachmentRetryRuntime {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// A retry taken off the book. Dropped before [`Self::finish`] -- its fetch panicked, or its
/// task ended mid-retry -- it hands the download back to wait out its next backoff
/// ([`AttachmentRetryBook::abandon`]), so it never stays running.
struct Attempt {
    book: Arc<AttachmentRetryBook>,
    origin_operation_id: RoomOperationId,
    generation: u64,
    finished: bool,
}

impl Attempt {
    /// [`AttachmentRetryBook::finish`] for this retry.
    fn finish(mut self, outcome: Option<RetryOutcome>, now: Instant) -> bool {
        self.finished = true;
        self.book
            .finish(self.origin_operation_id, self.generation, outcome, now)
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.finished {
            self.book
                .abandon(self.origin_operation_id, self.generation, Instant::now());
        }
    }
}

/// A retry's fetch, in a task of its own so that a panic in it ends only this retry; dropping
/// it ends the fetch.
struct Fetching(JoinHandle<RetryOutcome>);

impl Drop for Fetching {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How one wait for a retry's end ended.
enum Ran {
    Ended(Option<RetryOutcome>),
    /// The fetch's task panicked.
    Panicked(tokio::task::JoinError),
    Cancelled,
    Stopped,
}

async fn run_retries(
    book: Arc<AttachmentRetryBook>,
    source: Arc<dyn RetrySource>,
    foreground: Arc<ForegroundFetches>,
    stop: CancellationToken,
) {
    loop {
        let wake = book.wake.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();
        let next = book.next_due();
        if next.is_none_or(|due| due > Instant::now()) {
            tokio::select! {
                () = stop.cancelled() => return,
                () = &mut wake => {}
                () = async {
                    match next {
                        Some(due) => tokio::time::sleep_until(due).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
            continue;
        }
        // A person's fetch goes first.
        tokio::select! {
            () = stop.cancelled() => return,
            () = foreground.until(false) => {}
        }
        let Some((request, cancel, generation)) = book.take_due(Instant::now()) else {
            continue;
        };
        let attempt = Attempt {
            book: Arc::clone(&book),
            origin_operation_id: request.origin_operation_id,
            generation,
            finished: false,
        };
        let mut fetching = Fetching(tokio::spawn({
            let source = Arc::clone(&source);
            let request = request.clone();
            async move { source.fetch(request).await }
        }));
        let ran = tokio::select! {
            biased;
            () = stop.cancelled() => Ran::Stopped,
            () = cancel.cancelled() => Ran::Cancelled,
            // A person's fetch starting drops this one; the ranges already here stay.
            () = foreground.until(true) => Ran::Ended(None),
            joined = &mut fetching.0 => match joined {
                Ok(outcome) => Ran::Ended(Some(outcome)),
                Err(error) => Ran::Panicked(error),
            },
        };
        drop(fetching);
        match ran {
            Ran::Stopped => {
                attempt.finish(None, Instant::now());
                return;
            }
            // The cancel settled it; a newer wait of the file is not this one.
            Ran::Cancelled => {
                attempt.finish(None, Instant::now());
            }
            Ran::Panicked(error) => {
                tracing::warn!(
                    room = ?request.room_id,
                    origin = ?request.origin_operation_id,
                    %error,
                    "space file retry ended without an outcome"
                );
                drop(attempt);
            }
            Ran::Ended(outcome) => {
                if outcome.is_some_and(|outcome| outcome != RetryOutcome::Fetched) {
                    tracing::debug!(
                        room = ?request.room_id,
                        origin = ?request.origin_operation_id,
                        ?outcome,
                        "space file retry did not fetch it"
                    );
                }
                if attempt.finish(outcome, Instant::now()) {
                    source.settled(&request);
                }
            }
        }
    }
}

/// The presence book's `holders` (`super::space_presence`), the accounts one of whose devices
/// came online: wakes every waiting download whose uploader is among `accounts`, and every one in
/// a Space one of `accounts` mirrors. One bounded read per Space a download waits in, never a
/// walk of a Space's members.
pub(super) fn holders_came_online(app: &HubApp, accounts: &BTreeSet<AccountId>) {
    let book = app.scoped_room_runtime.attachment_retries();
    if accounts.is_empty() || book.is_empty() {
        return;
    }
    let mirrored: BTreeSet<RoomId> = presence_now_ms()
        .map(|now_ms| {
            let presence = app.scoped_room_runtime.space_presence();
            book.rooms()
                .into_iter()
                .filter(|room_id| {
                    !presence
                        .mirrored_among(*room_id, accounts, now_ms)
                        .is_empty()
                })
                .collect()
        })
        .unwrap_or_default();
    book.wake_where(Instant::now(), |request| {
        request
            .uploader_account_id
            .is_some_and(|uploader| accounts.contains(&uploader))
            || mirrored.contains(&request.room_id)
    });
}

/// A Space session with `peer` just started in `room_id`: every download waiting in that Space for
/// a file `peer` uploaded is tried now rather than at its next backoff step, since its holder is
/// linked this moment. The retry dials the uploader's device itself when the link is gone again.
pub(super) fn holder_linked(app: &HubApp, room_id: RoomId, peer: AccountId) {
    let book = app.scoped_room_runtime.attachment_retries();
    if book.is_empty() {
        return;
    }
    let woken = book.wake_where(Instant::now(), |request| {
        request.room_id == room_id && request.uploader_account_id == Some(peer)
    });
    if woken > 0 {
        tracing::info!(
            woken,
            "scoped attachment fetch: a holder linked; waiting downloads try now"
        );
    }
}

impl ScopedRoomUseCases {
    /// Stops waiting for a holder of the attachment `origin_operation_id` in `room_id`'s
    /// `channel_id` (see `attachment_retries`' module doc), and ends its retry in flight; the
    /// file reads `NotDownloaded` again. Whether it waited.
    pub fn cancel_attachment_wait(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
    ) -> bool {
        let Some(request) = self.app.scoped_room_runtime.attachment_retries().cancel(
            room_id,
            channel_id,
            origin_operation_id,
        ) else {
            return false;
        };
        crate::scoped_attachment_fetch::wake_projection(
            &self.app,
            request.room_id,
            request.channel_id,
        );
        true
    }

    /// What this device's waiting downloads did since the app started.
    pub fn attachment_retry_stats(&self) -> ScopedAttachmentRetryStats {
        self.app.scoped_room_runtime.attachment_retries().stats()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use super::*;
    use crate::AttachmentFetchMetadata;

    fn id(byte: u8) -> RoomOperationId {
        RoomOperationId::from_bytes([byte; 32])
    }

    fn numbered(index: usize) -> RoomOperationId {
        let mut bytes = [0x5a; 32];
        bytes[..8].copy_from_slice(&u64::try_from(index).unwrap().to_be_bytes());
        RoomOperationId::from_bytes(bytes)
    }

    fn request(origin: RoomOperationId, purpose: AttachmentFetchPurpose) -> RetryRequest {
        let metadata = AttachmentFetchMetadata {
            file_name: "itinerary.pdf".into(),
            media_type: "application/pdf".into(),
            plaintext_bytes: 1_024,
        };
        RetryRequest {
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            create_operation_id: RoomOperationId::from_bytes([3; 32]),
            origin_operation_id: origin,
            content_id: ContentId::from_bytes(*origin.as_bytes()),
            uploader_account_id: Some(AccountId::from_bytes([4; 32])),
            intent: match purpose {
                AttachmentFetchPurpose::Manual => AttachmentFetchIntent::manual(metadata),
                AttachmentFetchPurpose::Automatic => AttachmentFetchIntent::automatic(metadata),
            },
        }
    }

    fn manual(origin: RoomOperationId) -> RetryRequest {
        request(origin, AttachmentFetchPurpose::Manual)
    }

    #[test]
    fn retries_back_off_to_every_fifteen_minutes() {
        let waits: Vec<u64> = (1..=6)
            .map(|failures| retry_wait(failures).as_secs())
            .collect();
        assert_eq!(waits, [15, 60, 300, 900, 900, 900]);
        assert_eq!(retry_wait(u32::MAX), RETRY_STEADY);
    }

    /// Book full and not held are told apart from no access and a deleted message, and a
    /// network failure from a local fault: only what a holder coming online may cure waits.
    #[test]
    fn only_a_missing_holder_makes_a_download_wait() {
        use AttachmentFetchPhase as Phase;
        use ScopedAttachmentFetchError as E;
        use ScopedAttachmentTransferError as T;
        let refused =
            |reason| E::EveryPeerRefused(ScopedAttachmentPermitRequestError::Refused(reason));
        let transfer = E::EveryTransferFailed;
        let disk_full = || BlobStoreError::Upstream {
            operation: "write",
            detail: "there is not enough space on the disk".into(),
        };
        let content = ContentId::from_bytes([7; 32]);
        for waits in [
            E::NoConnectedPeer,
            E::Stalled(Phase::Connect),
            E::Stalled(Phase::Transfer),
            refused(RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED),
            refused(RoomScopedAttachmentPermitRefusal::BUSY),
            refused(RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT),
            E::EveryPeerRefused(ScopedAttachmentPermitRequestError::TimedOut),
            transfer(T::Connect),
            transfer(T::Slow(Duration::from_secs(30))),
            transfer(T::Endpoint(hub_net::EndpointHintError::InvalidRelayUrl)),
            transfer(T::Blob(BlobStoreError::IncompleteDownload)),
            transfer(T::Blob(BlobStoreError::SpaceBlobFetchIdleTimeout)),
        ] {
            assert!(waits_for_holder(&waits), "{waits:?} waits for a holder");
        }
        for fails in [
            refused(RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE),
            refused(RoomScopedAttachmentPermitRefusal::NOT_LIVE),
            transfer(T::PeerLacksProtocol),
            transfer(T::GrantMismatch),
            // Local: reading the store, persisting the file.
            E::Stalled(Phase::Plan),
            E::Stalled(Phase::Persist),
            // A full disk or a store fault, during the transfer or after it.
            transfer(T::Blob(disk_full())),
            transfer(T::Blob(BlobStoreError::SpaceBlobFetchClosed)),
            E::BlobStore(disk_full()),
            // Bytes that do not verify.
            transfer(T::Blob(BlobStoreError::ScopedAttachmentHashMismatch(
                content,
            ))),
            transfer(T::Blob(BlobStoreError::SpaceBlobFetchSizeMismatch {
                expected: 2,
                actual: 1,
            })),
            E::MessageDeleted,
            E::ContentUnavailable,
            E::ClockUnavailable,
        ] {
            assert!(!waits_for_holder(&fails), "{fails:?} stays an error");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_book_is_bounded_and_gives_a_download_up_at_its_age() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        for index in 0..RETRY_BOUND {
            assert!(book.wait(manual(numbered(index)), now).waits());
        }
        assert!(
            book.wait(manual(numbered(0)), now).waits(),
            "a waiting download still waits"
        );
        assert!(
            !book.wait(manual(id(0xee)), now).waits(),
            "a full book of downloads people asked for takes no new download"
        );
        let stats = book.stats();
        assert_eq!(
            (stats.waiting, stats.queued, stats.refused_full),
            (64, 64, 1)
        );
        let (room, channel) = (
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([2; 32]),
        );
        assert!(book.cancel(room, channel, numbered(3)).is_some());
        assert!(
            book.wait(manual(id(0xee)), now).waits(),
            "a freed place takes a new download"
        );

        // Each failure pushes the next retry out by its backoff, until the age ends the wait.
        let book = AttachmentRetryBook::default();
        let origin = id(1);
        assert!(book.wait(manual(origin), now).waits());
        let mut at = now;
        for failures in 1..=4 {
            let due = at + retry_wait(failures);
            assert!(book.take_due(due - Duration::from_millis(1)).is_none());
            let (_, _, generation) = book.take_due(due).expect("due once its backoff ended");
            assert!(!book.finish(origin, generation, Some(RetryOutcome::HoldersOffline), due));
            at = due;
        }
        let late = now + RETRY_MAX_AGE;
        book.lock().get_mut(&origin).unwrap().due = late;
        let (_, _, generation) = book.take_due(late).expect("due");
        assert!(book.finish(origin, generation, Some(RetryOutcome::HoldersOffline), late));
        assert!(!book.is_waiting(origin));
        assert_eq!(book.stats().gave_up, 1);
    }

    fn automatic(origin: RoomOperationId) -> RetryRequest {
        request(origin, AttachmentFetchPurpose::Automatic)
    }

    fn purpose(book: &AttachmentRetryBook, origin: RoomOperationId) -> AttachmentFetchPurpose {
        book.lock()[&origin].request.intent.purpose
    }

    /// A full book of automatic waits never locks out a download a person asked for: it takes
    /// the place of the automatic wait that waited longest and is not running, which settles.
    /// An automatic download still finds a full book full, and a person asking for a file that
    /// waits automatically makes its wait theirs.
    #[tokio::test(start_paused = true)]
    async fn a_persons_download_displaces_the_oldest_automatic_wait_from_a_full_book() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        for index in 0..RETRY_BOUND {
            let at = now + Duration::from_millis(u64::try_from(index).unwrap());
            assert!(book.wait(automatic(numbered(index)), at).waits());
        }
        // The oldest runs: it is not the one displaced.
        let (running, _, _) = book.take_due(now + retry_wait(1)).unwrap();
        assert_eq!(running.origin_operation_id, numbered(0));

        assert!(matches!(
            book.wait(automatic(id(0xee)), now),
            WaitAdmission::Refused
        ));
        let WaitAdmission::Displaced(displaced) = book.wait(manual(id(0xef)), now) else {
            panic!("a person's download takes an automatic wait's place");
        };
        assert_eq!(displaced.origin_operation_id, numbered(1));
        assert!(!book.is_waiting(numbered(1)));
        assert!(book.is_waiting(id(0xef)) && book.is_waiting(numbered(0)));

        assert_eq!(
            purpose(&book, numbered(2)),
            AttachmentFetchPurpose::Automatic
        );
        assert!(matches!(
            book.wait(manual(numbered(2)), now),
            WaitAdmission::Waits
        ));
        assert_eq!(purpose(&book, numbered(2)), AttachmentFetchPurpose::Manual);
        assert!(matches!(
            book.wait(automatic(numbered(2)), now),
            WaitAdmission::Waits
        ));
        assert_eq!(
            purpose(&book, numbered(2)),
            AttachmentFetchPurpose::Manual,
            "an automatic fetch never takes a person's wait back"
        );
        let stats = book.stats();
        assert_eq!(
            (stats.waiting, stats.displaced, stats.refused_full),
            (64, 1, 1)
        );
    }

    /// A holder appearing while a retry runs is not lost: when that retry finds no holder, the
    /// download is due at once with no failure counted. Without the wake it waits its backoff.
    #[tokio::test(start_paused = true)]
    async fn a_holder_appearing_during_a_retry_makes_it_due_once_it_finds_none() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        book.wait(manual(id(3)), now);
        let due = now + retry_wait(1);
        let (_, _, generation) = book.take_due(due).unwrap();
        assert_eq!(book.wake_where(due, |_| true), 0, "it runs");
        let ended = due + Duration::from_secs(1);
        assert!(!book.finish(id(3), generation, Some(RetryOutcome::HoldersOffline), ended));
        assert_eq!(book.lock()[&id(3)].failures, 1, "no failure counted");
        let (_, _, generation) = book.take_due(ended).expect("due at once");
        assert_eq!(book.stats().woken_early, 1);

        // The wake held for that retry only.
        assert!(!book.finish(id(3), generation, Some(RetryOutcome::HoldersOffline), ended));
        assert_eq!(book.lock()[&id(3)].failures, 2);
        assert!(book.take_due(ended).is_none());
        assert!(book.take_due(ended + retry_wait(2)).is_some());
    }

    /// A retry of a cancelled wait that ends late leaves a newer wait of the same file as it is.
    #[tokio::test(start_paused = true)]
    async fn a_late_end_of_a_cancelled_retry_leaves_a_newer_wait_alone() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        let (room, channel) = (
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([2; 32]),
        );
        book.wait(manual(id(4)), now);
        let due = now + retry_wait(1);
        let (_, _, cancelled) = book.take_due(due).unwrap();
        assert!(book.cancel(room, channel, id(4)).is_some());
        book.wait(manual(id(4)), due);
        for outcome in [
            None,
            Some(RetryOutcome::HoldersOffline),
            Some(RetryOutcome::Fetched),
            Some(RetryOutcome::Failed),
        ] {
            assert!(!book.finish(id(4), cancelled, outcome, due));
        }
        book.abandon(id(4), cancelled, due);
        {
            let waiting = book.lock();
            let entry = &waiting[&id(4)];
            assert_eq!((entry.failures, entry.due), (1, due + retry_wait(1)));
        }
        let stats = book.stats();
        assert_eq!((stats.recovered, stats.failed, stats.waiting), (0, 0, 1));
    }

    /// A retry whose task ends without its outcome hands the download back to wait out its next
    /// backoff instead of leaving it running for good.
    #[tokio::test(start_paused = true)]
    async fn an_attempt_dropped_without_its_outcome_waits_for_its_next_backoff() {
        let book = Arc::new(AttachmentRetryBook::default());
        let now = Instant::now();
        book.wait(manual(id(5)), now);
        let due = now + retry_wait(1);
        let (_, _, generation) = book.take_due(due).unwrap();
        tokio::time::advance(retry_wait(1)).await;
        drop(Attempt {
            book: Arc::clone(&book),
            origin_operation_id: id(5),
            generation,
            finished: false,
        });
        let waiting = book.lock();
        let entry = &waiting[&id(5)];
        assert!(!entry.running);
        assert_eq!((entry.failures, entry.due), (2, due + retry_wait(2)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_holder_announcing_the_file_wakes_its_wait_early() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        book.wait(manual(id(7)), now);
        book.wait(manual(id(8)), now);
        assert!(
            book.take_due(now).is_none(),
            "nothing is due before its backoff"
        );
        let announced = ContentId::from_bytes([7; 32]);
        assert_eq!(
            book.wake_where(now, |request| request.content_id == announced),
            1
        );
        let (taken, _, _) = book
            .take_due(now)
            .expect("the announced file is due at once");
        assert_eq!(taken.origin_operation_id, id(7));
        assert!(book.take_due(now).is_none(), "the other one still waits");
        assert_eq!(book.stats().woken_early, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_download_a_person_asked_for_is_retried_before_an_automatic_one() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        book.wait(request(id(1), AttachmentFetchPurpose::Automatic), now);
        book.wait(manual(id(2)), now + Duration::from_secs(1));
        let due = now + Duration::from_secs(60);
        assert_eq!(book.take_due(due).unwrap().0.origin_operation_id, id(2));
        assert_eq!(book.take_due(due).unwrap().0.origin_operation_id, id(1));
    }

    /// The stand-in holder: serves the file once it is online.
    #[derive(Default)]
    struct Holder {
        online: AtomicBool,
        /// While set, the next fetch panics.
        panics: AtomicBool,
        /// While set, a fetch waits here until it is dropped or notified.
        gate: Mutex<Option<Arc<Notify>>>,
        started: AtomicUsize,
        fetched: AtomicUsize,
        abandoned: AtomicUsize,
        settled: Mutex<Vec<RoomOperationId>>,
    }

    impl Holder {
        fn count(counter: &AtomicUsize) -> usize {
            counter.load(Ordering::Acquire)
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

    impl RetrySource for Holder {
        fn fetch(&self, _request: RetryRequest) -> RetryFetchFuture<'_> {
            Box::pin(async move {
                self.started.fetch_add(1, Ordering::AcqRel);
                assert!(
                    !self.panics.swap(false, Ordering::AcqRel),
                    "the stand-in holder panics"
                );
                let mut unfinished = Unfinished(&self.abandoned, false);
                let gate = self.gate.lock().unwrap().clone();
                if let Some(gate) = gate {
                    gate.notified().await;
                }
                unfinished.1 = true;
                if !self.online.load(Ordering::Acquire) {
                    return RetryOutcome::HoldersOffline;
                }
                self.fetched.fetch_add(1, Ordering::AcqRel);
                RetryOutcome::Fetched
            })
        }

        fn settled(&self, request: &RetryRequest) {
            self.settled
                .lock()
                .unwrap()
                .push(request.origin_operation_id);
        }
    }

    struct Fixture {
        book: Arc<AttachmentRetryBook>,
        holder: Arc<Holder>,
        foreground: Arc<ForegroundFetches>,
        runtime: AttachmentRetryRuntime,
    }

    fn fixture() -> Fixture {
        let book = Arc::new(AttachmentRetryBook::default());
        let holder = Arc::new(Holder::default());
        let foreground = Arc::new(ForegroundFetches::default());
        let runtime = AttachmentRetryRuntime::spawn(
            Arc::clone(&book),
            Arc::clone(&holder) as Arc<dyn RetrySource>,
            Arc::clone(&foreground),
        );
        Fixture {
            book,
            holder,
            foreground,
            runtime,
        }
    }

    /// Lets the paused clock run until `condition` holds; a hang guard only.
    async fn wait_until(condition: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(3 * 60 * 60), async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("the retry runtime reaches the expected state");
    }

    /// A fetch that failed while the holder was offline is fetched once the holder is back,
    /// with nobody asking: the first retry 15 s on finds it still offline, the next, a minute
    /// later, fetches it, and the download settles.
    #[tokio::test(start_paused = true)]
    async fn a_download_whose_holder_was_offline_is_fetched_once_it_is_back() {
        let fixture = fixture();
        let started = Instant::now();
        assert!(fixture.book.wait(manual(id(9)), started).waits());
        assert!(fixture.book.is_waiting(id(9)));
        wait_until(|| Holder::count(&fixture.holder.started) == 1).await;
        assert!(started.elapsed() >= Duration::from_secs(15));
        fixture.holder.online.store(true, Ordering::Release);
        wait_until(|| Holder::count(&fixture.holder.fetched) == 1).await;
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(75) && elapsed < Duration::from_secs(76),
            "the second retry runs a minute after the first: {elapsed:?}"
        );
        wait_until(|| !fixture.book.is_waiting(id(9))).await;
        assert_eq!(*fixture.holder.settled.lock().unwrap(), [id(9)]);
        let stats = fixture.book.stats();
        assert_eq!((stats.attempts, stats.recovered, stats.waiting), (2, 1, 0));
        fixture.runtime.shutdown().await.unwrap();
    }

    /// A retry whose fetch panics ends only that retry: the runtime goes on, the download waits
    /// out its next backoff instead of reading "waiting" for good, and is then fetched.
    #[tokio::test(start_paused = true)]
    async fn a_retry_that_panics_is_fetched_again_after_its_backoff() {
        let fixture = fixture();
        fixture.holder.panics.store(true, Ordering::Release);
        fixture.holder.online.store(true, Ordering::Release);
        let started = Instant::now();
        assert!(fixture.book.wait(manual(id(12)), started).waits());
        wait_until(|| Holder::count(&fixture.holder.fetched) == 1).await;
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(75) && elapsed < Duration::from_secs(76),
            "the retry after the panic runs a minute after it: {elapsed:?}"
        );
        wait_until(|| !fixture.book.is_waiting(id(12))).await;
        assert_eq!(*fixture.holder.settled.lock().unwrap(), [id(12)]);
        let stats = fixture.book.stats();
        assert_eq!((stats.attempts, stats.recovered), (2, 1));
        fixture.runtime.shutdown().await.unwrap();
    }

    /// The uploader coming online wakes its download before its backoff ends.
    #[tokio::test(start_paused = true)]
    async fn a_holder_coming_online_wakes_the_retry_before_its_backoff() {
        let fixture = fixture();
        let started = Instant::now();
        fixture.book.wait(manual(id(5)), started);
        fixture.holder.online.store(true, Ordering::Release);
        let uploader = AccountId::from_bytes([4; 32]);
        fixture.book.wake_where(Instant::now(), |request| {
            request.uploader_account_id == Some(uploader)
        });
        wait_until(|| Holder::count(&fixture.holder.fetched) == 1).await;
        assert!(started.elapsed() < Duration::from_secs(1));
        fixture.runtime.shutdown().await.unwrap();
    }

    /// No retry starts while a fetch a person asked for runs, and one starting drops the retry
    /// in flight, which runs again as soon as the person's fetch is done, with no failure
    /// counted.
    #[tokio::test(start_paused = true)]
    async fn a_persons_fetch_outranks_a_retry() {
        let fixture = fixture();
        fixture.holder.online.store(true, Ordering::Release);
        let person = fixture.foreground.begin();
        let started = Instant::now();
        fixture.book.wait(manual(id(6)), started);
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(
            Holder::count(&fixture.holder.started),
            0,
            "the person goes first"
        );
        drop(person);
        wait_until(|| Holder::count(&fixture.holder.fetched) == 1).await;

        let gate = Arc::new(Notify::new());
        *fixture.holder.gate.lock().unwrap() = Some(Arc::clone(&gate));
        let resumed = Instant::now();
        fixture.book.wait(manual(id(10)), resumed);
        wait_until(|| Holder::count(&fixture.holder.started) == 2).await;
        let person = fixture.foreground.begin();
        wait_until(|| Holder::count(&fixture.holder.abandoned) == 1).await;
        assert!(fixture.book.is_waiting(id(10)));
        *fixture.holder.gate.lock().unwrap() = None;
        let ended = Instant::now();
        drop(person);
        wait_until(|| Holder::count(&fixture.holder.fetched) == 2).await;
        assert!(
            ended.elapsed() < Duration::from_secs(1),
            "a dropped retry is due again at once"
        );
        assert_eq!(fixture.book.stats().attempts, 3);
        fixture.runtime.shutdown().await.unwrap();
    }

    /// Cancelling a waiting download ends its retry in flight; nothing settles it twice.
    #[tokio::test(start_paused = true)]
    async fn a_cancelled_wait_ends_its_retry_in_flight() {
        let fixture = fixture();
        let gate = Arc::new(Notify::new());
        *fixture.holder.gate.lock().unwrap() = Some(gate);
        let room = RoomId::from_bytes([1; 32]);
        let channel = RoomChannelId::from_bytes([2; 32]);
        fixture.book.wait(manual(id(11)), Instant::now());
        wait_until(|| Holder::count(&fixture.holder.started) == 1).await;
        assert!(
            fixture
                .book
                .cancel(room, RoomChannelId::from_bytes([9; 32]), id(11))
                .is_none(),
            "another channel's cancel leaves it"
        );
        assert!(fixture.book.cancel(room, channel, id(11)).is_some());
        wait_until(|| Holder::count(&fixture.holder.abandoned) == 1).await;
        assert!(fixture.holder.settled.lock().unwrap().is_empty());
        assert_eq!(fixture.book.stats().cancelled, 1);
        fixture.runtime.shutdown().await.unwrap();
    }
}
