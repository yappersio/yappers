//! One account-network-owned mailbox completion child, sharing its normal endpoint.
use super::*;
#[cfg(test)]
use crate::account_restore_tests::WindowBoundary;
use hub_core::time::unix_now_ms_saturating;
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpoint;
use hub_store::{AccountRestoreJournalPhase as Phase, AccountRestoreJournalReason as Reason};
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

pub(crate) struct AccountRestoreServiceRuntime {
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
    status: watch::Receiver<AccountRestoreStatus>,
}

impl AccountRestoreServiceRuntime {
    pub(crate) fn spawn_pending(
        app: Arc<crate::HubApp>,
        endpoint: IrohEndpoint,
        identity: hub_store::LocalIdentity,
        device: Arc<DeviceKeyBundle>,
    ) -> Result<Option<Self>, AccountRestoreError> {
        let slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(pending) = app.store().pending_restore_material()? else {
            return Ok(None);
        };
        if slot.is_some() {
            return Err(AccountRestoreError::Busy);
        }
        let owner = app.account_restore.owner.load(Ordering::Acquire);
        let keys = app
            .account_restore
            .credentials(pending.nonce())
            .ok_or(AccountRestoreError::CredentialsLocked)?;
        let binding = keys
            .device
            .opened_binding()
            .ok_or(AccountRestoreError::CredentialsLocked)?;
        let witness = app
            .store()
            .prepare_account_restore_activation(pending.status().attempt_generation, binding)?;
        let activated = app
            .store()
            .consume_account_restore_activation(witness, binding)?;
        if activated.identity != identity
            || endpoint.id().as_bytes() != identity.iroh_endpoint_id().as_bytes()
            || device.device_id() != binding.device_id()
            || device.generation() != binding.generation()
            || device.signing_key().public_key() != binding.signing_public_key()
            || device.encryption_key().public_key() != binding.encryption_public_key()
        {
            return Err(AccountRestoreError::OwnerStopped);
        }
        let mut service = app
            .account_restore
            .service
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if service.is_some() {
            return Err(AccountRestoreError::Busy);
        }
        let cancel = CancellationToken::new();
        *service = Some(AccountRestoreServiceOwner {
            generation: owner,
            identity,
            nonce: pending.nonce(),
            keys: Arc::clone(&keys),
            cancel: cancel.clone(),
        });
        let initial = app.store().update_account_restore(
            activated.status.attempt_generation,
            activated.status.phase,
            activated.status.reason,
            None,
            true,
        );
        let initial = match initial {
            Ok(status) => status,
            Err(error) => {
                service.take();
                cancel.cancel();
                return Err(error.into());
            }
        };
        let (sender, status) = watch::channel(initial.clone().into());
        drop(service);
        // Open the search at local handoff, even when the mailbox is unreachable. Keep the
        // registered owner so a window failure uses the normal retry path during app startup.
        let window = app
            .require_restore_backup_search_window(
                #[cfg(test)]
                WindowBoundary::EarlyServiceOpen,
            )
            .map_err(|_| Reason::ActivationFailed);
        drop(slot);
        let task = tokio::spawn(run(
            app,
            endpoint,
            identity,
            device,
            keys,
            owner,
            cancel.clone(),
            initial,
            sender,
            window,
        ));
        Ok(Some(Self {
            cancel,
            task: Some(task),
            status,
        }))
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.status.borrow().phase == AccountRestorePhase::Ready
    }

    pub(crate) async fn join_ready(&mut self) -> Result<(), AccountRestoreError> {
        if !self.is_ready() {
            return Err(AccountRestoreError::Unavailable);
        }
        if let Some(task) = self.task.take() {
            task.await.map_err(|_| AccountRestoreError::OwnerStopped)?;
        }
        Ok(())
    }

    pub(crate) async fn shutdown(mut self) -> Result<(), AccountRestoreError> {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.await.map_err(|_| AccountRestoreError::OwnerStopped)?;
        }
        Ok(())
    }
}

