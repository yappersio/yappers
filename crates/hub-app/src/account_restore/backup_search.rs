//! Test round 2026-10-15 #32: after a restore from the recovery words reaches Ready, the device
//! keeps looking for the backup its trusted friends hold, installs the newest verified copy, and
//! then stops.
//!
//! - **Open.** [`HubApp::open_restore_backup_search`] at Ready writes the store's search window
//!   (when it opened, until when it runs: [`SEARCH_WINDOW_MS`]). A missing or unreadable window
//!   looks for nothing. The UI holds the person on the restore step and offers
//!   [`HubApp::skip_restore_backup_search`] at any time.
//! - **Look.** While open, the account network serves the restore rendezvous on its endpoint
//!   (`AccountProtocolServer`) and keeps the restore locator live for the whole window: a
//!   [`RESTORE_LOCATOR_MAX_LIFETIME_MS`] record renewed about hourly ([`RENEW_EVERY`]), at the
//!   network's start and on [`HubApp::poke_restore_backup_search`]. The task holds only the
//!   locator secrets, never the root.
//! - **Install.** A friend's hint is answered with the base `retrieve_backup_for_restore`; the
//!   first verified copy waits [`INSTALL_GRACE`] for newer ones, then the base
//!   `adopt_account_backup` installs the newest. A5: a friend serves both copies it holds,
//!   and every verified copy found is merged after the install
//!   ([`HubApp::merge_found_restore_copies`]), so the copy the journal passed over is never
//!   lost. Its preferences wait for the embedder
//!   ([`HubApp::restore_backup_preferences`]) until it finishes that adoption. RS-2: the search
//!   stays open for its window after an install, and a later copy of a higher verified version
//!   is adopted too (adoption merges), so the first answer never hides a newer copy.
//! - **Anchor (RT-12).** A copy older than the newest backup version the restore learned of
//!   (the mailbox recovery record or a holder's grant names it) is never installed by itself: it
//!   waits for the person as after a skip, naming the newer version (`newer_known`).
//! - **Skip.** "Continue without backup" only lets the person go on and drops the words' root:
//!   the search keeps looking, since the person may add a trusted friend again later. A copy
//!   found after that waits for the person ([`RestoreBackupSearchStatus::ConfirmInstall`],
//!   [`HubApp::install_found_restore_backup`] or [`HubApp::decline_restore_backup`]).
//! - **Start empty (#179).** [`HubApp::start_account_restore_empty`] marks the window
//!   `started_empty`: the search no longer holds the person on the restore step, but it keeps
//!   looking and installs a found copy as before. Unlike a skip it is no fresh start: a backup
//!   of the empty account takes a friend's second slot, never the chained copy (A5).
//! - **Root.** The words' root stays open after Ready for the foreground window only
//!   ([`release_root_after_window`]); later the root opens for one retrieve or install and is
//!   locked again, as at every network start. A root that does not open without the person
//!   shows [`RestoreBackupSearchStatus::NeedsUnlock`].
//! - **Outside a restore.** Asking a friend while no search is open, on any device, never
//!   installs at once: the copy waits in memory with what it would add (`merge`) until the
//!   person confirms the merge.
use std::{
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use hub_core::{
    account_state_export::ExportPreferences,
    ids::{AccountId, DeviceId, IrohEndpointId},
    restore_locator::RESTORE_LOCATOR_MAX_LIFETIME_MS,
    time::unix_now_ms_saturating,
};
use hub_crypto::{RestoreRendezvousSecrets, RootVaultSession, VaultRecordKind};
use hub_net::{EndpointMode, IrohEndpoint, IrohEndpointAddr};
use hub_store::{LocalIdentity, VaultKey};
use tokio::{sync::mpsc, task::JoinSet, time::Instant};
use tokio_util::sync::CancellationToken;

use super::{RestoreCredentials, friends};
use crate::{HubApp, account_backup_buddies::RetrieveOutcome};

#[cfg(test)]
mod decision_tests;
mod merge;
pub use merge::BackupMergeReview;

/// How long a search stays open after the restore, unless a copy is installed or skipped.
pub const SEARCH_WINDOW_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
/// The window after the restore in which the locator is kept live and the root stays open.
pub const FOREGROUND_MS: u64 = 30 * 60 * 1_000;
/// How long the first verified copy waits for a newer one from another friend.
pub(crate) const INSTALL_GRACE: Duration = Duration::from_secs(5);
/// #59: how soon an accepted friend is asked again for this account's backup.
const FRIEND_ASK_EVERY: Duration = Duration::from_secs(60);
const MAX_RETRIEVES: usize = 4;

/// Where a retrieve came from: the search's own ask over a friend's known addresses, or a
/// friend's offer answering the locator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetrieveKind {
    Direct,
    Offered,
}

/// The retrieves in flight, counted per kind. A friend that answers the locator is reachable
/// now, so its offer never waits behind direct asks to stale addresses: each kind has its own
/// [`MAX_RETRIEVES`] slots.
#[derive(Debug, Default)]
struct RetrieveSlots {
    direct: usize,
    offered: usize,
}

impl RetrieveSlots {
    fn free(&self, kind: RetrieveKind) -> bool {
        match kind {
            RetrieveKind::Direct => self.direct < MAX_RETRIEVES,
            RetrieveKind::Offered => self.offered < MAX_RETRIEVES,
        }
    }

    fn count(&mut self, kind: RetrieveKind) -> &mut usize {
        match kind {
            RetrieveKind::Direct => &mut self.direct,
            RetrieveKind::Offered => &mut self.offered,
        }
    }

    fn take(&mut self, kind: RetrieveKind) {
        *self.count(kind) += 1;
    }

    fn give_back(&mut self, kind: RetrieveKind) {
        let count = self.count(kind);
        *count = count.saturating_sub(1);
    }
}
const REACHABLE_WAIT: Duration = Duration::from_secs(10);
/// How soon the locator is published again, drawn in this range: well inside its lifetime.
pub(crate) const RENEW_EVERY: (Duration, Duration) =
    (Duration::from_secs(50 * 60), Duration::from_secs(70 * 60));
const PUBLISH_RETRY: Duration = Duration::from_secs(5 * 60);
/// One retrieve carries the largest backup at its chunks' own deadlines.
const RETRIEVE_TIMEOUT: Duration = crate::account_backup_buddies::protocol::FILE_EXCHANGE_TIMEOUT;

/// What the backup search is doing, for the restore step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreBackupSearchStatus {
    /// Looking; `foreground` while the locator is kept live.
    Searching { until_ms: u64, foreground: bool },
    /// A friend answered with a verified copy; it installs shortly.
    Found { version: u64 },
    /// A friend answered, but the root does not open without the person.
    NeedsUnlock,
    /// After "continue without backup", or for a copy older than a known newer backup
    /// (`newer_known`): a verified copy waits for the person's yes or no. `holder_name` is the
    /// friend's verified profile name, when the friend is a contact again.
    ConfirmInstall {
        /// The journal retains the backup, not its holder's identity.
        holder_account: Option<AccountId>,
        holder_name: Option<String>,
        version: u64,
        found_at_ms: u64,
        /// #64: what the copy holds, when the root opened to read it.
        preview: Option<RestoreBackupPreview>,
        /// RT-12: the counter of a newer backup of this account the restore learned of (the
        /// mailbox recovery record or a holder's grant): this copy is older than it.
        newer_known: Option<u64>,
    },
    /// The person asked a friend for the backup directly; how far that got.
    Asking {
        holder_name: Option<String>,
        phase: RestoreAskPhase,
    },
    /// The newest copy is installed: friends, blocks, Spaces and settings are back.
    Installed {
        version: u64,
        contacts: usize,
        contacts_waiting: usize,
        contacts_failed: usize,
        spaces: usize,
        /// Signed records and lanes this device could not check yet: they stay out until a
        /// friend or device syncs them.
        records_left: usize,
    },
    /// The search ended: skipped, past its window, or after its install.
    Ended { installed: bool },
}

/// #64: what a found copy holds, read under the account root before it is installed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestoreBackupPreview {
    /// When the producing device sealed it; `None` for a copy without the field.
    pub created_at_ms: Option<u64>,
    pub contacts: usize,
    pub spaces: usize,
}

/// How far a direct ask of one friend got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreAskPhase {
    Connecting,
    Found,
    Restoring,
}

/// What a direct ask of one friend for this account's backup ended with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreBackupAskOutcome {
    /// The friend's copy is installed: friends, Spaces and settings are back.
    Installed,
    /// The friend holds no copy of this account's backup (or only this device's own).
    NoCopy,
    /// No device of the friend answered.
    Unreachable,
    /// The account root did not open without the person.
    NeedsUnlock,
    /// The friend's copy is older than a backup this device knows of: it waits for the
    /// person's confirmation ([`RestoreBackupSearchStatus::ConfirmInstall`]).
    NeedsConfirm,
    /// Outside a restore: the friend's copy waits for the person's review of what it would add
    /// ([`HubApp::backup_merge_review`]).
    Review,
}

/// The journal copy's counter when it is older than the newest backup version this device
/// has verified (its signed floor).
fn older_than_known(app: &HubApp, identity: LocalIdentity) -> Option<u64> {
    let pending = app.pending_account_backup_adoption().ok().flatten()?;
    let floor = app
        .store()
        .own_account_backup_versions()
        .state(identity.account_id())
        .ok()?
        .signed_floor?;
    (pending.backup_version < floor.version).then_some(pending.backup_version.counter)
}

/// RT-12: the anchor's counter when the journal's copy is older than the newest backup version
/// this restore learned of (the mailbox recovery record or an admitted holder's grant): such a
/// copy, which a former or malicious holder may serve, never installs without the person.
fn newer_known(app: &HubApp) -> Option<u64> {
    let pending = app.pending_account_backup_adoption().ok().flatten()?;
    let anchor = app
        .account_restore
        .backup_anchor
        .get(app.store().data_dir())?;
    (pending.backup_version < anchor).then_some(anchor.counter)
}

#[derive(Default)]
pub(crate) struct SearchState {
    status: Mutex<Option<RestoreBackupSearchStatus>>,
    contacting: Mutex<Option<(DeviceId, u32)>>,
    synced: std::sync::OnceLock<(DeviceId, u32)>,
    poke: tokio::sync::Notify,
    cancel: Mutex<Option<CancellationToken>>,
    /// The installed copy's preferences, with the ciphertext hash they belong to, until an
    /// adoption finishes.
    preferences: Mutex<Option<([u8; 32], ExportPreferences)>>,
    /// A friend's copy asked for outside a restore, until the person merges or drops it.
    merge: Mutex<Option<merge::MergeOffer>>,
    /// R-M1: the ciphertext hashes of copies this build can never adopt (a plaintext it
    /// cannot read, another owner, a conflict): never journaled again, so the search moves on.
    unusable: Mutex<std::collections::BTreeSet<[u8; 32]>>,
    /// A5: every verified copy a friend served during this restore, by ciphertext hash, until
    /// it is merged after an install ([`HubApp::merge_found_restore_copies`]).
    found: Mutex<std::collections::BTreeMap<[u8; 32], Vec<u8>>>,
}

impl SearchState {
    /// Whether the copy with `ciphertext_hash` was found unusable on this run.
    pub(crate) fn is_unusable(&self, ciphertext_hash: &[u8; 32]) -> bool {
        self.unusable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(ciphertext_hash)
    }

    fn mark_unusable(&self, ciphertext_hash: [u8; 32]) {
        self.unusable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(ciphertext_hash);
    }

