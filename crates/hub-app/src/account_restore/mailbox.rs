//! Explicit restore owners gather bounded encrypted records from configured
//! services. Partial/unreachable sources remain observations, never authority.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use crate::mailbox::restore::{
    RecoveryCandidate, RecoveryDownload, RecoveryDownloadError, download_recovery,
};
use hub_core::{mailbox::ids::StoreId, sibling_locator::SiblingLocatorRecoveryHead};
use hub_store::RestoreDecisionIdentity;
use hub_viewbase::{ValidatedGovernanceClosure, ValidatedMailboxAuthority};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Weak,
};

/// Complete candidates and scoped uncertainty from one finite restore pass.
pub(super) struct GatheredMailboxRecovery {
    /// Exact sources to use again in this pass's final read.
    pub(super) stores: Vec<StoreId>,
    /// Fully opened records; publisher checks still need the gathered union.
    pub(super) candidates: Vec<RecoveryCandidate>,
    /// Every partial or unreachable selected source in this finite pass.
    pub(super) issues: Vec<RecoverySourceIssue>,
}

/// A source can remain incomplete independently of every other configured source.
pub(super) enum RecoverySourceIssue {
    /// No mailbox was configured for this pass.
    NoSources,
    /// The original candidate still needs another finite download opportunity.
    Pending(StoreId),
    /// This source failed independently; other sources were still attempted.
    Unavailable(StoreId, RecoveryDownloadError),
    /// This source served a record refused by the same-store verified floor.
    Replayed(StoreId),
    /// An authenticated freshness observation could not be stored or checked.
    FloorUnavailable(StoreId),
}
impl GatheredMailboxRecovery {
    /// Initialized reconciliation keeps its existing retry/status owner while a
    /// selected source is pending, instead of asserting complete freshness.
    pub(super) fn uncertainty(&self) -> Option<AccountRestoreReason> {
        self.issues.first().map(|issue| {
            match issue {
                RecoverySourceIssue::NoSources => {}
                RecoverySourceIssue::Pending(store) => {
                    tracing::debug!(?store, "recovery record is partial")
                }
                RecoverySourceIssue::Unavailable(store, error) => {
                    tracing::debug!(?store, ?error, "recovery source is unavailable")
                }
                RecoverySourceIssue::Replayed(store) => {
                    tracing::warn!(?store, "recovery source served an old recovery record")
                }
                RecoverySourceIssue::FloorUnavailable(store) => {
                    tracing::warn!(?store, "recovery source freshness could not be established")
                }
            }
            match issue {
                RecoverySourceIssue::Unavailable(_, RecoveryDownloadError::Record(error))
                    if error.is_unknown() =>
                {
                    AccountRestoreReason::Unsupported
                }
                RecoverySourceIssue::Unavailable(_, RecoveryDownloadError::Acquisition(error))
                    if matches!(
                        error.as_ref(),
                        crate::mailbox::acquisition::AcquisitionError::Unsupported
                            | crate::mailbox::acquisition::AcquisitionError::Canonical(
                                hub_core::codec::CanonicalWireError::Unknown(_)
                            )
                    ) =>
                {
                    AccountRestoreReason::Unsupported
                }
                _ => AccountRestoreReason::MailboxUnavailable,
            }
        })
    }
}

/// Guards attended writes with the same owner generation as activation.
#[derive(Clone, Copy)]
pub(super) struct RecoveryOwner<'a> {
    /// The app whose restore is in progress.
    pub(super) app: &'a crate::HubApp,
    /// The restore owner generation.
    pub(super) generation: u64,
    /// The owner's cancellation token.
    pub(super) cancel: &'a tokio_util::sync::CancellationToken,
}

/// Checks ownership immediately before committing a durable observation.
pub(super) fn recovery_write<T>(
    owner: Option<RecoveryOwner<'_>>,
    write: impl FnOnce() -> Result<T, AccountRestoreReason>,
) -> Result<T, AccountRestoreReason> {
    if let Some(owner) = owner {
        let _slot = owner
            .app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if owner.cancel.is_cancelled()
            || owner.app.account_restore.owner.load(Ordering::Acquire) != owner.generation
        {
            return Err(AccountRestoreReason::ActivationFailed);
        }
        write()
    } else {
        write()
    }
}

#[derive(Default)]
struct PendingObservations {
    locators: HashMap<
        StoreId,
        (
            SiblingLocatorRecoveryHead,
            Option<SiblingLocatorRecoveryHead>,
        ),
    >,
    queued: HashSet<[u8; 16]>,
    jobs: std::collections::VecDeque<([u8; 16], Vec<hub_core::ids::GovernanceOpId>)>,
}

type PendingStore = (
    Weak<hub_store::Store>,
    RestoreDecisionIdentity,
    PendingObservations,
);
static PENDING_OBSERVATIONS: Mutex<Vec<PendingStore>> = Mutex::new(Vec::new());

fn pending_observations<T>(
    app: &crate::HubApp,
    identity: RestoreDecisionIdentity,
    edit: impl FnOnce(&mut PendingObservations) -> T,
) -> T {
    let store = Arc::downgrade(&app.shared_store());
    let mut pending = PENDING_OBSERVATIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    pending.retain(|(held, _, observations)| {
        held.strong_count() != 0
            && (!observations.locators.is_empty() || !observations.jobs.is_empty())
    });
    if let Some((_, _, observations)) = pending
        .iter_mut()
        .find(|(held, binding, _)| held.ptr_eq(&store) && *binding == identity)
    {
        return edit(observations);
    }
    let mut observations = PendingObservations::default();
    let result = edit(&mut observations);
    if !observations.locators.is_empty() || !observations.jobs.is_empty() {
        pending.push((store, identity, observations));
    }
    result
}

