//! Root reconciliation opens only encrypted recovery records and installs their
//! gathered authority under the existing restore-owner cancellation fence.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use crate::account_restore::mailbox::{
    RecoveryOwner, flush_record_anchors, reconcile_evidence, resume_recovery_jobs,
};
use crate::mailbox::restore::prepare_recovery_with_authority;
use hub_core::governance::GovernanceRefs;
use hub_viewbase::ValidatedGovernanceClosure;

/// Downloads one finite pass, then retains a shared worker permit through all
/// signature checks, root signing and durable reconciliation after cancellation.
pub(in crate::account_restore) async fn refresh_initialized_history(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    identity: hub_store::LocalIdentity,
    endpoint: &hub_net::IrohEndpoint,
    owner: u64,
    cancel: &CancellationToken,
) -> Result<(), AccountRestoreReason> {
    app.account_restore
        .freshness_uncertain
        .store(true, Ordering::Release);
    let floor_identity = crate::run_store_work(|| {
        app.store()
            .account_backup_adoptions()
            .restore_identity(identity.account_id())
    })
    .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let fence = RecoveryOwner {
        app,
        generation: owner,
        cancel,
    };
    crate::run_store_work(|| flush_record_anchors(fence, identity.account_id(), floor_identity))?;
    let stores = crate::account_restore::mailbox::source_ids(app, identity.account_id()).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let gathered = crate::account_restore::mailbox::gather_with_floors(
        app,
        keys,
        endpoint,
        &stores,
        floor_identity,
        deadline,
        Some(fence),
    )
    .await?;
    let resources = app
        .mailbox_resources
        .get(identity.account_id())
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let permit = Arc::clone(&resources.setup)
        .try_acquire_owned()
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let (app, keys, cancel) = (Arc::clone(app), Arc::clone(keys), cancel.clone());
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        install(
            &app,
            &keys,
            identity,
            owner,
            &cancel,
            floor_identity,
            gathered,
        )
    })
    .await
    .map_err(|_| AccountRestoreReason::InvalidHistory)?
}

fn install(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    identity: hub_store::LocalIdentity,
    owner: u64,
    cancel: &CancellationToken,
    floor_identity: hub_store::RestoreDecisionIdentity,
    gathered: crate::account_restore::mailbox::GatheredMailboxRecovery,
) -> Result<(), AccountRestoreReason> {
    if !active(app, owner, cancel) {
        return Err(AccountRestoreReason::ActivationFailed);
    }
    let account = identity.account_id();
    let fence = RecoveryOwner {
        app,
        generation: owner,
        cancel,
    };
    let local = crate::pairing_authorization::load_current_governance(app.store(), account)
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let local_closure =
        ValidatedGovernanceClosure::validate(account, local.operations().iter().cloned())
            .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let candidates = resume_recovery_jobs(
        app,
        keys,
        floor_identity,
        gathered.candidates,
        std::slice::from_ref(&local_closure),
        &gathered.issues,
        fence,
    )?;
    let evidence = reconcile_evidence(
        app.store(),
        account,
        floor_identity,
        candidates,
        &gathered.issues,
        Some(fence),
    )?;
    if evidence.candidates.is_empty() {
        return Err(AccountRestoreReason::MailboxUnavailable);
    }
    flush_record_anchors(fence, account, floor_identity)?;
    let authority = evidence.authority;
    let proof = app
        .store()
        .prepare_mailbox_account_restore_history(
            &authority,
            identity.iroh_endpoint_id(),
            keys.nonce,
        )
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let catalog = app
        .mailbox_catalog()
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let recovery = prepare_recovery_with_authority(
        app.store(),
        account,
        evidence.candidates,
        authority,
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    )
    .map_err(|error| {
        if error.control_pending() {
            AccountRestoreReason::MailboxUnavailable
        } else {
            AccountRestoreReason::InvalidHistory
        }
    })?;
    let complete = evidence.closure.complete_governance();
    if local_closure.operations() != evidence.closure.operations() {
        let union_authority = complete
            .authority_snapshot()
            .map_err(|_| AccountRestoreReason::InvalidHistory)?;
        if !union_authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == identity.device_id()
                    && entry.device_generation == identity.device_generation()
                    && entry.signing_public_key == keys.device.device().signing_key().public_key()
                    && entry.encryption_public_key
                        == keys.device.device().encryption_key().public_key()
                    && entry.iroh_endpoint_id == identity.iroh_endpoint_id()
            })
        {
            return Err(AccountRestoreReason::InvalidHistory);
        }
        let height = evidence
            .closure
            .operations()
            .iter()
            .map(|op| op.unsigned.id_body.logical_height)
            .max()
            .and_then(|height| height.checked_add(1))
            .ok_or(AccountRestoreReason::InvalidHistory)?;
        let descendant = keys
            .root
            .root()
            .authorize_device(
                keys.device.device(),
                identity.iroh_endpoint_id(),
                GovernanceRefs::new(complete.reduction().governance_heads.as_slice().to_vec())
                    .map_err(|_| AccountRestoreReason::InvalidHistory)?,
                height,
            )
            .map_err(|_| AccountRestoreReason::InvalidHistory)?;
        {
            let _slot = app
                .account_restore
                .cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !active(app, owner, cancel) {
                return Err(AccountRestoreReason::ActivationFailed);
            }
            recovery
                .commit(app.store())
                .map_err(|_| AccountRestoreReason::InvalidHistory)?;
            app.store()
                .repair_initialized_account_recovery(
                    &proof,
                    &descendant,
                    keys.device
                        .opened_binding()
                        .ok_or(AccountRestoreReason::InvalidHistory)?,
                    unix_now_ms_saturating(),
                )
                .map_err(|_| AccountRestoreReason::ActivationFailed)?;
        }
    } else {
        let _slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !active(app, owner, cancel) {
            return Err(AccountRestoreReason::ActivationFailed);
        }
        recovery
            .commit(app.store())
            .map_err(|_| AccountRestoreReason::InvalidHistory)?;
        app.store()
            .refresh_initialized_account_recovery_route(
                &proof,
                keys.device
                    .opened_binding()
                    .ok_or(AccountRestoreReason::InvalidHistory)?,
            )
            .map_err(|_| AccountRestoreReason::ActivationFailed)?;
    }
    app.rebuild_current_account_authority(identity.account_id())
        .map_err(|_| AccountRestoreReason::ActivationFailed)?;
    super::slot::admit(app, &keys.root, keys.device.device()).map_err(|error| {
        tracing::debug!(?error, "restored own slot admission remains pending");
        AccountRestoreReason::ActivationFailed
    })?;
    crate::account_view_publication::retry_view_publication(|| {
        app.rebuild_account_view(identity.account_id())
    })
    .map_err(|_| AccountRestoreReason::ActivationFailed)?;
    if active(app, owner, cancel) {
        app.account_restore
            .freshness_uncertain
            .store(evidence.uncertain, Ordering::Release);
    }
    Ok(())
}
