//! Root reconciliation: an initialized Root device whose mailbox resolver refused its
//! card (`ResolverRollback`, say a sibling restored from the words while it was offline)
//! restores the account's union history over its own and publishes the newer card.
use super::*;
use hub_core::time::unix_now_ms_saturating;
use hub_core::{
    governance::GovernanceRefs, ids::MailboxRequestId, mailbox_recovery::RecoveryReadUnsigned,
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{EndpointMode, MailboxClient, RecoveryReadError};
use std::{collections::BTreeMap, time::Duration};
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

pub(super) async fn start(
    app: Arc<crate::HubApp>,
    mode: EndpointMode,
    mailbox: &crate::DefaultMailboxRoute,
) -> Result<super::runtime::AccountRestoreRuntime, super::runtime::AccountRestoreError> {
    start_inner(app, mode, mailbox, None).await
}

pub(super) async fn start_with_root_password(
    app: Arc<crate::HubApp>,
    mode: EndpointMode,
    mailbox: &crate::DefaultMailboxRoute,
    password: VaultPassword,
    now_ms: u64,
) -> Result<super::runtime::AccountRestoreRuntime, super::runtime::AccountRestoreError> {
    start_inner(app, mode, mailbox, Some((password, now_ms))).await
}

async fn start_inner(
    app: Arc<crate::HubApp>,
    mode: EndpointMode,
    mailbox: &crate::DefaultMailboxRoute,
    root_password: Option<(VaultPassword, u64)>,
) -> Result<super::runtime::AccountRestoreRuntime, super::runtime::AccountRestoreError> {
    let identity = app
        .activate_local_account()
        .map_err(|_| super::runtime::AccountRestoreError::Unavailable)?
        .ok_or(super::runtime::AccountRestoreError::Unavailable)?;
    if identity.kind() != hub_store::LocalIdentityKind::Root {
        return Err(super::runtime::AccountRestoreError::Unavailable);
    }
    if app.store().pending_restore_material()?.is_some() {
        return Err(super::runtime::AccountRestoreError::Busy);
    }
    let generation = app.account_restore.owner.load(Ordering::Acquire);
    let root = if let Some((password, now_ms)) = root_password {
        let store = Arc::clone(&app.store);
        crate::app_password::blocking(move || {
            store.vault().unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &password,
                now_ms,
            )
        })
        .await?
        .map_err(|error| {
            app.password_unlock_error(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                error,
            )
        })?
    } else {
        app.store()
            .vault()
            .unlock_root_platform_user(VaultKey::new(identity.account_id(), VaultRecordKind::Root))
            .await
            .map_err(|_| super::runtime::AccountRestoreError::CredentialsLocked)?
    };
    let unlocked = app
        .unlock_local_device_platform_user()
        .await
        .map_err(|_| super::runtime::AccountRestoreError::CredentialsLocked)?;
    let device = unlocked
        .duplicate_vault_session()
        .map_err(|_| super::runtime::AccountRestoreError::CredentialsLocked)?;
    let mut nonce = [0; 32];
    OsEntropy
        .fill(&mut nonce)
        .map_err(|_| super::runtime::AccountRestoreError::Unavailable)?;
    let keys = Arc::new(RestoreCredentials {
        root,
        device,
        nonce,
    });
    let cancel = CancellationToken::new();
    let owner = {
        let mut slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.as_ref().is_some_and(|slot| !slot.is_cancelled())
            || app.account_restore.owner.load(Ordering::Acquire) != generation
        {
            return Err(super::runtime::AccountRestoreError::Busy);
        }
        let owner = app.account_restore.owner.fetch_add(1, Ordering::AcqRel) + 1;
        *slot = Some(cancel.clone());
        owner
    };
    let status = AccountRestoreStatus {
        account_id: identity.account_id(),
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
        endpoint_id: identity.iroh_endpoint_id(),
        attempt_generation: 1,
        phase: AccountRestorePhase::FetchingHistory,
        reason: None,
        retry_at_ms: None,
        retrying: true,
    };
    {
        let slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if app.account_restore.owner.load(Ordering::Acquire) != owner || cancel.is_cancelled() {
            return Err(super::runtime::AccountRestoreError::OwnerStopped);
        }
        *app.account_restore
            .transient
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((owner, status.clone()));
        drop(slot);
    }
    let (sender, receiver) = watch::channel(status.clone());
    let mailbox = mailbox.clone();
    let token = cancel.clone();
    let task: JoinHandle<()> = tokio::spawn(async move {
        let mut status = status;
        let mut failures = 0;
        let mut repaired = false;
        let transport = Arc::new(Mutex::new(None::<hub_net::IrohEndpoint>));
        while active(&app, owner, &token) {
            status.phase = if repaired {
                AccountRestorePhase::Activating
            } else {
                AccountRestorePhase::FetchingHistory
            };
            status.reason = None;
            status.retry_at_ms = None;
            status.retrying = true;
            publish(&app, owner, &sender, &status);
            let outcome = tokio::select! {biased;_=token.cancelled()=>break,result=repair(&app,&keys,identity,mode,&mailbox,owner,&token,&mut status,&sender,&transport,&mut repaired)=>result};
            let endpoint = transport
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(endpoint) = endpoint {
                endpoint.close().await;
            }
            if !active(&app, owner, &token) {
                break;
            }
            if outcome.is_ok() {
                status.phase = AccountRestorePhase::Ready;
                status.reason = None;
                status.retrying = false;
                if !publish(&app, owner, &sender, &status) {
                    status.phase = AccountRestorePhase::Incomplete;
                    status.reason = Some(AccountRestoreReason::ActivationFailed);
                }
                break;
            }
            if let Err(reason) = outcome
                && super::permanent_reason(reason)
            {
                status.phase = AccountRestorePhase::Incomplete;
                status.reason = Some(reason);
                status.retry_at_ms = None;
                status.retrying = false;
                publish(&app, owner, &sender, &status);
                break;
            }
            failures += 1;
            let delay = Duration::from_secs(2_u64.saturating_mul(1 << failures.min(7)).min(300));
            status.attempt_generation = status.attempt_generation.saturating_add(1);
            status.phase = AccountRestorePhase::Incomplete;
            status.reason = outcome.err();
            status.retry_at_ms = Some(unix_now_ms_saturating() + delay.as_millis() as u64);
            publish(&app, owner, &sender, &status);
            tokio::select! {_=token.cancelled()=>break,_=tokio::time::sleep(delay)=>{}}
        }
        let endpoint = transport
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(endpoint) = endpoint {
            endpoint.close().await;
        }
        status.retrying = false;
        sender.send_replace(status);
        let mut slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if app.account_restore.owner.load(Ordering::Acquire) == owner {
            slot.take();
            app.account_restore
                .transient
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
        }
    });
    Ok(super::runtime::AccountRestoreRuntime::from_root_reconcile(
        cancel, task, receiver, owner,
    ))
}