/// Uses the account's owned stores when it has any: the current/designated receive mailbox
/// first, then the remaining owned stores by their last authenticated control revision, at
/// most three. A words-only device with no owned stores falls back to the catalog: up to three
/// entries are read directly, but a larger catalog is ambiguous, so only the entries the
/// account's records name are gathered; if none or more than three are named, the previous
/// `Unsupported` refusal stands rather than guessing from catalog order.
pub(super) async fn source_ids(
    app: &Arc<crate::HubApp>,
    account: AccountId,
) -> Result<Vec<StoreId>, AccountRestoreReason> {
    let resources = app
        .mailbox_resources
        .get(account)
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let permit = Arc::clone(&resources.setup)
        .try_acquire_owned()
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let store = app.shared_store();
    let owned = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        store.mailbox().owned_store_headers(account)
    })
    .await
    .map_err(|_| AccountRestoreReason::InvalidHistory)?
    .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    if !owned.stores.is_empty() {
        let current = app.mailbox_providers().unwrap_or_default();
        let mut rows = Vec::with_capacity(owned.stores.len());
        for store in owned.stores {
            let control_revision = app
                .store()
                .mailbox()
                .store_control(account, store)
                .ok()
                .flatten()
                .map_or(0, |row| row.control_revision);
            rows.push((
                store,
                current.iter().position(|current| *current == store),
                control_revision,
            ));
        }
        return Ok(choose_owned_sources(rows));
    }
    let catalog = app
        .mailbox_catalog()
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let stores = catalog
        .stores()
        .map(|source| source.pin().store_id())
        .collect::<Vec<_>>();
    if stores.len() <= 3 {
        return Ok(stores);
    }
    let named = app.mailbox_providers().unwrap_or_default();
    let selected = stores
        .into_iter()
        .filter(|store| named.contains(store))
        .collect::<Vec<_>>();
    if selected.is_empty() || selected.len() > 3 {
        return Err(AccountRestoreReason::Unsupported);
    }
    Ok(selected)
}

/// The at most three owned sources: the designated receive mailboxes first in their configured
/// order, then the rest by the last authenticated service control revision. The catalog is not
/// consulted when the account owns stores.
fn choose_owned_sources(mut owned: Vec<(StoreId, Option<usize>, u64)>) -> Vec<StoreId> {
    owned.sort_by_key(|(store, current, control_revision)| {
        (
            current.is_none(),
            current.unwrap_or(usize::MAX),
            std::cmp::Reverse(*control_revision),
            *store,
        )
    });
    owned
        .into_iter()
        .take(3)
        .map(|(store, _, _)| store)
        .collect()
}

/// Reads each source within the same absolute deadline. A timed-out turn
/// leaves the independent sources already reached in the returned batch.
pub(super) async fn gather_with_floors(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    endpoint: &hub_net::IrohEndpoint,
    stores: &[StoreId],
    identity: RestoreDecisionIdentity,
    deadline: tokio::time::Instant,
    owner: Option<RecoveryOwner<'_>>,
) -> Result<GatheredMailboxRecovery, AccountRestoreReason> {
    if stores.len() > 3 || stores.iter().collect::<HashSet<_>>().len() != stores.len() {
        return Err(AccountRestoreReason::MailboxUnavailable);
    }
    let failed_locators = remember_locator_heads(app, identity, &[], owner);
    let (candidates, mut issues) = gather_until(stores, deadline, |source| {
        gather_source(app, keys, endpoint, source, identity, owner)
    })
    .await;
    issues.extend(
        failed_locators
            .into_iter()
            .map(RecoverySourceIssue::FloorUnavailable),
    );
    Ok(GatheredMailboxRecovery {
        stores: stores.to_vec(),
        candidates,
        issues,
    })
}

async fn gather_until<T, F>(
    stores: &[StoreId],
    deadline: tokio::time::Instant,
    mut read: impl FnMut(StoreId) -> F,
) -> (Vec<T>, Vec<RecoverySourceIssue>)
where
    F: std::future::Future<Output = Result<T, RecoverySourceIssue>>,
{
    let mut candidates = Vec::new();
    let mut issues = Vec::new();
    if stores.is_empty() {
        issues.push(RecoverySourceIssue::NoSources);
    }
    for (index, &source) in stores.iter().enumerate() {
        let Ok(turn) =
            crate::mailbox::resources::store_turn_deadline(deadline, stores.len() - index)
        else {
            issues.push(RecoverySourceIssue::Pending(source));
            continue;
        };
        match tokio::time::timeout_at(turn, read(source)).await {
            Ok(Ok(candidate)) => candidates.push(candidate),
            Ok(Err(issue)) => issues.push(issue),
            Err(_) => issues.push(RecoverySourceIssue::Pending(source)),
        }
    }
    (candidates, issues)
}