    fn found(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<[u8; 32], Vec<u8>>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl HubApp {
    /// A5: keeps a verified copy a friend served during this restore for the merge after the
    /// install, whichever copy the journal keeps.
    ///
    /// 0.0.3 review H7: the copy is kept in the store, so a kill before its merge loses
    /// nothing; only when that write fails does it wait in memory for this process.
    pub(crate) fn keep_found_restore_copy(&self, ciphertext_hash: [u8; 32], blob: Vec<u8>) {
        if let Err(error) = self.store().keep_found_restore_copy(ciphertext_hash, &blob) {
            tracing::warn!(%error, "restore: a found copy waits in memory only");
            self.account_restore
                .search
                .found()
                .insert(ciphertext_hash, blob);
        }
    }

    /// A5: merges every copy found during this restore other than `adopted` (the journal copy
    /// just installed): a merge only adds what this device lacks, so the copy the journal
    /// passed over -- a friend's second copy, or an older one -- still restores what only it
    /// holds. A merged copy, or one this build can never read, is dropped; any other failure
    /// keeps it for the next install. Returns how many merged.
    pub(crate) fn merge_found_restore_copies(
        &self,
        root: &RootVaultSession,
        adopted: Option<[u8; 32]>,
    ) -> usize {
        let mut found = std::mem::take(&mut *self.account_restore.search.found());
        match self.store().found_restore_copies() {
            Ok(kept) => found.extend(kept),
            Err(error) => tracing::warn!(%error, "restore: the found copies could not be read"),
        }
        let mut merged = 0;
        for (ciphertext_hash, blob) in found {
            let done = if Some(ciphertext_hash) == adopted {
                // The journal copy itself was just installed.
                true
            } else {
                match self.merge_account_backup(root, &blob) {
                    Ok(adoption) => {
                        merged += 1;
                        tracing::info!(
                            version = adoption.version.counter,
                            contacts = adoption.contacts,
                            spaces = adoption.spaces,
                            "restore: merged another copy a friend held"
                        );
                        true
                    }
                    Err(error) if never_adoptable(&error) => {
                        tracing::warn!(?error, "restore: a found copy cannot be merged here");
                        true
                    }
                    Err(error) => {
                        tracing::warn!(?error, "restore: a found copy was not merged yet");
                        false
                    }
                }
            };
            // A copy leaves the store only after its own result was recorded.
            if done {
                if let Err(error) = self.store().drop_found_restore_copy(ciphertext_hash) {
                    tracing::warn!(%error, "restore: a merged copy stays kept until next time");
                }
            } else {
                self.keep_found_restore_copy(ciphertext_hash, blob);
            }
        }
        merged
    }

    fn has_found_restore_copies(&self) -> bool {
        !self.account_restore.search.found().is_empty()
            || self.store().has_found_restore_copies().unwrap_or(false)
    }

    #[cfg(test)]
    pub(crate) fn has_found_restore_copies_for_test(&self) -> usize {
        self.account_restore.search.found().len()
            + self
                .store()
                .found_restore_copies()
                .map_or(0, |copies| copies.len())
    }

    /// H7: the found copies only this process holds (none while the store takes them).
    #[cfg(test)]
    pub(crate) fn found_restore_copies_in_memory_for_test(&self) -> usize {
        self.account_restore.search.found().len()
    }
}

/// The search window: when it opened, until when it runs (0: closed), whether the person went
/// on without a backup, and whether they chose "Start empty" (#179). Kept in the store.
type SearchWindow = hub_store::RestoreBackupSearchWindow;

/// The window, or `None` when there is none or it cannot be read.
fn read_window(app: &HubApp) -> Option<SearchWindow> {
    app.store().restore_backup_search_window().ok().flatten()
}

/// Replaces the window in one durable write. A failure is logged and reported: a restored
/// device that adopted nothing keeps its backups held back on a missing window.
fn write_window(app: &HubApp, window: SearchWindow) -> bool {
    match app.store().write_restore_backup_search_window(window) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(?error, "restore backup search state was not saved");
            false
        }
    }
}

/// Whether the person chose to go on without the backup ("Skip backup", confirmed): their
/// next backup may then replace the old copies their friends hold (a fresh start).
pub(crate) fn chose_fresh_start(app: &HubApp) -> bool {
    read_window(app).is_some_and(|window| window.skipped)
}

/// When this device was restored from the words, while its search file says so.
pub(crate) fn restored_at_ms(app: &HubApp) -> Option<u64> {
    read_window(app).map(|window| window.opened_ms)
}

fn open_window(app: &HubApp, now_ms: u64) -> Option<SearchWindow> {
    read_window(app).filter(|window| window.until_ms > now_ms)
}

/// #65: this restore's attempt, when one was noted for the window it belongs to. A row of an
/// earlier window, a missing row or one this build cannot read is no attempt.
fn read_attempt(app: &HubApp, window: &SearchWindow) -> Option<hub_store::RestoreAttempt> {
    app.store()
        .restore_attempt()
        .ok()
        .flatten()
        .filter(|attempt| attempt.opened_ms == window.opened_ms)
}

/// #65: whether this restore is settled: a sibling converged, a copy installed, or the person
/// went on from the restore step.
fn attempt_settled(app: &HubApp, window: &SearchWindow) -> bool {
    read_attempt(app, window).is_some_and(|attempt| attempt.settled)
}

/// #65: whether the search may hold the person now, from its window alone: inside the foreground
/// deadline, and neither skipped, started empty nor settled. A status cached by this process is
/// held to the same deadline, so a warm resume a day later is no foreground restore.
fn window_foreground(app: &HubApp, window: &SearchWindow, now_ms: u64) -> bool {
    !window.skipped
        && !window.started_empty
        && now_ms < window.opened_ms.saturating_add(FOREGROUND_MS)
        && !attempt_settled(app, window)
}

/// Keeps the words' root for the foreground window, then drops it.
pub(crate) fn release_root_after_window(app: &Arc<HubApp>) {
    let weak = Arc::downgrade(app);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(FOREGROUND_MS)).await;
        if let Some(app) = weak.upgrade() {
            app.account_restore.clear_credentials();
        }
    });
}

impl HubApp {
    /// Opens the backup search of a restored device: at its local handoff, else at Ready. Once
    /// only: a search this restore opened (or closed) already is left as it is.
    pub(crate) fn open_restore_backup_search(&self, now_ms: u64) {
        if read_window(self).is_some() {
            self.account_restore.search.poke.notify_one();
            return;
        }
        let started_empty = self.account_restore.start_empty.requested();
        let located = self
            .account_restore
            .sibling
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|locator| (locator.device_id, locator.device_generation));
        self.note_restore_device(located);
        // Owner decision 2026-12-05: this restore asks each restored friend for its history once.
        self.arm_restore_history_asks(now_ms, false);
        let _ = write_window(
            self,
            SearchWindow {
                opened_ms: now_ms,
                until_ms: now_ms.saturating_add(SEARCH_WINDOW_MS),
                skipped: false,
                started_empty,
            },
        );
        self.set_search_status(Some(RestoreBackupSearchStatus::Searching {
            until_ms: now_ms.saturating_add(SEARCH_WINDOW_MS),
            foreground: !started_empty,
        }));
        self.account_restore.search.poke.notify_one();
    }

    fn note_restore_device(&self, device: Option<(DeviceId, u32)>) {
        *self
            .account_restore
            .search
            .contacting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = device;
    }

    /// A live sibling may have replicated the account without having a
    /// sealed export. A handshake alone is not recovery. Require a clean
    /// document pass and a current profile before releasing the foreground.
    pub(crate) fn note_restored_sibling_sync(&self, report: &crate::AccountSyncReport) {
        let search = &self.account_restore.search;
        if search.synced.get().is_some()
            || report.disposition == crate::AccountSyncDisposition::PartiallyConverged
            || report.skipped_contacts != 0
            || report.account_core_document_id.is_none()
            || !matches!(
                self.restore_backup_search_status(),
                Some(RestoreBackupSearchStatus::Searching {
                    foreground: true,
                    ..
                })
            )
            || self
                .store()
                .account_views()
                .current_view(report.account_id)
                .ok()
                .flatten()
                .is_none_or(|view| view.profile().is_none())
        {
            return;
        }
        if search
            .synced
            .set((report.peer_device_id, report.peer_device_generation))
            .is_ok()
        {
            // #65: the converged sibling settles this restore for good, past a restart.
            self.settle_restore_attempt();
            let _ = self.publish_state_invalidation(
                report.account_id,
                [crate::StateInvalidationScope::AccountProjection],
            );
        }
    }

    /// The label can arrive after the very first dial, with the account core.
    pub fn restore_backup_device(&self) -> Option<(DeviceId, Option<String>, bool)> {
        let synced = self.account_restore.search.synced.get().copied();
        let key = synced.or(*self
            .account_restore
            .search
            .contacting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))?;
        let label = self
            .own_device_seen(
                key,
                crate::DeviceAuthorityStatus::Active,
                unix_now_ms_saturating(),
            )
            .and_then(|seen| seen.name);
        Some((key.0, label, synced.is_some()))
    }

    /// The search's progress; `None` when this device has none.
    pub fn restore_backup_search_status(&self) -> Option<RestoreBackupSearchStatus> {
        let now_ms = unix_now_ms_saturating();
        if let Some(status) = self
            .account_restore
            .search
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            // #65: a cached foreground ends at the window's deadline or once the restore settled.
            return Some(match status {
                RestoreBackupSearchStatus::Searching {
                    until_ms,
                    foreground: true,
                } => RestoreBackupSearchStatus::Searching {
                    until_ms,
                    foreground: read_window(self)
                        .is_some_and(|window| window_foreground(self, &window, now_ms)),
                },
                status => status,
            });
        }
        // RS-2: a search that installed a copy stays open, but no longer holds the person.
        let adopted = self
            .store()
            .local_identity()
            .ok()
            .flatten()
            .is_some_and(|identity| {
                self.store()
                    .own_account_backup_versions()
                    .state(identity.account_id())
                    .is_ok_and(|state| restored_version(state).is_some())
            });
        open_window(self, now_ms).map(|window| {
            journal_status(self, window.skipped).unwrap_or(RestoreBackupSearchStatus::Searching {
                until_ms: window.until_ms,
                foreground: !adopted && window_foreground(self, &window, now_ms),
            })
        })
    }

    /// "Continue without backup": the person goes on and the words' root goes; the search keeps
    /// looking, and a copy it finds now waits for the person's confirmation.
    ///
    /// 0.0.3 review U1: whether the choice was saved. A failed save changes nothing -- the
    /// credentials and the status stay -- so the person is told and can choose again, instead
    /// of a restart bringing back the old choice. With no open search there is nothing to save.
    pub fn skip_restore_backup_search(&self) -> bool {
        let Some(window) = open_window(self, unix_now_ms_saturating()) else {
            return true;
        };
        if !write_window(
            self,
            SearchWindow {
                skipped: true,
                ..window
            },
        ) {
            return false;
        }
        self.account_restore.clear_credentials();
        self.set_search_status(Some(journal_status(self, true).unwrap_or(
            RestoreBackupSearchStatus::Searching {
                until_ms: window.until_ms,
                foreground: false,
            },
        )));
        true
    }

    /// #179: "Start empty" after Ready: an open search stops holding the person. It keeps
    /// looking and installing, and this device's backups stay held back, as before.
    pub(crate) fn background_restore_backup_search(&self) {
        let Some(window) = open_window(self, unix_now_ms_saturating()) else {
            return;
        };
        if window.started_empty {
            return;
        }
        let _ = write_window(
            self,
            SearchWindow {
                started_empty: true,
                ..window
            },
        );
        let mut status = self
            .account_restore
            .search
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(RestoreBackupSearchStatus::Searching { foreground, .. }) = status.as_mut() {
            *foreground = false;
        }
        drop(status);
        if let Ok(Some(identity)) = self.store().local_identity() {
            let _ = self.publish_state_invalidation(
                identity.account_id(),
                [crate::StateInvalidationScope::AccountProjection],
            );
        }
    }

    /// #65: notes the source the person chose with the recovery words for this restore, and
    /// with `settle`, that they went on from the restore step. Only this restore's attempt
    /// row changes, never the window: no fresh start. Whether it was saved (no window: not).
    pub fn note_restore_attempt(
        &self,
        source: Option<hub_store::RestoreAttemptSource>,
        settle: bool,
    ) -> bool {
        let Some(window) = read_window(self) else {
            return false;
        };
        let before = read_attempt(self, &window);
        let mut attempt = before.unwrap_or(hub_store::RestoreAttempt {
            opened_ms: window.opened_ms,
            source: None,
            settled: false,
        });
        attempt.source = source.or(attempt.source);
        attempt.settled |= settle;
        if before == Some(attempt) {
            return true;
        }
        match self.store().write_restore_attempt(attempt) {
            Ok(()) => {
                if attempt.settled
                    && before.is_none_or(|before| !before.settled)
                    && let Ok(Some(identity)) = self.store().local_identity()
                {
                    let _ = self.publish_state_invalidation(
                        identity.account_id(),
                        [crate::StateInvalidationScope::AccountProjection],
                    );
                }
                true
            }
            Err(error) => {
                tracing::warn!(?error, "restore attempt was not saved");
                false
            }
        }
    }

    /// #65: the source noted for this restore, while its window is kept.
    pub fn restore_attempt_source(&self) -> Option<hub_store::RestoreAttemptSource> {
        let window = read_window(self)?;
        read_attempt(self, &window)?.source
    }

    fn settle_restore_attempt(&self) {
        self.note_restore_attempt(None, true);
    }

    /// The person's "no" to a found copy: the search ends.
    pub fn decline_restore_backup(&self) {
        self.close_restore_backup_search(RestoreBackupSearchStatus::Ended { installed: false });
    }

    /// The person's "yes" to a found copy, under the root they just unlocked: the base adoption
    /// merges it with what they did meanwhile, and the search ends. Whether a copy was there.
    pub fn install_found_restore_backup(
        &self,
        root: &RootVaultSession,
    ) -> Result<bool, crate::AccountBackupImportError> {
        let Some(pending) = self.pending_account_backup_adoption()? else {
            return Ok(false);
        };
        let adoption = self.adopt_account_backup(Some(root), pending.blob())?;
        self.merge_found_restore_copies(root, Some(adoption.ciphertext_hash));
        self.installed_restore_backup(adoption);
        Ok(true)
    }

    /// The restore step removed the old devices before finishing the install: the copy whose
    /// adoption already began (an install or the person's confirmation, never a mere offer)
    /// is adopted again, as an install does, so cutoffs that needed the removal are restated.
    /// Whether one was adopted.
    pub fn readopt_begun_restore_backup(
        &self,
        root: &RootVaultSession,
    ) -> Result<bool, crate::AccountBackupImportError> {
        let restored = self
            .store()
            .local_identity()?
            .is_some_and(|identity| identity.kind() == hub_store::LocalIdentityKind::Restored);
        let Some(pending) = self.pending_account_backup_adoption()? else {
            return Ok(false);
        };
        if !restored || !pending.begun() {
            tracing::info!(
                restored,
                begun = pending.begun(),
                "restore: a waiting copy is not adopted by a device removal"
            );
            return Ok(false);
        }
        let adoption = self.adopt_account_backup(Some(root), pending.blob())?;
        self.merge_found_restore_copies(root, Some(adoption.ciphertext_hash));
        self.installed_restore_backup(adoption);
        Ok(true)
    }

    fn installed_restore_backup(&self, adoption: crate::AccountBackupAdoption) {
        tracing::info!(
            version = adoption.version.counter,
            "restore: installed the verified backup"
        );
        *self
            .account_restore
            .search
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = adoption
            .preferences
            .map(|preferences| (adoption.ciphertext_hash, preferences));
        if let Ok(Some(identity)) = self.store().local_identity() {
            self.refresh_restored_devices(identity.account_id());
        }
        // A backup installed: the restore's history asks wait for no other one.
        self.note_restored_history(std::collections::BTreeMap::new());
        // #65: a completed import settles this restore.
        self.settle_restore_attempt();
        // RS-2: the search stays open for its window; a higher version found later installs too.
        self.account_restore.clear_credentials();
        self.set_search_status(Some(RestoreBackupSearchStatus::Installed {
            version: adoption.version.counter,
            contacts: adoption.contacts,
            contacts_waiting: adoption.contacts_waiting,
            contacts_failed: adoption.contacts_failed,
            spaces: adoption.spaces,
            records_left: adoption
                .account_records_left
                .saturating_add(adoption.lanes_left),
        }));
    }

    /// Publishes the restore locator once more, if a search is open: the person just asked a
    /// friend for something, so a friend may look soon. A no-op otherwise.
    pub fn poke_restore_backup_search(&self) {
        self.account_restore.search.poke.notify_one();
    }

    /// The preferences of the copy the search installed, with that copy's ciphertext hash.
    /// Reading does not consume them: they stay until [`HubApp::finish_account_backup_adoption`]
    /// ends the adoption, so a read that does not reach the webview loses nothing.
    pub fn restore_backup_preferences(&self) -> Option<([u8; 32], ExportPreferences)> {
        self.account_restore
            .search
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// An adoption finished: the journal holds one at a time, so whatever was held is installed
    /// or superseded, and no later read hands it out again.
    pub(crate) fn forget_restore_backup_preferences(&self) {
        *self
            .account_restore
            .search
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn close_restore_backup_search(&self, status: RestoreBackupSearchStatus) {
        if let Some(window) = read_window(self) {
            let _ = write_window(
                self,
                SearchWindow {
                    until_ms: 0,
                    ..window
                },
            );
        }
        if let Some(cancel) = self
            .account_restore
            .search
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            cancel.cancel();
        }
        self.account_restore.clear_credentials();
        self.account_restore
            .backup_anchor
            .clear(self.store().data_dir());
        self.set_search_status(Some(status));
    }

    fn set_search_status(&self, status: Option<RestoreBackupSearchStatus>) {
        let status = if matches!(
            &status,
            Some(RestoreBackupSearchStatus::Found { .. } | RestoreBackupSearchStatus::NeedsUnlock)
        ) && let Some(window) = open_window(self, unix_now_ms_saturating())
            && (window.skipped || newer_known(self).is_some())
        {
            journal_status(self, window.skipped).or(status)
        } else {
            status
        };
        *self
            .account_restore
            .search
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = status;
        if let Ok(Some(identity)) = self.store().local_identity() {
            let _ = self.publish_state_invalidation(
                identity.account_id(),
                [crate::StateInvalidationScope::AccountProjection],
            );
        }
    }

    /// Whether a search is open now and the network should serve it.
    pub(crate) fn restore_backup_search_open(&self, identity: LocalIdentity) -> bool {
        identity.kind() == hub_store::LocalIdentityKind::Restored
            && open_window(self, unix_now_ms_saturating()).is_some()
    }
}

