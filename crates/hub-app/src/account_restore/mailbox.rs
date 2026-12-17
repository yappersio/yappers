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
    jobs: HashSet<[u8; 16]>,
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
                let _ = remember_opened_job(app, identity, candidate.job(), owner);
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
    job: [u8; 16],
    owner: Option<RecoveryOwner<'_>>,
) -> Result<(), AccountRestoreReason> {
    crate::run_store_work(|| {
        recovery_write(owner, || {
            pending_observations(app, identity, |observed| {
                observed.jobs.insert(job);
            });
            let result = app.store().remember_opened_recovery_job(identity, job);
            if result.is_ok() {
                pending_observations(app, identity, |observed| {
                    observed.jobs.remove(&job);
                });
            }
            result.map_err(|_| AccountRestoreReason::MailboxUnavailable)
        })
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

fn reopen_jobs(
    app: &crate::HubApp,
    identity: RestoreDecisionIdentity,
    mut candidates: Vec<RecoveryCandidate>,
    owner: Option<RecoveryOwner<'_>>,
    mut reopen: impl FnMut([u8; 16]) -> Result<RecoveryCandidate, AccountRestoreReason>,
) -> Result<Vec<RecoveryCandidate>, AccountRestoreReason> {
    let durable = app
        .store()
        .opened_recovery_jobs(identity)
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?
        .into_iter()
        .collect::<HashSet<_>>();
    let mut jobs = durable.clone();
    jobs.extend(pending_observations(app, identity, |observed| {
        observed.jobs.clone()
    }));
    for candidate in &candidates {
        jobs.remove(&candidate.job());
    }
    for job in jobs {
        let candidate = reopen(job)?;
        if candidate.job() != job {
            return Err(AccountRestoreReason::MailboxUnavailable);
        }
        candidates.push(candidate);
    }
    // Even direct callers must leave a recoverable reference before comparing closures.
    for candidate in &candidates {
        if !durable.contains(&candidate.job()) {
            remember_opened_job(app, identity, candidate.job(), owner)?;
        }
    }
    Ok(candidates)
}

/// Reopens exact interrupted jobs with the normal encrypted mailbox reader.
pub(super) fn resume_recovery_jobs(
    app: &crate::HubApp,
    keys: &RestoreCredentials,
    account: AccountId,
    identity: RestoreDecisionIdentity,
    candidates: Vec<RecoveryCandidate>,
    owner: RecoveryOwner<'_>,
) -> Result<Vec<RecoveryCandidate>, AccountRestoreReason> {
    reopen_jobs(app, identity, candidates, Some(owner), |job| {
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
    })
}

/// Reconciles all completed records before promoting any record-derived floor.
pub(super) fn reconcile_evidence(
    store: &hub_store::Store,
    account: AccountId,
    identity: RestoreDecisionIdentity,
    mut candidates: Vec<RecoveryCandidate>,
    independent: &[ValidatedGovernanceClosure],
    issues: &[RecoverySourceIssue],
    owner: Option<RecoveryOwner<'_>>,
) -> Result<RecoveryEvidence, AccountRestoreReason> {
    let unavailable = AccountRestoreReason::MailboxUnavailable;
    let (prior, expected) = load_recovery_witness(store, account, identity, None)?;
    let mailbox = stored_mailbox_history(store, account)?;
    candidates.sort_by_key(|candidate| {
        let head = candidate.recovery_head();
        (head.store, head.revision, head.record_id, candidate.job())
    });
    candidates.dedup_by_key(|candidate| candidate.job());
    let mut opened = Vec::with_capacity(candidates.len());
    let mut blocked: HashSet<_> = issues
        .iter()
        .filter_map(|issue| match issue {
            RecoverySourceIssue::FloorUnavailable(source) => Some(*source),
            _ => None,
        })
        .collect();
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
        // Previously opened jobs can contain removals even after their transport is stale.
        opened.push((candidate, history, older));
    }
    let inputs: Vec<_> = prior
        .iter()
        .chain(mailbox.iter())
        .chain(independent)
        .chain(opened.iter().map(|(_, history, _)| history))
        .collect();
    let Some(closure) = merge_recovery_inputs(account, &inputs)? else {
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
            .retain_checked_recovery_witness(
                identity,
                expected.as_deref(),
                bytes
                    .as_deref()
                    .or(expected.as_deref())
                    .ok_or(unavailable)?,
            )
            .map_err(|_| unavailable)
    })?;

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
    // Equal-revision forks that are already known in this pass cannot raise an anchor.
    for group in admissible.chunk_by(|(left, _), (right, _)| {
        let left = left.recovery_head();
        let right = right.recovery_head();
        left.store == right.store && left.revision == right.revision
    }) {
        if let Some(((first, _), (last, _))) = group.first().zip(group.last())
            && first.recovery_head().record_id != last.recovery_head().record_id
        {
            let source = first.recovery_head().store;
            if !blocked.contains(&source) {
                recovery_write(owner, || {
                    for (candidate, _) in group {
                        store
                            .observe_verified_recovery_head(identity, candidate.recovery_head())
                            .map_err(|_| unavailable)?;
                    }
                    Ok(())
                })?;
                settled.extend(group.iter().map(|(candidate, _)| candidate.job()));
            }
            blocked.insert(source);
            uncertain = true;
            friend_only_blocked = true;
        }
    }
    let mut chosen = BTreeMap::new();
    for (candidate, history) in admissible {
        let head = candidate.recovery_head();
        if blocked.contains(&head.store) {
            continue;
        }
        let promote = || -> Result<Option<bool>, AccountRestoreReason> {
            if store
                .verified_recovery_head_is_older(identity, head)
                .map_err(|_| unavailable)?
            {
                return Ok(None);
            }
            if store
                .verified_recovery_head_refuses(identity, head)
                .map_err(|_| unavailable)?
            {
                recovery_write(owner, || {
                    store
                        .observe_verified_recovery_head(identity, head)
                        .map_err(|_| unavailable)
                })?;
                return Ok(Some(false));
            }
            let (old, expected) =
                load_recovery_witness(store, account, identity, Some(head.store))?;
            if old.as_ref().is_some_and(|old| {
                !crate::governance_checkpoint_writer::retains_recovery_history_in(
                    old, &history, &closure,
                )
            }) {
                return Ok(Some(false));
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
                    .map(Some)
                    .map_err(|_| unavailable)
            })
        };
        match promote() {
            Ok(Some(true)) => {
                settled.push(candidate.job());
                chosen.insert(head.store, candidate);
            }
            Ok(None) => {
                settled.push(candidate.job());
                uncertain = true;
            }
            Ok(Some(false)) | Err(_) => {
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
    uncertain |= store.verified_locator_conflicts(identity).unwrap_or(true);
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
) -> Result<Option<ValidatedGovernanceClosure>, AccountRestoreReason> {
    let Some((first, rest)) = inputs.split_first() else {
        return Ok(None);
    };
    let fast = rest.iter().try_fold((*first).clone(), |held, incoming| {
        merge_recovery_evidence(Some(&held), incoming)
    });
    if let Ok(merged) = fast {
        return Ok(Some(merged));
    }
    // A pruned branch can need parents supplied by a later independent input.
    // Verify all exact operations together once when the ordered pairwise merge cannot close.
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
    let merged = ValidatedGovernanceClosure::validate(account, indexed.into_values().cloned())
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    if inputs.iter().all(|witness| {
        crate::governance_checkpoint_writer::retains_recovery_history_in(witness, &merged, &merged)
    }) {
        Ok(Some(merged))
    } else {
        Err(AccountRestoreReason::MailboxUnavailable)
    }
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
        let candidates = reopen_jobs(self, binding, candidates, None, reopen)?;
        let cancel = tokio_util::sync::CancellationToken::new();
        let selection = reconcile_evidence(
            self.store(),
            account,
            binding,
            candidates,
            friends,
            issues.as_slice(),
            Some(RecoveryOwner {
                app: self, generation: self.account_restore.owner.load(Ordering::Acquire), cancel: &cancel,
            }),
        )?;
        assert!(raise_record_anchors(self, account, binding));
        if selection.candidates.is_empty() && selection.friend_only_blocked && !friends.is_empty() {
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

fn merge_recovery_evidence(
    held: Option<&ValidatedGovernanceClosure>,
    incoming: &ValidatedGovernanceClosure,
) -> Result<ValidatedGovernanceClosure, AccountRestoreReason> {
    let Some(held) = held else {
        return Ok(incoming.clone());
    };
    if held.operations() == incoming.operations() {
        return Ok(held.clone());
    }
    let merged = held
        .union(incoming)
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    if [held, incoming].into_iter().all(|witness| {
        crate::governance_checkpoint_writer::retains_recovery_history(witness, &merged)
    }) {
        Ok(merged)
    } else {
        Err(AccountRestoreReason::MailboxUnavailable)
    }
}

/// Flushes the recoverable backup observation persisted with record promotions.
pub(super) fn raise_record_anchors(
    app: &crate::HubApp,
    account: AccountId,
    identity: RestoreDecisionIdentity,
) -> bool {
    let version = match app.store().recovery_backup_observation(identity) {
        Ok(Some(version)) => version,
        Ok(None) => return true,
        Err(_) => return false,
    };
    app.account_restore
        .backup_anchor
        .observe(app.store(), account, version);
    app.store()
        .account_backup_adoptions()
        .restore_anchor(identity)
        .is_ok_and(|saved| saved.is_some_and(|floor| floor >= version))
}

#[cfg(test)]
#[test]
#[allow(clippy::unwrap_used)]
fn floor_003_failed_friend_raise_is_retried_without_a_mailbox_version() {
    let hub_store::mailbox::test_support::Fixture {directory, store, local, ..} =
        hub_store::mailbox::test_support::Fixture::new();
    let account = local.account();
    let id = store.account_backup_adoptions().restore_identity(account).unwrap();
    drop(store);
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let version = hub_core::account_backup::AccountBackupVersion {
        counter: 23, author_device_id: local.device.device_id(),
    };
    app.account_restore.backup_anchor.fail_next_raise();
    assert!(app.account_restore.backup_anchor.raise(app.store(), account, version).is_err());
    let cancel = tokio_util::sync::CancellationToken::new();
    let owner = RecoveryOwner {
        app: &app, generation: app.account_restore.owner.load(Ordering::Acquire), cancel: &cancel,
    };
    flush_record_anchors(owner, account, id).unwrap();
    drop(app);
    let store = hub_store::Store::open(Some(directory.path())).unwrap();
    assert_eq!(store.account_backup_adoptions().restore_anchor(id).unwrap(), Some(version));
}


/// Replays a committed backup observation before the restore can move on.
pub(super) fn flush_record_anchors(
    owner: RecoveryOwner<'_>,
    account: AccountId,
    identity: RestoreDecisionIdentity,
) -> Result<(), AccountRestoreReason> {
    recovery_write(Some(owner), || {
        let app = owner.app;
        if !raise_record_anchors(app, account, identity) {
            app.account_restore
                .backup_anchor
                .ensure(app.store(), account)
                .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
            if !raise_record_anchors(app, account, identity) {
                return Err(AccountRestoreReason::MailboxUnavailable);
            }
        }
        Ok(())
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
        &[],
        &batch.issues,
        None,
    )?;
    batch.candidates = evidence.candidates;
    let _ = raise_record_anchors(app, account, identity);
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