async fn gather_source(
    app: &crate::HubApp,
    keys: &RestoreCredentials,
    endpoint: &hub_net::IrohEndpoint,
    source: StoreId,
    identity: RestoreDecisionIdentity,
    owner: Option<RecoveryOwner<'_>>,
) -> Result<RecoveryCandidate, RecoverySourceIssue> {
    let attempt = hub_store::mailbox::acquisition::recovery_attempt(&keys.nonce);
    let mut resume = None;
    let mut previous = 0;
    for _ in 0..=hub_store::mailbox::restore::MAX_STAGED_RECORD_PAGES {
        let input = RecoveryDownload {
            root: &keys.root,
            attempt,
            resume,
            store: source,
            now_ms: app
                .message_clock()
                .now_ms(hub_core::time::unix_now_ms_saturating()),
        };
        let turn = download_recovery(app, endpoint, input)
            .await
            .map_err(|error| RecoverySourceIssue::Unavailable(source, error))?;
        if let Some(candidate) = turn.candidate {
            let head = candidate.recovery_head();
            let older = match crate::run_store_work(|| {
                app.store().verified_recovery_head_is_older(identity, head)
            }) {
                Ok(older) => older,
                Err(error) => {
                    tracing::warn!(%error, ?source, "restore: could not read the recovery floor");
                    false
                }
            };
            return if older {
                Err(RecoverySourceIssue::Replayed(source))
            } else {
                let _ =
                    crate::run_store_work(|| remember_opened_job(app, identity, &candidate, owner));
                Ok(candidate)
            };
        }
        let next = app
            .store()
            .mailbox()
            .record_progress(keys.root.root().account_id(), turn.job)
            .map_err(|error| {
                tracing::warn!(%error, ?source, "restore: could not read recovery progress");
                RecoverySourceIssue::FloorUnavailable(source)
            })?
            .map_or(0, |progress| progress.row().next_page);
        if next <= previous {
            break;
        }
        previous = next;
        resume = Some(turn.job);
    }
    Err(RecoverySourceIssue::Pending(source))
}

/// Holds the exact observations whose durable writes must still be retried.
pub(super) fn remember_locator_heads(
    app: &crate::HubApp,
    identity: RestoreDecisionIdentity,
    heads: &[SiblingLocatorRecoveryHead],
    owner: Option<RecoveryOwner<'_>>,
) -> HashSet<StoreId> {
    save_locator_heads(app, identity, heads, owner, |head| {
        app.store().observe_verified_recovery_head(identity, head)
    })
}

fn save_locator_heads(
    app: &crate::HubApp,
    identity: RestoreDecisionIdentity,
    heads: &[SiblingLocatorRecoveryHead],
    owner: Option<RecoveryOwner<'_>>,
    mut observe: impl FnMut(
        SiblingLocatorRecoveryHead,
    ) -> Result<bool, hub_store::AccountBackupAdoptionError>,
) -> HashSet<StoreId> {
    crate::run_store_work(|| {
        let mut failed = HashSet::new();
        let result = recovery_write(owner, || {
            let pending = pending_observations(app, identity, |observed| {
                for &head in heads {
                    let (held, fork) = observed.locators.entry(head.store).or_insert((head, None));
                    if head.revision > held.revision {
                        *held = head;
                        *fork = None;
                    } else if head.revision == held.revision && head.record_id != held.record_id {
                        *fork = Some(head);
                    }
                }
                observed.locators.clone()
            });
            for (source, observations) in pending {
                for head in std::iter::once(observations.0).chain(observations.1) {
                    if let Err(error) = observe(head) {
                        tracing::warn!(%error, store = ?head.store, "restore: could not save a locator head");
                        failed.insert(source);
                    }
                }
                if !failed.contains(&source) {
                    pending_observations(app, identity, |pending| {
                        if pending.locators.get(&source) == Some(&observations) {
                            pending.locators.remove(&source);
                        }
                    });
                }
            }
            Ok(())
        });
        if result.is_err() {
            failed.extend(heads.iter().map(|head| head.store));
        }
        failed
    })
}

fn remember_opened_job(
    app: &crate::HubApp,
    identity: RestoreDecisionIdentity,
    candidate: &RecoveryCandidate,
    owner: Option<RecoveryOwner<'_>>,
) -> Result<(), AccountRestoreReason> {
    let job = candidate.job();
    let ids = candidate
        .authority()
        .operations()
        .iter()
        .map(|op| op.unsigned.governance_op_id)
        .collect();
    recovery_write(owner, || {
        pending_observations(app, identity, |observed| {
            if observed.queued.insert(job) {
                observed.jobs.push_back((job, ids));
            }
        });
        Ok(())
    })?;
    flush_opened_jobs(app, identity, owner)
}

fn flush_opened_jobs(
    app: &crate::HubApp,
    identity: RestoreDecisionIdentity,
    owner: Option<RecoveryOwner<'_>>,
) -> Result<(), AccountRestoreReason> {
    recovery_write(owner, || {
        while let Some((job, ids)) =
            pending_observations(app, identity, |pending| pending.jobs.front().cloned())
        {
            app.store()
                .remember_recovery_stream(identity, job, &ids)
                .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
            pending_observations(app, identity, |pending| {
                if pending.queued.remove(&job) {
                    pending.jobs.pop_front();
                }
            });
        }
        Ok(())
    })
}

/// The exact authority used for publisher checks and installation.
pub(super) struct RecoveryEvidence {
    /// Retained complete history, including evidence supplied by revoked publishers.
    pub(super) closure: ValidatedGovernanceClosure,
    /// Checked mailbox membership derived once from that closure.
    pub(super) authority: ValidatedMailboxAuthority,
    /// Checked against the combined authority and their final per-store floors.
    pub(super) candidates: Vec<RecoveryCandidate>,
    /// A replay, conflict, unavailable floor or rejected publisher was reached.
    pub(super) uncertain: bool,
    /// A replay or unresolved floor blocks signing with a friend alone.
    pub(super) friend_only_blocked: bool,
}