impl crate::HubApp {
    pub(in crate::account_restore) fn require_restore_backup_search_window(
        &self,
        #[cfg(test)] boundary: WindowBoundary,
    ) -> hub_store::StoreResult<()> {
        #[cfg(test)]
        crate::account_restore_tests::window_fault(self, boundary)?;
        // The opener reports and logs failed reads and writes. A readable, expired window
        // still belongs to this restore and the opener leaves its choices intact.
        self.open_restore_backup_search(unix_now_ms_saturating())
            .then_some(())
            .ok_or(hub_store::StoreError::IdentityInitConflict)
    }
}

impl Drop for AccountRestoreServiceRuntime {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn current(
    app: &crate::HubApp,
    owner: u64,
    identity: hub_store::LocalIdentity,
    nonce: [u8; 32],
    cancel: &CancellationToken,
) -> bool {
    !cancel.is_cancelled()
        && app.account_restore.owner.load(Ordering::Acquire) == owner
        && app
            .account_restore
            .service
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|service| {
                service.generation == owner
                    && service.identity == identity
                    && service.nonce == nonce
                    && !service.cancel.is_cancelled()
            })
}

fn with_current<R>(
    app: &crate::HubApp,
    owner: u64,
    identity: hub_store::LocalIdentity,
    nonce: [u8; 32],
    cancel: &CancellationToken,
    action: impl FnOnce() -> hub_store::StoreResult<R>,
) -> Result<R, Reason> {
    let _slot = app
        .account_restore
        .cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !current(app, owner, identity, nonce, cancel) {
        return Err(Reason::ActivationFailed);
    }
    action().map_err(|_| Reason::ActivationFailed)
}

fn publish(
    app: &crate::HubApp,
    sender: &watch::Sender<AccountRestoreStatus>,
    status: &hub_store::AccountRestoreJournalStatus,
) {
    sender.send_replace(status.clone().into());
    let _ = app.publish_state_invalidation(
        status.account_id,
        [
            crate::StateInvalidationScope::AccountProjection,
            crate::StateInvalidationScope::NetworkRoutes,
        ],
    );
}

#[allow(clippy::too_many_arguments)]
async fn run(
    app: Arc<crate::HubApp>,
    endpoint: IrohEndpoint,
    identity: hub_store::LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    keys: Arc<RestoreCredentials>,
    owner: u64,
    cancel: CancellationToken,
    mut status: hub_store::AccountRestoreJournalStatus,
    sender: watch::Sender<AccountRestoreStatus>,
    mut window: Result<(), Reason>,
) {
    let mut failures = 0_u32;
    let mut initial_window_error = window.err();
    publish(&app, &sender, &status);
    while current(&app, owner, identity, keys.nonce, &cancel) {
        // Publish the early window failure through the retry journal once. This child still
        // owns inbox polling until Ready, so later turns must fetch even with a damaged window.
        let result = if let Some(reason) = initial_window_error.take() {
            Err(reason)
        } else {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                result = attempt(&app, &endpoint, identity, &device, &keys, owner, &cancel, &mut status)
                    => result,
            }
        };
        match result {
            Ok(()) => break,
            Err(reason) => {
                failures = failures.saturating_add(1);
                let delay = super::restore_retry_delay(failures);
                let retry_at = unix_now_ms_saturating()
                    .saturating_add(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX));
                // RS-3: a transient failure is retried for as long as the account network runs
                // (the delay is capped at 5 min): giving up left mailbox polling and route
                // publication off until the next start.
                let permanent = super::permanent_reason(reason);
                match with_current(&app, owner, identity, keys.nonce, &cancel, || {
                    app.store().update_account_restore(
                        status.attempt_generation,
                        Phase::Incomplete,
                        Some(reason),
                        (!permanent).then_some(retry_at),
                        !permanent,
                    )
                }) {
                    Ok(next) => {
                        status = next;
                        publish(&app, &sender, &status);
                    }
                    Err(_) => break,
                }
                if permanent {
                    break;
                }
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(delay) => {}
                }
                if window.is_err() {
                    window = with_current(&app, owner, identity, keys.nonce, &cancel, || {
                        app.require_restore_backup_search_window(
                            #[cfg(test)]
                            WindowBoundary::EarlyServiceOpen,
                        )
                    });
                }
            }
        }
    }
    {
        let _slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut service = app
            .account_restore
            .service
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if app.account_restore.owner.load(Ordering::Acquire) == owner
            && service.as_ref().is_some_and(|service| {
                service.generation == owner
                    && service.identity == identity
                    && service.nonce == keys.nonce
            })
        {
            if status.phase != Phase::Ready {
                if let Ok(next) = app.store().update_account_restore(
                    status.attempt_generation,
                    status.phase,
                    status.reason,
                    status.retry_at_ms,
                    false,
                ) {
                    status = next;
                }
            } else {
                app.account_restore.clear_credentials();
            }
            service.take();
        }
    }
    let mut stopped: AccountRestoreStatus = status.clone().into();
    stopped.retrying = false;
    sender.send_replace(stopped);
    let _ = app.publish_state_invalidation(
        identity.account_id(),
        [
            crate::StateInvalidationScope::AccountProjection,
            crate::StateInvalidationScope::NetworkRoutes,
        ],
    );
}

