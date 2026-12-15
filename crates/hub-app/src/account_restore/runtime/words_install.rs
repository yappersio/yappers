//! Complete reached histories select root activation independently of transport.
//! Shared blocking admission and the restore-owner fence survive cancellation.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use crate::account_restore::mailbox::GatheredMailboxRecovery;
use crate::governance_checkpoint_writer::recovery_history_covers;
use crate::mailbox::restore::{
    RecoveryCandidate, RecoveryHistoryBinding, RestoreHistorySources, select_restore_history,
};
use std::collections::BTreeMap;

/// Every complete source reached before the finite gathering deadline.
pub(super) struct Sources {
    /// Full encrypted candidates and explicit partial/unreachable observations.
    pub(super) mailbox: Option<GatheredMailboxRecovery>,
    /// Complete authenticated friend histories, bounded to eight.
    pub(super) histories: Vec<hub_net::friend_recovery::FetchedRecoveryClosure>,
    /// Last finite mailbox read before the commit.
    pub(super) reread: Option<GatheredMailboxRecovery>,
    /// A final pass may time out after recording an observation.
    pub(super) reread_incomplete: bool,
}
/// Selects only a nonempty set of complete sources; partial stages remain local.
pub(super) fn gathered(
    mailbox: Option<GatheredMailboxRecovery>,
    histories: Vec<hub_net::friend_recovery::FetchedRecoveryClosure>,
    error: Option<Reason>,
) -> Result<Sources, Reason> {
    if mailbox
        .as_ref()
        .is_some_and(|source| !source.candidates.is_empty())
        || !histories.is_empty()
    {
        Ok(Sources {
            mailbox,
            histories,
            reread: None,
            reread_incomplete: false,
        })
    } else {
        Err(error.unwrap_or(Reason::HistoryNotFound))
    }
}

/// Exact owner/journal inputs for one synchronous root activation commit.
pub(super) struct Commit {
    /// Current pending journal generation and claimant.
    pub(super) status: hub_store::AccountRestoreJournalStatus,
    /// Complete gathered evidence; no partial record is converted into authority.
    pub(super) sources: Sources,
    /// Account and journal attempt used by both mailbox passes.
    pub(super) floor_identity: hub_store::RestoreDecisionIdentity,
    /// Existing app restore-owner generation.
    pub(super) owner: u64,
    /// Existing cancellation fence, retained after async waiter cancellation.
    pub(super) cancel: CancellationToken,
    /// Existing progress publisher, never a remote success receipt.
    pub(super) sender: watch::Sender<AccountRestoreStatus>,
}

/// Verifies and commits behind the shared bounded disk lane. No writer crosses await.
pub(super) async fn finish(
    app: Arc<crate::HubApp>,
    keys: Arc<RestoreCredentials>,
    input: Commit,
) -> Result<hub_store::FinalizedAccountRestore, Reason> {
    let resources = app
        .mailbox_resources
        .get(input.status.account_id)
        .map_err(|_| Reason::MailboxUnavailable)?;
    let permit = Arc::clone(&resources.setup)
        .try_acquire_owned()
        .map_err(|_| Reason::MailboxUnavailable)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        install(&app, &keys, input)
    })
    .await
    .map_err(|_| Reason::InvalidHistory)?
}

/// Why a restore whose reached friend histories were all left out, with no mailbox candidate,
/// stops this attempt. Only a history this app cannot read is permanent; any other left-out
/// history came from the friends reached this time, and a later attempt may reach others.
fn no_source_left(unsupported: bool) -> Reason {
    if unsupported {
        Reason::Unsupported
    } else {
        Reason::HistoryNotFound
    }
}

fn current_candidates(
    store: &hub_store::Store,
    account: AccountId,
    identity: hub_store::RestoreDecisionIdentity,
    first: Vec<RecoveryCandidate>,
    fresh: Vec<RecoveryCandidate>,
    blocked: &mut bool,
    excluded: &mut Vec<hub_viewbase::ValidatedMailboxAuthority>,
) -> Vec<RecoveryCandidate> {
    let mut candidates: BTreeMap<_, _> = first
        .into_iter()
        .map(|candidate| (candidate.recovery_head().store, candidate))
        .collect();
    for candidate in fresh {
        let head = candidate.recovery_head();
        if let Some(prior) = candidates.get(&head.store) {
            if head == prior.recovery_head() {
                continue;
            }
            if !candidate.has_current_publisher().unwrap_or(false)
                || !recovery_history_covers(
                    account,
                    prior.authority().operations(),
                    candidate.authority().operations(),
                )
            {
                *blocked = true;
                continue;
            }
        }
        candidates.insert(head.store, candidate);
    }
    candidates.into_values().filter(|candidate| {
        let head = candidate.recovery_head();
        match store.verified_recovery_head_refuses(identity, head) {
            Ok(false) => true,
            refused => {
                tracing::warn!(?refused, store = ?head.store, "restore: previously gathered head no longer stands");
                *blocked = true;
                excluded.push(candidate.authority().clone());
                false
            }
        }
    }).collect()
}