impl RecoveryEvidence {
    /// A cached union can require removals, but cannot supply the only
    /// authority for signing a new head while all its sources are excluded.
    pub(super) fn friends_can_authorize(&self, friends: &[ValidatedGovernanceClosure]) -> bool {
        if self.friend_only_blocked || friends.is_empty() {
            return false;
        }
        let current: HashSet<_> = friends
            .iter()
            .flat_map(|friend| friend.operation_ids())
            .collect();
        self.closure
            .complete_governance()
            .reduction()
            .governance_heads
            .iter()
            .all(|head| current.contains(head))
    }
}

// The locally installed mailbox witness participates before publisher admission.
fn stored_mailbox_history(
    store: &hub_store::Store,
    account: AccountId,
) -> Result<Option<ValidatedGovernanceClosure>, AccountRestoreReason> {
    store
        .mailbox()
        .load_control_authority(account, account)
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?
        .map(|authority| {
            ValidatedGovernanceClosure::validate(account, authority.operations().iter().cloned())
                .map_err(|_| AccountRestoreReason::InvalidHistory)
        })
        .transpose()
}

fn unavailable_floors(issues: &[RecoverySourceIssue]) -> impl Iterator<Item = StoreId> + '_ {
    issues.iter().filter_map(|issue| match issue {
        RecoverySourceIssue::FloorUnavailable(source) => Some(*source),
        _ => None,
    })
}

fn reopen_jobs(
    app: &crate::HubApp,
    identity: RestoreDecisionIdentity,
    candidates: Vec<RecoveryCandidate>,
    independent: &[ValidatedGovernanceClosure],
    issues: &[RecoverySourceIssue],
    owner: Option<RecoveryOwner<'_>>,
    mut reopen: impl FnMut([u8; 16]) -> Result<RecoveryCandidate, AccountRestoreReason>,
) -> Result<Vec<RecoveryCandidate>, AccountRestoreReason> {
    let unavailable = AccountRestoreReason::MailboxUnavailable;
    let store = app.store();
    // Save a verified friend's evidence even if another input cannot be
    // reopened or the union is missing parents. Never promote its metadata.
    let mut encoded = Vec::with_capacity(independent.len());
    let mut supplied = Vec::new();
    for history in independent {
        encoded.push(
            store
                .encode_verified_recovery_witness(identity, history)
                .map_err(|_| unavailable)?,
        );
        supplied.extend_from_slice(history.operation_ids());
    }
    let awake = recovery_write(owner, || {
        app.account_restore
            .freshness_uncertain
            .store(true, Ordering::Release);
        store
            .remember_recovery_histories(identity, &encoded, &supplied)
            .map_err(|_| unavailable)
    })?;
    let mut fresh = HashMap::new();
    for candidate in candidates {
        if let std::collections::hash_map::Entry::Vacant(entry) = fresh.entry(candidate.job()) {
            remember_opened_job(app, identity, &candidate, owner)?;
            entry.insert(candidate);
        }
    }
    // A failed first marker write is retried before any later stream can
    // take its place. The job has already passed the encrypted reader.
    flush_opened_jobs(app, identity, owner)?;
    if !awake {
        // The installed mailbox witness can also acquire the missing
        // parents while this restore owner is stopped.
        let account = independent
            .first()
            .map(|history| history.account_id())
            .or_else(|| {
                fresh
                    .values()
                    .next()
                    .map(|candidate| candidate.authority().account())
            });
        let mailbox = account
            .map(|account| stored_mailbox_history(store, account))
            .transpose()?
            .flatten();
        if !recovery_write(owner, || {
            store
                .remember_recovery_histories(
                    identity,
                    &[],
                    mailbox
                        .as_ref()
                        .map_or(&[], |history| history.operation_ids()),
                )
                .map_err(|_| unavailable)
        })? {
            return Err(unavailable);
        }
    }
    let deferred: Vec<_> = unavailable_floors(issues).collect();
    let jobs = store
        .ready_recovery_jobs(identity, &deferred)
        .map_err(|_| unavailable)?;
    let mut ordered = Vec::with_capacity(jobs.len());
    for job in jobs {
        let candidate = match fresh.remove(&job) {
            Some(candidate) => candidate,
            None => reopen(job)?,
        };
        if candidate.job() != job {
            return Err(unavailable);
        }
        ordered.push(candidate);
    }
    // A repeated fresh download of a deferred job is already represented
    // in the witness. Any other omission would lose a newly opened record.
    for candidate in fresh.into_values() {
        let head = candidate.recovery_head();
        if !deferred.contains(&head.store)
            && store
                .verified_recovery_head_is_older(identity, head)
                .is_ok()
        {
            return Err(unavailable);
        }
    }
    Ok(ordered)
}

/// Reopens exact interrupted jobs with the normal encrypted mailbox reader.
pub(super) fn resume_recovery_jobs(
    app: &crate::HubApp,
    keys: &RestoreCredentials,
    identity: RestoreDecisionIdentity,
    candidates: Vec<RecoveryCandidate>,
    independent: &[ValidatedGovernanceClosure],
    issues: &[RecoverySourceIssue],
    owner: RecoveryOwner<'_>,
) -> Result<Vec<RecoveryCandidate>, AccountRestoreReason> {
    let account = keys.root.root().account_id();
    reopen_jobs(
        app,
        identity,
        candidates,
        independent,
        issues,
        Some(owner),
        |job| {
            let progress = app
                .store()
                .mailbox()
                .record_progress(account, job)
                .map_err(|_| AccountRestoreReason::MailboxUnavailable)?
                .ok_or(AccountRestoreReason::MailboxUnavailable)?;
            let catalog = app
                .mailbox_catalog()
                .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
            let root = keys
                .root
                .mailbox_root(progress.row().store)
                .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
            crate::mailbox::restore::read_recovery_staged_with_root(
                app.store(),
                account,
                job,
                &root,
                |source| catalog.pin(source).map(|pin| pin.service_key()),
            )
            .map_err(|_| AccountRestoreReason::MailboxUnavailable)
        },
    )
}

