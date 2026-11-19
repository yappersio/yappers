//! Complete mailbox and authenticated backup histories contribute to one local
//! activation selection. Transport snapshots stay exact and optional (I15/I34).
use super::selection::{RecoveryHistoryBinding, gather_authority};
use super::*;

/// Complete inputs gathered during this same finite restore attempt.
pub struct RestoreHistorySources {
    /// Opened encrypted mailbox records, with publisher checks still outstanding.
    pub mailbox: Vec<RecoveryCandidate>,
    /// Independently verified friend/backup histories bound to this local attempt.
    pub histories: Vec<hub_store::VerifiedAccountRestoreHistory>,
}

/// Root activation and mailbox control have separate capabilities and commit owners.
pub struct SelectedRestoreHistory {
    /// Complete gathered local history; any friend snapshot is the exact original.
    pub history: hub_store::VerifiedAccountRestoreHistory,
    /// Checked encrypted control state, absent for friend/backup-only recovery.
    pub control: Option<PreparedRecovery>,
}

/// Combines every complete reached history before choosing root activation input.
/// No account state, key, route or membership is installed by selection itself.
pub fn select_restore_history(
    store: &hub_store::Store,
    account: AccountId,
    sources: RestoreHistorySources,
    devices_declared_lost: bool,
    binding: RecoveryHistoryBinding,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<SelectedRestoreHistory, RestoreError> {
    if sources.histories.len() > 8
        || sources.mailbox.len() > 3
        || (sources.mailbox.is_empty() && sources.histories.is_empty())
    {
        return Err(RestoreError::Sources);
    }
    if devices_declared_lost {
        return Err(RestoreError::ResetRequired);
    }
    // RS-1: one friend's unusable history (another attempt's, invalid, or in conflict with the
    // rest) is left out; it never fails the histories that agree.
    let mut gathered = Vec::new();
    let mut bound = Vec::new();
    for history in sources.histories {
        let snapshot = history.snapshot();
        if snapshot.account_id != account
            || snapshot.claimant_endpoint_id != binding.claimant
            || snapshot.nonce != binding.nonce
        {
            tracing::info!("restore: a friend history for another attempt was left out");
            continue;
        }
        match ValidatedMailboxAuthority::validate(account, history.governance().to_vec())
            .and_then(|authority| authority.with_manifest(snapshot.manifest.clone()))
        {
            Ok(authority) => {
                gathered.push(authority);
                bound.push(history);
            }
            Err(error) => tracing::info!(?error, "restore: an invalid friend history was left out"),
        }
    }
    if sources.mailbox.is_empty() && gathered.is_empty() {
        return Err(RestoreError::Sources);
    }
    let authority = if sources.mailbox.is_empty() {
        let mut authority = store
            .mailbox()
            .load_control_authority(account, account)
            .map_err(AuthorityError::from)?;
        for incoming in &gathered {
            authority = Some(match authority {
                Some(current) => match current.union(incoming) {
                    Ok(union) => union,
                    Err(error) => {
                        tracing::info!(
                            ?error,
                            "restore: a conflicting friend history was left out"
                        );
                        current
                    }
                },
                None => incoming.clone(),
            });
        }
        authority.ok_or(RestoreError::Sources)?
    } else {
        gather_authority(store, account, &sources.mailbox, &gathered, false)?
    };
    authority
        .manifest()
        .map_err(|_| RestoreError::ResetRequired)?;
    let mut matching = None;
    for history in bound {
        if history.governance() == authority.operations()
            && authority
                .clone()
                .with_manifest(history.snapshot().manifest.clone())
                .is_ok()
        {
            matching = Some(history);
            break;
        }
    }
    let history = match matching {
        Some(history) => history,
        None => store
            .prepare_mailbox_account_restore_history(&authority, binding.claimant, binding.nonce)
            .map_err(hub_store::mailbox::MailboxError::from)
            .map_err(AuthorityError::from)?,
    };
    let control = if sources.mailbox.is_empty() {
        None
    } else {
        Some(prepare_recovery(
            store,
            account,
            sources.mailbox,
            &gathered,
            false,
            pins,
        )?)
    };
    Ok(SelectedRestoreHistory { history, control })
}