/// The root a retrieve or install signs with: the words' root while it is held, else the one
/// the network start opens (app password session, then the platform keystore).
enum SearchRoot {
    Words(Arc<RestoreCredentials>),
    Opened(Box<RootVaultSession>),
}

impl SearchRoot {
    async fn open(app: &HubApp, identity: LocalIdentity) -> Option<Self> {
        let account = identity.account_id();
        let held = app
            .account_restore
            .credentials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(keys) = held
            && keys.root.root().account_id() == account
        {
            return Some(Self::Words(keys));
        }
        if let Ok(Some(root)) = app.app_password_open_root(account) {
            return Some(Self::Opened(Box::new(root)));
        }
        app.store()
            .vault()
            .unlock_root_platform_user(VaultKey::new(account, VaultRecordKind::Root))
            .await
            .ok()
            .filter(|root| root.root().account_id() == account)
            .map(Box::new)
            .map(Self::Opened)
    }

    fn session(&self) -> &RootVaultSession {
        match self {
            Self::Words(keys) => &keys.root,
            Self::Opened(root) => root,
        }
    }

    fn release(self) {
        if let Self::Opened(root) = self {
            root.lock();
        }
    }
}

/// The search the account network runs while one is open (see the module doc).
pub(crate) struct RestoreBackupSearch {
    cancel: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

/// The restore locator a restore last sealed: whose, under which nonce, at which seal
/// generation. Kept in memory: the words phase sets it, the search after Ready continues it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RestoreLocatorSeal {
    pub(crate) account: AccountId,
    pub(crate) nonce: [u8; 32],
    pub(crate) generation: u32,
}

impl HubApp {
    /// The locator this process's restore of `account` last sealed, if any.
    pub(crate) fn restore_locator_seal(&self, account: AccountId) -> Option<RestoreLocatorSeal> {
        (*self
            .account_restore
            .locator
            .lock()
            .unwrap_or_else(PoisonError::into_inner))
        .filter(|seal| seal.account == account)
    }

    /// Records that the restore locator of `seal.account` went out under `seal`.
    pub(crate) fn remember_restore_locator_seal(&self, seal: RestoreLocatorSeal) {
        *self
            .account_restore
            .locator
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(seal);
    }
}

/// The seal generation the search after Ready publishes at. `held` is the generation the
/// friends' grants open (the one the record under the locator key names, never below what this
/// restore already sealed at); `store` is the account's own generation. A words restore moves
/// the store to the first generation of the next epoch (RT-2 fix 5) for its later grants, but
/// the friends still hold grants of `held` until those reach them -- and a words-only restore
/// learns its friends only from the backup they hold. So while the store sits exactly where the
/// restore moved it, the search keeps sealing for the friends' grants; once a revocation moved
/// the store on, it seals there, and a removed friend's grant opens nothing.
pub(crate) fn search_seal_generation(held: u32, store: u32) -> u32 {
    if store == friends::epoch_after(held) {
        held
    } else {
        held.max(store)
    }
}

/// The rendezvous handler the network's router serves, and what the search then runs on.
pub(crate) struct PreparedRestoreBackupSearch {
    handler: friends::RendezvousHandler,
    candidates: mpsc::Receiver<(IrohEndpointAddr, AccountId)>,
    secrets: Arc<RestoreRendezvousSecrets>,
    nonce: [u8; 32],
    /// The seal generation this restore's locator already went out at; the search never
    /// seals below it.
    floor: u32,
}

impl PreparedRestoreBackupSearch {
    /// A search under a fresh nonce that continues no earlier locator.
    #[cfg(test)]
    pub(crate) fn new(
        identity: LocalIdentity,
        secrets: Arc<RestoreRendezvousSecrets>,
    ) -> Option<Self> {
        Self::continuing(identity, secrets, None)
    }

    /// The search continuing `sealed`, the locator this restore already published (the words
    /// phase's, or this search's before a network restart): it answers under the same nonce,
    /// so a friend that read that locator and answers after Ready is taken (cross-machine rank
    /// 20/38), and admits hints at its generation from the start.
    pub(crate) fn continuing(
        identity: LocalIdentity,
        secrets: Arc<RestoreRendezvousSecrets>,
        sealed: Option<RestoreLocatorSeal>,
    ) -> Option<Self> {
        let sealed = sealed.filter(|sealed| sealed.account == identity.account_id());
        let nonce = match sealed {
            Some(sealed) => sealed.nonce,
            None => {
                let mut nonce = [0; 32];
                hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut nonce).ok()?;
                nonce
            }
        };
        let (handler, candidates) = friends::RendezvousHandler::new(
            nonce,
            identity.iroh_endpoint_id(),
            Arc::clone(&secrets),
        );
        if let Some(sealed) = sealed {
            handler
                .seal_gate()
                .store(sealed.generation, std::sync::atomic::Ordering::SeqCst);
        }
        Some(Self {
            handler,
            candidates,
            secrets,
            nonce,
            floor: sealed.map_or(0, |sealed| sealed.generation),
        })
    }

    pub(crate) fn handler(&self) -> friends::RendezvousHandler {
        self.handler.clone()
    }

    pub(crate) fn spawn(
        self,
        app: &Arc<HubApp>,
        endpoint: IrohEndpoint,
        mode: EndpointMode,
        identity: LocalIdentity,
        device: Arc<hub_crypto::DeviceKeyBundle>,
    ) -> RestoreBackupSearch {
        let cancel = CancellationToken::new();
        if let Some(previous) = app
            .account_restore
            .search
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(cancel.clone())
        {
            previous.cancel();
        }
        let task = tokio::spawn(run(
            Arc::downgrade(app),
            Search {
                registry: friends::locator_registry(app, &endpoint, mode),
                endpoint,
                mode,
                identity,
                device,
                seal: self.floor,
                prepared: self,
            },
            cancel.clone(),
        ));
        RestoreBackupSearch {
            cancel,
            task: Some(task),
        }
    }
}

