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
use crate::mailbox::restore::{
    RecoveryHistoryBinding, RestoreHistorySources, select_restore_history,
};

/// Every complete source reached before the finite gathering deadline.
pub(super) struct Sources {
    /// Full encrypted candidates and explicit partial/unreachable observations.
    pub(super) mailbox: Option<crate::account_restore::mailbox::GatheredMailboxRecovery>,
    /// Complete authenticated friend histories, bounded to eight.
    pub(super) histories: Vec<hub_net::friend_recovery::FetchedRecoveryClosure>,
    /// F2: the mailbox read again right before the commit, preferred when it selects a strictly
    /// longer governance (a checkpoint that landed while the restore gathered).
    pub(super) reread: Option<crate::account_restore::mailbox::GatheredMailboxRecovery>,
}
/// Selects only a nonempty set of complete sources; partial stages remain local.
pub(super) fn gathered(
    mailbox: Option<crate::account_restore::mailbox::GatheredMailboxRecovery>,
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
    app.account_restore.freshness_uncertain.store(
        input
            .sources
            .mailbox
            .as_ref()
            .is_none_or(|source| !source.issues.is_empty()),
        Ordering::Release,
    );
    let candidates = input
        .sources
        .mailbox
        .map(|source| source.candidates)
        .unwrap_or_default();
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
    let with_mailbox = !candidates.is_empty();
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
        Err(error) if with_mailbox && !input.sources.histories.is_empty() => {
            tracing::info!(
                ?error,
                "restore: the mailbox records were unusable; friends only"
            );
            let (histories, _) = prepare(&input.sources.histories);
            select_restore_history(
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
            .map_err(reason)?
        }
        Err(error) => return Err(reason(error)),
    };
    // F2: the re-read wins only when its selection holds strictly more accepted governance.
    let selected = match input.sources.reread.take() {
        Some(fresh) => {
            let (histories, _) = prepare(&input.sources.histories);
            match select_restore_history(
                app.store(),
                input.status.account_id,
                RestoreHistorySources {
                    mailbox: fresh.candidates,
                    histories,
                },
                false,
                binding(),
                pins,
            ) {
                Ok(fresh)
                    if crate::governance_checkpoint_writer::prefer_reread(
                        input.status.account_id,
                        selected.history.governance(),
                        fresh.history.governance(),
                    ) =>
                {
                    tracing::info!("restore: the mailbox re-read holds newer governance");
                    fresh
                }
                _ => selected,
            }
        }
        None => selected,
    };
    // m2: a friend's closure pruned below a newer checkpoint refuses an authorization over the
    // selected heads (its parents are pruned there). The root is open here: the authorization is
    // signed over that closure's heads instead.
    let selected = {
        let fetched = input
            .sources
            .histories
            .iter()
            .map(|history| history.governance())
            .collect::<Vec<_>>();
        match crate::governance_checkpoint_writer::pruned_past(
            input.status.account_id,
            selected.history.governance(),
            &fetched,
        )
        .and_then(|index| input.sources.histories.get(index))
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
                    Ok(pruned) => {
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
                }
            }
            None => selected,
        }
    };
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