fn install(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    mut input: Commit,
) -> Result<hub_store::FinalizedAccountRestore, Reason> {
    if !owned(app, input.owner, &input.cancel) {
        return Err(Reason::ActivationFailed);
    }
    // RS-1: a friend history that does not prepare is left out; the restore fails only when
    // no source is left.
    let prepare = |fetched: &[hub_net::friend_recovery::FetchedRecoveryClosure]| {
        let mut unsupported = false;
        let mut histories = Vec::new();
        for history in fetched {
            match app
                .store()
                .prepare_account_restore_history(history.snapshot(), history.governance())
            {
                Ok(prepared) => histories.push(prepared),
                Err(error) => {
                    unsupported |= matches!(error, hub_store::StoreError::UnknownBody(_));
                    tracing::info!(%error, "restore: a friend history was left out");
                }
            }
        }
        (histories, unsupported)
    };
    let (histories, unsupported) = prepare(&input.sources.histories);
    let first = input.sources.mailbox.take();
    let fresh = input.sources.reread.take();
    let passes = first.iter().chain(fresh.iter());
    let mut blocked = passes
        .clone()
        .any(GatheredMailboxRecovery::freshness_blocked);
    let uncertain = input.sources.reread_incomplete
        || first.is_none()
        || passes.clone().any(|source| !source.issues.is_empty());
    if passes.clone().any(|source| source.anchor_pending) {
        app.account_restore
            .backup_anchor
            .ensure(app.store(), input.status.account_id)
            .map_err(|_| Reason::MailboxUnavailable)?;
    }
    let mut excluded = Vec::new();
    let candidates = current_candidates(
        app.store(),
        input.status.account_id,
        input.floor_identity,
        first.map(|source| source.candidates).unwrap_or_default(),
        fresh.map(|source| source.candidates).unwrap_or_default(),
        &mut blocked,
        &mut excluded,
    );
    app.account_restore
        .freshness_uncertain
        .store(uncertain || blocked, Ordering::Release);
    if candidates.is_empty() && blocked {
        return Err(Reason::MailboxUnavailable);
    }
    if candidates.is_empty() && histories.is_empty() {
        return Err(no_source_left(unsupported));
    }
    let catalog = app
        .mailbox_catalog()
        .map_err(|_| Reason::MailboxUnavailable)?;
    let binding = || RecoveryHistoryBinding {
        claimant: input.status.endpoint_id,
        nonce: keys.nonce,
    };
    let pins = |store| catalog.pin(store).map(|pin| pin.service_key());
    let reason = |error: crate::mailbox::restore::RestoreError| match error {
        crate::mailbox::restore::RestoreError::Record(error) if error.is_unknown() => {
            Reason::Unsupported
        }
        _ => Reason::InvalidHistory,
    };
    let mailbox_evidence = candidates
        .iter()
        .map(|candidate| candidate.authority().clone())
        .collect::<Vec<_>>();
    let selected = match select_restore_history(
        app.store(),
        input.status.account_id,
        RestoreHistorySources {
            mailbox: candidates,
            histories,
        },
        false,
        binding(),
        pins,
    ) {
        Ok(selected) => selected,
        // RS-1: mailbox records no current publisher signed do not throw the friends'
        // histories away: those alone still select, without the mailbox control.
        Err(error)
            if !blocked && !mailbox_evidence.is_empty() && !input.sources.histories.is_empty() =>
        {
            tracing::info!(
                ?error,
                "restore: the mailbox records were unusable; friends only"
            );
            let (histories, _) = prepare(&input.sources.histories);
            let friend = select_restore_history(
                app.store(),
                input.status.account_id,
                RestoreHistorySources {
                    mailbox: Vec::new(),
                    histories,
                },
                false,
                binding(),
                pins,
            )
            .map_err(reason)?;
            if !mailbox_evidence.iter().all(|witness| {
                recovery_history_covers(
                    input.status.account_id,
                    witness.operations(),
                    friend.history.governance(),
                )
            }) {
                return Err(Reason::MailboxUnavailable);
            }
            friend
        }
        Err(_) if blocked => return Err(Reason::MailboxUnavailable),
        Err(error) => return Err(reason(error)),
    };
    // m2: a friend's closure pruned below a newer checkpoint refuses an authorization over the
    // selected heads (its parents are pruned there). The root is open here: the authorization is
    // signed over that closure's heads instead.
    let selected = if blocked {
        selected
    } else {
        let fetched = input
            .sources
            .histories
            .iter()
            .filter(|history| {
                let snapshot = history.snapshot();
                snapshot.account_id == input.status.account_id
                    && snapshot.claimant_endpoint_id == input.status.endpoint_id
                    && snapshot.nonce == keys.nonce
            })
            .collect::<Vec<_>>();
        let operations = fetched
            .iter()
            .map(|history| history.governance())
            .collect::<Vec<_>>();
        match crate::governance_checkpoint_writer::pruned_past(
            input.status.account_id,
            selected.history.governance(),
            &operations,
        )
        .and_then(|index| fetched.get(index).copied())
        {
            Some(pruned) => {
                let (histories, _) = prepare(std::slice::from_ref(pruned));
                match select_restore_history(
                    app.store(),
                    input.status.account_id,
                    RestoreHistorySources {
                        mailbox: Vec::new(),
                        histories,
                    },
                    false,
                    binding(),
                    pins,
                ) {
                    Ok(pruned)
                        if recovery_history_covers(
                            input.status.account_id,
                            selected.history.governance(),
                            pruned.history.governance(),
                        ) =>
                    {
                        tracing::info!(
                            "restore: a friend's copy pruned past the selected heads; \
                             authorizing over its heads"
                        );
                        pruned
                    }
                    Err(error) => {
                        tracing::info!(?error, "restore: the pruned friend copy did not select");
                        selected
                    }
                    Ok(_) => selected,
                }
            }
            None => selected,
        }
    };
    if !excluded.iter().all(|witness| {
        recovery_history_covers(
            input.status.account_id,
            witness.operations(),
            selected.history.governance(),
        )
    }) {
        return Err(Reason::MailboxUnavailable);
    }
    // Rank 35, path 1: the Spaces only the records this selection installs carry.
    let recovered_spaces = selected
        .control
        .as_ref()
        .map(|control| control.spaces().to_vec())
        .unwrap_or_default();
    let history = selected.history;
    let complete =
        hub_viewbase::validate_complete_governance(input.status.account_id, history.governance())
            .map_err(|_| Reason::InvalidHistory)?;
    let height = history
        .governance()
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .and_then(|height| height.checked_add(1))
        .ok_or(Reason::InvalidHistory)?;
    if history.snapshot().manifest.id_body.active_devices.len() >= hub_core::limits::ACTIVE_DEVICES
    {
        return Err(Reason::DeviceLimit);
    }
    let (authorization, activation) = authorize_restored_device(
        keys,
        input.status.endpoint_id,
        GovernanceRefs::new(complete.reduction().governance_heads.clone())
            .map_err(|_| Reason::InvalidHistory)?,
        height,
        &history.snapshot().commitment,
    )
    .map_err(|_| Reason::InvalidHistory)?;
    set_phase(
        app,
        input.owner,
        &input.cancel,
        &input.sender,
        &mut input.status,
        Phase::AuthorizingDevice,
    )?;
    let guard = app
        .account_restore
        .cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !owned(app, input.owner, &input.cancel) {
        return Err(Reason::ActivationFailed);
    }
    if let Some(control) = selected.control {
        control
            .commit(app.store())
            .map_err(|_| Reason::InvalidHistory)?;
    }
    // Rank 35: the Spaces go to their candidates file before the identity commits. A retry
    // after that commit skips this install, so a failure or a crash in the steps after it
    // would otherwise lose the Spaces only the recovery record named. A merge repeated by a
    // retry before the commit keeps each candidate once.
    if recovered_spaces.is_empty() {
        tracing::info!("restore: the mailbox recovery record brought no Spaces");
    }
    for directory in &recovered_spaces {
        crate::account_restore::spaces::merge(
            app,
            directory,
            crate::account_restore::spaces::SpacesSource::MailboxRecord,
            None,
        );
    }
    let binding = keys.device.opened_binding().ok_or(Reason::InvalidHistory)?;
    let finalized = app
        .store()
        .finalize_account_restore(
            input.status.attempt_generation,
            &history,
            &authorization,
            &activation,
            binding,
            unix_now_ms_saturating(),
        )
        .map_err(|_| Reason::ActivationFailed)?;
    drop(guard);
    app.rebuild_current_account_authority(input.status.account_id)
        .map_err(|_| Reason::ActivationFailed)?;
    if app
        .store()
        .mailbox()
        .current_control_image(input.status.account_id)
        .map_err(|_| Reason::InvalidHistory)?
        .is_some()
    {
        crate::account_restore::root_reconcile::slot::admit(app, &keys.root, keys.device.device())
            .map_err(|_| Reason::ActivationFailed)?;
    }
    // Written after the restore's authorization, so its parents stay the fetched heads; the
    // checkpoint then covers the restored device too. A failure leaves the restore standing.
    crate::governance_checkpoint_writer::checkpoint_after_restore(
        app,
        keys.root.root(),
        keys.device.device(),
        input.status.account_id,
    );
    app.rebuild_account_view(input.status.account_id)
        .map_err(|_| Reason::ActivationFailed)?;
    Ok(finalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A friend history that does not prepare says nothing about the next attempt: another
    /// friend that comes online later can still answer, so the driver keeps retrying. Only
    /// a history this app cannot read stops it.
    #[test]
    fn histories_left_out_keep_the_restore_retrying() {
        assert!(!crate::account_restore::permanent_reason(no_source_left(
            false
        )));
        assert_eq!(no_source_left(true), Reason::Unsupported);
    }
}