/// Reconciles all completed records before promoting any record-derived floor.
pub(super) fn reconcile_evidence(
    store: &hub_store::Store,
    account: AccountId,
    identity: RestoreDecisionIdentity,
    candidates: Vec<RecoveryCandidate>,
    issues: &[RecoverySourceIssue],
    owner: Option<RecoveryOwner<'_>>,
) -> Result<RecoveryEvidence, AccountRestoreReason> {
    let unavailable = AccountRestoreReason::MailboxUnavailable;
    let (prior, expected) = load_recovery_witness(store, account, identity, None)?;
    let mailbox = stored_mailbox_history(store, account)?;
    let mut pending = Vec::new();
    let mut hashes = Vec::new();
    for (hash, operations) in store
        .pending_recovery_histories(identity)
        .map_err(|_| unavailable)?
    {
        pending.push(
            ValidatedGovernanceClosure::validate(account, operations).map_err(|_| unavailable)?,
        );
        hashes.push(hash);
    }
    let mut opened = Vec::with_capacity(candidates.len());
    let mut blocked: HashSet<_> = unavailable_floors(issues).collect();
    let mut deferred = HashMap::new();
    let mut friend_only_blocked = !blocked.is_empty()
        || issues
            .iter()
            .any(|issue| matches!(issue, RecoverySourceIssue::Replayed(_)));
    let mut uncertain = !issues.is_empty();
    for candidate in candidates {
        let head = candidate.recovery_head();
        let history = ValidatedGovernanceClosure::validate(
            account,
            candidate.authority().operations().iter().cloned(),
        )
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
        let older = match store.verified_recovery_head_is_older(identity, head) {
            Ok(older) => older,
            Err(_) => {
                blocked.insert(head.store);
                true
            }
        };
        if older {
            uncertain = true;
            friend_only_blocked = true;
        }
        if blocked.contains(&head.store) {
            deferred.insert(head.store, candidate.job());
        }
        // Previously opened jobs can contain removals even after their transport is stale.
        opened.push((candidate, history, older));
    }
    let inputs: Vec<_> = prior
        .iter()
        .chain(mailbox.iter())
        .chain(&pending)
        .chain(opened.iter().map(|(_, history, _)| history))
        .collect();
    let Some(closure) = merge_recovery_inputs(account, &inputs, |missing| {
        recovery_write(owner, || {
            store
                .wait_for_recovery_parents(identity, missing)
                .map_err(|_| unavailable)
        })
    })?
    else {
        return Err(if friend_only_blocked {
            unavailable
        } else {
            AccountRestoreReason::HistoryNotFound
        });
    };
    let bytes = if prior
        .as_ref()
        .is_none_or(|prior| prior.operations() != closure.operations())
    {
        Some(
            store
                .encode_verified_recovery_witness(identity, &closure)
                .map_err(|_| unavailable)?,
        )
    } else {
        None
    };
    recovery_write(owner, || {
        store
            .commit_recovery_union(
                identity,
                expected.as_deref(),
                bytes
                    .as_deref()
                    .or(expected.as_deref())
                    .ok_or(unavailable)?,
                &hashes,
            )
            .map_err(|_| unavailable)
    })?;

    if !deferred.is_empty() {
        let last: Vec<_> = deferred.into_values().collect();
        recovery_write(owner, || {
            store
                .defer_recovery_jobs(identity, &last)
                .map_err(|_| unavailable)
        })?;
    }
    let authority = ValidatedMailboxAuthority::from_verified_closure(&closure)
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let mut admissible = Vec::new();
    let mut settled = Vec::new();
    for (candidate, history, older) in opened {
        if older
            || !candidate
                .publisher_current_in(&authority)
                .map_err(|_| AccountRestoreReason::InvalidHistory)?
        {
            uncertain = true;
            if !blocked.contains(&candidate.recovery_head().store) {
                settled.push(candidate.job());
            }
        } else {
            admissible.push((candidate, history));
        }
    }
    // Keep first-observed order, including across restarts. Index forks
    // before promoting either side, without reordering S12 then S11.
    let mut revisions: HashMap<_, Vec<_>> = HashMap::new();
    for (candidate, history) in &admissible {
        let head = candidate.recovery_head();
        revisions
            .entry((head.store, head.revision))
            .or_default()
            .push((head.record_id, history.clone()));
    }
    enum Admission {
        Promote,
        Replay,
        Exclude,
    }
    let mut chosen = BTreeMap::new();
    for (candidate, history) in admissible {
        let head = candidate.recovery_head();
        if blocked.contains(&head.store) {
            continue;
        }
        let Some(branches) = revisions.remove(&(head.store, head.revision)) else {
            // Handled with the other observations at this revision.
            settled.push(candidate.job());
            continue;
        };
        let promote = || -> Result<Admission, AccountRestoreReason> {
            if store
                .verified_recovery_head_is_older(identity, head)
                .map_err(|_| unavailable)?
            {
                return Ok(Admission::Replay);
            }
            let (old, expected) =
                load_recovery_witness(store, account, identity, Some(head.store))?;
            let conflict = branches.iter().any(|(id, _)| *id != head.record_id)
                || store
                    .verified_recovery_head_refuses(identity, head)
                    .map_err(|_| unavailable)?;
            let reduction = history.complete_governance().reduction();
            // A bridge can make the operations reduce together even when
            // the pruned checkpoint itself bypassed a friend's removal.
            let lost_removal = reduction.base_checkpoint.is_some()
                && !crate::governance_checkpoint_writer::retains_all_removals(
                    std::iter::once(closure.complete_governance().reduction()),
                    reduction,
                );
            let incompatible = old.as_ref().is_some_and(|old| {
                !crate::governance_checkpoint_writer::retains_recovery_history_in(
                    old, &history, &closure,
                )
            });
            if conflict {
                // Retain every branch with one indexed union, including
                // a previously accepted record if a fork arrived later.
                let required: Vec<_> = old
                    .iter()
                    .chain(branches.iter().map(|(_, branch)| branch))
                    .collect();
                let required =
                    merge_recovery_inputs(account, &required, |_| Ok(()))?.ok_or(unavailable)?;
                let bytes = store
                    .encode_verified_recovery_witness(identity, &required)
                    .map_err(|_| unavailable)?;
                recovery_write(owner, || {
                    store
                        .record_recovery_conflict(identity, head, expected.as_deref(), &bytes)
                        .map_err(|_| unavailable)
                })?;
                return Ok(Admission::Exclude);
            }
            if incompatible || lost_removal {
                // This branch is already part of the attempt witness. An
                // unproven replacement cannot advance the store's floor.
                return Ok(Admission::Exclude);
            }
            let bytes = if old
                .as_ref()
                .is_some_and(|old| old.operations() == history.operations())
            {
                None
            } else {
                Some(
                    store
                        .encode_verified_recovery_witness(identity, &history)
                        .map_err(|_| unavailable)?,
                )
            };
            recovery_write(owner, || {
                let bytes = bytes
                    .as_deref()
                    .or(expected.as_deref())
                    .ok_or(unavailable)?;
                store
                    .promote_checked_recovery_head(
                        identity,
                        head,
                        expected.as_deref(),
                        bytes,
                        candidate.newest_backup(),
                    )
                    .map(|stands| {
                        if stands {
                            Admission::Promote
                        } else {
                            Admission::Exclude
                        }
                    })
                    .map_err(|_| unavailable)
            })
        };
        match promote() {
            Ok(Admission::Promote) => {
                settled.push(candidate.job());
                chosen.insert(head.store, candidate);
            }
            Ok(accepted) => {
                settled.push(candidate.job());
                if matches!(accepted, Admission::Exclude) {
                    chosen.remove(&head.store);
                }
                uncertain = true;
                friend_only_blocked = true;
            }
            Err(_) => {
                tracing::warn!(store = ?head.store, "restore: recovery replacement remains unresolved");
                blocked.insert(head.store);
                uncertain = true;
                friend_only_blocked = true;
            }
        }
    }
    let candidates = chosen
        .into_iter()
        .filter_map(|(source, candidate)| {
            if blocked.contains(&source) {
                return None;
            }
            match store.verified_recovery_head_refuses(identity, candidate.recovery_head()) {
                Ok(false) => Some(candidate),
                _ => {
                    uncertain = true;
                    friend_only_blocked = true;
                    None
                }
            }
        })
        .collect();
    recovery_write(owner, || {
        store
            .settle_opened_recovery_jobs(identity, &settled)
            .map_err(|_| unavailable)
    })?;
    let unresolved = store.verified_locator_conflicts(identity).unwrap_or(true);
    uncertain |= unresolved;
    friend_only_blocked |= unresolved;
    Ok(RecoveryEvidence {
        closure,
        authority,
        candidates,
        uncertain,
        friend_only_blocked,
    })
}

