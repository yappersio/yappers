//! Recovery-word backup search. The journal, window and exact reviewed floors
//! decide admission on every path. Found files wait on disk until their own
//! result is committed. An additive branch never supplies settings.
//! The locator remains live through the window, including after an install.
use std::{
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use crate::AccountBackupImportError as ImportError;
use hub_core::{
    account_state_export::ExportPreferences,
    ids::{AccountId, DeviceId, IrohEndpointId},
    restore_locator::RESTORE_LOCATOR_MAX_LIFETIME_MS,
    time::unix_now_ms_saturating,
};
use hub_crypto::{RestoreRendezvousSecrets, RootVaultSession, VaultRecordKind};
use hub_net::{EndpointMode, IrohEndpoint, IrohEndpointAddr};
use hub_store::{
    BackupDecisionIntent, BackupDecisionMode, BackupSettingsDisposition, InstalledRestoreBackup,
    LocalIdentity, PendingAccountBackupAdoption, RestoreAttemptSource, RestoreBranchState,
    RestoreCopyKey, ReviewedBackupDecision, VaultKey,
};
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
        /// A read-only journal projection has no approval. Only the worker publishes
        /// a token, together with the preview computed for that exact decision.
        review_token: Option<[u8; 32]>,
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
    /// The copy installed by this restore, including any partial coverage.
    Installed {
        key: RestoreCopyKey,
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
    /// The requested branch is retained pending missing evidence.
    Incomplete,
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

/// Next operation for the native bridge. An unlock to fetch grants no install consent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreBackupAction {
    NeedsFetchUnlock {
        target: AccountId,
    },
    NeedsInstallUnlock {
        key: RestoreCopyKey,
        token: [u8; 32],
    },
    Review {
        key: RestoreCopyKey,
        token: [u8; 32],
    },
    Changed,
    Failed,
}

struct Approval {
    token: [u8; 32],
    key: RestoreCopyKey,
    decision: Option<ReviewedBackupDecision>,
    admission: Admission,
}

#[derive(Default)]
struct NextAction {
    action: Option<RestoreBackupAction>,
    approval: Option<Approval>,
    fetch: Option<(LocalIdentity, IrohEndpointAddr)>,
}

struct Delivery {
    installed: InstalledRestoreBackup,
    decision: Option<ReviewedBackupDecision>,
    preferences: Option<ExportPreferences>,
}

#[derive(Default)]
struct FoundQueue {
    #[cfg(test)]
    visits: usize,
    #[cfg(test)]
    interrupt_merge_after_import: Option<bool>,
    loaded: bool,
    dirty: std::collections::HashSet<[u8; 32]>,
    // Higher offers which arrived while the journal was occupied. Reconsider
    // them only after finish, not on each new arrival.
    waiting: std::collections::HashSet<[u8; 32]>,
    // Only newly retained responses enter this list. Deferring a preview
    // never requires scanning the encrypted backup backlog.
    alternatives: Vec<[u8; 32]>,
    declined: std::collections::HashSet<[u8; 32]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Admission {
    Automatic,
    Resume,
    Review,
    Merge(InstalledRestoreBackup),
}

struct Candidate {
    key: RestoreCopyKey,
    pending: PendingAccountBackupAdoption,
    admission: Admission,
    review: Option<ReviewedBackupDecision>,
    history: Vec<Vec<u8>>,
}

impl Candidate {
    fn confirmation(&self) -> RestoreBackupSearchStatus {
        RestoreBackupSearchStatus::ConfirmInstall {
            review_token: None,
            holder_account: None,
            holder_name: None,
            version: self.key.version.counter,
            found_at_ms: unix_now_ms_saturating(),
            preview: None,
            newer_known: self
                .review
                .as_ref()
                .and_then(ReviewedBackupDecision::newest_known)
                .filter(|floor| *floor > self.key.version)
                .map(|floor| floor.counter),
        }
    }

    fn matches(&self, approval: &Approval) -> bool {
        self.key == approval.key
            && self.admission == approval.admission
            && match (&self.review, &approval.decision) {
                (Some(current), Some(saved)) => current.same_inputs(saved),
                (None, None) => self.admission == Admission::Resume,
                _ => false,
            }
    }
}

fn decision_error(error: hub_store::AccountBackupAdoptionError) -> ImportError {
    match error {
        hub_store::AccountBackupAdoptionError::Changed => ImportError::Changed,
        hub_store::AccountBackupAdoptionError::Superseded => ImportError::Conflict,
        other => other.into(),
    }
}

fn installed_status(installed: InstalledRestoreBackup) -> RestoreBackupSearchStatus {
    RestoreBackupSearchStatus::Installed {
        key: installed.key,
        version: installed.key.version.counter,
        contacts: installed.contacts,
        contacts_waiting: installed.contacts_waiting,
        contacts_failed: installed.contacts_failed,
        spaces: installed.spaces,
        records_left: installed.records_left,
    }
}

#[derive(Default)]
pub(crate) struct SearchState {
    status: Mutex<Option<RestoreBackupSearchStatus>>,
    contacting: Mutex<Option<(DeviceId, u32)>>,
    synced: std::sync::OnceLock<(DeviceId, u32)>,
    poke: tokio::sync::Notify,
    cancel: Mutex<Option<CancellationToken>>,
    delivery: Mutex<Option<Delivery>>,
    next: Mutex<NextAction>,
    resume: tokio::sync::Notify,
    /// A friend's copy asked for outside a restore, until the person merges or drops it.
    merge: Mutex<merge::MergeOfferSlot>,
    /// R-M1: the ciphertext hashes of copies this build can never adopt (a plaintext it
    /// cannot read, another owner, a conflict): never journaled again, so the search moves on.
    unusable: Mutex<std::collections::BTreeSet<[u8; 32]>>,
    found: Mutex<FoundQueue>,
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

    fn found(&self) -> std::sync::MutexGuard<'_, FoundQueue> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next(&self) -> std::sync::MutexGuard<'_, NextAction> {
        self.next.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn delivery(&self) -> std::sync::MutexGuard<'_, Option<Delivery>> {
        self.delivery.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl HubApp {
    pub(crate) fn keep_found_restore_copy(
        &self,
        owner: AccountId,
        ciphertext_hash: [u8; 32],
        blob: &[u8],
    ) -> Result<Option<hub_store::AccountBackupOffer>, ImportError> {
        let kept = self
            .store()
            .account_backup_adoptions()
            .offer_and_keep(owner, blob)?;
        if kept == hub_store::AccountBackupOffer::HeldConflicting {
            self.store()
                .isolate_restore_conflict(ciphertext_hash, blob)?;
            return Ok(None);
        }
        let mut queue = self.account_restore.search.found();
        if queue.dirty.insert(ciphertext_hash) && kept == hub_store::AccountBackupOffer::HeldChosen
        {
            queue.alternatives.push(ciphertext_hash);
        }
        Ok(Some(kept))
    }

    #[cfg(test)]
    pub(crate) fn has_found_restore_copies_for_test(&self) -> usize {
        self.store().found_restore_hashes().unwrap().len()
    }

    fn installed_restore(&self) -> Result<Option<InstalledRestoreBackup>, ImportError> {
        let Some(identity) = self.store().local_identity()? else {
            return Ok(None);
        };
        self.store()
            .account_backup_adoptions()
            .installed_restore(identity.account_id())
            .map_err(decision_error)
    }

    fn take_found(&self) -> Result<std::collections::HashSet<[u8; 32]>, ImportError> {
        let search = &self.account_restore.search;
        let snapshot = if !search.found().loaded {
            self.store().found_restore_hashes()?
        } else {
            Vec::new()
        };
        let mut queue = search.found();
        queue.loaded = true;
        queue.dirty.extend(snapshot);
        Ok(std::mem::take(&mut queue.dirty))
    }

    /// A higher offer can arrive while a begun row owns the journal. After
    /// finish (or a kill before that wake), promote the newest retained offer
    /// without an unlock. It still needs its own review. Only hashes survive
    /// this pass, so neither the number nor the size of files is a memory cap.
    fn stage_next_branch(&self, installed: InstalledRestoreBackup) -> Result<(), ImportError> {
        let mut newest: Option<RestoreCopyKey> = None;
        let hashes = self.take_found()?;
        for hash in &hashes {
            let blob = match self.store().found_restore_copy(*hash) {
                Ok(Some(blob)) => blob,
                Ok(None) => continue,
                Err(error) => {
                    self.account_restore
                        .search
                        .found()
                        .dirty
                        .extend(hashes.iter().copied());
                    return Err(error.into());
                }
            };
            let Ok(key) = RestoreCopyKey::verify(installed.key.owner, &blob) else {
                continue;
            };
            if key.ciphertext_hash != *hash
                || key == installed.key
                || self.account_restore.search.is_unusable(hash)
                || self.account_restore.search.found().declined.contains(hash)
                || self.store().has_isolated_restore_copy(*hash, &blob)?
            {
                continue;
            }
            match self.store().account_backup_adoptions().restore_branch(key) {
                Ok(Some(RestoreBranchState::Incomplete)) => continue,
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        "restore: retaining a conflicting or unreadable branch"
                    );
                    continue;
                }
            }
            if newest.is_none_or(|held| key.version > held.version) {
                newest = Some(key);
            }
        }
        if let Some(key) = newest {
            self.account_restore.search.found().dirty.extend(hashes);
            if let Some(blob) = self.store().found_restore_copy(key.ciphertext_hash)? {
                self.offer_retrieved_backup_for_restore(&blob)?;
            }
        }
        Ok(())
    }

    /// Ignore the preferences returned by an additive merge. Mark that intent
    /// before import and commit the result and exact retirement in one writer.
    fn merge_branch(
        &self,
        root: &RootVaultSession,
        installed: InstalledRestoreBackup,
        key: RestoreCopyKey,
        blob: &[u8],
    ) -> Result<usize, ImportError> {
        let journal = self.store().account_backup_adoptions();
        let record = |state| {
            journal
                .record_restore_merge(installed.key, blob, state)
                .map_err(decision_error)
        };
        match journal.restore_branch(key).map_err(decision_error)? {
            Some(RestoreBranchState::Complete) => {
                record(RestoreBranchState::Complete)?;
                return Ok(0);
            }
            Some(RestoreBranchState::Merging) => {}
            Some(RestoreBranchState::Incomplete) => record(RestoreBranchState::Merging)?,
            None => {
                self.store()
                    .keep_found_restore_copy(key.ciphertext_hash, blob)?;
                record(RestoreBranchState::Merging)?;
            }
        }
        #[cfg(test)]
        self.interrupt_merge_for_test(false)?;
        let result = self.merge_account_backup(root, blob)?;
        #[cfg(test)]
        self.interrupt_merge_for_test(true)?;
        if result.is_complete() {
            record(RestoreBranchState::Complete)?;
            Ok(0)
        } else {
            record(RestoreBranchState::Incomplete)?;
            Ok(result
                .account_records_left
                .saturating_add(result.lanes_left)
                .max(1))
        }
    }

    #[cfg(test)]
    fn interrupt_merge_for_test(&self, after_import: bool) -> Result<(), ImportError> {
        let mut queue = self.account_restore.search.found();
        if queue.interrupt_merge_after_import == Some(after_import) {
            queue.interrupt_merge_after_import = None;
            return Err(ImportError::Changed);
        }
        Ok(())
    }

    /// One restart snapshot, then only the hashes whose receive actually completed.
    /// An unreadable or incomplete branch cannot discard its neighbours.
    fn merge_found_restore_copies(
        &self,
        root: &RootVaultSession,
        installed: InstalledRestoreBackup,
    ) -> Result<usize, ImportError> {
        let mut failed = None;
        let mut left = 0usize;
        let search = &self.account_restore.search;
        for hash in self.take_found()? {
            if search.is_unusable(&hash) || search.found().declined.contains(&hash) {
                continue;
            }
            #[cfg(test)]
            {
                search.found().visits += 1;
            }
            let result = (|| -> Result<(), ImportError> {
                let Some(blob) = self.store().found_restore_copy(hash)? else {
                    return Ok(());
                };
                let key =
                    RestoreCopyKey::verify(installed.key.owner, &blob).map_err(decision_error)?;
                if key.ciphertext_hash != hash {
                    return Err(ImportError::Changed);
                }
                if key == installed.key {
                    // An incomplete installation intentionally retains its source.
                    return Ok(());
                }
                if key.version.counter > installed.key.version.counter {
                    // Never let a late replacement inherit the previous install's consent.
                    search.found().waiting.insert(hash);
                    return Ok(());
                }
                // A fresh receive or another installation can provide evidence
                // for a retained branch. Incomplete alone never requeues work.
                left = left.saturating_add(self.merge_branch(root, installed, key, &blob)?);
                Ok(())
            })();
            if let Err(error) = result {
                if !never_adoptable(&error) {
                    search.found().dirty.insert(hash);
                }
                tracing::warn!(?error, "restore: retained an unmerged branch");
                failed = Some(error);
            }
        }
        failed.map_or(Ok(left), Err)
    }
}

/// The search window: when it opened, until when it runs (0: closed), whether the person went
/// on without a backup, and whether they chose "Start empty" (#179). Kept in the store.
type SearchWindow = hub_store::RestoreBackupSearchWindow;

/// The window, or `None` when there is none or it cannot be read.
fn read_window(app: &HubApp) -> Option<SearchWindow> {
    match app.store().restore_backup_search_window() {
        Ok(window) => window,
        Err(error) => {
            tracing::warn!(%error, "restore: search window is unreadable");
            None
        }
    }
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
    pub(crate) fn open_restore_backup_search(&self, now_ms: u64) -> bool {
        match self.store().restore_backup_search_window() {
            Ok(Some(_)) => {
                self.account_restore.search.poke.notify_one();
                return true;
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "restore: cannot open an unreadable search window");
                return false;
            }
        }
        let started_empty = self.account_restore.start_empty.requested();
        let located = self
            .account_restore
            .sibling
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|locator| (locator.device_id, locator.device_generation));
        if !write_window(
            self,
            SearchWindow {
                opened_ms: now_ms,
                until_ms: now_ms.saturating_add(SEARCH_WINDOW_MS),
                skipped: false,
                started_empty,
            },
        ) {
            return false;
        }
        self.note_restore_device(located);
        self.arm_restore_history_asks(now_ms, false);
        self.set_search_status(Some(RestoreBackupSearchStatus::Searching {
            until_ms: now_ms.saturating_add(SEARCH_WINDOW_MS),
            foreground: !started_empty,
        }));
        self.account_restore.search.poke.notify_one();
        true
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
        if self.note_restore_attempt(None, true)
            && search
                .synced
                .set((report.peer_device_id, report.peer_device_generation))
                .is_ok()
        {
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
            if !matches!(
                status,
                RestoreBackupSearchStatus::Installed { .. }
                    | RestoreBackupSearchStatus::Ended { .. }
            ) && read_window(self).is_some_and(|window| window.until_ms <= now_ms)
            {
                return Some(
                    self.installed_restore()
                        .ok()
                        .flatten()
                        .map(installed_status)
                        .unwrap_or(RestoreBackupSearchStatus::Ended { installed: false }),
                );
            }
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
        let window = open_window(self, now_ms)?;
        if let Some(status) = journal_status(self) {
            return Some(status);
        }
        Some(RestoreBackupSearchStatus::Searching {
            until_ms: window.until_ms,
            foreground: window_foreground(self, &window, now_ms),
        })
    }

    /// "Continue without backup": the person goes on and the words' root goes; the search keeps
    /// looking, and a copy it finds now waits for the person's confirmation.
    ///
    /// 0.0.3 review U1: whether the choice was saved. A failed save changes nothing -- the
    /// credentials and the status stay -- so the person is told and can choose again, instead
    /// of a restart bringing back the old choice. With no open search there is nothing to save.
    pub fn skip_restore_backup_search(&self) -> bool {
        let window = match self.store().restore_backup_search_window() {
            Ok(Some(window)) if window.until_ms > unix_now_ms_saturating() => window,
            Ok(_) => return true,
            Err(_) => return false,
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
        *self.account_restore.search.next() = NextAction::default();
        self.account_restore.search.resume.notify_one();
        self.set_search_status(Some(journal_status(self).unwrap_or(
            RestoreBackupSearchStatus::Searching {
                until_ms: window.until_ms,
                foreground: false,
            },
        )));
        true
    }

    /// #179: "Start empty" after Ready: an open search stops holding the person. It keeps
    /// looking for offers, and this device's backups stay held back, as before.
    pub(crate) fn background_restore_backup_search(&self) -> bool {
        let window = match self.store().restore_backup_search_window() {
            Ok(Some(w)) if w.until_ms > unix_now_ms_saturating() => w,
            Ok(_) => return true,
            Err(_) => return false,
        };
        if window.started_empty {
            return true;
        }
        if !write_window(
            self,
            SearchWindow {
                started_empty: true,
                ..window
            },
        ) {
            return false;
        }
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
        true
    }

    /// #65: notes the source the person chose with the recovery words for this restore, and
    /// with `settle`, that they went on from the restore step. Only this restore's attempt
    /// row changes, never the window: no fresh start. Whether it was saved (no window: not).
    pub fn note_restore_attempt(
        &self,
        source: Option<hub_store::RestoreAttemptSource>,
        settle: bool,
    ) -> bool {
        let Ok(Some(window)) = self.store().restore_backup_search_window() else {
            return false;
        };
        let Ok(attempt) = self.store().restore_attempt() else {
            return false;
        };
        let before = attempt.filter(|a| a.opened_ms == window.opened_ms);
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

    fn return_to_retained_offer(
        &self,
        key: RestoreCopyKey,
        token: [u8; 32],
    ) -> Result<bool, ImportError> {
        let journal = self.store().account_backup_adoptions();
        let identity = journal
            .restore_identity(key.owner)
            .map_err(decision_error)?;
        let saved = journal
            .selected_decision(identity)
            .map_err(decision_error)?
            .ok_or(ImportError::Changed)?;
        if self.restore_backup_action() != Some(RestoreBackupAction::Review { key, token })
            || !self.restore_backup_review_current(token)
            || RestoreCopyKey::verify(key.owner, saved.pending.blob()).map_err(decision_error)?
                != key
        {
            return Err(ImportError::Changed);
        }
        let Some(previous) = saved.review.filter(ReviewedBackupDecision::deferred_friend) else {
            return Ok(false);
        };
        let search = &self.account_restore.search;
        // All received versions are observed before they enter the queue.
        // Deferring the newest one needs no reads of other encrypted files.
        if self
            .store()
            .own_account_backup_versions()
            .state(key.owner)?
            .signed_floor
            .is_none_or(|floor| floor.version <= key.version)
        {
            return Ok(false);
        }
        let installed = self.installed_restore()?;
        // Inspect the append-only queue without consuming skipped entries
        // or holding its lock while opening files. Later arrivals get their own turn.
        let count = search.found().alternatives.len();
        let queued = (0..count)
            .rev()
            .filter_map(|index| search.found().alternatives.get(index).copied());
        for hash in previous.displaced_friend_offer().into_iter().chain(queued) {
            if hash == key.ciphertext_hash
                || search.is_unusable(&hash)
                || search.found().declined.contains(&hash)
            {
                continue;
            }
            let Some(blob) = self.store().found_restore_copy(hash)? else {
                continue;
            };
            let Ok(other) = RestoreCopyKey::verify(key.owner, &blob) else {
                continue;
            };
            if other.ciphertext_hash != hash
                || other.version <= key.version
                || installed.is_some_and(|done| other.version.counter <= done.key.version.counter)
                || self.store().has_isolated_restore_copy(hash, &blob)?
            {
                continue;
            }
            self.switch_friend_review(&previous, other)?;
            search.found().declined.insert(key.ciphertext_hash);
            *search.next() = NextAction::default();
            self.set_search_status(journal_status(self));
            return Ok(true);
        }
        Ok(false)
    }

    /// "Not now" never ends the search or grants installation consent.
    pub async fn defer_restore_review(
        self: &Arc<Self>,
        key: RestoreCopyKey,
        token: [u8; 32],
    ) -> Result<(), ImportError> {
        if crate::run_store_work(|| self.return_to_retained_offer(key, token))? {
            let identity = self.store().local_identity()?.ok_or(ImportError::Changed)?;
            let candidate = self.restore_candidate(false)?.ok_or(ImportError::Changed)?;
            if candidate.admission != Admission::Review {
                return Err(ImportError::Changed);
            }
            publish_review(self, identity, &candidate, None).await?;
        }
        Ok(())
    }

    /// One admission policy for a direct ask, the grace timer, and restart.
    /// Read-only status projection never stages a decision or binds a new floor.
    fn restore_candidate(&self, prepare: bool) -> Result<Option<Candidate>, ImportError> {
        let Some(identity) = self.store().local_identity()? else {
            return Ok(None);
        };
        let owner = identity.account_id();
        let journal = self.store().account_backup_adoptions();
        let Some(pending) = journal
            .pending_restore_offer(owner)
            .map_err(decision_error)?
        else {
            return Ok(None);
        };
        let key = RestoreCopyKey::verify(owner, pending.blob()).map_err(decision_error)?;
        if self.store().restore_backup_search_window()?.is_none() {
            return Err(ImportError::Changed);
        }
        let installed = self.installed_restore()?;
        if pending.begun() {
            let saved = journal
                .resume_decision(owner)
                .map_err(decision_error)?
                .filter(|saved| saved.pending == pending)
                .ok_or(ImportError::Changed)?;
            if saved
                .review
                .as_ref()
                .is_some_and(|r| r.mode() == BackupDecisionMode::Settings)
            {
                // The file importer owns ordinary Settings work, including history.
                return Ok(None);
            }
            return Ok(Some(Candidate {
                key,
                pending,
                review: saved.review,
                history: saved.history,
                admission: Admission::Resume,
            }));
        }
        let identity = journal.restore_identity(owner).map_err(decision_error)?;
        let selected = journal
            .selected_decision(identity)
            .map_err(decision_error)?;
        if selected.as_ref().is_some_and(|s| s.pending != pending) {
            return Err(ImportError::Changed);
        }
        let (saved, history) =
            selected.map_or_else(|| (None, Vec::new()), |s| (s.review, s.history));
        let prior = saved.as_ref();
        let (source, deferred) = match prior.map(ReviewedBackupDecision::mode) {
            Some(BackupDecisionMode::Restore { source, defer }) => (source, defer),
            Some(BackupDecisionMode::Settings) => return Ok(None),
            None if pending.chosen() => (RestoreAttemptSource::File, false),
            None => (RestoreAttemptSource::Friend, false),
        };
        let mode = BackupDecisionMode::Restore {
            source,
            defer: false,
        };
        let mut intent = prior.map_or(
            BackupDecisionIntent::Current,
            ReviewedBackupDecision::intent,
        );
        let mut settings = prior.map_or_else(
            || {
                if pending.chosen() {
                    BackupSettingsDisposition::KeepLocal
                } else {
                    BackupSettingsDisposition::ApplyReviewed
                }
            },
            ReviewedBackupDecision::settings_disposition,
        );
        let blob = pending.blob();
        let mut review = if prepare {
            self.review_account_backup_decision(blob, &history, mode, intent, settings)?
        } else {
            journal
                .review_decision(owner, blob, &history, mode, intent, settings)
                .map_err(decision_error)?
        };
        let (window, attempt) = review.restore_context();
        let window = window
            .filter(|w| w.until_ms > unix_now_ms_saturating())
            .ok_or(ImportError::Changed)?;
        let state = journal.restore_branch(key).map_err(decision_error)?;
        let below = review
            .newest_known()
            .is_some_and(|floor| floor > key.version);
        let picked_older = prior.is_some_and(|r| {
            r.intent() == BackupDecisionIntent::ConfirmOlder
                && r.newest_known() == review.newest_known()
        });
        let restricted = window.skipped || window.started_empty || deferred;
        // Secondary branches are never an installation. In particular a tie
        // broken by author ordering is not a newer settings backup.
        let branch = installed.filter(|done| {
            !pending.chosen()
                && prior.is_none()
                && (state.is_some()
                    || (!restricted
                        && key.version.counter <= done.key.version.counter
                        && review
                            .newest_known()
                            .is_none_or(|floor| floor.counter <= done.key.version.counter)
                        && review
                            .external_anchor()
                            .is_none_or(|floor| key.version >= floor)))
        });
        let admission = if let Some(done) = branch {
            Admission::Merge(done)
        } else if restricted
            || installed.is_some()
            || (below && !picked_older)
            || attempt.is_some_and(|a| a.settled || a.source.is_some_and(|s| s != source))
        {
            if below {
                intent = BackupDecisionIntent::ConfirmOlder;
                settings = BackupSettingsDisposition::KeepLocal;
            }
            if prepare && (!deferred || prior.is_some_and(|r| r.settings_disposition() != settings))
            {
                // Stage the exact bytes and history, then take a fresh begin
                // snapshot. Skip or a changed floor invalidates the old snapshot.
                let defer = BackupDecisionMode::Restore {
                    source,
                    defer: true,
                };
                let selection = journal
                    .review_decision(owner, blob, &history, defer, intent, settings)
                    .map_err(decision_error)?;
                if !selection.holds_reviewed_copy() {
                    return Err(ImportError::Changed);
                }
                journal
                    .defer_restore_offer(&selection, blob, &history, unix_now_ms_saturating())
                    .map_err(decision_error)?;
                return self.restore_candidate(false);
            }
            if intent != review.intent() || settings != review.settings_disposition() {
                review = journal
                    .review_decision(owner, blob, &history, mode, intent, settings)
                    .map_err(decision_error)?;
            }
            Admission::Review
        } else {
            Admission::Automatic
        };
        if !review.holds_reviewed_copy() {
            return Err(ImportError::Changed);
        }
        Ok(Some(Candidate {
            key,
            pending,
            admission,
            review: Some(review),
            history,
        }))
    }

    /// A token identifies one preview, including the attempt, floors and window.
    /// Keep the actual decision in-process. It is never accepted from the webview.
    fn remember_action(&self, candidate: &Candidate) -> Result<[u8; 32], ImportError> {
        let mut next = self.account_restore.search.next();
        if let Some(saved) = &next.approval
            && candidate.matches(saved)
        {
            return Ok(saved.token);
        }
        let mut token = [0; 32];
        hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut token)
            .map_err(|_| ImportError::Changed)?;
        let key = candidate.key;
        let confirm = candidate.admission == Admission::Review;
        next.action = Some(if confirm {
            RestoreBackupAction::Review { key, token }
        } else {
            RestoreBackupAction::NeedsInstallUnlock { key, token }
        });
        next.approval = Some(Approval {
            key,
            token,
            admission: candidate.admission,
            decision: candidate.review.clone(),
        });
        next.fetch = None;
        Ok(token)
    }

    pub fn restore_backup_action(&self) -> Option<RestoreBackupAction> {
        self.account_restore.search.next().action
    }

    pub fn restore_backup_review_current(&self, token: [u8; 32]) -> bool {
        let Ok(Some(candidate)) = self.restore_candidate(false) else {
            return false;
        };
        self.account_restore
            .search
            .next()
            .approval
            .as_ref()
            .is_some_and(|approval| token == approval.token && candidate.matches(approval))
    }

    /// Whether the account changed under the review the person sees, so a yes to it would be
    /// refused: the search then shows a fresh one.
    fn shown_review_outdated(&self) -> bool {
        matches!(
            self.restore_backup_action(),
            Some(
                RestoreBackupAction::Review { token, .. }
                    | RestoreBackupAction::NeedsInstallUnlock { token, .. }
            ) if !self.restore_backup_review_current(token)
        )
    }

    pub fn install_reviewed_restore_backup(
        &self,
        root: &RootVaultSession,
        token: [u8; 32],
    ) -> Result<bool, ImportError> {
        let approval = {
            let mut next = self.account_restore.search.next();
            if next
                .approval
                .as_ref()
                .is_none_or(|held| held.token != token)
            {
                return Err(ImportError::Changed);
            }
            next.action = None;
            next.approval.take().ok_or(ImportError::Changed)?
        };
        let result = (|| {
            self.account_restore
                .backup_anchor
                .ensure(self.store(), approval.key.owner)?;
            let candidate = self.restore_candidate(false)?.ok_or(ImportError::Changed)?;
            if !candidate.matches(&approval) {
                return Err(ImportError::Changed);
            }
            self.apply_candidate(root, candidate, Some(approval))
                .map(|result| matches!(result, SearchResult::Installed(_)))
        })();
        if let Err(error) = &result {
            self.rest_search(Some(if matches!(error, ImportError::Changed) {
                RestoreBackupAction::Changed
            } else {
                RestoreBackupAction::Failed
            }));
        }
        result
    }

    /// Reschedule a failed pass. A stale review never authorizes this retry.
    pub fn retry_restore_backup_search(&self) {
        self.account_restore.search.resume.notify_one();
    }

    /// Exercise the same classification and publication as a network pass with a local fixture.
    #[cfg(feature = "test-hooks")]
    pub async fn drive_restore_backup_for_test(self: &Arc<Self>) {
        if let Ok(Some(identity)) = self.store().local_identity() {
            drive(self, identity, None).await;
        }
    }

    /// Run the worker with an already open test vault, without binding an endpoint.
    #[cfg(test)]
    pub(crate) fn apply_search_candidate_for_test(
        &self,
        root: &RootVaultSession,
    ) -> Result<bool, ImportError> {
        let Some(candidate) = self.restore_candidate(true)? else {
            return Ok(false);
        };
        self.apply_candidate(root, candidate, None)
            .map(|result| matches!(result, SearchResult::Installed(_)))
    }

    fn apply_candidate(
        &self,
        root: &RootVaultSession,
        candidate: Candidate,
        approval: Option<Approval>,
    ) -> Result<SearchResult, ImportError> {
        let Candidate {
            key,
            pending,
            admission,
            review,
            history,
        } = candidate;
        if root.root().account_id() != key.owner {
            return Err(ImportError::OwnerMismatch);
        }
        let blob = pending.blob();
        let (adoption, decision) = match admission {
            Admission::Merge(done) => {
                let left = self.merge_branch(root, done, key, blob)?;
                self.account_restore
                    .search
                    .found()
                    .dirty
                    .remove(&key.ciphertext_hash);
                let left = left.saturating_add(self.merge_found_restore_copies(root, done)?);
                let mut coverage = done;
                coverage.records_left = coverage.records_left.saturating_add(left);
                self.set_search_status(Some(installed_status(coverage)));
                return Ok(if left == 0 {
                    SearchResult::Merged
                } else {
                    SearchResult::Incomplete
                });
            }
            Admission::Resume => {
                let (adoption, saved) = self.resume_account_backup(root, blob)?;
                if saved != review {
                    return Err(ImportError::Changed);
                }
                (adoption, saved)
            }
            Admission::Automatic if approval.is_none() => {
                let (adoption, decision) =
                    self.adopt_restore_account_backup(root, blob, key.ciphertext_hash)?;
                (adoption, Some(decision))
            }
            Admission::Automatic | Admission::Review => {
                let approval = approval.ok_or(ImportError::Changed)?;
                let decision = approval.decision.ok_or(ImportError::Changed)?;
                let adoption = self.adopt_account_backup_reviewed(
                    root,
                    &decision,
                    blob,
                    &history,
                    approval.admission == Admission::Review,
                )?;
                (adoption, Some(decision))
            }
        };
        let installed = InstalledRestoreBackup {
            key,
            contacts: adoption.contacts,
            contacts_waiting: adoption.contacts_waiting,
            contacts_failed: adoption.contacts_failed,
            spaces: adoption.spaces,
            records_left: adoption
                .account_records_left
                .saturating_add(adoption.lanes_left),
        };
        self.store()
            .account_backup_adoptions()
            .record_restore_install(installed, decision.as_ref(), adoption.is_complete())
            .map_err(decision_error)?;
        if decision.is_none() {
            self.settle_restore_attempt();
        }
        let search = &self.account_restore.search;
        *search.delivery() = Some(Delivery {
            installed,
            decision,
            preferences: adoption.preferences,
        });
        *search.next() = NextAction::default();
        self.refresh_own_devices(key.owner);
        self.note_restored_history(std::collections::BTreeMap::new());
        self.account_restore.clear_credentials();
        self.set_search_status(Some(installed_status(installed)));
        drop(pending);
        // The install and its delivery are committed. Each remaining branch
        // owns its retry and retained bytes, even if the snapshot itself fails.
        if let Err(error) = self.merge_found_restore_copies(root, installed) {
            tracing::warn!(?error, "restore: installed copy has outstanding branches");
        }
        Ok(SearchResult::Installed(key.version.counter))
    }

    /// Publishes the restore locator once more, if a search is open: the person just asked a
    /// friend for something, so a friend may look soon. A no-op otherwise.
    pub fn poke_restore_backup_search(&self) {
        self.account_restore.search.poke.notify_one();
    }

    /// The exact install awaiting delivery, including installations with no preferences.
    pub fn installed_restore_backup(&self) -> Option<InstalledRestoreBackup> {
        self.account_restore
            .search
            .delivery()
            .as_ref()
            .map(|d| d.installed)
    }

    /// Match the delivery to the resumed decision before exposing any preferences.
    pub fn restore_delivery_matches(
        &self,
        key: RestoreCopyKey,
        review: Option<&ReviewedBackupDecision>,
    ) -> bool {
        self.account_restore
            .search
            .delivery()
            .as_ref()
            .is_some_and(|held| held.installed.key == key && held.decision.as_ref() == review)
    }

    pub fn restore_backup_preferences(&self) -> Option<([u8; 32], ExportPreferences)> {
        let delivery = self.account_restore.search.delivery();
        let held = delivery.as_ref()?;
        Some((
            held.installed.key.ciphertext_hash,
            held.preferences.clone()?,
        ))
    }

    pub fn finish_installed_restore_backup(
        &self,
        key: RestoreCopyKey,
    ) -> Result<bool, ImportError> {
        let decision = {
            let delivery = self.account_restore.search.delivery();
            let Some(held) = delivery.as_ref().filter(|held| held.installed.key == key) else {
                return Ok(false);
            };
            held.decision.clone()
        };
        match decision {
            Some(decision) => self.finish_account_backup_reviewed(&decision),
            None => self.finish_account_backup_adoption(key.ciphertext_hash),
        }
    }

    pub(crate) fn forget_restore_backup_preferences(
        &self,
        decision: Option<&ReviewedBackupDecision>,
    ) {
        let search = &self.account_restore.search;
        let mut delivery = search.delivery();
        if delivery
            .as_ref()
            .is_some_and(|held| held.decision.as_ref() == decision)
        {
            *delivery = None;
            drop(delivery);
            let mut queue = search.found();
            let waiting = std::mem::take(&mut queue.waiting);
            queue.dirty.extend(waiting);
            search.resume.notify_one();
        }
    }

    fn close_restore_backup_search(&self, status: RestoreBackupSearchStatus) -> bool {
        let Ok(Some(window)) = self.store().restore_backup_search_window() else {
            return false;
        };
        if !write_window(
            self,
            SearchWindow {
                until_ms: 0,
                ..window
            },
        ) {
            return false;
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
        *self.account_restore.search.next() = NextAction::default();
        self.set_search_status(Some(status));
        true
    }

    fn set_search_status(&self, status: Option<RestoreBackupSearchStatus>) {
        let status = if matches!(
            status,
            Some(RestoreBackupSearchStatus::Found { .. } | RestoreBackupSearchStatus::NeedsUnlock)
        ) && (matches!(
            self.restore_backup_action(),
            Some(RestoreBackupAction::Review { .. })
        ) || read_window(self).is_some_and(|window| window.skipped))
        {
            journal_status(self).or(status)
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

/// One publication of a search of `app` that continues no locator, as after a restart: the
/// generation it was sealed at.
#[cfg(test)]
pub(crate) async fn publish_first_for_test(
    app: &Arc<HubApp>,
    registry: Arc<dyn hub_net::short_code_registry::ShortCodeRegistry>,
    endpoint: IrohEndpoint,
    secrets: Arc<RestoreRendezvousSecrets>,
    device: Arc<hub_crypto::DeviceKeyBundle>,
) -> Option<u32> {
    let identity = app.store().local_identity().ok()??;
    let prepared = PreparedRestoreBackupSearch::new(identity, secrets)?;
    let mut search = Search {
        registry: Some(registry),
        endpoint,
        mode: EndpointMode::LocalOnly,
        identity,
        device,
        seal: prepared.floor,
        prepared,
    };
    search.publish(&Arc::downgrade(app)).await?;
    Some(search.seal)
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
    ///
    /// The words phase moves the account past the generation it read, but it may end before its
    /// read answers, or the read may fail. The first publication of this process that continues
    /// no locator then does it with what it reads, so the account never goes on in an epoch
    /// whose grants were given out before the restore.
    async fn publish(&mut self, app: &Weak<HubApp>) -> Option<Instant> {
        let registry = self.registry.as_ref()?;
        let store = app.upgrade()?.store().restore_seal_generation().ok()?;
        let floor = self.seal;
        let first = app
            .upgrade()?
            .restore_locator_seal(self.identity.account_id())
            .is_none();
        let seen = std::sync::atomic::AtomicU32::new(0);
        let choose = |read: u32| {
            seen.store(read, std::sync::atomic::Ordering::SeqCst);
            search_seal_generation(read.max(floor), store)
        };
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
            if first {
                friends::continue_after_words_restore(
                    &app,
                    Some(seen.load(std::sync::atomic::Ordering::SeqCst)),
                );
            }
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
pub(super) const RETRIEVE_RETRY_DELAYS: [Duration; 2] =
    [Duration::from_secs(3), Duration::from_secs(10)];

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchResult {
    Installed(u64),
    Merged,
    Incomplete,
    Review,
    NeedsInstallUnlock,
    Changed,
    Failed,
    Empty,
}

impl HubApp {
    fn rest_search(&self, action: Option<RestoreBackupAction>) {
        let search = &self.account_restore.search;
        *search.next() = NextAction {
            action,
            ..Default::default()
        };
        // A failed pass (or an empty answer from one holder) says nothing
        // about an offer another holder may already have committed.
        let status = match self.store().restore_backup_search_window() {
            Ok(Some(window)) if window.until_ms > unix_now_ms_saturating() => journal_status(self),
            Ok(_) => self
                .installed_restore()
                .ok()
                .flatten()
                .map(installed_status),
            Err(_) => return self.set_search_status(self.restore_backup_search_status()),
        };
        self.set_search_status(Some(
            status.unwrap_or(RestoreBackupSearchStatus::Ended { installed: false }),
        ));
    }

    fn needs_fetch(&self, identity: LocalIdentity, target: AccountId, address: IrohEndpointAddr) {
        let mut next = self.account_restore.search.next();
        if next.approval.is_some() {
            return;
        }
        next.action = Some(RestoreBackupAction::NeedsFetchUnlock { target });
        next.fetch = Some((identity, address));
        drop(next);
        self.set_search_status(Some(RestoreBackupSearchStatus::NeedsUnlock));
    }

    #[cfg(test)]
    pub(crate) async fn retry_from_holder_for_test(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        holder: AccountId,
        address: IrohEndpointAddr,
    ) -> RestoreBackupAskOutcome {
        self.needs_fetch(
            self.store().local_identity().unwrap().unwrap(),
            holder,
            address,
        );
        self.retry_restore_backup_fetch(endpoint, holder)
            .await
            .unwrap()
    }

    /// Retry only the original fetch, with the unlocked session. Any installation
    /// still goes through classification, including Skip and late-setting review.
    pub async fn retry_restore_backup_fetch(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        target: AccountId,
    ) -> Result<RestoreBackupAskOutcome, ImportError> {
        let (identity, address) = {
            let mut next = self.account_restore.search.next();
            if next.action != Some(RestoreBackupAction::NeedsFetchUnlock { target }) {
                return Err(ImportError::Changed);
            }
            next.action = None;
            next.fetch.take().ok_or(ImportError::Changed)?
        };
        if self.store().local_identity()? != Some(identity)
            || self
                .store()
                .restore_backup_search_window()?
                .is_none_or(|w| w.until_ms <= unix_now_ms_saturating())
        {
            return Err(ImportError::Changed);
        }
        match retrieve(
            Arc::clone(self),
            endpoint.clone(),
            identity,
            address.clone(),
        )
        .await
        {
            None => {
                self.needs_fetch(identity, target, address);
                Ok(RestoreBackupAskOutcome::NeedsUnlock)
            }
            Some(RetrieveOutcome::Copies { keys, .. }) => {
                Ok(drive_requested(self, identity, target, &keys).await)
            }
            Some(outcome) => {
                self.rest_search(None);
                Ok(if outcome == RetrieveOutcome::Failed {
                    RestoreBackupAskOutcome::Unreachable
                } else {
                    RestoreBackupAskOutcome::NoCopy
                })
            }
        }
    }
}

fn direct_result(result: SearchResult) -> RestoreBackupAskOutcome {
    match result {
        SearchResult::Installed(_) | SearchResult::Merged => RestoreBackupAskOutcome::Installed,
        SearchResult::Incomplete => RestoreBackupAskOutcome::Incomplete,
        SearchResult::Review => RestoreBackupAskOutcome::NeedsConfirm,
        SearchResult::NeedsInstallUnlock => RestoreBackupAskOutcome::NeedsUnlock,
        SearchResult::Changed | SearchResult::Failed => RestoreBackupAskOutcome::Unreachable,
        SearchResult::Empty => RestoreBackupAskOutcome::NoCopy,
    }
}

#[derive(Clone, Copy)]
struct HolderResponse<'a> {
    holder: AccountId,
    keys: &'a [RestoreCopyKey],
    requested: bool,
}

async fn drive_requested(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    holder: AccountId,
    keys: &[RestoreCopyKey],
) -> RestoreBackupAskOutcome {
    let response = HolderResponse {
        holder,
        keys,
        requested: true,
    };
    direct_result(drive(app, identity, Some(response)).await)
}

impl HubApp {
    fn live_restore_copy(&self, key: RestoreCopyKey) -> Result<Vec<u8>, ImportError> {
        if self
            .account_restore
            .search
            .is_unusable(&key.ciphertext_hash)
        {
            return Err(ImportError::Changed);
        }
        let blob = self
            .store()
            .found_restore_copy(key.ciphertext_hash)?
            .ok_or(ImportError::Changed)?;
        if self
            .store()
            .has_isolated_restore_copy(key.ciphertext_hash, &blob)?
            || RestoreCopyKey::verify(key.owner, &blob).map_err(decision_error)? != key
        {
            return Err(ImportError::Changed);
        }
        Ok(blob)
    }

    /// A direct ask may replace only another deferred friend preview. A
    /// settings import, begun work, a file or an automatic winner keeps its turn.
    fn select_requested_copy(
        &self,
        key: RestoreCopyKey,
        installed: Option<InstalledRestoreBackup>,
    ) -> Result<Option<InstalledRestoreBackup>, ImportError> {
        if self
            .account_restore
            .search
            .is_unusable(&key.ciphertext_hash)
        {
            return Err(ImportError::Changed);
        }
        let journal = self.store().account_backup_adoptions();
        let Some(pending) = journal
            .pending_restore_offer(key.owner)
            .map_err(decision_error)?
        else {
            return Ok(None);
        };
        if pending.begun() {
            return Ok(None);
        }
        let identity = journal
            .restore_identity(key.owner)
            .map_err(decision_error)?;
        let selected = journal
            .selected_decision(identity)
            .map_err(decision_error)?;
        let previous = selected
            .as_ref()
            .and_then(|selection| selection.review.as_ref());
        if previous.map_or(pending.chosen(), |review| !review.deferred_friend()) {
            return Ok(None);
        }
        if let Some(done) = installed.filter(|done| key.version.counter <= done.key.version.counter)
        {
            return Ok(Some(done));
        }
        let Some(previous) = previous else {
            return Ok(None);
        };
        if RestoreCopyKey::verify(key.owner, pending.blob()).map_err(decision_error)? != key {
            self.switch_friend_review(previous, key)?;
        }
        Ok(None)
    }

    fn switch_friend_review(
        &self,
        previous: &ReviewedBackupDecision,
        key: RestoreCopyKey,
    ) -> Result<(), ImportError> {
        let blob = self.live_restore_copy(key)?;
        let mode = BackupDecisionMode::Restore {
            source: RestoreAttemptSource::Friend,
            defer: true,
        };
        let review = self.review_backup_file(&blob, &[], mode)?;
        self.store()
            .account_backup_adoptions()
            .request_restore_offer(previous, &review, &blob, unix_now_ms_saturating())
            .map_err(decision_error)?;
        Ok(())
    }

    /// A fresh request can repair either slot without taking ownership of the
    /// settings journal. Recompute any outstanding preview after the writes.
    fn merge_requested_copies(
        &self,
        root: &RootVaultSession,
        done: InstalledRestoreBackup,
        keys: &[RestoreCopyKey],
    ) -> Result<SearchResult, ImportError> {
        let journal = self.store().account_backup_adoptions();
        let identity = journal
            .restore_identity(done.key.owner)
            .map_err(decision_error)?;
        let selected = journal
            .selected_decision(identity)
            .map_err(decision_error)?;
        let mut left = 0usize;
        for &key in keys {
            let blob = self.live_restore_copy(key)?;
            if let Some(review) = selected.as_ref().and_then(|row| row.review.as_ref())
                && review.ciphertext_hash() == key.ciphertext_hash
            {
                journal
                    .begin_requested_merge(done.key, &blob, review)
                    .map_err(decision_error)?;
                let mut next = self.account_restore.search.next();
                if next.approval.as_ref().is_some_and(|saved| saved.key == key) {
                    *next = NextAction::default();
                }
            }
            left = left.saturating_add(self.merge_branch(root, done, key, &blob)?);
            self.account_restore
                .search
                .found()
                .dirty
                .remove(&key.ciphertext_hash);
        }
        let mut coverage = done;
        coverage.records_left = coverage.records_left.saturating_add(left);
        self.set_search_status(Some(installed_status(coverage)));
        Ok(if left == 0 {
            SearchResult::Merged
        } else {
            SearchResult::Incomplete
        })
    }
}

async fn drive(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    response: Option<HolderResponse<'_>>,
) -> SearchResult {
    match drive_once(app, identity, response).await {
        Ok(result) => result,
        Err(error) => {
            tracing::warn!(?error, "restore: could not complete the found copy");
            if matches!(error, ImportError::Changed) {
                app.rest_search(Some(RestoreBackupAction::Changed));
                SearchResult::Changed
            } else {
                app.rest_search(Some(RestoreBackupAction::Failed));
                SearchResult::Failed
            }
        }
    }
}

async fn drive_once(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    response: Option<HolderResponse<'_>>,
) -> Result<SearchResult, ImportError> {
    if app.store().local_identity()? != Some(identity)
        || app
            .store()
            .restore_backup_search_window()?
            .is_none_or(|w| w.until_ms <= unix_now_ms_saturating())
    {
        return Err(ImportError::Changed);
    }
    let installed = app.installed_restore()?;
    let mut merged = None;
    if let Some(answer) = response.filter(|r| r.requested) {
        let Some(&key) = answer.keys.iter().max_by_key(|key| key.version) else {
            return Ok(SearchResult::Empty);
        };
        if let Some(done) = crate::run_store_work(|| app.select_requested_copy(key, installed))? {
            let Some(root) = SearchRoot::open(app, identity).await else {
                return Err(ImportError::WaitingForUnlock);
            };
            let result = crate::run_store_work(|| {
                app.merge_requested_copies(root.session(), done, answer.keys)
            });
            root.release();
            merged = Some(result?);
        }
    }
    let candidate = crate::run_store_work(|| {
        if !response.is_some_and(|r| r.requested)
            && let Some(done) = installed
            && app.pending_account_backup_adoption()?.is_none()
        {
            app.stage_next_branch(done)?;
        }
        app.restore_candidate(true)
    })?;
    let Some(candidate) = candidate else {
        if let Some(result) = merged {
            return Ok(result);
        }
        if let Some(installed) = installed {
            app.set_search_status(Some(installed_status(installed)));
            return Ok(SearchResult::Empty);
        }
        if response.is_some()
            || matches!(
                app.restore_backup_search_status(),
                Some(
                    RestoreBackupSearchStatus::Found { .. }
                        | RestoreBackupSearchStatus::Asking { .. }
                )
            )
        {
            app.rest_search(None);
        }
        return Ok(SearchResult::Empty);
    };
    let key = candidate.key;
    if let Some(result) = merged
        && candidate.admission != Admission::Review
    {
        return Ok(result);
    }
    let holder = response.filter(|r| r.keys.contains(&key)).map(|r| r.holder);
    if let Admission::Merge(done) = candidate.admission
        // A completed primary says nothing about the other slot in this answer.
        && response.is_none_or(|answer| answer.keys.len() == 1)
        && let Some(state @ RestoreBranchState::Complete) = app
            .store()
            .account_backup_adoptions()
            .restore_branch(key)
            .map_err(decision_error)?
    {
        // A settled duplicate needs neither another import nor an unlock.
        app.store()
            .account_backup_adoptions()
            .record_restore_merge(done.key, candidate.pending.blob(), state)
            .map_err(decision_error)?;
        app.account_restore
            .search
            .found()
            .dirty
            .remove(&key.ciphertext_hash);
        app.set_search_status(Some(installed_status(done)));
        return Ok(SearchResult::Merged);
    }
    if candidate.admission == Admission::Review {
        publish_review(app, identity, &candidate, holder).await?;
        return Ok(merged.unwrap_or(SearchResult::Review));
    }
    if candidate.admission == Admission::Resume
        && let Some(done) = app
            .installed_restore_backup()
            .filter(|done| done.key == key)
    {
        // The install already awaits delivery. It must never be replayed
        // merely because another holder answered before the acknowledgement.
        app.set_search_status(Some(installed_status(done)));
        return Ok(SearchResult::Merged);
    }
    let Some(root) = SearchRoot::open(app, identity).await else {
        app.remember_action(&candidate)?;
        app.set_search_status(Some(RestoreBackupSearchStatus::NeedsUnlock));
        return Ok(SearchResult::NeedsInstallUnlock);
    };
    let result = crate::run_store_work(|| {
        let retire = candidate.admission == Admission::Automatic && !candidate.pending.chosen();
        let result = app.apply_candidate(root.session(), candidate, None);
        match result {
            Ok(result) => Ok(result),
            Err(error) => {
                if retire && never_adoptable(&error) {
                    let journal = app.store().account_backup_adoptions();
                    if let Some(held) = journal.pending(key.owner)?
                        && held.ciphertext_hash == key.ciphertext_hash
                        && journal.retire_unusable_offer(key.owner, held.blob())?
                    {
                        app.account_restore
                            .search
                            .mark_unusable(key.ciphertext_hash);
                    }
                }
                Err(error)
            }
        }
    });
    root.release();
    result
}

/// Replay only staged history belonging to a begun import. An offer, a finished import
/// or unrelated 0.0.3 parts must not require a root unlock or stall the restore's asks.
pub(crate) async fn restore_history(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: &Arc<hub_crypto::DeviceKeyBundle>,
) -> Option<Instant> {
    if app.store().has_staged_backup_history().unwrap_or(false) {
        let matching = crate::run_store_work(|| {
            let Some(pending) = app.pending_account_backup_adoption()?.filter(|p| p.begun()) else {
                return Ok(false);
            };
            app.has_matching_staged_backup_history(identity.account_id(), pending.blob())
        });
        let imported = match matching {
            Ok(false) => Ok(()),
            Ok(true) => {
                let root = SearchRoot::open(app, identity).await?;
                let result = app
                    .import_staged_backup_history(root.session(), device)
                    .await;
                root.release();
                result.map(|_| ())
            }
            Err(error) => Err(error),
        };
        // The selection can change between the signed check and replay.
        if let Err(error) = imported
            && !matches!(error, ImportError::Changed)
        {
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
fn retrieve_found_copy(outcome: &RetrieveOutcome, pending: Option<u64>) -> bool {
    match outcome {
        RetrieveOutcome::Copies { journaled, .. } => *journaled || pending.is_some(),
        RetrieveOutcome::NotHeld | RetrieveOutcome::OwnCopy | RetrieveOutcome::Failed => false,
    }
}

fn pending_version(app: &HubApp) -> Option<u64> {
    app.pending_account_backup_adoption()
        .ok()
        .flatten()
        .map(|pending| pending.backup_version.counter)
}

/// Read-only projection. The worker persists any required review before
/// publishing its token, including after a process restart.
fn journal_status(app: &HubApp) -> Option<RestoreBackupSearchStatus> {
    match app.restore_candidate(false) {
        Ok(Some(candidate)) => Some(match candidate.admission {
            Admission::Review => candidate.confirmation(),
            Admission::Merge(done) => installed_status(done),
            Admission::Automatic | Admission::Resume => RestoreBackupSearchStatus::Found {
                version: candidate.key.version.counter,
            },
        }),
        Ok(None) => app.installed_restore().ok().flatten().map(installed_status),
        // A torn read during replacement is not evidence of exhaustion.
        Err(_) => app
            .installed_restore()
            .ok()
            .flatten()
            .map(installed_status)
            .or_else(|| {
                let now = unix_now_ms_saturating();
                open_window(app, now).map(|window| RestoreBackupSearchStatus::Searching {
                    until_ms: window.until_ms,
                    foreground: window_foreground(app, &window, now),
                })
            }),
    }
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

async fn publish_review(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    candidate: &Candidate,
    holder: Option<AccountId>,
) -> Result<(), ImportError> {
    let mut status = candidate.confirmation();
    let preview = preview(app, identity, candidate.pending.blob()).await;
    let token = app.remember_action(candidate)?;
    if !app.restore_backup_review_current(token) {
        return Err(ImportError::Changed);
    }
    if let RestoreBackupSearchStatus::ConfirmInstall {
        holder_account,
        holder_name: name,
        preview: contents,
        review_token,
        ..
    } = &mut status
    {
        *holder_account = holder;
        *name = holder.and_then(|id| holder_name(app, identity, id));
        *contents = preview;
        *review_token = Some(token);
    }
    app.set_search_status(Some(status));
    Ok(())
}

/// #64: what the journal's copy holds, read under the account root; `None` when the root does
/// not open without the person or the copy does not read.
async fn preview(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    blob: &[u8],
) -> Option<RestoreBackupPreview> {
    let root = SearchRoot::open(app, identity).await?;
    let read = (|| {
        let plaintext = root.session().open_account_backup(blob).ok()?;
        let snapshot: hub_core::account_state_export::AccountStateExport =
            hub_core::codec::decode_canonical_body(&plaintext).ok()?;
        let spaces = snapshot
            .spaces
            .as_slice()
            .iter()
            .map(|space| space.room_id)
            .collect::<std::collections::HashSet<_>>()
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
    /// account's backup over `endpoint`. The same admission and settings
    /// rules apply. Outside an open search the person reviews an additive merge.
    pub async fn ask_friend_for_restore_backup(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        holder: AccountId,
        holder_name: Option<String>,
    ) -> RestoreBackupAskOutcome {
        let Some(identity) = self.store().local_identity().ok().flatten() else {
            return RestoreBackupAskOutcome::NoCopy;
        };
        let Ok(window) = self.store().restore_backup_search_window() else {
            self.rest_search(Some(RestoreBackupAction::Failed));
            return RestoreBackupAskOutcome::Unreachable;
        };
        if identity.kind() != hub_store::LocalIdentityKind::Restored
            || window.is_none_or(|w| w.until_ms <= unix_now_ms_saturating())
        {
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
            match retrieve(
                Arc::clone(self),
                endpoint.clone(),
                identity,
                address.clone(),
            )
            .await
            {
                None => {
                    self.needs_fetch(identity, holder, address);
                    return RestoreBackupAskOutcome::NeedsUnlock;
                }
                Some(RetrieveOutcome::Copies { keys, .. }) => {
                    return drive_requested(self, identity, holder, &keys).await;
                }
                Some(RetrieveOutcome::NotHeld | RetrieveOutcome::OwnCopy) => {
                    outcome = RestoreBackupAskOutcome::NoCopy;
                }
                Some(RetrieveOutcome::Failed) => {}
            }
        }
        self.rest_search(
            (outcome == RestoreBackupAskOutcome::Unreachable)
                .then_some(RestoreBackupAction::Failed),
        );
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
        app.note_restore_device(Some(key));
        let _ = app.publish_state_invalidation(
            account,
            [crate::StateInvalidationScope::AccountProjection],
        );
        tracing::info!(device = ?key.0, "restore: asking an own device for the backup");
        let Some(outcome) = retrieve(
            Arc::clone(app),
            search.endpoint.clone(),
            identity,
            address.clone(),
        )
        .await
        else {
            app.needs_fetch(identity, account, address);
            return;
        };
        if retrieve_found_copy(&outcome, pending_version(app)) {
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
    let installed = app
        .upgrade()
        .and_then(|live| live.installed_restore().ok().flatten());
    // The normal endpoint is up now. Before advertising to friends or
    // draining offers, try the sibling locator and the other active devices.
    // A rebind must not fetch the same backup again after adoption.
    if let Some(live) = app.upgrade() {
        if pending_version(&live).is_none()
            && matches!(
                live.restore_backup_search_status(),
                Some(RestoreBackupSearchStatus::Searching { .. })
            )
            && installed.is_none()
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
    // Replay a begun decision explicitly. A pending selection uses exactly
    // the same classification as a live offer and a direct ask.
    let mut retry = RETRIEVE_RETRY_DELAYS.iter();
    let mut grace = None;
    if let Some(app) = app.upgrade() {
        let Some(result) = or_cancel(&cancel, drive(&app, search.identity, None)).await else {
            return;
        };
        if matches!(result, SearchResult::Failed | SearchResult::Changed) {
            grace = retry.next().map(|delay| Instant::now() + *delay);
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
                    app.installed_restore().ok().flatten().map(|done| done.key.version.counter),
                );
                if crate::run_store_work(|| app.shown_review_outdated()) {
                    grace.get_or_insert(Instant::now());
                }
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
                    (retrieve(app, endpoint, identity, candidate.clone()).await, holder, candidate)
                });
                slots.take(RetrieveKind::Direct);
                kinds.insert(task.id(), RetrieveKind::Direct);
            }
            () = tokio::time::sleep_until(deadline) => {
                if let Some(app) = app.upgrade() {
                    tracing::info!("restore: the backup search ended at its deadline");
                    let installed = app.installed_restore().ok().flatten();
                    app.close_restore_backup_search(installed.map(installed_status).unwrap_or(
                        RestoreBackupSearchStatus::Ended { installed: false }));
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
                if let Some(version) = search.prepared.handler.newest_backup()
                    && let Err(error) = app.account_restore.backup_anchor
                        .raise(app.store(), search.identity.account_id(), version)
                {
                    tracing::warn!(?error, "restore: cannot durably record the grant floor");
                    search.prepared.handler.release(holder);
                    app.rest_search(Some(RestoreBackupAction::Failed));
                    continue;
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
                    let outcome = retrieve(app, endpoint, identity, candidate.clone()).await;
                    drop(retrieved);
                    (outcome, holder, candidate)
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
                    Some((None, holder, candidate)) => {
                        search.prepared.handler.release(holder);
                        app.needs_fetch(search.identity, holder, candidate);
                    }
                    Some((Some(RetrieveOutcome::Copies { keys, journaled }), holder, _)) =>
                    {
                        if journaled || found_from.is_none() {
                            found_from = Some((holder, keys));
                        }
                        if let Some(status @ RestoreBackupSearchStatus::Found { .. }) = journal_status(&app)
                            && app.installed_restore_backup().is_none()
                        {
                            app.set_search_status(Some(status));
                        }
                        retry = RETRIEVE_RETRY_DELAYS.iter();
                        grace.get_or_insert(Instant::now() + INSTALL_GRACE);
                    }
                    Some((Some(_), holder, _)) => {
                        search.prepared.handler.release(holder);
                        if retrieves.is_empty() && grace.is_none() && pending_version(&app).is_none()
                            && matches!(app.restore_backup_search_status(), Some(RestoreBackupSearchStatus::Found { .. }))
                        {
                            app.rest_search(None);
                        }
                    }
                    _ => {}
                }
            }
            () = async {
                match app.upgrade() {
                    Some(app) => app.account_restore.search.resume.notified().await,
                    None => std::future::pending().await,
                }
            } => {
                retry = RETRIEVE_RETRY_DELAYS.iter();
                grace = Some(Instant::now());
            }
            () = sleep_until(grace) => {
                grace = None;
                let Some(app) = app.upgrade() else { break };
                let response = found_from.as_ref().map(|(holder, keys)| HolderResponse {
                    holder: *holder, keys, requested: false,
                });
                let Some(result) = or_cancel(&cancel, drive(&app, search.identity, response)).await
                else { break };
                match result {
                    SearchResult::Installed(_) | SearchResult::Merged | SearchResult::Incomplete => {
                        found_from = None;
                        ask_friends_at = Some(Instant::now());
                    }
                    SearchResult::Failed | SearchResult::Changed => {
                        grace = retry.next().map(|delay| Instant::now() + *delay);
                    }
                    _ => {}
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
    fn a_rebind_never_infers_an_install_from_a_seal_or_merge() {
        let (_dir, app, _, _) = journaled_search();
        let held = app.pending_account_backup_adoption().unwrap().unwrap();
        let owner = app.store().local_identity().unwrap().unwrap().account_id();
        app.store()
            .own_account_backup_versions()
            .observe_adopted(owner, held.backup_version)
            .unwrap();
        assert_eq!(app.installed_restore().unwrap(), None);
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
                !retrieve_found_copy(&outcome, Some(3)),
                "{outcome:?} counted as a copy found from this holder"
            );
            assert!(!retrieve_found_copy(&outcome, None), "{outcome:?}");
        }
        let copies = |journaled| RetrieveOutcome::Copies {
            keys: Vec::new(),
            journaled,
        };
        assert!(retrieve_found_copy(&copies(true), None));
        assert!(retrieve_found_copy(&copies(true), Some(3)));
        assert!(retrieve_found_copy(&copies(false), Some(3)));
        assert!(!retrieve_found_copy(&copies(false), None));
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
        assert!(app.open_restore_backup_search(unix_now_ms_saturating()));
        assert_eq!(drive(&app, identity, None).await, SearchResult::Failed);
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
        assert_eq!(
            drive(&app, identity, None).await,
            SearchResult::Installed(version)
        );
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
        let (entered, release) = crate::account_state_import::pause_restore_adoption_at_begin(
            Some(identity.account_id()),
        );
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
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                1,
            )
            .unwrap();
        assert!(app.apply_search_candidate_for_test(&root).unwrap());
        let backup_b = app
            .export_account_state(Some(&root), preferences("light"), &mut OsEntropy)
            .unwrap();
        assert!(
            !app.offer_retrieved_backup_for_restore(backup_b.bytes())
                .unwrap()
        );
        assert!(!app.finish_account_backup_adoption(hash_a).unwrap());
        let installed = app.installed_restore_backup().unwrap();
        let mut wrong = installed.key;
        wrong.ciphertext_hash = [2; 32];
        assert!(!app.finish_installed_restore_backup(wrong).unwrap());
        let (hash, prefs) = app.restore_backup_preferences().unwrap();
        assert_eq!(hash, hash_a);
        assert_eq!(prefs.theme.as_str(), "dark");
        assert!(app.finish_installed_restore_backup(installed.key).unwrap());
        assert!(app.restore_backup_preferences().is_none());
        assert!(app.pending_account_backup_adoption().unwrap().is_none());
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
            .raise(
                app.store(),
                app.store().local_identity().unwrap().unwrap().account_id(),
                newer,
            )
            .unwrap();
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
            .raise(
                app.store(),
                app.store().local_identity().unwrap().unwrap().account_id(),
                pending,
            )
            .unwrap();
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

    /// A change to the account outdates the review the person sees. The search shows a fresh one
    /// by itself, so the yes they give later still counts.
    #[tokio::test]
    async fn a_waiting_review_is_refreshed_when_the_account_changes() {
        let (_directory, app, secrets, password) = journaled_search();
        app.skip_restore_backup_search();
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
        let cancel = CancellationToken::new();
        let running = tokio::spawn(run(Arc::downgrade(&app), search, cancel.clone()));
        let current_review = || async {
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if let Some(RestoreBackupSearchStatus::ConfirmInstall {
                        review_token: Some(token),
                        ..
                    }) = app.restore_backup_search_status()
                        && app.restore_backup_review_current(token)
                    {
                        return token;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
        };
        let mut shown = current_review()
            .await
            .expect("the copy waits for the person");
        // More than once: the skip above left the search one wake-up of its own.
        for name in ["First", "Second", "Third"] {
            app.profile_authoring()
                .set(
                    &node.shared_signing_device(),
                    crate::ProfileUpdate {
                        display_name: hub_core::bounded::BoundedString::new(name.to_owned())
                            .unwrap(),
                        about: None,
                        status: None,
                        avatar: crate::ProfileAvatarUpdate::Remove,
                        banner: crate::ProfileBannerUpdate::Remove,
                        automated: None,
                    },
                    unix_now_ms_saturating(),
                )
                .unwrap();
            assert!(!app.restore_backup_review_current(shown));
            shown = current_review().await.expect("a fresh review is shown");
        }
        cancel.cancel();
        running.await.unwrap();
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

    /// Skip keeps the search open until the deadline closes it.
    #[test]
    fn the_search_window_stays_open_after_skip_until_the_deadline() {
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
        assert!(
            app.close_restore_backup_search(RestoreBackupSearchStatus::Ended { installed: false })
        );
        assert_eq!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Ended { installed: false })
        );
        assert!(task.is_cancelled(), "no more renewals");
        assert!(open_window(&app, now).is_none());
        assert_eq!(restored_at_ms(&app), Some(now));
    }

    /// #179: "Start empty" stops the search holding the person, before or after Ready, but it
    /// stays open. A late copy still requires review and no fresh start is recorded.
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
        assert!(app.start_account_restore_empty());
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
        assert_eq!(journal_status(&app), None);

        // Chosen before Ready: the search opens in the background.
        let other = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(other.path())).unwrap();
        assert!(app.start_account_restore_empty());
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
