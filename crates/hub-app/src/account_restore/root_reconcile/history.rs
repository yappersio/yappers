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
use hub_core::governance::GovernanceRefs;
use std::collections::HashMap;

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
    let stores = crate::account_restore::mailbox::source_ids(app, identity.account_id()).await?;
    let floor_identity = crate::run_store_work(|| {
        app.store()
            .account_backup_adoptions()
            .restore_identity(identity.account_id())
    })
    .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let gathered = crate::account_restore::mailbox::gather_with_floors(
        app,
        keys,
        endpoint,
        &stores,
        floor_identity,
        &[],
    )
    .await?;
    let uncertainty = gathered.uncertainty();
    app.account_restore
        .freshness_uncertain
        .store(uncertainty.is_some(), Ordering::Release);
    if gathered.candidates.is_empty() {
        return Err(uncertainty.unwrap_or(AccountRestoreReason::HistoryNotFound));
    }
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
        install(&app, &keys, identity, owner, &cancel, gathered)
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
    gathered: crate::account_restore::mailbox::GatheredMailboxRecovery,
) -> Result<(), AccountRestoreReason> {
    if !active(app, owner, cancel) {
        return Err(AccountRestoreReason::ActivationFailed);
    }
    if gathered.anchor_pending {
        app.account_restore
            .backup_anchor
            .ensure(app.store(), identity.account_id())
            .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    }
    let local =
        crate::pairing_authorization::load_current_governance(app.store(), identity.account_id())
            .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let complete_local = hub_viewbase::ValidatedMailboxAuthority::validate(
        identity.account_id(),
        local.operations().to_vec(),
    )
    .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let proof = crate::mailbox::restore::prepare_recovery_history(
        app.store(),
        identity.account_id(),
        &gathered.candidates,
        std::slice::from_ref(&complete_local),
        false,
        crate::mailbox::restore::RecoveryHistoryBinding {
            claimant: identity.iroh_endpoint_id(),
            nonce: keys.nonce,
        },
    )
    .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let catalog = app
        .mailbox_catalog()
        .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
    let current = local
        .complete()
        .authority_snapshot()
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let remote = &proof.snapshot().manifest;
    let mut union = HashMap::with_capacity(local.operations().len());
    let mut operations = local.operations().to_vec();
    for op in local.operations() {
        union.insert(op.unsigned.governance_op_id, op);
    }
    for op in proof.governance() {
        match union.entry(op.unsigned.governance_op_id) {
            std::collections::hash_map::Entry::Occupied(entry) if *entry.get() != op => {
                return Err(AccountRestoreReason::InvalidHistory);
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(op);
                operations.push(op.clone());
            }
            std::collections::hash_map::Entry::Occupied(_) => {}
        }
    }
    for op in gathered
        .candidates
        .iter()
        .flat_map(|candidate| candidate.authority().operations())
    {
        if union
            .get(&op.unsigned.governance_op_id)
            .is_some_and(|known| *known != op)
        {
            return Err(AccountRestoreReason::InvalidHistory);
        }
    }
    let recovery = crate::mailbox::restore::prepare_recovery(
        app.store(),
        identity.account_id(),
        gathered.candidates,
        std::slice::from_ref(&complete_local),
        false,
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    )
    .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let needs_descendant = operations.len() > local.operations().len()
        || (current.manifest().id_body.generation == remote.id_body.generation
            && current.manifest().manifest_id != remote.manifest_id);
    if needs_descendant {
        let complete =
            hub_viewbase::validate_complete_governance(identity.account_id(), &operations)
                .map_err(|_| AccountRestoreReason::InvalidHistory)?;
        if !crate::governance_checkpoint_writer::retains_recovery_history(
            local.operations(),
            local.complete().reduction(),
            &operations,
            complete.reduction(),
        ) {
            return Err(AccountRestoreReason::MailboxUnavailable);
        }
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
        let height = operations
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
    Ok(())
}
