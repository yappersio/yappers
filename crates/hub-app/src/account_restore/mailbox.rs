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
use hub_core::mailbox::ids::StoreId;

/// Complete candidates and scoped uncertainty from one finite restore pass.
pub(super) struct GatheredMailboxRecovery {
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
    /// C4b: this source served a recovery record older than the one the account's sibling
    /// locator names: a replay, never installed.
    Replayed(StoreId),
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
/// C4b: a record older than the head `locator` names for its store is refused as a replay.
pub(super) async fn gather(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    endpoint: &hub_net::IrohEndpoint,
    stores: &[StoreId],
    locator: Option<&hub_core::sibling_locator::SiblingLocator>,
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
        candidates: Vec::new(),
        issues: Vec::new(),
    };
    for source in stores {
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
                        if locator.is_some_and(|locator| candidate.older_than(locator)) {
                            result.issues.push(RecoverySourceIssue::Replayed(*source));
                        } else {
                            // RT-12: the newest backup the record names anchors this restore.
                            if let Some(version) = candidate.newest_backup() {
                                app.account_restore
                                    .backup_anchor
                                    .raise(app.store(), keys.root.root().account_id(), version)
                                    .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
                            }
                            result.candidates.push(candidate);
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