fn merge_recovery_inputs(
    account: AccountId,
    inputs: &[&ValidatedGovernanceClosure],
    mut wait: impl FnMut(&[hub_core::ids::GovernanceOpId]) -> Result<(), AccountRestoreReason>,
) -> Result<Option<ValidatedGovernanceClosure>, AccountRestoreReason> {
    let Some(largest) = inputs
        .iter()
        .copied()
        .max_by_key(|history| history.operations().len())
    else {
        return Ok(None);
    };
    // Index exact envelopes once. Validating a growing prefix for each
    // witness both repeats work and rejects parents supplied out of order.
    let mut indexed = HashMap::new();
    for operation in inputs.iter().flat_map(|closure| closure.operations()) {
        let id = operation.unsigned.governance_op_id;
        if indexed
            .insert(id, operation)
            .is_some_and(|previous| previous != operation)
        {
            return Err(AccountRestoreReason::MailboxUnavailable);
        }
    }
    let merged = if indexed.len() == largest.operations().len() {
        Some(largest.clone())
    } else {
        ValidatedGovernanceClosure::validate(account, indexed.values().copied().cloned()).ok()
    };
    if let Some(merged) = merged {
        let reduction = merged.complete_governance().reduction();
        let mut pending = reduction.governance_heads.clone();
        let mut reached = HashSet::new();
        while let Some(id) = pending.pop() {
            if reached.insert(id)
                && let Some(op) = indexed.get(&id)
            {
                pending.extend(op.unsigned.id_body.parents.as_slice());
            }
        }
        let priors = inputs
            .iter()
            .map(|history| history.complete_governance().reduction());
        if priors
            .clone()
            .all(|prior| prior.governance_heads.iter().all(|id| reached.contains(id)))
            && crate::governance_checkpoint_writer::retains_all_removals(priors, reduction)
        {
            return Ok(Some(merged));
        }
    }
    let missing: HashSet<_> = indexed
        .values()
        .flat_map(|op| op.unsigned.id_body.parents.as_slice())
        .copied()
        .filter(|parent| !indexed.contains_key(parent))
        .collect();
    if !missing.is_empty() {
        wait(&missing.into_iter().collect::<Vec<_>>())?;
    }
    Err(AccountRestoreReason::MailboxUnavailable)
}

