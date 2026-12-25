//! File downloads that wait for a holder: a Space channel's files and, in the same book and by
//! the same rules, the files of direct messages (`crate::dm_attachment_retries` says what is
//! particular to those). A fetch -- one a person asked for or an
//! automatic one -- whose holders are offline, hold no copy or have a full permit book ends
//! without the file ([`waits_for_holder`]); instead of failing it waits in this app's
//! [`AttachmentRetryBook`] and is fetched again without anyone asking.
//!
//! - **Bounded.** At most [`RETRY_BOUND`] downloads wait at once. A further automatic one fails
//!   as it did before; a further one a person asked for takes the place of the automatic one that
//!   waited longest, which settles ([`WaitAdmission::Displaced`]). A person asking for a file that
//!   waits automatically makes its wait theirs. Each waits at most [`RETRY_MAX_AGE`] from its
//!   first failure, then gives up.
//! - **Backoff.** A download no holder could be reached for is fetched again 15 s, 1 min and
//!   5 min after its first, second and third failure, then every 15 min: a holder coming back
//!   wakes it (below). One a holder was reached for but whose transfer broke, stalled or found
//!   the holder busy ([`interrupted`]) is fetched again 5 s, 15 s and 30 s on, then every
//!   minute: nothing may announce that holder's return, as its session and presence may never
//!   have dropped (test 0.0.1 #212). See [`retry_wait`].
//! - **Resume.** Every fetch plans only the ranges the store does not hold verified yet, so a
//!   retry resumes where the last one stopped.
//! - **Early wake.** A holder appearing makes a waiting download due at once: a session peer
//!   announcing the file (`ObjectHave`, [`super::attachment_holders`]), a Space session with the
//!   uploader or with a mirror of the Space starting ([`holder_linked`]), and any device of the
//!   uploader, or of a mirror of its Space, coming online, even while another device of its
//!   account is online (the presence book's `holders`, [`holders_came_online`]). One whose retry
//!   runs then is due at once if that retry finds no holder, with no failure counted. Each wake
//!   reads only the waits of the Space it names, at most [`RETRY_BOUND`], never its members.
//! - **No stale ends.** Each wait has a generation of its own: a retry of a cancelled wait that
//!   ends late never touches a newer wait of the same file. A retry's fetch runs in a task of its
//!   own; one that panics, or a retry whose task ends without its outcome, leaves the download
//!   waiting for its next backoff ([`Attempt`]).
//! - **A person's wait is a person's fetch.** One retry runs at a time. A retry of a download a
//!   person asked for runs as soon as it is due, beside any other fetch, and counts as a
//!   foreground fetch while it runs ([`ForegroundFetches`]). An automatic one never starts while
//!   a foreground fetch runs; one starting drops it, whose verified ranges stay, and it runs
//!   again once they are done, its schedule unchanged. Among due retries the ones a person asked
//!   for go first. A person may also try a wait again at once
//!   ([`ScopedRoomUseCases::retry_attachment_wait`]).
//! - **Honest state.** A waiting download reads [`super::ScopedAttachmentState::Waiting`] in the
//!   projection, with the verified bytes held after its last try and whether a retry runs now
//!   ([`super::ScopedAttachmentWait`]); a retry starting and ending wakes the projection. It
//!   settles -- fetched (by a retry, a person's fetch or a mirror's), given up, cancelled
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
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId, RoomChannelId, RoomId,
        RoomOperationId,
    },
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
    AttachmentDownloadFile, AttachmentFetchIntent, AttachmentFetchPhase, AttachmentFetchPurpose,
    HubApp, ScopedAttachmentFetchError, ScopedAttachmentTransferError,
    scoped_attachment_fetch::ForegroundFetches,
};

/// How many downloads wait for a holder at once.
pub(crate) const RETRY_BOUND: usize = 64;
/// How long a download waits for a holder, from its first failure, before it is given up.
pub(crate) const RETRY_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// The waits after a download's first, second and third failure to reach a holder.
const RETRY_WAITS: [Duration; 3] = [
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
];
/// The wait after every later failure to reach a holder.
const RETRY_STEADY: Duration = Duration::from_secs(15 * 60);
/// The waits after a download's first, second and third [`interrupted`] transfer.
const INTERRUPTED_WAITS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];
/// The wait after every later [`interrupted`] transfer.
const INTERRUPTED_STEADY: Duration = Duration::from_secs(60);

/// How long a download waits after its `failures`th failed fetch, the last of them
/// `interrupted` or not (see the module doc).
pub(crate) fn retry_wait(failures: u32, interrupted: bool) -> Duration {
    let (waits, steady) = if interrupted {
        (INTERRUPTED_WAITS, INTERRUPTED_STEADY)
    } else {
        (RETRY_WAITS, RETRY_STEADY)
    };
    usize::try_from(failures.saturating_sub(1))
        .ok()
        .and_then(|index| waits.get(index).copied())
        .unwrap_or(steady)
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
        E::Paused => true,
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
            T::Blob(
                BlobStoreError::IncompleteDownload
                    | BlobStoreError::SpaceBlobFetchIdleTimeout
                    | BlobStoreError::SpaceBlobFetchInterrupted(_)
            ) | T::Connect
                | T::Endpoint(_)
        ),
        _ => false,
    }
}

/// Whether `error`, one [`waits_for_holder`], came after a holder was reached: its permit timed
/// out or found it busy, or its transfer broke, stalled or could not open. Its holder may come
/// back without a session or presence change saying so, so it is tried again soon
/// ([`retry_wait`]).
pub(crate) fn interrupted(error: &ScopedAttachmentFetchError) -> bool {
    use ScopedAttachmentFetchError as E;
    use ScopedAttachmentTransferError as T;
    match error {
        E::Paused => true,
        E::Stalled(phase) => *phase == AttachmentFetchPhase::Transfer,
        E::EveryPeerRefused(ScopedAttachmentPermitRequestError::Refused(reason)) => {
            *reason == RoomScopedAttachmentPermitRefusal::BUSY
        }
        E::EveryPeerRefused(ScopedAttachmentPermitRequestError::TimedOut) => true,
        E::EveryTransferFailed(error) => matches!(
            error,
            T::Blob(
                BlobStoreError::IncompleteDownload
                    | BlobStoreError::SpaceBlobFetchIdleTimeout
                    | BlobStoreError::SpaceBlobFetchInterrupted(_)
            ) | T::Connect
        ),
        _ => false,
    }
}

