//! Initialized root reconciliation gathers encrypted recovery and local governance
//! under one cancellable owner before authorizing and publishing current state.
use super::*;
use hub_core::time::unix_now_ms_saturating;
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::EndpointMode;
use std::time::Duration;
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

pub(super) async fn start(
    app: Arc<crate::HubApp>,
    mode: EndpointMode,
) -> Result<super::runtime::AccountRestoreRuntime, super::runtime::AccountRestoreError> {
    start_inner(app, mode, None).await
}

pub(super) async fn start_with_root_password(
    app: Arc<crate::HubApp>,
    mode: EndpointMode,
    password: VaultPassword,
    now_ms: u64,
) -> Result<super::runtime::AccountRestoreRuntime, super::runtime::AccountRestoreError> {
    start_inner(app, mode, Some((password, now_ms))).await
}

async fn start_inner(
    app: Arc<crate::HubApp>,
    mode: EndpointMode,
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
                now_ms,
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
    let token = cancel.clone();
    let transport = Arc::new(Mutex::new(None::<hub_net::IrohEndpoint>));
    #[cfg(any(all(test, windows), feature = "scale-lab"))]
    let observed_transport = Arc::clone(&transport);
    let task: JoinHandle<()> = tokio::spawn(async move {
        let mut status = status;
        let mut failures = 0_u32;
        let mut repaired = false;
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
            let before = app
                .store()
                .mailbox()
                .recovery_download_progress(identity.account_id())
                .ok();
            let outcome = tokio::select! {biased;_=token.cancelled()=>break,result=repair(&app,&keys,identity,mode,owner,&token,&mut status,&sender,&transport,&mut repaired)=>result};
            let endpoint = transport
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(endpoint) = endpoint {
                app.mailbox_resources.close_from(endpoint.id());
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
            let progressed = before.is_some_and(|before| {
                app.store()
                    .mailbox()
                    .recovery_download_progress(identity.account_id())
                    .is_ok_and(|after| after > before)
            });
            if progressed {
                failures = 0;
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
            if !progressed {
                failures = failures.saturating_add(1);
            }
            let delay = super::automatic_restore_delay(failures, |failures| {
                Duration::from_secs(2_u64.saturating_mul(1 << failures.min(7)).min(300))
            });
            status.attempt_generation = status.attempt_generation.saturating_add(1);
            status.phase = AccountRestorePhase::Incomplete;
            status.reason = outcome.err();
            tracing::debug!(reason=?status.reason, "root restore attempt remains incomplete");
            status.retry_at_ms = Some(unix_now_ms_saturating() + delay.as_millis() as u64);
            publish(&app, owner, &sender, &status);
            tokio::select! {_=token.cancelled()=>break,_=tokio::time::sleep(delay)=>{}}
        }
        let endpoint = transport
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(endpoint) = endpoint {
            app.mailbox_resources.close_from(endpoint.id());
            endpoint.close().await;
        }
        let attempt = hub_store::mailbox::acquisition::recovery_attempt(&keys.nonce);
        if let Err(error) = app.store().mailbox().finish_acquisition_retry(
            identity.account_id(),
            identity.account_id(),
            attempt,
        ) {
            tracing::warn!(%error, "finished root repair allowance cleanup remains pending");
        }
        status.retrying = false;
        status.retry_at_ms = None;
        let incomplete = status.phase != AccountRestorePhase::Ready;
        sender.send_replace(status);
        let mut slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if app.account_restore.owner.load(Ordering::Acquire) == owner {
            if incomplete {
                token.cancel();
            }
            slot.take();
            app.account_restore
                .transient
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
        }
    });
    Ok(super::runtime::AccountRestoreRuntime::from_root_reconcile(
        cancel,
        task,
        receiver,
        owner,
        #[cfg(any(all(test, windows), feature = "scale-lab"))]
        observed_transport,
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

mod history;
pub(super) use history::refresh_initialized_history;
pub(in crate::account_restore) mod slot;

#[expect(
    clippy::too_many_arguments,
    reason = "The attended restore turn binds credentials, owner generation, cancellation, status and its existing transport."
)]
async fn repair(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    identity: hub_store::LocalIdentity,
    mode: EndpointMode,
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
            refresh_initialized_history(app, keys, identity, node.endpoint(), owner, cancel)
                .await?;
            *repaired = true;
        }
        status.attempt_generation = status.attempt_generation.saturating_add(1);
        status.phase = AccountRestorePhase::Activating;
        publish(app, owner, sender, status);
        let prepared = node
            .prepare_local_hub_card(app, unix_now_ms_saturating())
            .map_err(|_| AccountRestoreReason::ActivationFailed)?;
        if let Err(error) = crate::account_restore::mailbox::publish_ready(
            app,
            node.endpoint(),
            identity,
            &node.shared_signing_device(),
            &prepared,
            unix_now_ms_saturating(),
        )
        .await
        {
            tracing::debug!(?error, "restored current publication remains pending");
            if error.authority_refresh_required() {
                *repaired = false;
            }
            return Err(AccountRestoreReason::MailboxUnavailable);
        }
        super::mailbox::fetch_ready(
            app,
            node.endpoint(),
            identity.account_id(),
            node.shared_signing_device(),
        )
        .await?;
        if !active(app, owner, cancel) {
            return Err(AccountRestoreReason::ActivationFailed);
        }
        Ok(())
    }
    .await;
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    transport
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    outcome
}
