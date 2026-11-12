//! The existing foreground retry owner resumes best-effort slots after durable ACT.
//! Every configured store shares one account lease, original deadline and byte allowance.
use super::*;
use crate::HubApp;
use hub_core::{
    governance::{DeviceActivatedPayload, GovernanceEnvelope},
    pairing_bootstrap::derive_pairing_bootstrap_hash,
    wire::GovernanceActionKind,
};
use hub_crypto::OsEntropy;
use std::sync::{Arc, atomic::Ordering};

/// Tries each already approved target once; missing/unavailable mailbox setup
/// leaves that store pending and does not fail ordinary live pairing/catch-up.
pub(crate) async fn installed_slots(
    app: &HubApp,
    account: AccountId,
    device: Arc<DeviceKeyBundle>,
    endpoint: &hub_net::IrohEndpoint,
) -> Result<(), super::super::fetch::FetchError> {
    use super::super::{connections::AccountMailboxConnections, fetch::FetchError};
    let resources = app.mailbox_resources.get(account)?;
    if resources.paired_slots_ready.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut opportunity = resources.fetch.begin_wait().await?;
    if resources.paired_slots_ready.load(Ordering::Acquire) {
        return Ok(());
    }
    let store = app.shared_store();
    let local = Arc::clone(&device);
    let lease = opportunity.lease();
    let permit = tokio::time::timeout_at(
        opportunity.deadline(),
        Arc::clone(&resources.setup).acquire_owned(),
    )
    .await
    .map_err(|_| FetchError::Deadline)?
    .map_err(|_| FetchError::Poisoned)?;
    let loading = tokio::task::spawn_blocking(move || {
        let (_lease, _permit) = (lease, permit);
        load(&store, account, &local)
    });
    let (targets, activation) = tokio::time::timeout_at(opportunity.deadline(), loading)
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| FetchError::Poisoned)??;
    if targets.is_empty() {
        resources.paired_slots_ready.store(true, Ordering::Release);
        return Ok(());
    }
    let catalog = app.mailbox_catalog()?;
    let connections = AccountMailboxConnections::with_account_resources(
        account,
        app.shared_store(),
        device,
        catalog,
        &resources,
        false,
    );
    let total = targets.len();
    let mut pending = total;
    let mut failure = None;
    for (index, target) in targets.into_iter().enumerate() {
        let now = hub_core::time::unix_now_ms_saturating();
        let until = super::super::resources::store_turn_deadline(
            opportunity.deadline(),
            total.saturating_sub(index),
        )?;
        // A silent store cannot spend every other approved store's setup turn.
        // The inner opportunity retains its original budget/deadline on cancellation.
        match tokio::time::timeout_at(
            until,
            connections.connect_configured_slot(
                until,
                &mut opportunity,
                endpoint,
                target,
                Some(activation.clone()),
                now,
                &mut OsEntropy,
            ),
        )
        .await
        {
            Ok(Ok(connection)) => {
                drop(connection);
                pending -= 1;
            }
            Ok(Err(error)) => {
                failure.get_or_insert(error);
            }
            Err(_) => {
                failure.get_or_insert(FetchError::Deadline);
            }
        }
        if tokio::time::Instant::now() >= opportunity.deadline() {
            break;
        }
    }
    if pending > 0 {
        tracing::warn!(
            pending_stores = pending,
            error = ?failure,
            "pairing mailbox stores remain pending"
        );
        return Err(failure.unwrap_or(FetchError::Deadline));
    }
    resources.paired_slots_ready.store(true, Ordering::Release);
    Ok(())
}
fn load(
    store: &hub_store::Store,
    account: AccountId,
    device: &DeviceKeyBundle,
) -> MailboxResult<(Vec<StoreId>, CanonicalBytes<GovernanceEnvelope, 2048>)> {
    use hub_store::mailbox::MailboxError;
    let installed = store
        .pairing_bootstraps()
        .get(account)
        .map_err(|error| match error {
            hub_store::PairingBootstrapStoreError::Store(error) => MailboxError::from(error),
            _ => MailboxError::PendingAuthority,
        })?
        .ok_or(MailboxError::PendingAuthority)?;
    let Some(route) = &installed.bundle.account_route else {
        return Err(MailboxError::PendingAuthority);
    };
    let seed = route.decode()?.mailbox.decode()?;
    let targets = seed
        .rosters
        .as_slice()
        .iter()
        .map(|row| row.decode().map(|row| row.store_id))
        .collect::<Result<Vec<_>, _>>()?;
    let expected = derive_pairing_bootstrap_hash(&installed.bundle)?;
    let authority = store
        .mailbox()
        .load_control_authority(account, account)?
        .ok_or(MailboxError::PendingAuthority)?;
    let activation: &GovernanceEnvelope = authority
        .operations()
        .iter()
        .find(|operation| {
            if !operation
                .unsigned
                .id_body
                .is_known_action(GovernanceActionKind::DEVICE_ACTIVATED)
            {
                return false;
            }
            hub_core::codec::decode_canonical_body::<DeviceActivatedPayload>(
                operation.unsigned.id_body.action_payload.as_slice(),
            )
            .is_ok_and(|payload| {
                payload.account_id == account
                    && payload.device_id == device.device_id()
                    && payload.device_generation == device.generation()
                    && payload.authorization_op_id == installed.bundle.authorization_operation_id
                    && payload.bootstrap_hash == expected
            })
        })
        .ok_or(MailboxError::PendingAuthority)?;
    Ok((targets, CanonicalBytes::from_value(activation)?))
}