impl RestoreBackupSearch {
    pub(crate) async fn shutdown(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for RestoreBackupSearch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Search {
    registry: Option<Arc<dyn hub_net::short_code_registry::ShortCodeRegistry>>,
    endpoint: IrohEndpoint,
    mode: EndpointMode,
    identity: LocalIdentity,
    /// Signs the re-link friend requests (REC-11).
    device: Arc<hub_crypto::DeviceKeyBundle>,
    prepared: PreparedRestoreBackupSearch,
    /// The seal generation the locator last went out at: RT-2, it never goes lower, however
    /// long no friend answers and whatever older record a relay serves later.
    seal: u32,
}

impl Search {
    /// Publishes the locator; when it stops being live. Nothing goes out while the account's
    /// own seal generation does not read (RT-2: never a guess).
    async fn publish(&mut self, app: &Weak<HubApp>) -> Option<Instant> {
        let registry = self.registry.as_ref()?;
        let store = app.upgrade()?.store().restore_seal_generation().ok()?;
        let floor = self.seal;
        let choose = move |read: u32| search_seal_generation(read.max(floor), store);
        let (until, generation) = super::runtime::publish_locator(
            registry.as_ref(),
            &self.prepared.secrets,
            &self.endpoint,
            (self.identity.account_id(), self.identity.iroh_endpoint_id()),
            self.prepared.nonce,
            RESTORE_LOCATOR_MAX_LIFETIME_MS,
            Some(&choose),
            Some(self.prepared.handler.seal_gate()),
        )
        .await?;
        self.seal = generation;
        if let Some(app) = app.upgrade() {
            app.remember_restore_locator_seal(RestoreLocatorSeal {
                account: self.identity.account_id(),
                nonce: self.prepared.nonce,
                generation,
            });
        }
        Some(until)
    }

    /// Publishes the locator; when to publish it next.
    async fn renew(&mut self, app: &Weak<HubApp>) -> Instant {
        let next = match self.publish(app).await {
            Some(_) => friends::lookup_delay(RENEW_EVERY, &mut hub_crypto::OsEntropy),
            None => PUBLISH_RETRY,
        };
        Instant::now() + next
    }
}

/// The verified profile name of `holder`, when it is a contact of the local account.
pub(super) fn holder_name(
    app: &HubApp,
    identity: LocalIdentity,
    holder: AccountId,
) -> Option<String> {
    app.project_account(identity.account_id(), unix_now_ms_saturating())
        .ok()?
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == holder)?
        .profile
        .map(|profile| profile.display_name)
}

/// Retrieves the copy the holder at `candidate` keeps; `None` when the root did not open.
async fn retrieve(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    candidate: IrohEndpointAddr,
) -> Option<RetrieveOutcome> {
    let Some(candidate) = friends::dialable_candidate(&app, &endpoint, candidate) else {
        return Some(RetrieveOutcome::Failed);
    };
    let root = SearchRoot::open(&app, identity).await?;
    let claimant: IrohEndpointId = identity.iroh_endpoint_id();
    let mut retries = RETRIEVE_RETRY_DELAYS.iter();
    let kept = loop {
        let kept = tokio::time::timeout(
            RETRIEVE_TIMEOUT,
            crate::account_backup_buddies::retrieve_backup_for_restore(
                &app,
                &endpoint,
                candidate.clone(),
                root.session().root(),
                claimant,
            ),
        )
        .await
        .unwrap_or(RetrieveOutcome::Failed);
        match (kept, retries.next()) {
            (RetrieveOutcome::Failed, Some(delay)) => tokio::time::sleep(*delay).await,
            (kept, _) => break kept,
        }
    };
    root.release();
    Some(kept)
}

/// How long a failed retrieve waits before each next attempt. The friend's device takes one
/// backup connection from this device at a time and refuses another
/// (`EndpointConnectionLimit`): a re-link or a Spaces ask to the same friend, which this search
/// also starts, can hold that place when the retrieve dials.
const RETRIEVE_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(10)];

/// REC-11: re-links with the proven friend `holder` at `candidate` under the search's root
/// (`super::relink`); `None` when the root did not open.
async fn relink(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    candidate: IrohEndpointAddr,
    holder: AccountId,
) -> Option<super::relink::RelinkOutcome> {
    let Some(candidate) = friends::dialable_candidate(&app, &endpoint, candidate) else {
        return Some(super::relink::RelinkOutcome::Failed);
    };
    // Rank 35: a friend that is a contact already is still asked for the Spaces it shares,
    // once; a blocked one, or one that needs nothing more, opens no root.
    if !super::relink::holder_needs_anything(&app, identity.account_id(), holder) {
        return Some(super::relink::RelinkOutcome::NotNeeded);
    }
    // RT-2 (fix 3): a holder the person has not kept opens no root and is sent nothing.
    if !super::relink::may_relink(&app, identity.account_id(), holder) {
        return Some(super::relink::RelinkOutcome::AwaitingChoice);
    }
    let root = SearchRoot::open(&app, identity).await?;
    let mut attempt = 0;
    let outcome = loop {
        let outcome = super::relink::relink_holder(
            &app,
            &endpoint,
            identity,
            &device,
            root.session().root(),
            candidate.clone(),
            holder,
        )
        .await;
        match super::relink::retry_after(outcome, attempt) {
            Some(delay) => {
                attempt += 1;
                tokio::time::sleep(delay).await;
            }
            None => break outcome,
        }
    };
    root.release();
    Some(outcome)
}

/// Installs the copy the adoption journal holds, when `adopt`, then merges every other copy
/// found (A5); the version installed, if one was.
async fn install(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    adopt: bool,
) -> Result<Option<u64>, ()> {
    let Some(root) = SearchRoot::open(app, identity).await else {
        return Err(());
    };
    let worker = Arc::clone(app);
    let session = match &root {
        SearchRoot::Words(keys) => keys.root.duplicate().ok(),
        SearchRoot::Opened(root) => root.duplicate().ok(),
    };
    root.release();
    let Some(session) = session else {
        return Err(());
    };
    let adopted = crate::run_store_work(move || {
        let result = (|| {
            if !adopt {
                return Ok(None);
            }
            let mut last_hash = None;
            for _ in 0..4 {
                let Some(pending) = worker.pending_account_backup_adoption().ok().flatten() else {
                    return Ok(None);
                };
                last_hash = Some(pending.ciphertext_hash);
                match worker.adopt_account_backup_if_current(
                    &session,
                    pending.blob(),
                    pending.ciphertext_hash,
                ) {
                    Ok(adoption) => return Ok(Some(adoption)),
                    Err(crate::AccountBackupImportError::Changed) => continue,
                    Err(error) => return Err((error, pending.ciphertext_hash)),
                }
            }
            Err((
                crate::AccountBackupImportError::Changed,
                last_hash.unwrap_or_default(),
            ))
        })();
        if let Ok(adoption) = &result {
            worker.merge_found_restore_copies(
                &session,
                adoption.as_ref().map(|adoption| adoption.ciphertext_hash),
            );
        }
        session.lock();
        result
    });
    match adopted {
        Ok(Some(adoption)) => {
            // Take the version from the adoption itself: a fast finish may already have
            // removed the journal row, so re-reading it here would race to `None`.
            let version = adoption.version.counter;
            app.installed_restore_backup(adoption);
            Ok(Some(version))
        }
        Ok(None) => Ok(None),
        Err((error, ciphertext_hash)) => {
            tracing::warn!(?error, "restore: a friend's backup copy was not installed");
            if never_adoptable(&error) {
                // R-M1: this copy would fail every install for the whole window. It leaves the
                // journal and is never journaled again, so friends are asked anew and a
                // readable copy may take its place.
                app.account_restore.search.mark_unusable(ciphertext_hash);
                if let Err(error) = app
                    .store()
                    .account_backup_adoptions()
                    .finish(identity.account_id(), ciphertext_hash)
                {
                    tracing::warn!(?error, "restore: an unusable copy stayed in the journal");
                }
            }
            Ok(None)
        }
    }
}

/// Imports the DM history a picked backup file left in the store, under the root a retrieve or
/// install signs with, then sends the restore's history asks that are due. Returns when the
/// asks stop waiting for a backup, while they still wait. History that cannot be imported yet
/// holds the asks back, so they still start where the backup ends.
async fn restore_history(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &Arc<hub_crypto::DeviceKeyBundle>,
) -> Option<Instant> {
    if app.store().has_staged_backup_history().unwrap_or(false) {
        let root = SearchRoot::open(app, identity).await?;
        let imported = app
            .import_staged_backup_history(root.session(), device)
            .await;
        root.release();
        if let Err(error) = imported {
            tracing::warn!(
                ?error,
                "restore: the backup's DM history was not imported yet"
            );
            return None;
        }
    }
    let now_ms = unix_now_ms_saturating();
    let pass = app.ask_restored_friends_for_history(device, now_ms);
    if pass.asked > 0 {
        tracing::info!(
            asked = pass.asked,
            "restore: asked friends for the DM history"
        );
    }
    pass.settles_at_ms
        .map(|at| Instant::now() + Duration::from_millis(at.saturating_sub(now_ms)))
}

/// Whether `error` fails every adoption of the same copy on this build.
fn never_adoptable(error: &crate::AccountBackupImportError) -> bool {
    matches!(
        error,
        crate::AccountBackupImportError::Unsupported
            | crate::AccountBackupImportError::Malformed
            | crate::AccountBackupImportError::OwnerMismatch
            | crate::AccountBackupImportError::Conflict
    )
}

/// Whether this holder's own retrieve found a copy the journal holds. A copy another holder
/// put in the journal does not count: a holder whose retrieve kept nothing is released, so its
/// next hint is dialed again (a newer copy may sit only there).
fn retrieve_found_copy(outcome: RetrieveOutcome, pending: Option<u64>) -> bool {
    match outcome {
        RetrieveOutcome::Kept => true,
        RetrieveOutcome::AlreadyHeld => pending.is_some(),
        RetrieveOutcome::NotHeld | RetrieveOutcome::OwnCopy | RetrieveOutcome::Failed => false,
    }
}

fn pending_version(app: &HubApp) -> Option<u64> {
    app.pending_account_backup_adoption()
        .ok()
        .flatten()
        .map(|pending| pending.backup_version.counter)
}

/// What the journal's copy shows: it waits for the person after a skip or when it is older
/// than a known newer backup (RT-12), else it installs.
fn journal_status(app: &HubApp, skipped: bool) -> Option<RestoreBackupSearchStatus> {
    pending_version(app).map(|version| {
        let newer_known = newer_known(app);
        if skipped || newer_known.is_some() {
            RestoreBackupSearchStatus::ConfirmInstall {
                holder_account: None,
                holder_name: None,
                version,
                found_at_ms: unix_now_ms_saturating(),
                preview: None,
                newer_known,
            }
        } else {
            RestoreBackupSearchStatus::Found { version }
        }
    })
}