/// Where a waiting download stands after a fetch of it failed waiting for a holder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WaitProgress {
    /// The failure was [`interrupted`]: the short schedule applies.
    pub(crate) interrupted: bool,
    /// The verified ciphertext bytes the store holds of it now.
    pub(crate) received_bytes: u64,
}

/// A Space channel file: where its message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpaceRetryFile {
    pub(crate) room_id: RoomId,
    pub(crate) channel_id: RoomChannelId,
    pub(crate) create_operation_id: RoomOperationId,
    pub(crate) origin_operation_id: RoomOperationId,
    /// The account that uploaded it: its coming online wakes the wait.
    pub(crate) uploader_account_id: Option<AccountId>,
}

/// A file of a direct message: where its message is archived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DmRetryFile {
    /// The conversation: one of this account's own devices coming online wakes the wait, and
    /// so does any of this friend's.
    pub(crate) peer_account_id: AccountId,
    pub(crate) delivery_id: DeliveryId,
    /// The friend sent it, so it is fetched only while the friend is a contact.
    pub(crate) received: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetryFile {
    Space(SpaceRetryFile),
    DirectMessage(DmRetryFile),
}

/// One download waiting for a holder: what its fetch needs again.
#[derive(Clone, Debug)]
pub(crate) struct RetryRequest {
    pub(crate) file: RetryFile,
    pub(crate) content_id: ContentId,
    /// Its ciphertext: what a failed retry reads its progress from.
    pub(crate) ciphertext_blob_hash: CiphertextBlobHash,
    /// The intent the first fetch ran under; every retry runs under it.
    pub(crate) intent: AttachmentFetchIntent,
}

impl RetryRequest {
    /// What its card and the book know the file by.
    pub(crate) fn key(&self) -> AttachmentDownloadFile {
        match &self.file {
            RetryFile::Space(file) => AttachmentDownloadFile::Space(file.origin_operation_id),
            RetryFile::DirectMessage(_) => AttachmentDownloadFile::DirectMessage(self.content_id),
        }
    }

    pub(crate) fn space(&self) -> Option<&SpaceRetryFile> {
        match &self.file {
            RetryFile::Space(file) => Some(file),
            RetryFile::DirectMessage(_) => None,
        }
    }

    pub(crate) fn direct_message(&self) -> Option<&DmRetryFile> {
        match &self.file {
            RetryFile::Space(_) => None,
            RetryFile::DirectMessage(file) => Some(file),
        }
    }

    /// Whether this is a file of `room_id`'s `channel_id`.
    fn is_in_channel(&self, room_id: RoomId, channel_id: RoomChannelId) -> bool {
        self.space()
            .is_some_and(|file| file.room_id == room_id && file.channel_id == channel_id)
    }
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
    /// Its holders still could not serve it ([`waits_for_holder`]): it waits again, from where
    /// this left it.
    HoldersOffline(WaitProgress),
    /// Anything else -- no access, the message deleted, a local fault: it waits no more.
    Failed,
}

pub(crate) type RetryFetchFuture<'a> = Pin<Box<dyn Future<Output = RetryOutcome> + Send + 'a>>;

/// Where retries fetch from: the account's scoped attachment fetch in production.
pub(crate) trait RetrySource: Send + Sync {
    /// Fetches `request`'s file again, as the account's fetch of it would.
    fn fetch(&self, request: RetryRequest) -> RetryFetchFuture<'_>;
    /// How `request`'s wait reads changed -- a retry of it started or ended, or it waits no
    /// more: its channel's projection is read again.
    fn changed(&self, request: &RetryRequest);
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
    /// Waiting downloads a retry fetched, or a person's or a mirror's fetch did.
    pub recovered: u64,
    /// Waiting downloads given up after [`RETRY_MAX_AGE`].
    pub gave_up: u64,
    /// Waiting downloads a retry ended for good (no access, the message deleted, a fault).
    pub failed: u64,
    /// Waiting downloads the person cancelled.
    pub cancelled: u64,
    /// Waits a holder appearing made due before their backoff ended.
    pub woken_early: u64,
    /// Waits a person asked to try again at once.
    pub retried_by_person: u64,
    /// Retries that ended with a holder reached but the transfer broken ([`interrupted`]).
    pub interrupted: u64,
}

struct Waiting {
    request: RetryRequest,
    /// Where its last fetch left it.
    progress: WaitProgress,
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
    retried_by_person: AtomicU64,
    interrupted: AtomicU64,
}

fn bump(counter: &AtomicU64, by: u64) {
    counter.fetch_add(by, Ordering::Relaxed);
}

/// This app's waiting downloads, by file (see the module doc).
#[derive(Default)]
pub(crate) struct AttachmentRetryBook {
    waiting: Mutex<BTreeMap<AttachmentDownloadFile, Waiting>>,
    /// Wakes the runtime when what is due next changed.
    wake: Notify,
    /// The next wait's generation.
    generations: AtomicU64,
    counters: RetryCounters,
}

