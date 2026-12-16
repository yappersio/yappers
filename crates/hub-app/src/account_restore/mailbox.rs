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
use std::collections::{BTreeMap, HashSet};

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
) -> Result<GatheredMailboxRecovery, AccountRestoreReason> {
    if stores.len() > 3 || stores.iter().collect::<HashSet<_>>().len() != stores.len() {
        return Err(AccountRestoreReason::MailboxUnavailable);
    }
    let (candidates, issues) = gather_until(stores, deadline, |source| {
        gather_source(app, keys, endpoint, source, identity)
    })
    .await;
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
    for &source in stores {
        match tokio::time::timeout_at(deadline, read(source)).await {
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
    store: &hub_store::Store,
    identity: RestoreDecisionIdentity,
    heads: &[SiblingLocatorRecoveryHead],
) -> Vec<SiblingLocatorRecoveryHead> {
    crate::run_store_work(|| {
        heads.iter().copied().filter(|head| {
            if let Err(error) = store.observe_verified_recovery_head(identity, *head) {
                tracing::warn!(%error, store = ?head.store, "restore: could not save a locator head");
                true
            } else {
                false
            }
        }).collect()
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

/// Reconciles all completed records before promoting any record-derived floor.
pub(super) fn reconcile_evidence(
    store: &hub_store::Store,
    account: AccountId,
    identity: RestoreDecisionIdentity,
    candidates: Vec<RecoveryCandidate>,
    independent: &[ValidatedGovernanceClosure],
    issues: &[RecoverySourceIssue],
) -> Result<RecoveryEvidence, AccountRestoreReason> {
    let unavailable = AccountRestoreReason::MailboxUnavailable;
    let prior = load_recovery_witness(store, account, identity, None)?;
    let mut combined = prior.clone();
    let mut opened = Vec::with_capacity(candidates.len());
    let mut blocked: HashSet<_> = issues
        .iter()
        .filter_map(|issue| {
            if let RecoverySourceIssue::FloorUnavailable(source) = issue {
                Some(*source)
            } else {
                None
            }
        })
        .collect();
    let mut friend_only_blocked = !blocked.is_empty()
        || issues
            .iter()
            .any(|issue| matches!(issue, RecoverySourceIssue::Replayed(_)));
    let mut uncertain = !issues.is_empty();
    for candidate in candidates {
        let head = candidate.recovery_head();
        match store.verified_recovery_head_is_older(identity, head) {
            Ok(false) => {}
            Ok(true) => {
                uncertain = true;
                friend_only_blocked = true;
                continue;
            }
            Err(_) => {
                blocked.insert(head.store);
                uncertain = true;
                friend_only_blocked = true;
            }
        }
        let closure = ValidatedGovernanceClosure::validate(
            account,
            candidate.authority().operations().iter().cloned(),
        )
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
        combined = Some(merge_recovery_evidence(combined.as_ref(), &closure)?);
        opened.push((candidate, closure));
    }
    for closure in independent {
        combined = Some(merge_recovery_evidence(combined.as_ref(), closure)?);
    }
    let closure = combined.ok_or(if friend_only_blocked {
        unavailable
    } else {
        AccountRestoreReason::HistoryNotFound
    })?;
    // Retain valid governance before promoting a head. Revocation evidence must
    // survive a retry even when every record publisher is excluded.
    if prior
        .as_ref()
        .is_none_or(|prior| prior.operations() != closure.operations())
    {
        store
            .retain_verified_recovery_witness(identity, &closure)
            .map_err(|error| {
                tracing::warn!(%error, "restore: could not retain gathered recovery history");
                unavailable
            })?;
    }
    let authority = ValidatedMailboxAuthority::from_verified_closure(&closure)
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let mut chosen = BTreeMap::new();
    let mut witnesses = BTreeMap::new();
    for (candidate, history) in opened {
        let head = candidate.recovery_head();
        if !candidate
            .publisher_current_in(&authority)
            .map_err(|_| AccountRestoreReason::InvalidHistory)?
        {
            uncertain = true;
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
                // A current publisher can establish an equal-revision conflict.
                store
                    .promote_verified_recovery_head(identity, head, &history)
                    .map_err(|_| unavailable)?;
                return Ok(Some(false));
            }
            let saved = if witnesses.contains_key(&head.store) {
                None
            } else {
                load_recovery_witness(store, account, identity, Some(head.store))?
            };
            let held = witnesses.get(&head.store).or(saved.as_ref());
            if held.is_some_and(|old| {
                !crate::governance_checkpoint_writer::retains_recovery_history(old, &history)
            }) {
                return Ok(Some(false));
            }
            store
                .promote_verified_recovery_head(identity, head, &history)
                .map(Some)
                .map_err(|_| unavailable)
        };
        match promote() {
            Ok(Some(true)) => {
                witnesses.insert(head.store, history);
                chosen.insert(head.store, candidate);
            }
            Ok(None) => uncertain = true,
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
    Ok(RecoveryEvidence {
        closure,
        authority,
        candidates,
        uncertain,
        friend_only_blocked,
    })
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
        let selection = reconcile_evidence(
            self.store(),
            account,
            binding,
            candidates,
            friends,
            issues.as_slice(),
        )?;
        assert!(raise_record_anchors(
            self,
            account,
            binding,
            &selection.candidates
        ));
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

fn load_recovery_witness(
    store: &hub_store::Store,
    account: AccountId,
    identity: RestoreDecisionIdentity,
    source: Option<StoreId>,
) -> Result<Option<ValidatedGovernanceClosure>, AccountRestoreReason> {
    store
        .verified_recovery_witness(identity, source)
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?
        .map(|operations| {
            ValidatedGovernanceClosure::validate(account, operations)
                .map_err(|_| AccountRestoreReason::MailboxUnavailable)
        })
        .transpose()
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

/// Raises backup anchors only after final per-store and publisher admission.
pub(super) fn raise_record_anchors(
    app: &crate::HubApp,
    account: AccountId,
    identity: RestoreDecisionIdentity,
    candidates: &[RecoveryCandidate],
) -> bool {
    let Some(version) = candidates
        .iter()
        .filter_map(RecoveryCandidate::newest_backup)
        .max()
    else {
        return true;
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
        && !remember_locator_heads(app.store(), identity, locator.recovery.as_slice()).is_empty()
    {
        return Err(AccountRestoreReason::MailboxUnavailable);
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut batch = gather_with_floors(app, keys, endpoint, stores, identity, deadline).await?;
    let evidence = reconcile_evidence(
        app.store(),
        account,
        identity,
        std::mem::take(&mut batch.candidates),
        &[],
        &batch.issues,
    )?;
    batch.candidates = evidence.candidates;
    let _ = raise_record_anchors(app, account, identity, &batch.candidates);
    Ok(batch)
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
mod tests;