#[allow(clippy::too_many_arguments)]
async fn attempt(
    app: &Arc<crate::HubApp>,
    endpoint: &IrohEndpoint,
    identity: hub_store::LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    keys: &Arc<RestoreCredentials>,
    owner: u64,
    cancel: &CancellationToken,
    status: &mut hub_store::AccountRestoreJournalStatus,
) -> Result<(), Reason> {
    let binding = keys
        .device
        .opened_binding()
        .ok_or(Reason::ActivationFailed)?;
    *status = with_current(app, owner, identity, keys.nonce, cancel, || {
        let witness = app
            .store()
            .prepare_account_restore_activation(status.attempt_generation, binding)?;
        let active = app
            .store()
            .consume_account_restore_activation(witness, binding)?;
        if active.identity != identity {
            return Err(hub_store::StoreError::IdentityInitConflict);
        }
        app.store().update_account_restore(
            status.attempt_generation,
            Phase::Activating,
            None,
            None,
            true,
        )
    })?;
    if app
        .store()
        .mailbox()
        .current_control_image(identity.account_id())
        .map_err(|_| Reason::InvalidHistory)?
        .is_none()
    {
        super::root_reconcile::refresh_initialized_history(
            app, keys, identity, endpoint, owner, cancel,
        )
        .await?;
    }
    {
        let _guard = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !current(app, owner, identity, keys.nonce, cancel) {
            return Err(Reason::ActivationFailed);
        }
        super::root_reconcile::slot::admit(app, &keys.root, keys.device.device())
            .map_err(|_| Reason::ActivationFailed)?;
    }
    let prepared = app
        .prepare_local_hub_card_for_active_device(
            identity,
            endpoint,
            device,
            unix_now_ms_saturating(),
        )
        .map_err(|_| Reason::ActivationFailed)?;
    if let Err(error) = super::mailbox::publish_ready(
        app,
        endpoint,
        identity,
        device,
        &prepared,
        unix_now_ms_saturating(),
    )
    .await
    {
        if error.authority_refresh_required() {
            super::root_reconcile::refresh_initialized_history(
                app, keys, identity, endpoint, owner, cancel,
            )
            .await?;
        }
        return Err(Reason::MailboxUnavailable);
    }
    super::mailbox::fetch_ready(app, endpoint, identity.account_id(), Arc::clone(device)).await?;
    *status = with_current(app, owner, identity, keys.nonce, cancel, || {
        let witness = app
            .store()
            .prepare_account_restore_activation(status.attempt_generation, binding)?;
        let active = app
            .store()
            .consume_account_restore_activation(witness, binding)?;
        if active.identity != identity {
            return Err(hub_store::StoreError::IdentityInitConflict);
        }
        // RS-7: the search file is written before Ready commits, so a crash between them
        // never leaves a Ready restore without its backup search.
        app.require_restore_backup_search_window(
            #[cfg(test)]
            WindowBoundary::ServiceReady,
        )?;
        app.store()
            .complete_account_restore(status.attempt_generation)
    })?;
    Ok(())
}