#[cfg(test)]
impl crate::HubApp {
    /// Exercises the production reconciliation and anchor path with staged test records.
    pub(crate) fn verify_recovery_fixture(
        &self,
        account: AccountId,
        candidates: Vec<RecoveryCandidate>,
        friends: &[ValidatedGovernanceClosure],
        failed_source: Option<StoreId>,
        reopen: impl FnMut([u8; 16]) -> Result<RecoveryCandidate, AccountRestoreReason>,
    ) -> Result<
        (
            Vec<SiblingLocatorRecoveryHead>,
            Vec<hub_core::ids::GovernanceOpId>,
            bool,
        ),
        AccountRestoreReason,
    > {
        let binding = self
            .store()
            .account_backup_adoptions()
            .restore_identity(account)
            .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
        let issues = failed_source.map(RecoverySourceIssue::FloorUnavailable);
        let candidates = reopen_jobs(
            self,
            binding,
            candidates,
            friends,
            issues.as_slice(),
            None,
            reopen,
        )?;
        let cancel = tokio_util::sync::CancellationToken::new();
        let selection = reconcile_evidence(
            self.store(),
            account,
            binding,
            candidates,
            issues.as_slice(),
            Some(RecoveryOwner {
                app: self,
                generation: self.account_restore.owner.load(Ordering::Acquire),
                cancel: &cancel,
            }),
        )?;
        if selection.candidates.is_empty()
            && !friends.is_empty()
            && !selection.friends_can_authorize(friends)
        {
            return Err(AccountRestoreReason::MailboxUnavailable);
        }
        Ok((
            selection
                .candidates
                .iter()
                .map(RecoveryCandidate::recovery_head)
                .collect(),
            selection.closure.operation_ids().to_vec(),
            selection.uncertain,
        ))
    }
}

#[cfg(test)]
#[test]
#[allow(clippy::unwrap_used)]
fn floor_003_failed_locator_write_survives_a_retry_without_the_locator() {
    let hub_store::mailbox::test_support::Fixture {
        directory,
        store,
        local,
        ..
    } = hub_store::mailbox::test_support::Fixture::new();
    drop(store);
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let identity = app
        .store()
        .account_backup_adoptions()
        .restore_identity(local.account())
        .unwrap();
    let head = SiblingLocatorRecoveryHead {
        store: StoreId::from_bytes([1; 16]),
        record_id: [12; 32],
        revision: 12,
    };
    assert!(
        save_locator_heads(&app, identity, &[head], None, |_| {
            Err(hub_store::StoreError::IdentityInitConflict.into())
        })
        .contains(&head.store)
    );
    assert!(remember_locator_heads(&app, identity, &[], None).is_empty());
    let replay = SiblingLocatorRecoveryHead {
        revision: 11,
        record_id: [11; 32],
        ..head
    };
    assert!(
        app.store()
            .verified_recovery_head_refuses(identity, replay)
            .unwrap()
    );
    let independent = SiblingLocatorRecoveryHead {
        store: StoreId::from_bytes([2; 16]),
        ..replay
    };
    assert!(
        !app.store()
            .verified_recovery_head_refuses(identity, independent)
            .unwrap()
    );
}

fn load_recovery_witness(
    store: &hub_store::Store,
    account: AccountId,
    identity: RestoreDecisionIdentity,
    source: Option<StoreId>,
) -> Result<(Option<ValidatedGovernanceClosure>, Option<Vec<u8>>), AccountRestoreReason> {
    let unavailable = AccountRestoreReason::MailboxUnavailable;
    let (operations, expected) = store
        .verified_recovery_witness_snapshot(identity, source)
        .map_err(|_| unavailable)?;
    let closure = operations
        .map(|operations| ValidatedGovernanceClosure::validate(account, operations))
        .transpose()
        .map_err(|_| unavailable)?;
    Ok((closure, expected))
}

#[cfg(test)]
#[test]
#[allow(clippy::unwrap_used)]
fn floor_003_failed_friend_raise_is_retried_without_a_mailbox_version() {
    let hub_store::mailbox::test_support::Fixture {
        directory,
        store,
        local,
        ..
    } = hub_store::mailbox::test_support::Fixture::new();
    let account = local.account();
    let id = store
        .account_backup_adoptions()
        .restore_identity(account)
        .unwrap();
    drop(store);
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let version = hub_core::account_backup::AccountBackupVersion {
        counter: 23,
        author_device_id: local.device.device_id(),
    };
    app.account_restore.backup_anchor.fail_next_raise();
    assert!(
        app.account_restore
            .backup_anchor
            .raise(app.store(), account, version)
            .is_err()
    );
    let cancel = tokio_util::sync::CancellationToken::new();
    let owner = RecoveryOwner {
        app: &app,
        generation: app.account_restore.owner.load(Ordering::Acquire),
        cancel: &cancel,
    };
    flush_record_anchors(owner, account, id).unwrap();
    drop(app);
    let store = hub_store::Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        store.account_backup_adoptions().restore_anchor(id).unwrap(),
        Some(version)
    );
}