impl AttachmentRetryBook {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<AttachmentDownloadFile, Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes `request`, whose fetch just failed waiting for a holder and left it at `progress`
    /// (see [`WaitAdmission`]). One that waited already keeps its schedule; a person asking for
    /// it makes it theirs.
    pub(crate) fn wait(
        &self,
        request: RetryRequest,
        progress: WaitProgress,
        now: Instant,
    ) -> WaitAdmission {
        let manual = request.intent.purpose == AttachmentFetchPurpose::Manual;
        let key = request.key();
        let mut waiting = self.lock();
        if let Some(entry) = waiting.get_mut(&key) {
            if manual {
                entry.request.intent = request.intent;
            }
            entry.progress = progress;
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
                .map(|(file, _)| *file);
            match oldest {
                Some(file) if manual => displaced = waiting.remove(&file),
                _ => {
                    drop(waiting);
                    bump(&self.counters.refused_full, 1);
                    return WaitAdmission::Refused;
                }
            }
        }
        waiting.insert(
            key,
            Waiting {
                request,
                progress,
                failures: 1,
                since: now,
                due: now + retry_wait(1, progress.interrupted),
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

    /// Whether `file` waits for a holder.
    #[cfg(test)]
    pub(crate) fn is_waiting(&self, file: impl Into<AttachmentDownloadFile>) -> bool {
        self.lock().contains_key(&file.into())
    }

    /// Test support: runs the due retry as the worker would, with `during` happening while it
    /// runs, ending with no holder reached; when the download is next due, if it still waits.
    #[cfg(test)]
    pub(crate) fn retry_offline_for_test(
        &self,
        now: Instant,
        during: impl FnOnce(),
    ) -> Option<Instant> {
        let (request, _, generation) = self.take_due(now, false)?;
        during();
        self.finish(
            request.key(),
            generation,
            Some(RetryOutcome::HoldersOffline(WaitProgress::default())),
            now,
        );
        self.lock().get(&request.key()).map(|entry| entry.due)
    }

    /// How `file`'s wait for a holder reads, when it waits.
    pub(crate) fn wait_status(
        &self,
        file: impl Into<AttachmentDownloadFile>,
    ) -> Option<super::ScopedAttachmentWait> {
        self.lock()
            .get(&file.into())
            .map(|entry| super::ScopedAttachmentWait {
                received_bytes: entry.progress.received_bytes,
                retrying: entry.running,
            })
    }

    /// A person asked to try the wait of `origin_operation_id` in `room_id`'s `channel_id`
    /// again: it is theirs now and due at once, or, while its retry runs, due again at once if
    /// that retry finds no holder. Whether it waited.
    pub(crate) fn retry_now(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
        now: Instant,
    ) -> bool {
        let mut waiting = self.lock();
        let Some(entry) = waiting
            .get_mut(&origin_operation_id.into())
            .filter(|entry| entry.request.is_in_channel(room_id, channel_id))
        else {
            return false;
        };
        entry.request.intent.purpose = AttachmentFetchPurpose::Manual;
        if entry.running {
            entry.woken = true;
        } else {
            entry.due = now;
        }
        drop(waiting);
        bump(&self.counters.retried_by_person, 1);
        self.wake.notify_one();
        true
    }

    /// Another fetch -- a person's, or a mirror's -- holds `file` now: its wait ends, and its
    /// retry in flight with it. The request it was, when it waited.
    pub(crate) fn fetched(&self, file: impl Into<AttachmentDownloadFile>) -> Option<RetryRequest> {
        let entry = self.lock().remove(&file.into())?;
        entry.cancel.cancel();
        bump(&self.counters.recovered, 1);
        self.wake.notify_one();
        Some(entry.request)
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
        self.cancel_where(origin_operation_id, |request| {
            request.is_in_channel(room_id, channel_id)
        })
    }

    /// Ends the wait of `file`, and its retry in flight, when `named` says it is the one meant;
    /// the request it was, when it waited.
    pub(crate) fn cancel_where(
        &self,
        file: impl Into<AttachmentDownloadFile>,
        named: impl FnOnce(&RetryRequest) -> bool,
    ) -> Option<RetryRequest> {
        let file = file.into();
        let mut waiting = self.lock();
        if !named(&waiting.get(&file)?.request) {
            return None;
        }
        let entry = waiting.remove(&file)?;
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
            .filter_map(|entry| Some(entry.request.space()?.room_id))
            .collect()
    }

    /// The friends whose files wait here.
    pub(crate) fn senders(&self) -> BTreeSet<AccountId> {
        self.lock()
            .values()
            .filter_map(|entry| entry.request.direct_message())
            .filter(|file| file.received)
            .map(|file| file.peer_account_id)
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
    /// one due longest; with `manual_only`, only one a person asked for. Its wait's generation
    /// comes with it.
    fn take_due(
        &self,
        now: Instant,
        manual_only: bool,
    ) -> Option<(RetryRequest, CancellationToken, u64)> {
        let mut waiting = self.lock();
        let entry = waiting
            .values_mut()
            .filter(|entry| !entry.running && entry.due <= now)
            .filter(|entry| {
                !manual_only || entry.request.intent.purpose == AttachmentFetchPurpose::Manual
            })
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

    /// Records how the retry of `file`'s wait `generation` ended -- `None` when it
    /// was dropped before it did, which leaves it due as it was. The end of a retry of an earlier
    /// wait of the file, cancelled since, changes nothing. `true` when the download waits no
    /// more.
    fn finish(
        &self,
        file: impl Into<AttachmentDownloadFile>,
        generation: u64,
        outcome: Option<RetryOutcome>,
        now: Instant,
    ) -> bool {
        let file = file.into();
        let mut waiting = self.lock();
        // Cancelled meanwhile: the cancel settled it.
        let Some(entry) = waiting
            .get_mut(&file)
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
            Some(RetryOutcome::HoldersOffline(progress)) => {
                entry.progress = progress;
                if progress.interrupted {
                    bump(&self.counters.interrupted, 1);
                }
                if now.saturating_duration_since(entry.since) < RETRY_MAX_AGE {
                    if woken {
                        // A holder appeared while this retry ran: due at once, no failure.
                        entry.due = now;
                        drop(waiting);
                        bump(&self.counters.woken_early, 1);
                    } else {
                        entry.failures = entry.failures.saturating_add(1);
                        entry.due = now + retry_wait(entry.failures, progress.interrupted);
                    }
                    return false;
                }
                &self.counters.gave_up
            }
        };
        waiting.remove(&file);
        drop(waiting);
        bump(counter, 1);
        true
    }

    /// The retry of `file`'s wait `generation` ended without an outcome -- its
    /// fetch panicked, or its task ended mid-retry: it runs no more, and is fetched again after
    /// its next backoff.
    fn abandon(&self, file: impl Into<AttachmentDownloadFile>, generation: u64, now: Instant) {
        let mut waiting = self.lock();
        if let Some(entry) = waiting
            .get_mut(&file.into())
            .filter(|entry| entry.generation == generation && entry.running)
        {
            entry.running = false;
            entry.woken = false;
            entry.failures = entry.failures.saturating_add(1);
            entry.due = now + retry_wait(entry.failures, entry.progress.interrupted);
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
            retried_by_person: read(&counters.retried_by_person),
            interrupted: read(&counters.interrupted),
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
        transfers: Arc<crate::background_transfer::BackgroundTransfers>,
    ) -> Self {
        let stop = CancellationToken::new();
        let join = tokio::spawn(run_retries(
            book,
            source,
            foreground,
            transfers,
            stop.clone(),
        ));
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
    file: AttachmentDownloadFile,
    generation: u64,
    finished: bool,
}

impl Attempt {
    /// [`AttachmentRetryBook::finish`] for this retry.
    fn finish(mut self, outcome: Option<RetryOutcome>, now: Instant) -> bool {
        self.finished = true;
        self.book.finish(self.file, self.generation, outcome, now)
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.finished {
            self.book
                .abandon(self.file, self.generation, Instant::now());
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
    /// The system took the background window: the fetch stops and stays due as it was.
    Paused,
}

async fn run_retries(
    book: Arc<AttachmentRetryBook>,
    source: Arc<dyn RetrySource>,
    foreground: Arc<ForegroundFetches>,
    transfers: Arc<crate::background_transfer::BackgroundTransfers>,
    stop: CancellationToken,
) {
    loop {
        // A system expiry pauses the work; the next resume wakes this loop and the book's
        // waits are due at once.
        if transfers.is_paused() {
            tokio::select! {
                () = stop.cancelled() => return,
                () = transfers.wait_resumed() => continue,
            }
        }
        let wake = book.wake.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();
        let next = book.next_due();
        if next.is_none_or(|due| due > Instant::now()) {
            tokio::select! {
                () = stop.cancelled() => return,
                () = transfers.wait_paused() => continue,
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
        // A retry a person asked for goes at once; an automatic one after every person's fetch.
        let taken = match book.take_due(Instant::now(), true) {
            Some(taken) => Some(taken),
            None => {
                tokio::select! {
                    () = stop.cancelled() => return,
                    // A wait a person asked for may come due meanwhile.
                    () = &mut wake => continue,
                    () = foreground.until(false) => {}
                }
                book.take_due(Instant::now(), false)
            }
        };
        let Some((request, cancel, generation)) = taken else {
            continue;
        };
        let manual = request.intent.purpose == AttachmentFetchPurpose::Manual;
        // A person's retry is a person's fetch: background work goes after it.
        let _person = manual.then(|| foreground.begin());
        source.changed(&request);
        let attempt = Attempt {
            book: Arc::clone(&book),
            file: request.key(),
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
            () = transfers.wait_paused() => Ran::Paused,
            () = cancel.cancelled() => Ran::Cancelled,
            // A person's fetch starting drops an automatic one; the ranges already here stay.
            () = async {
                if manual {
                    std::future::pending::<()>().await;
                }
                foreground.until(true).await;
            } => Ran::Ended(None),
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
            Ran::Paused => {
                // A dropped fetch leaves its wait due as it was: the resume path starts it
                // again from the verified prefix.
                attempt.finish(None, Instant::now());
            }
            Ran::Panicked(error) => {
                tracing::warn!(
                    file = ?request.key(),
                    %error,
                    "file retry ended without an outcome"
                );
                drop(attempt);
                source.changed(&request);
            }
            Ran::Ended(outcome) => {
                if outcome.is_some_and(|outcome| outcome != RetryOutcome::Fetched) {
                    tracing::info!(
                        file = ?request.key(),
                        ?outcome,
                        "file retry did not fetch it"
                    );
                }
                attempt.finish(outcome, Instant::now());
                source.changed(&request);
            }
        }
    }
}

/// The presence book's `holders` (`super::space_presence`), the accounts one of whose devices
/// came online: wakes every waiting download whose uploader is among `accounts`, every one in
/// a Space one of `accounts` mirrors, and every direct message file one of `accounts` may hold
/// (`local` is this account: its other devices may hold any). One bounded read per Space a
/// download waits in, never a walk of a Space's members.
pub(super) fn holders_came_online(app: &HubApp, local: AccountId, accounts: &BTreeSet<AccountId>) {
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
    book.wake_where(Instant::now(), |request| match &request.file {
        RetryFile::Space(file) => {
            file.uploader_account_id
                .is_some_and(|uploader| accounts.contains(&uploader))
                || mirrored.contains(&file.room_id)
        }
        RetryFile::DirectMessage(file) => {
            accounts.contains(&file.peer_account_id) || accounts.contains(&local)
        }
    });
}

/// Whether `device_id` of `account_id` shows online in a Space this device is in.
pub(crate) fn device_shows_online(
    app: &HubApp,
    account_id: AccountId,
    device_id: DeviceId,
) -> bool {
    presence_now_ms().is_some_and(|now_ms| {
        app.scoped_room_runtime
            .space_presence()
            .device_online_in_any_space(account_id, device_id, now_ms)
    })
}

/// A Space session with `peer` just started in `room_id`: every download waiting in that Space for
/// a file `peer` uploaded -- every one in the Space when `peer` mirrors it -- is tried now rather
/// than at its next backoff step, since its holder is linked this moment. The retry dials the
/// uploader's device itself when the link is gone again. A mirror on this device retries the
/// Space's files it waits for too (test 0.0.1 #211). One presence lookup for `peer`, never a walk
/// of the Space's members.
pub(super) fn holder_linked(app: &HubApp, room_id: RoomId, peer: AccountId) {
    app.scoped_room_runtime
        .cached_mirrors()
        .holder_back(room_id);
    let book = app.scoped_room_runtime.attachment_retries();
    if book.is_empty() {
        return;
    }
    let mirror = presence_now_ms().is_some_and(|now_ms| {
        !app.scoped_room_runtime
            .space_presence()
            .mirrored_among(room_id, &BTreeSet::from([peer]), now_ms)
            .is_empty()
    });
    let woken = book.wake_where(Instant::now(), |request| {
        request.space().is_some_and(|file| {
            file.room_id == room_id && (mirror || file.uploader_account_id == Some(peer))
        })
    });
    if woken > 0 {
        tracing::info!(
            woken,
            mirror,
            "scoped attachment fetch: a holder linked; waiting downloads try now"
        );
    }
}

/// Another fetch -- a person's or a mirror's -- holds the attachment `origin_operation_id` now: a
/// wait of it ends, and its card is read again.
pub(crate) fn fetched_elsewhere(app: &Arc<HubApp>, origin_operation_id: RoomOperationId) {
    if let Some(request) = app
        .scoped_room_runtime
        .attachment_retries()
        .fetched(origin_operation_id)
    {
        read_again(app, &request);
    }
}

/// Puts `request`, whose fetch left it at `progress`, among the waiting downloads, and has its
/// card read again, and that of an automatic one it displaced. Whether it waits.
pub(crate) fn begin_waiting(
    app: &Arc<HubApp>,
    request: RetryRequest,
    progress: WaitProgress,
) -> bool {
    let admission = app.scoped_room_runtime.attachment_retries().wait(
        request.clone(),
        progress,
        Instant::now(),
    );
    if let WaitAdmission::Displaced(displaced) = &admission {
        read_again(app, displaced);
    }
    let waits = admission.waits();
    if waits {
        read_again(app, &request);
    }
    waits
}

/// The channel or the conversation of `request`'s file is read again: how its wait reads changed.
pub(crate) fn read_again(app: &Arc<HubApp>, request: &RetryRequest) {
    match &request.file {
        RetryFile::Space(file) => {
            crate::scoped_attachment_fetch::wake_projection(app, file.room_id, file.channel_id);
        }
        RetryFile::DirectMessage(file) => {
            crate::dm_attachment_retries::read_conversation_again(app, file.peer_account_id);
        }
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
        read_again(&self.app, &request);
        true
    }

    /// Tries the attachment `origin_operation_id` of `room_id`'s `channel_id`, which waits for
    /// a holder, again at once as a download the person asked for (test 0.0.1 #212's Retry): it
    /// resumes from the verified bytes already here and reads `retrying` while it runs. Whether
    /// it waited.
    pub fn retry_attachment_wait(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
    ) -> bool {
        self.app.scoped_room_runtime.attachment_retries().retry_now(
            room_id,
            channel_id,
            origin_operation_id,
            Instant::now(),
        )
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
            file: RetryFile::Space(SpaceRetryFile {
                room_id: RoomId::from_bytes([1; 32]),
                channel_id: RoomChannelId::from_bytes([2; 32]),
                create_operation_id: RoomOperationId::from_bytes([3; 32]),
                origin_operation_id: origin,
                uploader_account_id: Some(AccountId::from_bytes([4; 32])),
            }),
            content_id: ContentId::from_bytes(*origin.as_bytes()),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes(*origin.as_bytes()),
            intent: match purpose {
                AttachmentFetchPurpose::Manual => AttachmentFetchIntent::manual(metadata),
                AttachmentFetchPurpose::Automatic => AttachmentFetchIntent::automatic(metadata),
            },
        }
    }

    fn manual(origin: RoomOperationId) -> RetryRequest {
        request(origin, AttachmentFetchPurpose::Manual)
    }

    /// The book as the tests drive it: a download whose holder could not be reached, and the
    /// next due retry of any purpose.
    trait TestBook {
        fn wait_offline(&self, request: RetryRequest, now: Instant) -> WaitAdmission;
        fn take_any(&self, now: Instant) -> Option<(RetryRequest, CancellationToken, u64)>;
    }

    impl TestBook for AttachmentRetryBook {
        fn wait_offline(&self, request: RetryRequest, now: Instant) -> WaitAdmission {
            self.wait(request, WaitProgress::default(), now)
        }

        fn take_any(&self, now: Instant) -> Option<(RetryRequest, CancellationToken, u64)> {
            self.take_due(now, false)
        }
    }

    #[test]
    fn retries_back_off_to_every_fifteen_minutes() {
        let waits: Vec<u64> = (1..=6)
            .map(|failures| retry_wait(failures, false).as_secs())
            .collect();
        assert_eq!(waits, [15, 60, 300, 900, 900, 900]);
        assert_eq!(retry_wait(u32::MAX, false), RETRY_STEADY);
    }

    /// #212: a transfer that broke after its holder was reached is tried again within seconds,
    /// then every minute, since nothing may announce that holder's return.
    #[test]
    fn an_interrupted_transfer_is_tried_again_within_a_minute() {
        let waits: Vec<u64> = (1..=6)
            .map(|failures| retry_wait(failures, true).as_secs())
            .collect();
        assert_eq!(waits, [5, 15, 30, 60, 60, 60]);
        assert_eq!(retry_wait(u32::MAX, true), INTERRUPTED_STEADY);
    }

    /// A holder reached whose transfer broke is told from no holder reached at all.
    #[test]
    fn a_broken_transfer_is_told_from_an_unreachable_holder() {
        use AttachmentFetchPhase as Phase;
        use ScopedAttachmentFetchError as E;
        use ScopedAttachmentTransferError as T;
        let refused =
            |reason| E::EveryPeerRefused(ScopedAttachmentPermitRequestError::Refused(reason));
        let transfer = E::EveryTransferFailed;
        for broken in [
            E::Stalled(Phase::Transfer),
            refused(RoomScopedAttachmentPermitRefusal::BUSY),
            E::EveryPeerRefused(ScopedAttachmentPermitRequestError::TimedOut),
            transfer(T::Connect),
            transfer(T::Blob(BlobStoreError::IncompleteDownload)),
            transfer(T::Blob(BlobStoreError::SpaceBlobFetchIdleTimeout)),
            transfer(T::Blob(BlobStoreError::SpaceBlobFetchInterrupted(
                hub_net::BlobFetchInterruption::Broken,
            ))),
        ] {
            assert!(
                waits_for_holder(&broken) && interrupted(&broken),
                "{broken:?}"
            );
        }
        for unreachable in [
            E::NoConnectedPeer,
            E::Stalled(Phase::Connect),
            refused(RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED),
            refused(RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT),
            transfer(T::Endpoint(hub_net::EndpointHintError::InvalidRelayUrl)),
        ] {
            assert!(
                waits_for_holder(&unreachable) && !interrupted(&unreachable),
                "{unreachable:?}"
            );
        }
        assert!(!interrupted(&E::MessageDeleted));
    }

    /// A wait reads how far its download got and whether a retry runs; the short schedule
    /// follows a broken transfer, and a person's Retry makes it theirs and due at once.
    #[tokio::test(start_paused = true)]
    async fn a_wait_reads_its_progress_and_a_person_may_retry_it_at_once() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        let broken = WaitProgress {
            interrupted: true,
            received_bytes: 4_096,
        };
        assert!(
            book.wait(
                request(id(1), AttachmentFetchPurpose::Automatic),
                broken,
                now
            )
            .waits()
        );
        assert_eq!(
            book.wait_status(id(1)),
            Some(crate::ScopedAttachmentWait {
                received_bytes: 4_096,
                retrying: false
            })
        );
        assert!(book.take_any(now + Duration::from_secs(4)).is_none());
        let (_, _, generation) = book
            .take_any(now + retry_wait(1, true))
            .expect("due after the short wait");
        assert!(book.wait_status(id(1)).unwrap().retrying);
        let ended = now + Duration::from_secs(6);
        let further = WaitProgress {
            interrupted: false,
            received_bytes: 8_192,
        };
        assert!(!book.finish(
            id(1),
            generation,
            Some(RetryOutcome::HoldersOffline(further)),
            ended
        ));
        assert_eq!(
            book.wait_status(id(1)),
            Some(crate::ScopedAttachmentWait {
                received_bytes: 8_192,
                retrying: false
            })
        );
        assert!(
            book.take_any(ended + retry_wait(2, false) - Duration::from_millis(1))
                .is_none()
        );

        let (room, channel) = (
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([2; 32]),
        );
        assert!(!book.retry_now(room, RoomChannelId::from_bytes([9; 32]), id(1), ended));
        assert!(!book.retry_now(room, channel, id(2), ended), "not waiting");
        assert!(book.retry_now(room, channel, id(1), ended));
        assert_eq!(purpose(&book, id(1)), AttachmentFetchPurpose::Manual);
        assert!(
            book.take_due(ended, true).is_some(),
            "due at once, as a person's"
        );
        assert_eq!(book.stats().retried_by_person, 1);
    }

    /// A person's or a mirror's fetch that got the file ends its wait and its retry in flight.
    #[tokio::test(start_paused = true)]
    async fn a_file_fetched_elsewhere_waits_no_more() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        book.wait_offline(manual(id(1)), now);
        let (_, cancel, _) = book.take_any(now + retry_wait(1, false)).unwrap();
        assert_eq!(
            book.fetched(id(1)).map(|request| request.key()),
            Some(id(1).into())
        );
        assert!(cancel.is_cancelled() && !book.is_waiting(id(1)));
        assert!(book.fetched(id(1)).is_none());
        assert_eq!(book.stats().recovered, 1);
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
        assert!(interrupted(&E::Paused));
        for waits in [
            E::NoConnectedPeer,
            E::Paused,
            E::Stalled(Phase::Connect),
            E::Stalled(Phase::Transfer),
            refused(RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED),
            refused(RoomScopedAttachmentPermitRefusal::BUSY),
            refused(RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT),
            E::EveryPeerRefused(ScopedAttachmentPermitRequestError::TimedOut),
            transfer(T::Connect),
            transfer(T::Endpoint(hub_net::EndpointHintError::InvalidRelayUrl)),
            transfer(T::Blob(BlobStoreError::IncompleteDownload)),
            transfer(T::Blob(BlobStoreError::SpaceBlobFetchIdleTimeout)),
            // The holder's connection broke mid-transfer (#212).
            transfer(T::Blob(BlobStoreError::SpaceBlobFetchInterrupted(
                hub_net::BlobFetchInterruption::Broken,
            ))),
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
            assert!(book.wait_offline(manual(numbered(index)), now).waits());
        }
        assert!(
            book.wait_offline(manual(numbered(0)), now).waits(),
            "a waiting download still waits"
        );
        assert!(
            !book.wait_offline(manual(id(0xee)), now).waits(),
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
            book.wait_offline(manual(id(0xee)), now).waits(),
            "a freed place takes a new download"
        );

        // Each failure pushes the next retry out by its backoff, until the age ends the wait.
        let book = AttachmentRetryBook::default();
        let origin = id(1);
        assert!(book.wait_offline(manual(origin), now).waits());
        let mut at = now;
        for failures in 1..=4 {
            let due = at + retry_wait(failures, false);
            assert!(book.take_any(due - Duration::from_millis(1)).is_none());
            let (_, _, generation) = book.take_any(due).expect("due once its backoff ended");
            assert!(!book.finish(
                origin,
                generation,
                Some(RetryOutcome::HoldersOffline(WaitProgress::default())),
                due
            ));
            at = due;
        }
        let late = now + RETRY_MAX_AGE;
        book.lock().get_mut(&origin.into()).unwrap().due = late;
        let (_, _, generation) = book.take_any(late).expect("due");
        assert!(book.finish(
            origin,
            generation,
            Some(RetryOutcome::HoldersOffline(WaitProgress::default())),
            late
        ));
        assert!(!book.is_waiting(origin));
        assert_eq!(book.stats().gave_up, 1);
    }

    fn automatic(origin: RoomOperationId) -> RetryRequest {
        request(origin, AttachmentFetchPurpose::Automatic)
    }

    fn purpose(book: &AttachmentRetryBook, origin: RoomOperationId) -> AttachmentFetchPurpose {
        book.lock()[&origin.into()].request.intent.purpose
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
            assert!(book.wait_offline(automatic(numbered(index)), at).waits());
        }
        // The oldest runs: it is not the one displaced.
        let (running, _, _) = book.take_any(now + retry_wait(1, false)).unwrap();
        assert_eq!(running.key(), numbered(0).into());

        assert!(matches!(
            book.wait_offline(automatic(id(0xee)), now),
            WaitAdmission::Refused
        ));
        let WaitAdmission::Displaced(displaced) = book.wait_offline(manual(id(0xef)), now) else {
            panic!("a person's download takes an automatic wait's place");
        };
        assert_eq!(displaced.key(), numbered(1).into());
        assert!(!book.is_waiting(numbered(1)));
        assert!(book.is_waiting(id(0xef)) && book.is_waiting(numbered(0)));

        assert_eq!(
            purpose(&book, numbered(2)),
            AttachmentFetchPurpose::Automatic
        );
        assert!(matches!(
            book.wait_offline(manual(numbered(2)), now),
            WaitAdmission::Waits
        ));
        assert_eq!(purpose(&book, numbered(2)), AttachmentFetchPurpose::Manual);
        assert!(matches!(
            book.wait_offline(automatic(numbered(2)), now),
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
        book.wait_offline(manual(id(3)), now);
        let due = now + retry_wait(1, false);
        let (_, _, generation) = book.take_any(due).unwrap();
        assert_eq!(book.wake_where(due, |_| true), 0, "it runs");
        let ended = due + Duration::from_secs(1);
        assert!(!book.finish(
            id(3),
            generation,
            Some(RetryOutcome::HoldersOffline(WaitProgress::default())),
            ended
        ));
        assert_eq!(book.lock()[&id(3).into()].failures, 1, "no failure counted");
        let (_, _, generation) = book.take_any(ended).expect("due at once");
        assert_eq!(book.stats().woken_early, 1);

        // The wake held for that retry only.
        assert!(!book.finish(
            id(3),
            generation,
            Some(RetryOutcome::HoldersOffline(WaitProgress::default())),
            ended
        ));
        assert_eq!(book.lock()[&id(3).into()].failures, 2);
        assert!(book.take_any(ended).is_none());
        assert!(book.take_any(ended + retry_wait(2, false)).is_some());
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
        book.wait_offline(manual(id(4)), now);
        let due = now + retry_wait(1, false);
        let (_, _, cancelled) = book.take_any(due).unwrap();
        assert!(book.cancel(room, channel, id(4)).is_some());
        book.wait_offline(manual(id(4)), due);
        for outcome in [
            None,
            Some(RetryOutcome::HoldersOffline(WaitProgress::default())),
            Some(RetryOutcome::Fetched),
            Some(RetryOutcome::Failed),
        ] {
            assert!(!book.finish(id(4), cancelled, outcome, due));
        }
        book.abandon(id(4), cancelled, due);
        {
            let waiting = book.lock();
            let entry = &waiting[&id(4).into()];
            assert_eq!((entry.failures, entry.due), (1, due + retry_wait(1, false)));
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
        book.wait_offline(manual(id(5)), now);
        let due = now + retry_wait(1, false);
        let (_, _, generation) = book.take_any(due).unwrap();
        tokio::time::advance(retry_wait(1, false)).await;
        drop(Attempt {
            book: Arc::clone(&book),
            file: id(5).into(),
            generation,
            finished: false,
        });
        let waiting = book.lock();
        let entry = &waiting[&id(5).into()];
        assert!(!entry.running);
        assert_eq!((entry.failures, entry.due), (2, due + retry_wait(2, false)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_holder_announcing_the_file_wakes_its_wait_early() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        book.wait_offline(manual(id(7)), now);
        book.wait_offline(manual(id(8)), now);
        assert!(
            book.take_any(now).is_none(),
            "nothing is due before its backoff"
        );
        let announced = ContentId::from_bytes([7; 32]);
        assert_eq!(
            book.wake_where(now, |request| request.content_id == announced),
            1
        );
        let (taken, _, _) = book
            .take_any(now)
            .expect("the announced file is due at once");
        assert_eq!(taken.key(), id(7).into());
        assert!(book.take_any(now).is_none(), "the other one still waits");
        assert_eq!(book.stats().woken_early, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_system_expiry_pauses_the_running_retry_and_resume_rearms_it() {
        let fixture = fixture();
        let gate = Arc::new(Notify::new());
        *fixture.holder.gate.lock().unwrap() = Some(Arc::clone(&gate));
        fixture.book.wait_offline(
            request(id(20), AttachmentFetchPurpose::Automatic),
            Instant::now(),
        );
        wait_until(|| Holder::count(&fixture.holder.started) >= 1).await;
        let attempts = fixture.book.stats().attempts;

        fixture.transfers.pause();
        wait_until(|| Holder::count(&fixture.holder.abandoned) >= 1).await;
        tokio::time::advance(Duration::from_secs(10 * 60)).await;
        assert_eq!(
            fixture.book.stats().attempts,
            attempts,
            "a paused retry never starts"
        );
        assert_eq!(Holder::count(&fixture.holder.fetched), 0);

        fixture.holder.online.store(true, Ordering::Release);
        *fixture.holder.gate.lock().unwrap() = None;
        fixture.transfers.resume();
        wait_until(|| Holder::count(&fixture.holder.fetched) >= 1).await;
        assert_eq!(fixture.book.stats().recovered, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_download_a_person_asked_for_is_retried_before_an_automatic_one() {
        let book = AttachmentRetryBook::default();
        let now = Instant::now();
        book.wait_offline(request(id(1), AttachmentFetchPurpose::Automatic), now);
        book.wait_offline(manual(id(2)), now + Duration::from_secs(1));
        let due = now + Duration::from_secs(60);
        assert_eq!(book.take_any(due).unwrap().0.key(), id(2).into());
        assert_eq!(book.take_any(due).unwrap().0.key(), id(1).into());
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
        changed: Mutex<Vec<AttachmentDownloadFile>>,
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
                    return RetryOutcome::HoldersOffline(WaitProgress::default());
                }
                self.fetched.fetch_add(1, Ordering::AcqRel);
                RetryOutcome::Fetched
            })
        }

        fn changed(&self, request: &RetryRequest) {
            self.changed.lock().unwrap().push(request.key());
        }
    }

    struct Fixture {
        book: Arc<AttachmentRetryBook>,
        holder: Arc<Holder>,
        foreground: Arc<ForegroundFetches>,
        transfers: Arc<crate::background_transfer::BackgroundTransfers>,
        runtime: AttachmentRetryRuntime,
    }

    fn fixture() -> Fixture {
        let book = Arc::new(AttachmentRetryBook::default());
        let holder = Arc::new(Holder::default());
        let foreground = Arc::new(ForegroundFetches::default());
        let transfers = Arc::new(crate::background_transfer::BackgroundTransfers::default());
        let runtime = AttachmentRetryRuntime::spawn(
            Arc::clone(&book),
            Arc::clone(&holder) as Arc<dyn RetrySource>,
            Arc::clone(&foreground),
            Arc::clone(&transfers),
        );
        Fixture {
            book,
            holder,
            foreground,
            transfers,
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
        assert!(fixture.book.wait_offline(manual(id(9)), started).waits());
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
        // Each retry's start and end is read again: two retries.
        assert_eq!(*fixture.holder.changed.lock().unwrap(), [id(9).into(); 4]);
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
        assert!(fixture.book.wait_offline(manual(id(12)), started).waits());
        wait_until(|| Holder::count(&fixture.holder.fetched) == 1).await;
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(75) && elapsed < Duration::from_secs(76),
            "the retry after the panic runs a minute after it: {elapsed:?}"
        );
        wait_until(|| !fixture.book.is_waiting(id(12))).await;
        // The panicked retry's start and end, then the second retry's.
        assert_eq!(*fixture.holder.changed.lock().unwrap(), [id(12).into(); 4]);
        let stats = fixture.book.stats();
        assert_eq!((stats.attempts, stats.recovered), (2, 1));
        fixture.runtime.shutdown().await.unwrap();
    }

    /// The uploader coming online wakes its download before its backoff ends.
    #[tokio::test(start_paused = true)]
    async fn a_holder_coming_online_wakes_the_retry_before_its_backoff() {
        let fixture = fixture();
        let started = Instant::now();
        fixture.book.wait_offline(manual(id(5)), started);
        fixture.holder.online.store(true, Ordering::Release);
        let uploader = AccountId::from_bytes([4; 32]);
        fixture.book.wake_where(Instant::now(), |request| {
            request
                .space()
                .is_some_and(|file| file.uploader_account_id == Some(uploader))
        });
        wait_until(|| Holder::count(&fixture.holder.fetched) == 1).await;
        assert!(started.elapsed() < Duration::from_secs(1));
        fixture.runtime.shutdown().await.unwrap();
    }

    /// No automatic retry starts while a fetch a person asked for runs, and one starting drops
    /// the automatic retry in flight, which runs again as soon as the person's fetch is done,
    /// with no failure counted.
    #[tokio::test(start_paused = true)]
    async fn a_persons_fetch_outranks_an_automatic_retry() {
        let fixture = fixture();
        fixture.holder.online.store(true, Ordering::Release);
        let person = fixture.foreground.begin();
        let started = Instant::now();
        fixture.book.wait_offline(automatic(id(6)), started);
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
        fixture.book.wait_offline(automatic(id(10)), resumed);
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

    /// #212: a retry of a download a person asked for is that person's fetch: it runs while
    /// other foreground fetches (an avatar, an automatic image) run, no fetch starting drops it,
    /// and it counts as foreground itself, so background work waits for it.
    #[tokio::test(start_paused = true)]
    async fn a_persons_retry_runs_beside_other_fetches_and_holds_back_background_work() {
        let fixture = fixture();
        fixture.holder.online.store(true, Ordering::Release);
        let other = fixture.foreground.begin();
        let gate = Arc::new(Notify::new());
        *fixture.holder.gate.lock().unwrap() = Some(Arc::clone(&gate));
        let started = Instant::now();
        fixture.book.wait_offline(manual(id(13)), started);
        wait_until(|| Holder::count(&fixture.holder.started) == 1).await;
        assert!(
            started.elapsed() < retry_wait(1, false) + Duration::from_secs(1),
            "it ran when due, although another fetch runs"
        );
        assert!(fixture.book.wait_status(id(13)).unwrap().retrying);
        drop(other);
        assert!(
            fixture.foreground.busy(),
            "the person's retry is a foreground fetch itself"
        );
        let more = fixture.foreground.begin();
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(
            Holder::count(&fixture.holder.abandoned),
            0,
            "a fetch starting never drops a person's retry"
        );
        *fixture.holder.gate.lock().unwrap() = None;
        gate.notify_one();
        wait_until(|| Holder::count(&fixture.holder.fetched) == 1).await;
        wait_until(|| !fixture.book.is_waiting(id(13))).await;
        drop(more);
        assert!(!fixture.foreground.busy());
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
        fixture.book.wait_offline(manual(id(11)), Instant::now());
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
        // Only the retry's start was read; the cancel itself reads the card, not the runtime.
        assert_eq!(*fixture.holder.changed.lock().unwrap(), [id(11).into()]);
        assert_eq!(fixture.book.stats().cancelled, 1);
        fixture.runtime.shutdown().await.unwrap();
    }
}