/// The dial addresses of `holder`'s devices this device knows (its current hub cards).
fn holder_addresses(app: &HubApp, holder: AccountId) -> Vec<IrohEndpointAddr> {
    app.store()
        .hub_cards()
        .current(holder)
        .ok()
        .flatten()
        .map(|current| {
            current
                .cards()
                .iter()
                .filter_map(|card| {
                    hub_net::endpoint_addr_from_device_route(
                        card.unsigned.iroh_endpoint_id,
                        card.unsigned.route.as_ref(),
                    )
                    .ok()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the search may ask accepted friends directly: never while a copy waits in the
/// journal and never after one was installed. Offers still reach the open window through the
/// rendezvous/locator path.
fn direct_friend_asks_allowed(
    pending_version: Option<u64>,
    installed_version: Option<u64>,
) -> bool {
    pending_version.is_none() && installed_version.is_none()
}

/// #59: queues every accepted friend not asked within [`FRIEND_ASK_EVERY`] for a direct ask.
fn queue_friend_asks(
    app: &HubApp,
    identity: LocalIdentity,
    asked: &mut std::collections::BTreeMap<AccountId, Instant>,
    direct: &mut std::collections::VecDeque<(IrohEndpointAddr, AccountId)>,
    installed_version: Option<u64>,
) {
    // #59 review item 6: once a copy waits in the journal, no friend is asked again; the
    // install (or the person) decides, and no full copy is downloaded every minute. After an
    // install only the rendezvous path looks for a higher copy, so the open search window does
    // not re-download every friend's copy for days.
    if app.account_restore.search.synced.get().is_some()
        || !direct_friend_asks_allowed(pending_version(app), installed_version)
    {
        return;
    }
    let now = Instant::now();
    let friends = friends::accepted_contacts(app, identity.account_id()).unwrap_or_default();
    for friend in friends {
        if asked
            .get(&friend)
            .is_some_and(|at| now.saturating_duration_since(*at) < FRIEND_ASK_EVERY)
        {
            continue;
        }
        let addresses = holder_addresses(app, friend);
        if addresses.is_empty() {
            continue;
        }
        asked.insert(friend, now);
        tracing::info!(
            ?friend,
            devices = addresses.len(),
            "restore: asking an accepted friend directly for the backup"
        );
        direct.extend(addresses.into_iter().map(|address| (address, friend)));
    }
}

/// #64: what the journal's copy holds, read under the account root; `None` when the root does
/// not open without the person or the copy does not read.
async fn preview(app: &Arc<HubApp>, identity: LocalIdentity) -> Option<RestoreBackupPreview> {
    let root = SearchRoot::open(app, identity).await?;
    let read = (|| {
        let pending = app.pending_account_backup_adoption().ok().flatten()?;
        let plaintext = root.session().open_account_backup(pending.blob()).ok()?;
        let snapshot: hub_core::account_state_export::AccountStateExport =
            hub_core::codec::decode_canonical_body(&plaintext).ok()?;
        let spaces = snapshot
            .spaces
            .as_slice()
            .iter()
            .map(|space| space.room_id)
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        Some(RestoreBackupPreview {
            created_at_ms: snapshot.ext.created_at_ms,
            contacts: snapshot
                .contacts
                .as_slice()
                .iter()
                .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
                .count(),
            spaces,
        })
    })();
    root.release();
    read
}

impl HubApp {
    /// #59 "Get your backup from a trusted friend": asks `holder`'s devices directly for this
    /// account's backup over `endpoint`. While a restore's search is open, a verified copy
    /// installs at once (the person asked, so no confirmation follows), and progress shows as
    /// [`RestoreBackupSearchStatus::Asking`]. On any other device, or after the search, the copy
    /// only waits for the person's review ([`RestoreBackupAskOutcome::Review`]).
    pub async fn ask_friend_for_restore_backup(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        holder: AccountId,
        holder_name: Option<String>,
    ) -> RestoreBackupAskOutcome {
        let Some(identity) = self.store().local_identity().ok().flatten() else {
            return RestoreBackupAskOutcome::NoCopy;
        };
        if !self.restore_backup_search_open(identity) {
            return self
                .ask_friend_for_backup_merge(endpoint, identity, holder, holder_name)
                .await;
        }
        let asking = |phase| RestoreBackupSearchStatus::Asking {
            holder_name: holder_name.clone(),
            phase,
        };
        self.set_search_status(Some(asking(RestoreAskPhase::Connecting)));
        let addresses = holder_addresses(self, holder);
        tracing::info!(
            ?holder,
            devices = addresses.len(),
            "restore: the person asked a friend for the backup"
        );
        let mut outcome = RestoreBackupAskOutcome::Unreachable;
        for address in addresses {
            match retrieve(Arc::clone(self), endpoint.clone(), identity, address).await {
                None => {
                    outcome = RestoreBackupAskOutcome::NeedsUnlock;
                    break;
                }
                Some(RetrieveOutcome::Kept | RetrieveOutcome::AlreadyHeld) => {
                    outcome = RestoreBackupAskOutcome::Installed;
                    break;
                }
                Some(RetrieveOutcome::NotHeld | RetrieveOutcome::OwnCopy) => {
                    outcome = RestoreBackupAskOutcome::NoCopy;
                }
                Some(RetrieveOutcome::Failed) => {}
            }
        }
        let newer = newer_known(self);
        if outcome == RestoreBackupAskOutcome::Installed
            && let Some(version) = older_than_known(self, identity)
                .or_else(|| newer.and_then(|_| pending_version(self)))
        {
            // #59 review item 8: this friend's copy is older than a backup this device knows
            // of (RT-12: or than one the restore learned of): the person sees what it holds
            // and confirms.
            let preview = preview(self, identity).await;
            tracing::info!(
                ?holder,
                version,
                ?preview,
                "restore: the asked copy is older than a known one; waiting for the person"
            );
            self.set_search_status(Some(RestoreBackupSearchStatus::ConfirmInstall {
                holder_account: Some(holder),
                holder_name: holder_name.clone(),
                version,
                found_at_ms: unix_now_ms_saturating(),
                preview,
                newer_known: newer,
            }));
            return RestoreBackupAskOutcome::NeedsConfirm;
        }
        if outcome == RestoreBackupAskOutcome::Installed {
            self.set_search_status(Some(asking(RestoreAskPhase::Found)));
            self.set_search_status(Some(asking(RestoreAskPhase::Restoring)));
            outcome = match install(self, identity, true).await {
                Ok(Some(_)) => RestoreBackupAskOutcome::Installed,
                Ok(None) => RestoreBackupAskOutcome::NoCopy,
                Err(()) => RestoreBackupAskOutcome::NeedsUnlock,
            };
        }
        tracing::info!(
            ?holder,
            ?outcome,
            "restore: the direct ask of a friend ended"
        );
        if outcome != RestoreBackupAskOutcome::Installed {
            // Back to what the search itself shows.
            self.set_search_status(None);
        }
        outcome
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// #6: `future`'s output, or `None` once `cancel` fires: a network stop or lock never waits
/// out a publish or a reachability wait.
async fn or_cancel<T>(cancel: &CancellationToken, future: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        () = cancel.cancelled() => None,
        output = future => Some(output),
    }
}

// The store excludes unbased post-restore seals from the adopted floor.
// Once a device builds on an adoption it can itself be the newest author.
fn restored_version(state: hub_store::OwnAccountBackupVersionState) -> Option<u64> {
    state.adopted_floor.map(|version| version.counter)
}

fn sibling_targets(
    mut devices: Vec<crate::AccountDevice>,
    located: Option<(DeviceId, u32)>,
) -> Vec<crate::AccountDevice> {
    devices
        .retain(|device| !device.is_local && device.status == crate::DeviceAuthorityStatus::Active);
    devices.sort_by_key(|device| Some((device.device_id, device.device_generation)) != located);
    devices
}

/// The locator is a routing hint. Only active siblings of this account
/// can be targets. Use the normal sync route (direct/LAN/discovery) and
/// supplement it with the locator relay only for the matching endpoint.
async fn ask_own_devices(app: &Arc<HubApp>, search: &Search) {
    let identity = search.identity;
    let account = identity.account_id();
    let sync = app.account_sync();
    let Ok(list) = crate::run_store_work(|| app.devices().list_readonly()) else {
        return;
    };
    if list.account_id != account {
        return;
    }
    let located = app
        .account_restore
        .sibling
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|locator| (locator.device_id, locator.device_generation));
    for peer in sibling_targets(list.devices, located) {
        if pending_version(app).is_some() || !app.restore_backup_search_open(identity) {
            break;
        }
        let key = (peer.device_id, peer.device_generation);
        let Ok(mut address) = crate::run_store_work(|| sync.destination(key.0, key.1)) else {
            continue;
        };
        let endpoint_id = IrohEndpointId::from_bytes(*address.id.as_bytes());
        if endpoint_id == identity.iroh_endpoint_id() {
            continue;
        }
        if let Some(hint) = app.sibling_dial_hint(key.0, key.1, endpoint_id) {
            for relay in hint.relay_urls() {
                address = address.with_relay_url(relay.clone());
            }
        }
        let Some(address) = friends::dialable_candidate(app, &search.endpoint, address) else {
            continue;
        };
        let Some(root) = SearchRoot::open(app, identity).await else {
            return;
        };
        app.note_restore_device(Some(key));
        let _ = app.publish_state_invalidation(
            account,
            [crate::StateInvalidationScope::AccountProjection],
        );
        tracing::info!(device = ?key.0, "restore: asking an own device for the backup");
        let result = tokio::time::timeout(
            RETRIEVE_TIMEOUT,
            crate::account_backup_buddies::retrieve_backup_for_restore(
                app,
                &search.endpoint,
                address,
                root.session().root(),
                identity.iroh_endpoint_id(),
            ),
        )
        .await;
        root.release();
        if result.is_ok_and(|outcome| retrieve_found_copy(outcome, pending_version(app))) {
            break;
        }
    }
}

async fn run(app: Weak<HubApp>, mut search: Search, cancel: CancellationToken) {
    // A normal endpoint can start while its restore completion service is
    // still retrying the mailbox. Keep its handler ready until Ready opens the search.
    let window = loop {
        let Some(app) = app.upgrade() else { return };
        let wake = app.account_restore.search.poke.notified();
        if let Some(window) = open_window(&app, unix_now_ms_saturating()) {
            break window;
        }
        tokio::select! {
            () = cancel.cancelled() => return,
            () = wake => {}
        }
    };
    let deadline = Instant::now()
        + Duration::from_millis(window.until_ms.saturating_sub(unix_now_ms_saturating()));
    let mut installed_version = app.upgrade().and_then(|live| {
        live.store()
            .own_account_backup_versions()
            .state(search.identity.account_id())
            .ok()
            .and_then(restored_version)
    });
    // The normal endpoint is up now. Before advertising to friends or
    // draining offers, try the sibling locator and the other active devices.
    // A rebind must not fetch the same backup again after adoption.
    if let Some(live) = app.upgrade() {
        if pending_version(&live).is_none()
            && matches!(
                live.restore_backup_search_status(),
                Some(RestoreBackupSearchStatus::Searching { .. })
            )
            && installed_version.is_none()
        {
            let completed = or_cancel(&cancel, ask_own_devices(&live, &search)).await;
            live.note_restore_device(None);
            if completed.is_none() {
                return;
            }
            if pending_version(&live).is_none() {
                let _ = live.publish_state_invalidation(
                    search.identity.account_id(),
                    [crate::StateInvalidationScope::AccountProjection],
                );
            }
        } else {
            live.note_restore_device(None);
        }
    }
    // A copy may have arrived before Ready, or been staged by the person.
    // Use the same adoption path (and verification) as a newly retrieved copy.
    let mut installed = installed_version.is_some();
    if let Some(app) = app.upgrade()
        && let Some(current) = open_window(&app, unix_now_ms_saturating())
        && let Some(status) = journal_status(&app, current.skipped)
    {
        // After a skip, or for a copy below the anchor (RT-12), the person decides.
        let waits = matches!(status, RestoreBackupSearchStatus::ConfirmInstall { .. });
        app.set_search_status(Some(status));
        if !waits {
            match or_cancel(&cancel, install(&app, search.identity, true)).await {
                None => return,
                Some(Ok(Some(version))) => {
                    // RS-2: the search stays open for its window; a higher version found later
                    // installs too, so this is not an end of the task.
                    installed = true;
                    installed_version = Some(version);
                }
                Some(Err(())) => {
                    app.set_search_status(Some(RestoreBackupSearchStatus::NeedsUnlock));
                }
                Some(Ok(None)) => {}
            }
        }
    }
    // A locator read straight after the bind would name no relay to dial back by.
    let reachable = hub_net::wait_until_reachable(&search.endpoint, search.mode, REACHABLE_WAIT);
    if or_cancel(&cancel, reachable).await.is_none() {
        return;
    }
    let Some(mut renew_at) = or_cancel(&cancel, search.renew(&app)).await else {
        return;
    };
    let mut retrieves = JoinSet::new();
    // The kind of each retrieve in flight, so a finished one gives back its own slot.
    let mut slots = RetrieveSlots::default();
    let mut kinds = std::collections::HashMap::<tokio::task::Id, RetrieveKind>::new();
    // REC-11: the proven friends the restore met before Ready, then each one this search meets
    // and each one the person keeps later (RT-2 fix 3).
    let mut relinks = Relinks::default();
    if let Some(app) = app.upgrade() {
        for (candidate, holder) in app
            .account_restore
            .proven_holders
            .all(app.store().data_dir())
        {
            relinks.spawn(&app, &search, candidate, holder, None);
        }
    }
    let mut grace = None;
    let mut found_from = None;
    // #59: the account id is the identity. Every accepted friend is asked directly over its
    // known devices, at the start, on a poke and when the friends change (a re-friend), at
    // most every FRIEND_ASK_EVERY each; the locator above stays for friends this device does
    // not know yet.
    let mut asked = std::collections::BTreeMap::<AccountId, Instant>::new();
    let mut direct = std::collections::VecDeque::<(IrohEndpointAddr, AccountId)>::new();
    let mut invalidations = app.upgrade().map(|app| app.subscribe_state_invalidations());
    let mut ask_friends_at = Some(Instant::now());
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            () = sleep_until(ask_friends_at) => {
                ask_friends_at = None;
                let Some(app) = app.upgrade() else { break };
                queue_friend_asks(
                    &app,
                    search.identity,
                    &mut asked,
                    &mut direct,
                    installed_version,
                );
                let Some(settles_at) =
                    or_cancel(&cancel, restore_history(&app, search.identity, &search.device)).await
                else {
                    break;
                };
                if let Some(at) = settles_at {
                    ask_friends_at = Some(at);
                }
            }
            changed = async {
                match invalidations.as_mut() {
                    Some(receiver) => receiver.recv().await.ok(),
                    None => std::future::pending().await,
                }
            } => {
                if changed.is_some_and(|invalidation| {
                    invalidation.account_id == search.identity.account_id()
                        && invalidation
                            .scopes
                            .as_slice()
                            .contains(&crate::StateInvalidationScope::AccountProjection)
                }) {
                    ask_friends_at.get_or_insert(Instant::now() + Duration::from_secs(1));
                }
            }
            () = std::future::ready(()), if !direct.is_empty() && slots.free(RetrieveKind::Direct) => {
                let (Some((candidate, holder)), Some(app)) = (direct.pop_front(), app.upgrade()) else {
                    continue;
                };
                if app.account_restore.search.synced.get().is_some() {
                    direct.clear();
                    continue;
                }
                let endpoint = search.endpoint.clone();
                let identity = search.identity;
                let task = retrieves.spawn(async move {
                    (retrieve(app, endpoint, identity, candidate).await, holder)
                });
                slots.take(RetrieveKind::Direct);
                kinds.insert(task.id(), RetrieveKind::Direct);
            }
            () = tokio::time::sleep_until(deadline) => {
                if let Some(app) = app.upgrade() {
                    tracing::info!("restore: the backup search ended at its deadline");
                    app.close_restore_backup_search(RestoreBackupSearchStatus::Ended { installed });
                }
                break;
            }
            () = tokio::time::sleep_until(renew_at) => {
                let Some(next) = or_cancel(&cancel, search.renew(&app)).await else { break };
                renew_at = next;
            }
            () = async {
                match app.upgrade() {
                    Some(app) => app.account_restore.search.poke.notified().await,
                    None => std::future::pending().await,
                }
            } => {
                ask_friends_at.get_or_insert(Instant::now());
                let Some(next) = or_cancel(&cancel, search.renew(&app)).await else { break };
                renew_at = next;
            }
            // RT-2 (fix 3): the person kept holders that answered as friends: re-link them.
            () = async {
                match app.upgrade() {
                    Some(app) => app.account_restore.proven_holders.kept_changed().await,
                    None => std::future::pending().await,
                }
            } => {
                let Some(app) = app.upgrade() else { break };
                for (candidate, holder) in app
                    .account_restore
                    .proven_holders
                    .kept(app.store().data_dir())
                {
                    relinks.spawn(&app, &search, candidate, holder, None);
                }
            }
            candidate = search.prepared.candidates.recv(), if slots.free(RetrieveKind::Offered) => {
                let (Some((candidate, holder)), Some(app)) = (candidate, app.upgrade()) else {
                    break;
                };
                let candidate = search
                    .prepared
                    .handler
                    .current(holder)
                    .unwrap_or(candidate);
                tracing::info!(?holder, "restore: a friend offered the held backup; asking its device");
                // RT-12: the hint's grant may name a newer backup than the copy it serves.
                if let Some(version) = search.prepared.handler.newest_backup() {
                    app.account_restore
                        .backup_anchor
                        .raise(app.store().data_dir(), version);
                }
                // RT-2 (fix 3): the holder waits for the person's choice like one the restore met.
                app.account_restore
                    .proven_holders
                    .note(app.store().data_dir(), candidate.clone(), holder);
                let endpoint = search.endpoint.clone();
                let identity = search.identity;
                // The friend's device takes one connection from this device at a time (its
                // per-peer inbound limit) and drops a second one: the re-link waits for the
                // retrieve to end, so it never costs the retrieve its connection.
                let (retrieved, retrieve_ended) = tokio::sync::oneshot::channel::<()>();
                relinks.spawn(&app, &search, candidate.clone(), holder, Some(retrieve_ended));
                let task = retrieves.spawn(async move {
                    let outcome = retrieve(app, endpoint, identity, candidate).await;
                    drop(retrieved);
                    (outcome, holder)
                });
                slots.take(RetrieveKind::Offered);
                kinds.insert(task.id(), RetrieveKind::Offered);
            }
            Some((holder, outcome)) = relinks.join_next(), if !relinks.is_empty() => {
                // A failed re-link is tried again later; one waiting for the person's choice
                // stays listed until the person decides.
                if let Some(outcome) = outcome
                    && !matches!(
                        outcome,
                        super::relink::RelinkOutcome::Failed
                            | super::relink::RelinkOutcome::AwaitingChoice
                    )
                    && let Some(app) = app.upgrade()
                {
                    app.account_restore
                        .proven_holders
                        .remove(app.store().data_dir(), holder);
                }
            }
            Some(result) = retrieves.join_next_with_id(), if !retrieves.is_empty() => {
                let id = match &result {
                    Ok((id, _)) => *id,
                    Err(error) => error.id(),
                };
                if let Some(kind) = kinds.remove(&id) {
                    slots.give_back(kind);
                }
                let Some(app) = app.upgrade() else { break };
                match result.ok().map(|(_, value)| value) {
                    Some((None, holder)) => {
                        search.prepared.handler.release(holder);
                        app.set_search_status(Some(RestoreBackupSearchStatus::NeedsUnlock));
                    }
                    Some((Some(outcome), holder))
                        if retrieve_found_copy(outcome, pending_version(&app)) =>
                    {
                        found_from = Some(holder);
                        if !read_window(&app).is_some_and(|window| window.skipped)
                            && let Some(version) = pending_version(&app)
                        {
                            app.set_search_status(Some(RestoreBackupSearchStatus::Found { version }));
                        }
                        grace.get_or_insert(Instant::now() + INSTALL_GRACE);
                    }
                    Some((Some(_), holder)) => search.prepared.handler.release(holder),
                    _ => {}
                }
            }
            () = sleep_until(grace) => {
                grace = None;
                let Some(app) = app.upgrade() else { break };
                let pending = pending_version(&app);
                let adopt =
                    installed_version.is_none_or(|done| pending.is_some_and(|next| next > done));
                // RT-12: a copy below the anchor waits for the person, as after a skip.
                let newer = newer_known(&app);
                if read_window(&app).is_some_and(|window| window.skipped)
                    || (adopt && newer.is_some())
                {
                    if let (Some(holder), Some(version)) = (found_from, pending) {
                        let preview = or_cancel(&cancel, preview(&app, search.identity)).await.flatten();
                        tracing::info!(?holder, version, ?newer, ?preview, "restore: a found copy waits for the person");
                        app.set_search_status(Some(RestoreBackupSearchStatus::ConfirmInstall {
                            holder_account: Some(holder),
                            holder_name: holder_name(&app, search.identity, holder),
                            version,
                            found_at_ms: unix_now_ms_saturating(),
                            preview,
                            newer_known: newer,
                        }));
                    }
                    continue;
                }
                // A5: a copy found after the install is merged even when the journal has
                // nothing newer to install.
                if !adopt && !app.has_found_restore_copies() {
                    continue;
                }
                match or_cancel(&cancel, install(&app, search.identity, adopt)).await {
                    None => break,
                    // RS-2: keep looking for a higher version until the window ends.
                    Some(Ok(Some(version))) => {
                        installed = true;
                        installed_version = Some(version);
                        found_from = None;
                        ask_friends_at = Some(Instant::now());
                    }
                    Some(Ok(None)) => {}
                    Some(Err(())) => {
                        app.set_search_status(Some(RestoreBackupSearchStatus::NeedsUnlock));
                    }
                }
            }
        }
    }
    retrieves.abort_all();
    while retrieves.join_next().await.is_some() {}
}

/// The re-links in flight, one per holder: a holder already being re-linked is not started
/// again, whether the search met it again or the person kept it meanwhile.
#[derive(Default)]
struct Relinks {
    tasks: JoinSet<(AccountId, Option<super::relink::RelinkOutcome>)>,
    holders: std::collections::HashMap<tokio::task::Id, AccountId>,
}

impl Relinks {
    /// Starts the re-link of `holder` at `candidate`, after `after` ends when given.
    fn spawn(
        &mut self,
        app: &Arc<HubApp>,
        search: &Search,
        candidate: IrohEndpointAddr,
        holder: AccountId,
        after: Option<tokio::sync::oneshot::Receiver<()>>,
    ) {
        if self.holders.values().any(|running| *running == holder) {
            return;
        }
        let (app, endpoint, identity, device) = (
            Arc::clone(app),
            search.endpoint.clone(),
            search.identity,
            Arc::clone(&search.device),
        );
        let task = self.tasks.spawn(async move {
            if let Some(after) = after {
                let _ = after.await;
            }
            (
                holder,
                relink(app, endpoint, identity, device, candidate, holder).await,
            )
        });
        self.holders.insert(task.id(), holder);
    }

    fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// The next finished re-link: its holder and outcome (`None` outcome: the root did not
    /// open); `None` when one ended without an answer (a panic) or none runs.
    async fn join_next(&mut self) -> Option<(AccountId, Option<super::relink::RelinkOutcome>)> {
        let result = self.tasks.join_next_with_id().await?;
        let id = match &result {
            Ok((id, _)) => *id,
            Err(error) => error.id(),
        };
        self.holders.remove(&id);
        result.ok().map(|(_, value)| value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rebind_uses_adopted_lineage_and_ignores_a_signed_only_local_copy() {
        let version = hub_core::account_backup::AccountBackupVersion {
            counter: 1,
            author_device_id: DeviceId::from_bytes([1; 32]),
        };
        let mut state = hub_store::OwnAccountBackupVersionState {
            signed_floor: Some(hub_store::OwnAccountBackupSignedFloor {
                version,
                ciphertext_hash: [1; 32],
            }),
            ..Default::default()
        };
        assert_eq!(restored_version(state), None);
        state.adopted_floor = Some(version);
        assert_eq!(restored_version(state), Some(1));
    }

    #[test]
    fn the_located_active_sibling_is_first_and_revoked_or_local_devices_are_never_dialed() {
        let device = |byte, status, is_local| crate::AccountDevice {
            device_id: DeviceId::from_bytes([byte; 32]),
            device_generation: 1,
            status,
            is_local,
            iroh_endpoint_id: Some(IrohEndpointId::from_bytes([byte; 32])),
        };
        use crate::DeviceAuthorityStatus::{Active, Revoked};
        let located = device(4, Active, false);
        let other = device(3, Active, false);
        let candidates = sibling_targets(
            vec![
                device(1, Active, true),
                device(2, Revoked, false),
                other,
                located,
            ],
            Some((located.device_id, 1)),
        );
        assert_eq!(candidates, vec![located, other]);
    }

    /// A holder whose retrieve kept nothing is released for a later hint, even when another
    /// holder's copy already waits in the journal: only this holder's own verified copy counts
    /// as found from it.
    #[test]
    fn a_failed_retrieve_is_released_while_another_holders_copy_waits() {
        for outcome in [
            RetrieveOutcome::Failed,
            RetrieveOutcome::NotHeld,
            RetrieveOutcome::OwnCopy,
        ] {
            assert!(
                !retrieve_found_copy(outcome, Some(3)),
                "{outcome:?} counted as a copy found from this holder"
            );
            assert!(!retrieve_found_copy(outcome, None), "{outcome:?}");
        }
        assert!(retrieve_found_copy(RetrieveOutcome::Kept, None));
        assert!(retrieve_found_copy(RetrieveOutcome::Kept, Some(3)));
        assert!(retrieve_found_copy(RetrieveOutcome::AlreadyHeld, Some(3)));
        assert!(!retrieve_found_copy(RetrieveOutcome::AlreadyHeld, None));
    }

    /// The flaky restore: direct asks to a friend's stale addresses fill every slot while the
    /// friend itself answers the locator. Its offer still starts at once, and a finished ask
    /// gives back only its own slot.
    #[test]
    fn an_offer_never_waits_behind_stale_direct_asks() {
        let mut slots = RetrieveSlots::default();
        for _ in 0..MAX_RETRIEVES {
            assert!(slots.free(RetrieveKind::Direct));
            slots.take(RetrieveKind::Direct);
        }
        assert!(!slots.free(RetrieveKind::Direct), "direct asks are bounded");
        for _ in 0..MAX_RETRIEVES {
            assert!(
                slots.free(RetrieveKind::Offered),
                "an offer waited behind direct asks"
            );
            slots.take(RetrieveKind::Offered);
        }
        assert!(!slots.free(RetrieveKind::Offered), "offers are bounded too");
        slots.give_back(RetrieveKind::Direct);
        assert!(slots.free(RetrieveKind::Direct));
        assert!(!slots.free(RetrieveKind::Offered));
        slots.give_back(RetrieveKind::Offered);
        assert!(slots.free(RetrieveKind::Offered));
    }

    pub(super) fn journaled_search() -> (
        tempfile::TempDir,
        Arc<HubApp>,
        Arc<RestoreRendezvousSecrets>,
        hub_crypto::VaultPassword,
    ) {
        use hub_core::{
            bounded::{BoundedString, BoundedVec},
            codec::OpaqueExtensions,
        };
        use hub_crypto::{OsEntropy, VaultPassword};
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = VaultPassword::new("search-pending-copy");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1,
            )
            .unwrap();
        let backup = app
            .export_account_state(
                Some(&root),
                ExportPreferences {
                    language: BoundedString::new("en".to_owned()).unwrap(),
                    theme: BoundedString::new("dark".to_owned()).unwrap(),
                    requests_with_code: None,
                    requests_from_spaces: None,
                    protect_trusted_friends: None,
                    nicknames: BoundedVec::new(Vec::new()).unwrap(),
                    spaces: BoundedVec::new(Vec::new()).unwrap(),
                    desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
                    ext: OpaqueExtensions::default(),
                },
                &mut OsEntropy,
            )
            .unwrap();
        assert!(
            app.offer_retrieved_backup_for_restore(backup.bytes())
                .unwrap()
        );
        assert!(
            !app.offer_retrieved_backup_for_restore(backup.bytes())
                .unwrap(),
            "re-received copy is AlreadyHeld"
        );
        let secrets = Arc::new(
            hub_crypto::AccountMnemonic::import(&root.backup_words())
                .unwrap()
                .derive_restore_rendezvous()
                .unwrap(),
        );
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        *app.account_restore.credentials.lock().unwrap() = Some(Arc::new(RestoreCredentials {
            root,
            device: unlocked.duplicate_vault_session().unwrap(),
            nonce: [7; 32],
        }));
        app.open_restore_backup_search(unix_now_ms_saturating());
        (directory, app, secrets, password)
    }

    /// R-M1: a journaled copy this build can never adopt (its plaintext does not decode) is
    /// marked unusable and leaves the journal, so the search goes on and a readable copy may
    /// be journaled in its place; the same copy offered again is refused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_journaled_copy_this_build_cannot_read_is_dropped_and_not_offered_again() {
        use hub_crypto::{OsEntropy, VaultPassword};
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = VaultPassword::new("unreadable-copy");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1,
            )
            .unwrap();
        let unreadable = root
            .seal_account_backup(
                hub_core::account_backup::AccountBackupVersion {
                    counter: 30,
                    author_device_id: identity.device_id(),
                },
                hub_core::account_state_export::ACCOUNT_STATE_EXPORT_SCHEMA,
                b"not an account state this build reads",
                &mut OsEntropy,
            )
            .unwrap();
        assert!(app.offer_retrieved_backup_for_restore(&unreadable).unwrap());
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        *app.account_restore.credentials.lock().unwrap() = Some(Arc::new(RestoreCredentials {
            root,
            device: unlocked.duplicate_vault_session().unwrap(),
            nonce: [7; 32],
        }));
        assert_eq!(install(&app, identity, true).await, Ok(None));
        assert!(
            app.pending_account_backup_adoption().unwrap().is_none(),
            "the copy that can never be adopted leaves the journal"
        );
        assert!(
            !app.offer_retrieved_backup_for_restore(&unreadable).unwrap(),
            "the unusable copy is not journaled again"
        );
    }

    /// LOW (review 2026-11-24): the install reports the version from the returned adoption, so
    /// a fast finish that clears the journal before the caller reads it cannot race the report
    /// to `None`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_install_reports_the_adopted_version() {
        let (_directory, app, _secrets, _password) = journaled_search();
        let identity = app.store().local_identity().unwrap().unwrap();
        let version = app
            .pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .backup_version
            .counter;
        assert_eq!(install(&app, identity, true).await, Ok(Some(version)));
    }

    /// HUNT-sync-backup-9: after an install the open search window does not re-download every
    /// friend's copy on the direct-ask timer; only the rendezvous path remains.
    #[test]
    fn an_installed_copy_stops_direct_friend_redownloads() {
        assert!(direct_friend_asks_allowed(None, None));
        assert!(!direct_friend_asks_allowed(Some(1), None));
        assert!(!direct_friend_asks_allowed(None, Some(2)));
        assert!(!direct_friend_asks_allowed(Some(1), Some(2)));
    }

    /// HUNT-sync-backup-4: an adoption that has already chosen copy A must not overwrite a
    /// newer copy B offered before its journal write and install A; the journal is the
    /// newest-copy rule's source of truth.
    #[test]
    fn an_older_adoption_never_overwrites_a_newer_offer() {
        use hub_core::account_state_export::ExportPreferences;
        use hub_core::bounded::{BoundedString, BoundedVec};
        use hub_crypto::OsEntropy;

        let (_directory, app, _secrets, password) = journaled_search();
        let identity = app.store().local_identity().unwrap().unwrap();
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1,
            )
            .unwrap();
        let older = app.pending_account_backup_adoption().unwrap().unwrap();
        let newer = app
            .export_account_state(
                Some(&root),
                ExportPreferences {
                    language: BoundedString::new("en".to_owned()).unwrap(),
                    theme: BoundedString::new("light".to_owned()).unwrap(),
                    requests_with_code: None,
                    requests_from_spaces: None,
                    protect_trusted_friends: None,
                    nicknames: BoundedVec::new(Vec::new()).unwrap(),
                    spaces: BoundedVec::new(Vec::new()).unwrap(),
                    desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
                    ext: Default::default(),
                },
                &mut OsEntropy,
            )
            .unwrap();
        let newer_version =
            hub_crypto::account_backup::verify_account_backup(newer.bytes(), identity.account_id())
                .unwrap()
                .envelope()
                .unsigned
                .metadata
                .backup_version;
        let (entered, release) =
            crate::account_state_import::pause_next_restore_adoption_at_begin();
        let blob = older.blob().to_vec();
        let expected = older.ciphertext_hash;
        let worker = Arc::clone(&app);
        let adoption = std::thread::spawn(move || {
            worker
                .adopt_account_backup_if_current(&root, &blob, expected)
                .map(|adoption| adoption.version)
        });
        entered
            .recv_timeout(Duration::from_secs(30))
            .expect("the adoption reached its journal write");
        assert!(
            app.offer_retrieved_backup_for_restore(newer.bytes())
                .unwrap(),
            "the newer copy is journaled"
        );
        release.send(()).unwrap();
        assert!(matches!(
            adoption.join().unwrap(),
            Err(crate::AccountBackupImportError::Changed)
        ));
        let held = app.pending_account_backup_adoption().unwrap().unwrap();
        assert_eq!(
            held.backup_version, newer_version,
            "the older adoption overwrote the newer offer in the journal"
        );
    }

    /// H6: ending an adoption must not clear settings the journal has already replaced,
    /// or a newer copy's install loses the settings that were actually delivered.
    #[test]
    fn a_finish_that_removed_nothing_keeps_the_installed_settings() {
        use hub_core::account_state_export::ExportPreferences;
        use hub_core::bounded::{BoundedString, BoundedVec};
        use hub_crypto::OsEntropy;

        fn preferences(theme: &str) -> ExportPreferences {
            ExportPreferences {
                language: BoundedString::new("en".to_owned()).unwrap(),
                theme: BoundedString::new(theme.to_owned()).unwrap(),
                requests_with_code: None,
                requests_from_spaces: None,
                protect_trusted_friends: None,
                nicknames: BoundedVec::new(Vec::new()).unwrap(),
                spaces: BoundedVec::new(Vec::new()).unwrap(),
                desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
                ext: Default::default(),
            }
        }

        let (_directory, app, _secrets, password) = journaled_search();
        let identity = app.store().local_identity().unwrap().unwrap();
        let pending_a = app.pending_account_backup_adoption().unwrap().unwrap();
        let hash_a = pending_a.ciphertext_hash;
        let version_a = pending_a.backup_version;
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1,
            )
            .unwrap();
        let backup_b = app
            .export_account_state(Some(&root), preferences("light"), &mut OsEntropy)
            .unwrap();
        root.lock();

        app.installed_restore_backup(crate::AccountBackupAdoption {
            owner: identity.account_id(),
            version: version_a,
            ciphertext_hash: hash_a,
            relation: crate::AccountBackupVersionRelation::Current,
            contacts: 0,
            contacts_waiting: 0,
            contacts_failed: 0,
            omitted_records: 0,
            omitted_preferences: 0,
            omitted_metadata: 0,
            blocks: 0,
            spaces: 0,
            account_records_merged: 0,
            account_records_left: 0,
            lanes_merged: 0,
            lanes_left: 0,
            preferences: Some(preferences("dark")),
        });
        assert_eq!(
            app.restore_backup_preferences().map(|(hash, preferences)| {
                assert_eq!(hash, hash_a, "the settings carry their own copy's hash");
                preferences.theme.as_str().to_owned()
            }),
            Some("dark".to_owned())
        );
        assert!(
            app.offer_retrieved_backup_for_restore(backup_b.bytes())
                .unwrap(),
            "the higher copy replaces the journal row"
        );
        let hash_b = app
            .pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .ciphertext_hash;
        assert_ne!(hash_a, hash_b);
        assert!(
            !app.finish_account_backup_adoption(hash_a).unwrap(),
            "A was replaced in the journal"
        );
        assert!(
            app.pending_account_backup_adoption().unwrap().is_some(),
            "B still waits for its own install"
        );
        assert!(
            app.restore_backup_preferences()
                .is_some_and(|(hash, _)| hash == hash_a),
            "a finish that removed nothing must keep the settings that were delivered"
        );
    }

    /// Review B: a device removal re-adopts only a copy whose adoption began; an offered copy
    /// still waiting for the person is not installed by it.
    #[test]
    fn a_device_removal_never_installs_an_offered_copy() {
        let (_directory, app, _secrets, password) = journaled_search();
        let identity = app.store().local_identity().unwrap().unwrap();
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1,
            )
            .unwrap();
        let pending = app.pending_account_backup_adoption().unwrap().unwrap();
        assert!(!pending.begun(), "an offered copy has not begun");
        assert!(!app.readopt_begun_restore_backup(&root).unwrap());
        assert_eq!(
            app.pending_account_backup_adoption()
                .unwrap()
                .unwrap()
                .blob(),
            pending.blob()
        );
        assert!(!matches!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Installed { .. })
        ));
    }

    #[tokio::test]
    async fn search_installs_a_journaled_copy_without_a_network_candidate() {
        let (_directory, app, secrets, password) = journaled_search();
        let identity = app.store().local_identity().unwrap().unwrap();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let node = unlocked.bind(EndpointMode::LocalOnly).await.unwrap();
        let search = Search {
            prepared: PreparedRestoreBackupSearch::new(identity, secrets).unwrap(),
            endpoint: node.endpoint().clone(),
            mode: EndpointMode::LocalOnly,
            identity,
            device: node.shared_signing_device(),
            registry: None,
            seal: 0,
        };
        // RS-2/M18: the search stays open after an install; it is stopped here once installed.
        let cancel = CancellationToken::new();
        let mut running = tokio::spawn(run(Arc::downgrade(&app), search, cancel.clone()));
        tokio::time::timeout(Duration::from_secs(10), async {
            while !matches!(
                app.restore_backup_search_status(),
                Some(RestoreBackupSearchStatus::Installed { .. })
            ) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::select! {
            biased;
            result = &mut running => panic!("the search must stay open after an early install: {result:?}"),
            () = tokio::task::yield_now() => {}
        }
        cancel.cancel();
        running.await.unwrap();
        node.shutdown().await;
    }

    /// Runs the search of a journaled restore until its copy is installed or waits for the
    /// person (at most ten seconds), then stops it; the status it settled on.
    async fn settled_search(
        app: &Arc<HubApp>,
        secrets: Arc<RestoreRendezvousSecrets>,
        password: &hub_crypto::VaultPassword,
    ) -> Option<RestoreBackupSearchStatus> {
        let identity = app.store().local_identity().unwrap().unwrap();
        let unlocked = app.unlock_local_device_password(password, 1).unwrap();
        let node = unlocked.bind(EndpointMode::LocalOnly).await.unwrap();
        let search = Search {
            prepared: PreparedRestoreBackupSearch::new(identity, secrets).unwrap(),
            endpoint: node.endpoint().clone(),
            mode: EndpointMode::LocalOnly,
            identity,
            device: node.shared_signing_device(),
            registry: None,
            seal: 0,
        };
        let cancel = CancellationToken::new();
        let running = tokio::spawn(run(Arc::downgrade(app), search, cancel.clone()));
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            while !matches!(
                app.restore_backup_search_status(),
                Some(
                    RestoreBackupSearchStatus::Installed { .. }
                        | RestoreBackupSearchStatus::ConfirmInstall { .. }
                )
            ) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        cancel.cancel();
        running.await.unwrap();
        node.shutdown().await;
        app.restore_backup_search_status()
    }

    /// The journaled copy's version and one `steps` counters above it.
    fn journaled_version_and_above(
        app: &HubApp,
        steps: u64,
    ) -> (
        hub_core::account_backup::AccountBackupVersion,
        hub_core::account_backup::AccountBackupVersion,
    ) {
        let pending = app
            .pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .backup_version;
        let above = hub_core::account_backup::AccountBackupVersion {
            counter: pending.counter + steps,
            ..pending
        };
        (pending, above)
    }

    /// RT-12: a copy below the newest backup version the restore learned of (a former or
    /// malicious holder serving an old copy) is never installed by itself, even though the
    /// person did not skip: it waits for the person, naming the newer version.
    #[tokio::test]
    async fn a_copy_below_the_anchor_waits_for_the_person() {
        let (_directory, app, secrets, password) = journaled_search();
        let (pending, newer) = journaled_version_and_above(&app, 1);
        app.account_restore
            .backup_anchor
            .raise(app.store().data_dir(), newer);
        let status = settled_search(&app, secrets, &password).await;
        assert!(
            matches!(
                status,
                Some(RestoreBackupSearchStatus::ConfirmInstall {
                    version,
                    newer_known: Some(known),
                    ..
                }) if version == pending.counter && known == newer.counter
            ),
            "an older copy installed by itself: {status:?}"
        );
        assert_eq!(
            pending_version(&app),
            Some(pending.counter),
            "it still waits"
        );
    }

    /// RT-12: a copy at the newest backup version the restore learned of installs as before.
    #[tokio::test]
    async fn a_copy_at_the_anchor_installs_as_before() {
        let (_directory, app, secrets, password) = journaled_search();
        let (pending, _) = journaled_version_and_above(&app, 0);
        app.account_restore
            .backup_anchor
            .raise(app.store().data_dir(), pending);
        let status = settled_search(&app, secrets, &password).await;
        assert!(
            matches!(
                status,
                Some(RestoreBackupSearchStatus::Installed { version, .. })
                    if version == pending.counter
            ),
            "{status:?}"
        );
    }

    #[tokio::test]
    async fn skipped_search_restarts_with_journal_confirmation_while_holder_is_offline() {
        let (directory, app, secrets, password) = journaled_search();
        app.skip_restore_backup_search();
        let version = pending_version(&app).unwrap();
        drop(app);
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let identity = app.store().local_identity().unwrap().unwrap();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let node = unlocked.bind(EndpointMode::LocalOnly).await.unwrap();
        let search = Search {
            prepared: PreparedRestoreBackupSearch::new(identity, secrets).unwrap(),
            endpoint: node.endpoint().clone(),
            mode: EndpointMode::LocalOnly,
            identity,
            device: node.shared_signing_device(),
            registry: None,
            seal: 0,
        };
        assert!(
            matches!(app.restore_backup_search_status(), Some(RestoreBackupSearchStatus::ConfirmInstall { holder_account: None, version: found, .. }) if found == version)
        );
        let cancel = CancellationToken::new();
        let running = run(Arc::downgrade(&app), search, cancel.clone());
        tokio::pin!(running);
        tokio::select! {
            biased;
            () = &mut running => panic!("the skipped search must remain open"),
            () = tokio::task::yield_now() => {}
        }
        assert!(
            matches!(app.restore_backup_search_status(), Some(RestoreBackupSearchStatus::ConfirmInstall { holder_account: None, version: found, .. }) if found == version)
        );
        assert_eq!(pending_version(&app), Some(version));
        assert!(app.restore_backup_preferences().is_none());
        for late in [
            RestoreBackupSearchStatus::Found { version },
            RestoreBackupSearchStatus::NeedsUnlock,
        ] {
            app.set_search_status(Some(late));
            assert!(matches!(
                app.restore_backup_search_status(),
                Some(RestoreBackupSearchStatus::ConfirmInstall { .. })
            ));
        }
        cancel.cancel();
        running.await;
        node.shutdown().await;
    }

    /// #6: a cancelled search never waits out a publish or a reachability wait.
    #[tokio::test(start_paused = true)]
    async fn a_cancelled_search_stops_waiting_at_once() {
        let cancel = CancellationToken::new();
        let waiting = tokio::spawn({
            let cancel = cancel.clone();
            async move { or_cancel(&cancel, std::future::pending::<()>()).await }
        });
        tokio::task::yield_now().await;
        cancel.cancel();
        assert_eq!(waiting.await.unwrap(), None);
        assert_eq!(
            or_cancel(&CancellationToken::new(), async { 7 }).await,
            Some(7)
        );
    }

    /// The window opens once and is bounded. Skipping keeps the search open; the person's "no"
    /// closes it, stops its task and keeps when the restore happened.
    #[test]
    fn the_search_window_skips_and_declines() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        assert_eq!(app.restore_backup_search_status(), None);
        assert_eq!(read_window(&app), None);
        let now = unix_now_ms_saturating();
        app.open_restore_backup_search(now);
        assert!(open_window(&app, now + SEARCH_WINDOW_MS - 1).is_some());
        assert!(
            open_window(&app, now + SEARCH_WINDOW_MS).is_none(),
            "bounded"
        );
        let task = CancellationToken::new();
        *app.account_restore.search.cancel.lock().unwrap() = Some(task.clone());
        app.skip_restore_backup_search();
        assert!(read_window(&app).unwrap().skipped);
        assert!(open_window(&app, now).is_some(), "skipping keeps looking");
        assert!(!task.is_cancelled());
        app.decline_restore_backup();
        assert_eq!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Ended { installed: false })
        );
        assert!(task.is_cancelled(), "no more renewals");
        assert!(open_window(&app, now).is_none());
        assert_eq!(restored_at_ms(&app), Some(now));
    }

    /// #179: "Start empty" stops the search holding the person, before or after Ready, but it
    /// stays open, unlike a skip: no fresh start, and a found copy is no confirmation prompt.
    #[test]
    fn start_empty_backgrounds_the_search_without_a_fresh_start() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let now = unix_now_ms_saturating();
        let until_ms = now + SEARCH_WINDOW_MS;
        app.open_restore_backup_search(now);
        assert_eq!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Searching {
                until_ms,
                foreground: true
            })
        );
        app.start_account_restore_empty();
        let window = read_window(&app).unwrap();
        assert!(window.started_empty && !window.skipped);
        assert!(
            !chose_fresh_start(&app),
            "the empty account is no fresh start"
        );
        assert!(open_window(&app, now).is_some(), "the search keeps looking");
        let background = Some(RestoreBackupSearchStatus::Searching {
            until_ms,
            foreground: false,
        });
        assert_eq!(app.restore_backup_search_status(), background);
        app.set_search_status(None);
        assert_eq!(app.restore_backup_search_status(), background, "read back");
        assert_eq!(journal_status(&app, window.skipped), None);

        // Chosen before Ready: the search opens in the background.
        let other = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(other.path())).unwrap();
        app.start_account_restore_empty();
        assert_eq!(read_window(&app), None, "no search before Ready");
        app.open_restore_backup_search(now);
        assert_eq!(app.restore_backup_search_status(), background);
        assert!(read_window(&app).unwrap().started_empty);
        app.skip_restore_backup_search();
        let window = read_window(&app).unwrap();
        assert!(window.skipped && window.started_empty);
    }

    /// #65: a status this process cached stays foreground only until the window's deadline: a
    /// warm resume a day after the restore holds nobody and offers no friend by itself.
    #[test]
    fn a_cached_foreground_ends_at_the_window_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let opened = unix_now_ms_saturating() - FOREGROUND_MS - 1;
        app.open_restore_backup_search(opened);
        assert_eq!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Searching {
                until_ms: opened + SEARCH_WINDOW_MS,
                foreground: false,
            }),
            "the cached status is held to the deadline"
        );
        assert!(
            open_window(&app, unix_now_ms_saturating()).is_some(),
            "still looking"
        );
    }

    /// #65: the source chosen with the words and the settled restore are kept with this
    /// restore's attempt, past a restart, and settling never sets the fresh-start bit.
    #[test]
    fn a_settled_restore_stays_settled_after_a_restart() {
        use hub_store::RestoreAttemptSource;
        let directory = tempfile::tempdir().unwrap();
        let now = unix_now_ms_saturating();
        let until_ms = now + SEARCH_WINDOW_MS;
        {
            let app = HubApp::open(Some(directory.path())).unwrap();
            assert!(
                !app.note_restore_attempt(Some(RestoreAttemptSource::Device), false),
                "no window yet"
            );
            app.open_restore_backup_search(now);
            assert!(app.note_restore_attempt(Some(RestoreAttemptSource::Device), false));
            assert_eq!(
                app.restore_attempt_source(),
                Some(RestoreAttemptSource::Device)
            );
            assert_eq!(
                app.restore_backup_search_status(),
                Some(RestoreBackupSearchStatus::Searching {
                    until_ms,
                    foreground: true
                })
            );
            // The sibling converged, a copy installed or the person went on.
            app.settle_restore_attempt();
            assert_eq!(
                app.restore_backup_search_status(),
                Some(RestoreBackupSearchStatus::Searching {
                    until_ms,
                    foreground: false
                }),
                "the cached status lets go at once"
            );
        }
        let app = HubApp::open(Some(directory.path())).unwrap();
        assert_eq!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Searching {
                until_ms,
                foreground: false
            }),
            "settled after a restart, inside the foreground window"
        );
        assert_eq!(
            app.restore_attempt_source(),
            Some(RestoreAttemptSource::Device)
        );
        // A later note keeps the settled restore and its source.
        assert!(app.note_restore_attempt(None, false));
        assert_eq!(
            app.restore_attempt_source(),
            Some(RestoreAttemptSource::Device)
        );
        let window = read_window(&app).unwrap();
        assert!(
            !window.skipped && !chose_fresh_start(&app),
            "no fresh start"
        );
        assert!(open_window(&app, now).is_some(), "the search keeps looking");
    }

    /// #65: an attempt noted for an earlier window says nothing of this one.
    #[test]
    fn an_attempt_of_an_earlier_window_is_ignored() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let now = unix_now_ms_saturating();
        app.store()
            .write_restore_attempt(hub_store::RestoreAttempt {
                opened_ms: now - 1,
                source: Some(hub_store::RestoreAttemptSource::File),
                settled: true,
            })
            .unwrap();
        app.open_restore_backup_search(now);
        app.set_search_status(None);
        assert_eq!(app.restore_attempt_source(), None);
        assert_eq!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Searching {
                until_ms: now + SEARCH_WINDOW_MS,
                foreground: true,
            })
        );
    }

    /// The search's locator outlives its renewal: a friend that looks two hours after the last
    /// publish, at the latest renewal, still finds it live and its hint is still admissible.
    #[tokio::test]
    async fn a_lookup_hours_after_ready_finds_the_live_locator() {
        use hub_net::short_code_registry::{MemoryShortCodeRegistry, ShortCodeRegistry};
        assert!(RENEW_EVERY.1 < Duration::from_millis(RESTORE_LOCATOR_MAX_LIFETIME_MS));
        let secrets = hub_crypto::AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon              abandon about",
        )
        .unwrap()
        .derive_restore_rendezvous()
        .unwrap();
        let endpoint = hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[0x5a; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let registry = MemoryShortCodeRegistry::default();
        let claimant = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        super::super::runtime::publish_locator(
            &registry,
            &secrets,
            &endpoint,
            (secrets.account_id(), claimant),
            [7; 32],
            RESTORE_LOCATOR_MAX_LIFETIME_MS,
            None,
            None,
        )
        .await
        .unwrap();
        let grant = secrets.grant_for(AccountId::from_bytes([9; 32])).unwrap();
        let packet = registry
            .resolve_packet(&grant.locator_key)
            .await
            .unwrap()
            .unwrap();
        let record =
            hub_net::short_code_registry::restore_locator_record(&packet, &grant.locator_key)
                .unwrap();
        let locator = hub_crypto::open_restore_locator(&grant, &record.sealed).unwrap();
        let later = locator.issued_at_ms + RENEW_EVERY.1.as_millis() as u64 + 60_000;
        assert!(
            locator.validate_at(later).is_ok(),
            "still live past the latest renewal"
        );
        let hint = friends::holder_hint(
            &grant,
            &locator,
            IrohEndpointId::from_bytes([3; 32]),
            friends::route_hints(&endpoint),
        );
        assert!(hint.validate_at(later).is_ok());
        endpoint.close().await;
    }
}