/// Mailbox observations already participate in admission. A friend raise
/// can still be pending even if no mailbox metadata named a backup.
pub(super) fn flush_record_anchors(
    owner: RecoveryOwner<'_>,
    account: AccountId,
    identity: RestoreDecisionIdentity,
) -> Result<(), AccountRestoreReason> {
    recovery_write(Some(owner), || {
        let app = owner.app;
        if app
            .store()
            .account_backup_adoptions()
            .restore_identity(account)
            .ok()
            != Some(identity)
        {
            return Err(AccountRestoreReason::MailboxUnavailable);
        }
        app.account_restore
            .backup_anchor
            .retry_discovery(app.store(), account)
            .map_err(|_| AccountRestoreReason::MailboxUnavailable)
    })
}

#[cfg(test)]
async fn gather(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    endpoint: &hub_net::IrohEndpoint,
    stores: &[StoreId],
    locator: Option<&hub_core::sibling_locator::SiblingLocator>,
) -> Result<GatheredMailboxRecovery, AccountRestoreReason> {
    let account = keys.root.root().account_id();
    let identity = app
        .store()
        .account_backup_adoptions()
        .restore_identity(account)
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    if let Some(locator) = locator
        && !remember_locator_heads(app, identity, locator.recovery.as_slice(), None).is_empty()
    {
        return Err(AccountRestoreReason::MailboxUnavailable);
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut batch =
        gather_with_floors(app, keys, endpoint, stores, identity, deadline, None).await?;
    let evidence = reconcile_evidence(
        app.store(),
        account,
        identity,
        std::mem::take(&mut batch.candidates),
        &batch.issues,
        None,
    )?;
    batch.candidates = evidence.candidates;
    Ok(batch)
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn floor_003_gather_reserves_time_for_the_third_store() {
    let stores = [[1; 16], [2; 16], [3; 16]].map(StoreId::from_bytes);
    let healthy = StoreId::from_bytes([3; 16]);
    for _ in 0..2 {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        let (completed, _) = gather_until(&stores, deadline, |store| async move {
            if store != healthy {
                std::future::pending().await
            } else {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                Ok(store)
            }
        })
        .await;
        assert_eq!(completed, [healthy]);
    }
    let (completed, issues) = gather_until(&[], tokio::time::Instant::now(), |store| async move {
        Ok(store)
    })
    .await;
    assert!(completed.is_empty());
    assert!(matches!(
        issues.as_slice(),
        [RecoverySourceIssue::NoSources]
    ));
}

#[cfg(test)]
#[test]
#[allow(clippy::unwrap_used)]
fn floor_003_old_owner_cannot_resume_a_write_after_owner_change() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::HubApp::open(Some(dir.path())).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    app.account_restore.owner.store(1, Ordering::Release);
    let owner = RecoveryOwner {
        app: &app,
        generation: 1,
        cancel: &cancel,
    };
    let (resume, paused) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let app = &app;
        let worker = scope.spawn(move || {
            paused.recv().unwrap();
            recovery_write(Some(owner), || {
                app.account_restore.owner.store(3, Ordering::Release);
                Ok(())
            })
        });
        app.account_restore.owner.store(2, Ordering::Release);
        resume.send(()).unwrap();
        assert_eq!(
            worker.join().unwrap(),
            Err(AccountRestoreReason::ActivationFailed)
        );
        assert_eq!(app.account_restore.owner.load(Ordering::Acquire), 2);
    });
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn floor_003_final_read_returns_a_completed_store_when_the_next_store_hangs() {
    let done = StoreId::from_bytes([1; 16]);
    let hung = StoreId::from_bytes([2; 16]);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let (candidates, issues) = gather_until(&[done, hung], deadline, |source| async move {
        if source == done {
            Ok(source)
        } else {
            std::future::pending().await
        }
    })
    .await;
    assert_eq!(candidates, [done]);
    assert!(matches!(issues.as_slice(), [RecoverySourceIssue::Pending(store)] if *store == hung));
}

/// A verified current reader must exist before the restore journal can become Ready.
/// Partial/outage reports stay retryable; local state is never replaced with fresh material.
pub(super) async fn fetch_ready(
    app: &Arc<crate::HubApp>,
    endpoint: &hub_net::IrohEndpoint,
    account: AccountId,
    device: Arc<hub_crypto::DeviceKeyBundle>,
) -> Result<(), AccountRestoreReason> {
    let inbox = crate::MailboxInbox::new(Arc::clone(app), account, device);
    let report = inbox
        .fetch(endpoint)
        .await
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    if report.stores_connected == 0 {
        return Err(AccountRestoreReason::MailboxUnavailable);
    }
    Ok(())
}

/// Readiness needs one confirmed authority source; other named routes and recovery keep retrying.
pub(super) async fn publish_ready(
    app: &crate::HubApp,
    endpoint: &hub_net::IrohEndpoint,
    identity: hub_store::LocalIdentity,
    device: &Arc<hub_crypto::DeviceKeyBundle>,
    prepared: &crate::PreparedLocalHubCard,
    now: u64,
) -> Result<(), crate::LocalHubCardError> {
    use crate::mailbox::authority::current::AuthorityPublishError;
    let report = app
        .publish_prepared_authority(identity, endpoint, device, prepared, now)
        .await?;
    let pending = if report.authority_changed {
        app.signal_mailbox_work(identity.account_id());
        Some(AuthorityPublishError::AuthorityChanged)
    } else if report.owner_sync_needed {
        Some(AuthorityPublishError::Unreadable)
    } else if report.published == 0 {
        Some(AuthorityPublishError::Pending)
    } else {
        None
    };
    if let Some(error) = pending {
        return Err(crate::LocalHubCardError::Publication(Box::new(error)));
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
