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
use crate::account_restore::mailbox::{
    GatheredMailboxRecovery, RecoveryOwner, RecoverySourceIssue, flush_record_anchors,
    reconcile_evidence, remember_locator_heads, resume_recovery_jobs,
};
use crate::mailbox::restore::{
    SelectedRestoreHistory, prepare_recovery_with_authority, recovery_control_or_friend,
};
use hub_viewbase::ValidatedGovernanceClosure;

/// Every complete source reached before the finite gathering deadline.
pub(super) struct Sources {
    /// Full encrypted candidates and explicit partial/unreachable observations.
    pub(super) mailbox: Option<GatheredMailboxRecovery>,
    /// Complete authenticated friend histories, bounded to eight.
    pub(super) histories: Vec<hub_net::friend_recovery::FetchedRecoveryClosure>,
    /// Preserve the transport reason if no verified input can be recovered.
    pub(super) error: Option<Reason>,
    /// Last finite mailbox read before the commit.
    pub(super) reread: Option<GatheredMailboxRecovery>,
    /// A locator lookup or final source enumeration was incomplete.
    pub(super) reread_incomplete: bool,
}
/// A replay or timeout can be the only network response after a crash.
/// Decide availability after the final read and reopening saved streams.
pub(super) fn gathered(
    mailbox: Option<GatheredMailboxRecovery>,
    histories: Vec<hub_net::friend_recovery::FetchedRecoveryClosure>,
    error: Option<Reason>,
) -> Sources {
    Sources {
        mailbox,
        histories,
        error,
        reread: None,
        reread_incomplete: false,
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

fn install(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    mut input: Commit,
) -> Result<hub_store::FinalizedAccountRestore, Reason> {
    if !owned(app, input.owner, &input.cancel) {
        return Err(Reason::ActivationFailed);
    }
    let account = input.status.account_id;
    let owner = RecoveryOwner {
        app,
        generation: input.owner,
        cancel: &input.cancel,
    };
    let mut independent = Vec::new();
    let mut friends = Vec::new();
    let mut unsupported = false;
    for friend in &input.sources.histories {
        let snapshot = friend.snapshot();
        if snapshot.account_id != account
            || snapshot.claimant_endpoint_id != input.status.endpoint_id
            || snapshot.nonce != keys.nonce
        {
            continue;
        }
        let history = match app
            .store()
            .prepare_account_restore_history(snapshot, friend.governance())
        {
            Ok(history) => history,
            Err(error) => {
                unsupported |= matches!(error, hub_store::StoreError::UnknownBody(_));
                tracing::info!(%error, "restore: a friend history was left out");
                continue;
            }
        };
        let Ok(closure) =
            ValidatedGovernanceClosure::validate(account, history.governance().iter().cloned())
        else {
            continue;
        };
        independent.push(closure);
        friends.push(history);
    }
    let mut candidates = Vec::new();
    let mut issues = Vec::new();
    let uncertain = input.sources.reread_incomplete || input.sources.mailbox.is_none();
    for batch in input
        .sources
        .mailbox
        .take()
        .into_iter()
        .chain(input.sources.reread.take())
    {
        candidates.extend(batch.candidates);
        issues.extend(batch.issues);
    }
    issues.extend(
        remember_locator_heads(app, input.floor_identity, &[], Some(owner))
            .into_iter()
            .map(RecoverySourceIssue::FloorUnavailable),
    );
    let candidates = resume_recovery_jobs(
        app,
        keys,
        input.floor_identity,
        candidates,
        &independent,
        &issues,
        owner,
    )?;
    if candidates.is_empty() && friends.is_empty() {
        return Err(if input.sources.histories.is_empty() {
            input.sources.error.unwrap_or(Reason::HistoryNotFound)
        } else {
            no_source_left(unsupported)
        });
    }
    let evidence = reconcile_evidence(
        app.store(),
        account,
        input.floor_identity,
        candidates,
        &issues,
        Some(owner),
    )?;
    if evidence.candidates.is_empty() && !evidence.friends_can_authorize(&independent) {
        return Err(Reason::MailboxUnavailable);
    }
    flush_record_anchors(owner, account, input.floor_identity)?;
    let freshness = uncertain || evidence.uncertain;
    let complete = evidence.closure.complete_governance();
    let authority = evidence.authority;
    let exact_friend = friends.into_iter().find(|friend| {
        friend.governance() == authority.operations()
            && authority
                .clone()
                .with_manifest(friend.snapshot().manifest.clone())
                .is_ok()
    });
    let friend_fallback = exact_friend.is_some() && !evidence.friend_only_blocked;
    let history = match exact_friend {
        Some(friend) => friend,
        None => app
            .store()
            .prepare_mailbox_account_restore_history(
                &authority,
                input.status.endpoint_id,
                keys.nonce,
            )
            .map_err(|_| Reason::InvalidHistory)?,
    };
    let control = if evidence.candidates.is_empty() {
        None
    } else {
        match app.mailbox_catalog() {
            Ok(catalog) => recovery_control_or_friend(
                prepare_recovery_with_authority(
                    app.store(),
                    account,
                    evidence.candidates,
                    authority,
                    |store| catalog.pin(store).map(|pin| pin.service_key()),
                ),
                friend_fallback,
            )
            .map_err(|error| {
                if error.control_pending() {
                    Reason::MailboxUnavailable
                } else {
                    Reason::InvalidHistory
                }
            })?,
            Err(_) if friend_fallback => None,
            Err(_) => return Err(Reason::MailboxUnavailable),
        }
    };
    let selected = SelectedRestoreHistory { history, control };
    // Rank 35, path 1: the Spaces only the records this selection installs carry.
    let recovered_spaces = selected
        .control
        .as_ref()
        .map(|control| control.spaces().to_vec())
        .unwrap_or_default();
    let history = selected.history;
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
    app.account_restore
        .freshness_uncertain
        .store(freshness, Ordering::Release);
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

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn floor_003_words_installs_the_interrupted_job_when_only_a_replay_arrives() {
        use crate::account_restore::mailbox::tests::four_store_catalog;
        use hub_store::mailbox::test_support::Fixture;
        let fixture = Fixture::new();
        let dir = tempfile::tempdir().unwrap();
        let open = || Arc::new(crate::HubApp::open(Some(dir.path())).unwrap());
        let app = open();
        let account = fixture.local.account();
        let password = || VaultPassword::new("J9 test password");
        app.import_account(
            &fixture.local.mnemonic.expose_words(),
            crate::InitialVaultProtector::Password(&password()),
        )
        .unwrap();
        let id = app
            .store()
            .account_backup_adoptions()
            .restore_identity(account)
            .unwrap();
        let job = app.stage_words_record(&fixture, 13);
        let older = app.stage_words_record(&fixture, 12);
        let read = |job| {
            crate::mailbox::restore::read_recovery_staged(
                app.store(),
                account,
                job,
                &fixture.local.mnemonic,
                |_| Some(hub_store::mailbox::test_support::owner_service().public_key()),
            )
            .unwrap()
        };
        app.store().remember_opened_recovery_job(id, job).unwrap();
        app.store()
            .interrupt_recovery_promotion_for_test(id, read(job).recovery_head())
            .unwrap();
        let stale = read(older).recovery_head();
        drop(app);
        let app = open();
        app.configure_mailbox_providers(four_store_catalog(), vec![stale.store])
            .unwrap();
        app.unlock_app_password(password(), unix_now_ms_saturating())
            .await
            .unwrap();
        let pending = app.store().pending_restore_material().unwrap().unwrap();
        let keys = app.account_restore.credentials(pending.nonce()).unwrap();
        let mut status = pending.status().clone();
        let (sender, _) = watch::channel(status.clone().into());
        let cancel = CancellationToken::new();
        let owner = app.account_restore.owner.load(Ordering::Acquire);
        set_phase(
            &app,
            owner,
            &cancel,
            &sender,
            &mut status,
            Phase::FetchingHistory,
        )
        .unwrap();
        assert!(
            app.store()
                .verified_recovery_head_is_older(id, stale)
                .unwrap()
        );
        let batch = || GatheredMailboxRecovery {
            stores: vec![stale.store],
            candidates: vec![],
            issues: vec![RecoverySourceIssue::Replayed(stale.store)],
        };
        let version = hub_core::account_backup::AccountBackupVersion {
            counter: 23,
            author_device_id: fixture.local.device.device_id(),
        };
        app.account_restore.backup_anchor.fail_next_raise();
        assert!(
            app.account_restore
                .backup_anchor
                .raise(app.store(), account, version)
                .is_err()
        );
        let mut sources = gathered(Some(batch()), vec![], Some(Reason::MailboxUnavailable));
        sources.reread = Some(batch());
        let result = finish(
            app.clone(),
            keys,
            Commit {
                status,
                sources,
                owner,
                cancel,
                sender,
                floor_identity: id,
            },
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.err());
        assert!(app.store().local_identity().unwrap().is_some());
        assert!(app.store().opened_recovery_jobs(id).unwrap().is_empty());
        drop(result);
        drop(app);
        let app = open();
        assert_eq!(
            app.store()
                .account_backup_adoptions()
                .restore_anchor(id)
                .unwrap(),
            Some(version)
        );
    }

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