fn active(app: &crate::HubApp, owner: u64, cancel: &CancellationToken) -> bool {
    !cancel.is_cancelled() && app.account_restore.owner.load(Ordering::Acquire) == owner
}
fn publish(
    app: &crate::HubApp,
    owner: u64,
    sender: &watch::Sender<AccountRestoreStatus>,
    status: &AccountRestoreStatus,
) -> bool {
    let slot = app
        .account_restore
        .cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if app.account_restore.owner.load(Ordering::Acquire) != owner
        || slot.as_ref().is_none_or(|token| token.is_cancelled())
    {
        return false;
    }
    *app.account_restore
        .transient
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some((owner, status.clone()));
    if status.phase == AccountRestorePhase::Ready {
        app.account_restore
            .root_reconcile_requested
            .store(false, Ordering::Release);
    }
    sender.send_replace(status.clone());
    let _ = app.publish_state_invalidation(
        status.account_id,
        [crate::StateInvalidationScope::AccountProjection],
    );
    true
}

/// Refreshes an installed identity against the mailbox's exact current history.
/// Concurrent restores may publish another child between fetch and activation.
pub(super) async fn refresh_initialized_history(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    identity: hub_store::LocalIdentity,
    endpoint: &hub_net::IrohEndpoint,
    mailbox: &crate::DefaultMailboxRoute,
    owner: u64,
    cancel: &CancellationToken,
) -> Result<(), AccountRestoreReason> {
    let mut id = [0; 16];
    OsEntropy
        .fill(&mut id)
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let destination = mailbox.destination();
    let request = keys
        .root
        .root()
        .sign_recovery_read(RecoveryReadUnsigned {
            version: WireVersion::new(),
            request_id: MailboxRequestId::from_bytes(id),
            account_id: identity.account_id(),
            service_endpoint_id: IrohEndpointId::from_bytes(*destination.id.as_bytes()),
            claimant_endpoint_id: identity.iroh_endpoint_id(),
            nonce: keys.nonce,
            expected: None,
            after: None,
            limit: 512,
            ext: Default::default(),
        })
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let history = MailboxClient::new()
        .fetch_recovery_closure(endpoint, destination, &request)
        .await
        .map_err(|error| match error {
            RecoveryReadError::Unavailable | RecoveryReadError::SnapshotChanged => {
                AccountRestoreReason::MailboxUnavailable
            }
            RecoveryReadError::HistoryNotFound => AccountRestoreReason::HistoryNotFound,
            RecoveryReadError::Incomplete => AccountRestoreReason::Unsupported,
            _ => AccountRestoreReason::InvalidHistory,
        })?;
    if !active(app, owner, cancel) {
        return Err(AccountRestoreReason::ActivationFailed);
    }
    let proof = app
        .store()
        .prepare_account_restore_history(history.snapshot(), history.governance())
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let local =
        crate::pairing_authorization::load_current_governance(app.store(), identity.account_id())
            .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let current = local
        .complete()
        .authority_snapshot()
        .map_err(|_| AccountRestoreReason::InvalidHistory)?;
    let remote = &history.snapshot().manifest;
    let needs_descendant = history.governance().iter().any(|remote_op| {
        !local
            .operations()
            .iter()
            .any(|local_op| local_op == remote_op)
    }) || (current.manifest().id_body.generation
        == remote.id_body.generation
        && current.manifest().manifest_id != remote.manifest_id);
    if needs_descendant {
        let mut union = local
            .operations()
            .iter()
            .chain(history.governance())
            .map(|op| (op.unsigned.governance_op_id, op.clone()))
            .collect::<BTreeMap<_, _>>();
        let operations = std::mem::take(&mut union).into_values().collect::<Vec<_>>();
        let complete =
            hub_viewbase::validate_complete_governance(identity.account_id(), &operations)
                .map_err(|_| AccountRestoreReason::InvalidHistory)?;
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
                history.snapshot().manifest.id_body.mailbox_inbox_id,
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
    crate::account_view_publication::retry_view_publication(|| {
        app.rebuild_account_view(identity.account_id())
    })
    .map_err(|_| AccountRestoreReason::ActivationFailed)?;
    Ok(())
}

async fn repair(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    identity: hub_store::LocalIdentity,
    mode: EndpointMode,
    mailbox: &crate::DefaultMailboxRoute,
    owner: u64,
    cancel: &CancellationToken,
    status: &mut AccountRestoreStatus,
    sender: &watch::Sender<AccountRestoreStatus>,
    transport: &Arc<Mutex<Option<hub_net::IrohEndpoint>>>,
    repaired: &mut bool,
) -> Result<(), AccountRestoreReason> {
    let unlocked = crate::local_device::validate_unlocked(
        identity,
        keys.device
            .duplicate()
            .map_err(|_| AccountRestoreReason::ActivationFailed)?,
    )
    .map_err(|_| AccountRestoreReason::ActivationFailed)?;
    let node = unlocked
        .bind(mode)
        .await
        .map_err(|_| AccountRestoreReason::ActivationFailed)?;
    *transport.lock().unwrap_or_else(PoisonError::into_inner) = Some(node.endpoint().clone());
    let outcome = async {
        if !*repaired {
            refresh_initialized_history(
                app,
                keys,
                identity,
                node.endpoint(),
                mailbox,
                owner,
                cancel,
            )
            .await?;
            *repaired = true;
        }
        status.attempt_generation = status.attempt_generation.saturating_add(1);
        status.phase = AccountRestorePhase::Activating;
        publish(app, owner, sender, status);
        let prepared = node
            .prepare_local_hub_card(app, mailbox, unix_now_ms_saturating())
            .map_err(|_| AccountRestoreReason::ActivationFailed)?;
        if let Err(error) = node
            .publish_local_hub_card(app, mailbox, &prepared, unix_now_ms_saturating())
            .await
        {
            if matches!(
                error,
                crate::LocalHubCardError::ResolverRejected(
                    hub_core::wire::MailboxOutcome::REJECTED
                )
            ) {
                *repaired = false;
            }
            return Err(AccountRestoreReason::MailboxUnavailable);
        }
        let authority = app
            .current_manifest_authority(identity.account_id())
            .map_err(|_| AccountRestoreReason::ActivationFailed)?;
        let inbox = crate::MailboxInbox::new_with_authority(
            Arc::clone(app),
            node.shared_signing_device(),
            authority,
        )
        .map_err(|_| AccountRestoreReason::ActivationFailed)?;
        let mut fetch = [0; 16];
        let mut ack = [0; 16];
        OsEntropy
            .fill(&mut fetch)
            .map_err(|_| AccountRestoreReason::ActivationFailed)?;
        OsEntropy
            .fill(&mut ack)
            .map_err(|_| AccountRestoreReason::ActivationFailed)?;
        inbox
            .poll(
                node.endpoint(),
                mailbox.destination(),
                crate::MailboxPollRequestIds {
                    fetch: MailboxRequestId::from_bytes(fetch),
                    lease_ack: MailboxRequestId::from_bytes(ack),
                },
                unix_now_ms_saturating(),
                1,
            )
            .await
            .map_err(|_| AccountRestoreReason::MailboxUnavailable)?;
        if !active(app, owner, cancel) {
            return Err(AccountRestoreReason::ActivationFailed);
        }
        Ok(())
    }
    .await;
    node.shutdown().await;
    transport
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    outcome
}
