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
use std::collections::HashSet;

/// Complete candidates and scoped uncertainty from one finite restore pass.
pub(super) struct GatheredMailboxRecovery {
    /// Exact sources to use again in this pass's final read.
    pub(super) stores: Vec<StoreId>,
    /// Fully opened records; publisher checks still need the gathered union.
    pub(super) candidates: Vec<RecoveryCandidate>,
    /// Every partial or unreachable selected source in this finite pass.
    pub(super) issues: Vec<RecoverySourceIssue>,
    /// History can still be read while a failed backup anchor write awaits retry.
    pub(super) anchor_pending: bool,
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
    /// An unresolved replay or storage failure rules out an unguarded friend fallback.
    pub(super) fn freshness_blocked(&self) -> bool {
        self.issues.iter().any(|issue| {
            matches!(
                issue,
                RecoverySourceIssue::Replayed(_) | RecoverySourceIssue::FloorUnavailable(_)
            )
        })
    }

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

/// Each source continues only while durable pages advance, within its explicit byte allowance.
/// A stalled source returns to the owner's capped backoff without blocking another source.
/// Every pass checks the same durable, per-store freshness observations.
pub(super) async fn gather_with_floors(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    endpoint: &hub_net::IrohEndpoint,
    stores: &[StoreId],
    identity: RestoreDecisionIdentity,
    locator_heads: &[SiblingLocatorRecoveryHead],
) -> Result<GatheredMailboxRecovery, AccountRestoreReason> {
    if stores.is_empty()
        || stores.len() > 3
        || stores
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != stores.len()
    {
        return Err(AccountRestoreReason::MailboxUnavailable);
    }
    let attempt = hub_store::mailbox::acquisition::recovery_attempt(&keys.nonce);
    let mut result = GatheredMailboxRecovery {
        stores: stores.to_vec(),
        candidates: Vec::new(),
        issues: Vec::new(),
        anchor_pending: false,
    };
    let failed = remember_locator_heads(app.store(), identity, locator_heads);
    for source in stores {
        if failed.contains(source) {
            result
                .issues
                .push(RecoverySourceIssue::FloorUnavailable(*source));
            continue;
        }
        let mut resume = None;
        let mut previous = 0;
        for _ in 0..=hub_store::mailbox::restore::MAX_STAGED_RECORD_PAGES {
            let input = RecoveryDownload {
                root: &keys.root,
                attempt,
                resume,
                store: *source,
                now_ms: app
                    .message_clock()
                    .now_ms(hub_core::time::unix_now_ms_saturating()),
            };
            match download_recovery(app, endpoint, input).await {
                Ok(turn) => {
                    if let Some(candidate) = turn.candidate {
                        match crate::run_store_work(|| {
                            accept_candidate(app, identity, keys, &candidate)
                        }) {
                            Ok(anchor_pending) => {
                                result.anchor_pending |= anchor_pending;
                                result.candidates.push(candidate);
                            }
                            Err(issue) => result.issues.push(issue),
                        }
                        break;
                    }
                    let next = app
                        .store()
                        .mailbox()
                        .record_progress(keys.root.root().account_id(), turn.job)
                        .map_err(|_| AccountRestoreReason::InvalidHistory)?
                        .map_or(0, |progress| progress.row().next_page);
                    if next <= previous {
                        result.issues.push(RecoverySourceIssue::Pending(*source));
                        break;
                    }
                    previous = next;
                    resume = Some(turn.job);
                }
                Err(error) => {
                    result
                        .issues
                        .push(RecoverySourceIssue::Unavailable(*source, error));
                    break;
                }
            }
        }
    }
    Ok(result)
}

/// Keeps authenticated locator evidence even when source enumeration fails.
pub(super) fn remember_locator_heads(
    store: &hub_store::Store,
    identity: RestoreDecisionIdentity,
    heads: &[SiblingLocatorRecoveryHead],
) -> HashSet<StoreId> {
    crate::run_store_work(|| {
        heads.iter().filter_map(|&head| {
            store.observe_verified_recovery_head(identity, head).err().map(|error| {
                tracing::warn!(%error, store = ?head.store, "restore: could not save a locator head");
                head.store
            })
        }).collect()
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
    let identity = app
        .store()
        .account_backup_adoptions()
        .restore_identity(keys.root.root().account_id())
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let heads = locator.map_or(&[][..], |locator| locator.recovery.as_slice());
    gather_with_floors(app, keys, endpoint, stores, identity, heads).await
}

fn accept_candidate(
    app: &crate::HubApp,
    identity: RestoreDecisionIdentity,
    keys: &RestoreCredentials,
    candidate: &RecoveryCandidate,
) -> Result<bool, RecoverySourceIssue> {
    let head = candidate.recovery_head();
    let store = head.store;
    let publisher = candidate.has_current_publisher().unwrap_or(false);
    let stands = if publisher {
        app.store().observe_verified_recovery_head(identity, head)
    } else {
        app.store()
            .verified_recovery_head_refuses(identity, head)
            .map(|refused| !refused)
    }
    .map_err(|error| {
        tracing::warn!(%error, ?store, "restore: could not check a recovery head");
        RecoverySourceIssue::FloorUnavailable(store)
    })?;
    if !stands {
        return Err(RecoverySourceIssue::Replayed(store));
    }
    // A rejected publisher may still carry useful governance. Only a current
    // publisher with an admitted head can raise the backup anchor.
    let anchor_pending = if publisher && let Some(version) = candidate.newest_backup() {
        app.account_restore.backup_anchor.observe(
            app.store(),
            keys.root.root().account_id(),
            version,
        );
        !app.store()
            .account_backup_adoptions()
            .restore_anchor(identity)
            .is_ok_and(|saved| saved.is_some_and(|floor| floor >= version))
    } else {
        false
    };
    Ok(anchor_pending)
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
