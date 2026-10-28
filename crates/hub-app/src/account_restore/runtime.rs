//! One cancellable owner of a durable pending restore; retries never create authority.
use super::*;
use hub_core::restore_locator::RESTORE_LOCATOR_LIFETIME_MS;
use hub_core::time::unix_now_ms_saturating;
use hub_core::{
    friend_recovery::RecoveryReadUnsigned, governance::GovernanceRefs, wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    EndpointMode, IrohEndpoint,
    friend_recovery::{FriendRecoveryClient, RecoveryReadError},
};
use hub_store::{AccountRestoreJournalPhase as Phase, AccountRestoreJournalReason as Reason};
use std::time::Duration;
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

mod words;
mod words_install;

/// How long friends may still answer once the mailbox failed and no locator
/// is out (LocalOnly, or a failed publication).
const FRIEND_FALLBACK_WINDOW: Duration = Duration::from_secs(10);
/// The pause before the next attempt after one that listened through a whole
/// locator lifetime: the attempt itself took that long, and the next one
/// publishes a fresh locator, so friends find the restore at any time.
const LOCATOR_RENEW_DELAY: Duration = Duration::from_secs(1);
/// One friend's history read, connection included; a silent candidate frees
/// its slot after this.
const FRIEND_FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a finished restore read waits for friends' backup copies still arriving.
const BACKUP_DRAIN: Duration = Duration::from_secs(5);
/// How long other friends may still answer after the first verified friend history, never
/// past the locator's lifetime; the freshest history of the window wins.
const FRIEND_HISTORY_GRACE: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum AccountRestoreError {
    #[error("no pending account restore is available")]
    Unavailable,
    #[error("an account restore owner is already running")]
    Busy,
    #[error("account restore credentials are locked")]
    CredentialsLocked,
    #[error("account restore owner stopped")]
    OwnerStopped,
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Password(#[from] crate::AppPasswordError),
}

/// A verified local activation handoff produced only after the restore task joins.
/// It carries no exposed credential session and deliberately cannot be cloned.
/// Mailbox recovery still needs its separately owned retry child and native
/// session/network/lock guards; this capability never claims journal Ready.
pub struct AccountRestoreLocalHandoff {
    app: std::sync::Weak<crate::HubApp>,
    owner_generation: u64,
    nonce: [u8; 32],
    status: AccountRestoreStatus,
    witness: hub_store::AccountRestoreActivationWitness,
}

impl AccountRestoreLocalHandoff {
    #[must_use]
    pub fn status(&self) -> &AccountRestoreStatus {
        &self.status
    }

    #[must_use]
    pub const fn owner_generation(&self) -> u64 {
        self.owner_generation
    }
}

pub struct AccountRestoreRuntime {
    app: Option<std::sync::Weak<crate::HubApp>>,
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
    status: watch::Receiver<AccountRestoreStatus>,
    owner_generation: u64,
    root_reconcile: bool,
    #[cfg(test)]
    transport: Option<Arc<Mutex<Option<IrohEndpoint>>>>,
}

impl AccountRestoreRuntime {
    pub async fn start_root_reconcile(
        app: Arc<crate::HubApp>,
        mode: EndpointMode,
    ) -> Result<Self, AccountRestoreError> {
        super::root_reconcile::start(app, mode).await
    }
    /// Opens both password-protected credentials through their real repositories.
    pub async fn start_root_reconcile_with_password(
        app: Arc<crate::HubApp>,
        mode: EndpointMode,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<Self, AccountRestoreError> {
        let generation = app.account_restore.owner.load(Ordering::Acquire);
        let unlocked = app
            .unlock_local_device_password(&password, now_ms)
            .map_err(|_| AccountRestoreError::CredentialsLocked)?;
        {
            let _slot = app
                .account_restore
                .cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if app.account_restore.owner.load(Ordering::Acquire) != generation {
                return Err(AccountRestoreError::CredentialsLocked);
            }
            app.replace_app_password_open(Some(unlocked));
        }
        Self::start_root_reconcile_with_root_password(app, mode, password, now_ms).await
    }
    /// The device must already be unlocked; the root credential may use a different password.
    pub async fn start_root_reconcile_with_root_password(
        app: Arc<crate::HubApp>,
        mode: EndpointMode,
        root_password: VaultPassword,
        now_ms: u64,
    ) -> Result<Self, AccountRestoreError> {
        super::root_reconcile::start_with_root_password(app, mode, root_password, now_ms).await
    }

    pub(super) fn from_root_reconcile(
        cancel: CancellationToken,
        task: JoinHandle<()>,
        status: watch::Receiver<AccountRestoreStatus>,
        owner_generation: u64,
    ) -> Self {
        Self {
            cancel,
            task: Some(task),
            status,
            owner_generation,
            root_reconcile: true,
            app: None,
            #[cfg(test)]
            transport: None,
        }
    }
    pub async fn start(
        app: Arc<crate::HubApp>,
        mode: EndpointMode,
    ) -> Result<Self, AccountRestoreError> {
        let pending = app
            .store()
            .pending_restore_material()?
            .ok_or(AccountRestoreError::Unavailable)?;
        if pending.status().phase == Phase::Ready {
            return Err(AccountRestoreError::Unavailable);
        }
        let before_unlock = app.account_restore.owner.load(Ordering::Acquire);
        let keys = app
            .open_platform_restore_credentials(&pending)
            .await
            .map_err(|error| match error {
                crate::AppPasswordError::CurrentRequired => AccountRestoreError::CredentialsLocked,
                error => AccountRestoreError::Password(error),
            })?;
        let cancel = CancellationToken::new();
        let owner_generation = {
            let mut owner = app
                .account_restore
                .cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if owner.as_ref().is_some_and(|owner| !owner.is_cancelled()) {
                return Err(AccountRestoreError::Busy);
            }
            if app.account_restore.owner.load(Ordering::Acquire) != before_unlock {
                return Err(AccountRestoreError::CredentialsLocked);
            }
            let generation = app.account_restore.owner.fetch_add(1, Ordering::AcqRel) + 1;
            *owner = Some(cancel.clone());
            generation
        };
        let initial_result = {
            let _slot = app
                .account_restore
                .cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !owned(&app, owner_generation, &cancel) {
                return Err(AccountRestoreError::OwnerStopped);
            }
            app.store().update_account_restore(
                pending.status().attempt_generation,
                pending.status().phase,
                None,
                None,
                true,
            )
        };
        let initial = match initial_result {
            Ok(status) => status,
            Err(error) => {
                cancel.cancel();
                let mut slot = app
                    .account_restore
                    .cancel
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if app.account_restore.owner.load(Ordering::Acquire) == owner_generation {
                    slot.take();
                }
                return Err(error.into());
            }
        };
        let (sender, status) = watch::channel(initial.clone().into());
        let transport = Arc::new(Mutex::new(None::<IrohEndpoint>));
        let handoff_app = Arc::downgrade(&app);
        let task = tokio::spawn(run(
            app,
            keys,
            initial,
            mode,
            owner_generation,
            cancel.clone(),
            sender,
            Arc::clone(&transport),
        ));
        Ok(Self {
            cancel,
            task: Some(task),
            status,
            owner_generation,
            root_reconcile: false,
            app: Some(handoff_app),
            #[cfg(test)]
            transport: Some(transport),
        })
    }

    pub async fn start_with_password(
        app: Arc<crate::HubApp>,
        mode: EndpointMode,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<Self, AccountRestoreError> {
        app.unlock_app_password(password, now_ms).await?;
        Self::start(app, mode).await
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<AccountRestoreStatus> {
        self.status.clone()
    }
    #[must_use]
    pub fn status(&self) -> AccountRestoreStatus {
        self.status.borrow().clone()
    }
    #[must_use]
    pub const fn owner_generation(&self) -> u64 {
        self.owner_generation
    }
    #[must_use]
    pub const fn is_root_reconcile(&self) -> bool {
        self.root_reconcile
    }

    #[cfg(test)]
    pub(crate) fn active_endpoint_addr(&self) -> Option<hub_net::IrohEndpointAddr> {
        self.transport
            .as_ref()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(IrohEndpoint::addr)
    }

    /// Stops and joins the temporary transport before preparing local activation.
    /// The normal online Ready path and ordinary shutdown retain their behavior.
    /// A lock or another restore owner invalidates the handoff before preparation.
    pub async fn shutdown_into_local_handoff(
        mut self,
    ) -> Result<AccountRestoreLocalHandoff, AccountRestoreError> {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.await.map_err(|_| AccountRestoreError::OwnerStopped)?;
        }
        let app_ref = self.app.as_ref().ok_or(AccountRestoreError::Unavailable)?;
        let app = app_ref.upgrade().ok_or(AccountRestoreError::OwnerStopped)?;
        let slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // run() keeps pending credentials while removing its joined owner slot.
        // Ready scrubs them, and lock_pending_account_restore changes this epoch.
        if app.account_restore.owner.load(Ordering::Acquire) != self.owner_generation
            || slot.is_some()
        {
            return Err(AccountRestoreError::OwnerStopped);
        }
        let pending = app
            .store()
            .pending_restore_material()?
            .ok_or(AccountRestoreError::Unavailable)?;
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
        Ok(AccountRestoreLocalHandoff {
            app: app_ref.clone(),
            owner_generation: self.owner_generation,
            nonce: pending.nonce(),
            status: pending.status().clone().into(),
            witness,
        })
    }

    pub async fn shutdown(mut self) -> Result<(), AccountRestoreError> {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.await.map_err(|_| AccountRestoreError::OwnerStopped)?;
        }
        Ok(())
    }
}
impl crate::HubApp {
    /// Consumes a joined local handoff under the current App owner/lock epoch.
    /// No endpoint is opened here: the normal account runtime owns that binding.
    /// The caller must additionally guard its current native session/network
    /// generation, then preserve normal startup's fresh current-device checks.
    pub fn consume_account_restore_local_handoff(
        &self,
        handoff: AccountRestoreLocalHandoff,
    ) -> Result<hub_store::FinalizedAccountRestore, AccountRestoreError> {
        let app = handoff
            .app
            .upgrade()
            .ok_or(AccountRestoreError::OwnerStopped)?;
        if !std::ptr::eq(app.as_ref(), self) {
            return Err(AccountRestoreError::OwnerStopped);
        }
        let slot = self
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.account_restore.owner.load(Ordering::Acquire) != handoff.owner_generation
            || slot.is_some()
        {
            return Err(AccountRestoreError::OwnerStopped);
        }
        let pending = self
            .store()
            .pending_restore_material()?
            .ok_or(AccountRestoreError::Unavailable)?;
        if pending.nonce() != handoff.nonce {
            return Err(AccountRestoreError::OwnerStopped);
        }
        let keys = self
            .account_restore
            .credentials(handoff.nonce)
            .ok_or(AccountRestoreError::CredentialsLocked)?;
        let binding = keys
            .device
            .opened_binding()
            .ok_or(AccountRestoreError::CredentialsLocked)?;
        let activated = self
            .store()
            .consume_account_restore_activation(handoff.witness, binding)?;
        if pending.device_vault().protector_kind() == VaultProtectorKind::PasswordArgon2id {
            let vault = keys
                .device
                .duplicate()
                .map_err(crate::AppPasswordError::Vault)?;
            let unlocked = crate::local_device::validate_unlocked(activated.identity, vault)
                .map_err(crate::AppPasswordError::Unlock)?;
            self.replace_app_password_open(Some(unlocked));
        }
        // Pending root/device cache remains private for eventual union repair.
        // Without the future mailbox child there is deliberately no live retry.
        Ok(activated)
    }
}

impl Drop for AccountRestoreRuntime {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn owned(app: &crate::HubApp, owner: u64, cancel: &CancellationToken) -> bool {
    !cancel.is_cancelled() && app.account_restore.owner.load(Ordering::Acquire) == owner
}

fn publish(
    app: &crate::HubApp,
    sender: &watch::Sender<AccountRestoreStatus>,
    status: hub_store::AccountRestoreJournalStatus,
    owner: u64,
    cancel: &CancellationToken,
) {
    let _slot = app
        .account_restore
        .cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !owned(app, owner, cancel) {
        let mut stopped: AccountRestoreStatus = status.into();
        stopped.retrying = false;
        sender.send_replace(stopped);
        return;
    }
    let mut projected: AccountRestoreStatus = status.clone().into();
    projected.retrying &= !cancel.is_cancelled();
    sender.send_replace(projected);
    let _ = app.publish_state_invalidation(
        status.account_id,
        [crate::StateInvalidationScope::AccountProjection],
    );
}

async fn run(
    app: Arc<crate::HubApp>,
    keys: Arc<RestoreCredentials>,
    mut status: hub_store::AccountRestoreJournalStatus,
    mode: EndpointMode,
    owner: u64,
    cancel: CancellationToken,
    sender: watch::Sender<AccountRestoreStatus>,
    transport: Arc<Mutex<Option<IrohEndpoint>>>,
) {
    let router = Arc::new(Mutex::new(None::<hub_net::HubRouter>));
    let mut failures = 0_u32;
    while owned(&app, owner, &cancel) {
        let mut listened = false;
        let attempt = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            result = attempt(
                &app,
                &keys,
                &mut status,
                mode,
                owner,
                &cancel,
                &sender,
                &transport,
                &router,
                &mut listened,
            ) => result,
        };
        close_attempt(&router, &transport).await;
        match attempt {
            Ok(()) => break,
            Err(reason) => {
                // An attempt that listened through its whole locator lifetime waited already;
                // the next one renews the locator at once, so the restore stays findable.
                let delay = if listened {
                    failures = 0;
                    LOCATOR_RENEW_DELAY
                } else {
                    failures = failures.saturating_add(1);
                    super::restore_retry_delay(failures)
                };
                let at = unix_now_ms_saturating()
                    .saturating_add(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX));
                if !owned(&app, owner, &cancel) {
                    break;
                }
                let permanent = super::permanent_reason(reason);
                match with_owned(&app, owner, &cancel, || {
                    app.store().update_account_restore(
                        status.attempt_generation,
                        Phase::Incomplete,
                        Some(reason),
                        (!permanent).then_some(at),
                        !permanent,
                    )
                }) {
                    Ok(next) => {
                        status = next;
                        publish(&app, &sender, status.clone(), owner, &cancel);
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
            }
        }
    }
    close_attempt(&router, &transport).await;
    if status.phase != Phase::Ready {
        let mut stopped: AccountRestoreStatus = status.clone().into();
        stopped.retrying = false;
        sender.send_replace(stopped);
    }
    {
        let mut slot = app
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if app.account_restore.owner.load(Ordering::Acquire) != owner {
            return;
        }
        if status.phase != Phase::Ready {
            if let Ok(next) = app.store().update_account_restore(
                status.attempt_generation,
                status.phase,
                status.reason,
                status.retry_at_ms,
                false,
            ) {
                let mut stopped: AccountRestoreStatus = next.into();
                stopped.retrying = false;
                sender.send_replace(stopped);
            }
        }
        if app.account_restore.owner.load(Ordering::Acquire) == owner {
            slot.take();
            if status.phase == Phase::Ready {
                // #32: the words' root stays open for the backup search's foreground window
                // only, then goes (sooner on install, skip or lock).
                super::backup_search::release_root_after_window(&app);
            }
        }
    }
}

/// Cheap account scope filter only. Full root/governance verification and union
/// run in the bounded words-install worker before any activation effect.
fn history_scope(
    account: hub_core::ids::AccountId,
    fetched: &hub_net::friend_recovery::FetchedRecoveryClosure,
) -> Option<()> {
    (fetched.snapshot().account_id == account).then_some(())
}

/// Publishes the restore locator of `status`'s restore at `endpoint` under `nonce`; the time
/// its lifetime ends when a relay took it.
pub(super) async fn publish_locator(
    registry: &dyn hub_net::short_code_registry::ShortCodeRegistry,
    secrets: &hub_crypto::RestoreRendezvousSecrets,
    endpoint: &IrohEndpoint,
    mode: EndpointMode,
    (account_id, claimant_endpoint_id): (hub_core::ids::AccountId, IrohEndpointId),
    nonce: [u8; 32],
    lifetime_ms: u64,
) -> Option<tokio::time::Instant> {
    let routes = super::friends::route_hints(endpoint, mode);
    let issued_at_ms = unix_now_ms_saturating();
    let locator = hub_core::restore_locator::RestoreLocatorBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        claimant_endpoint_id,
        nonce,
        issued_at_ms,
        expires_at_ms: issued_at_ms.saturating_add(lifetime_ms),
        direct_addresses: routes.0,
        relay_urls: routes.1,
    };
    let packet = secrets.sign_locator_packet(&locator, &mut OsEntropy).ok()?;
    registry.publish_packet(&packet).await.ok()?;
    Some(tokio::time::Instant::now() + Duration::from_millis(lifetime_ms))
}

/// Moves the owned restore to `phase`, still retrying, and publishes it.
fn set_phase(
    app: &crate::HubApp,
    owner: u64,
    cancel: &CancellationToken,
    sender: &watch::Sender<AccountRestoreStatus>,
    status: &mut hub_store::AccountRestoreJournalStatus,
    phase: Phase,
) -> Result<(), Reason> {
    *status = with_owned(app, owner, cancel, || {
        app.store()
            .update_account_restore(status.attempt_generation, phase, None, None, true)
    })?;
    publish(app, sender, status.clone(), owner, cancel);
    Ok(())
}

/// Ends an attempt's own listener and endpoint, when it left them open.
async fn close_attempt(
    router: &Mutex<Option<hub_net::HubRouter>>,
    transport: &Mutex<Option<IrohEndpoint>>,
) {
    let active = router.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(active) = active {
        let _ = active.shutdown().await;
    }
    let endpoint = transport
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(endpoint) = endpoint {
        endpoint.close().await;
    }
}

fn with_owned<R>(
    app: &crate::HubApp,
    owner: u64,
    cancel: &CancellationToken,
    action: impl FnOnce() -> hub_store::StoreResult<R>,
) -> Result<R, Reason> {
    let _slot = app
        .account_restore
        .cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !owned(app, owner, cancel) {
        return Err(Reason::ActivationFailed);
    }
    action().map_err(|_| Reason::ActivationFailed)
}

async fn attempt(
    app: &Arc<crate::HubApp>,
    keys: &Arc<RestoreCredentials>,
    status: &mut hub_store::AccountRestoreJournalStatus,
    mode: EndpointMode,
    owner: u64,
    cancel: &CancellationToken,
    sender: &watch::Sender<AccountRestoreStatus>,
    transport: &Arc<Mutex<Option<IrohEndpoint>>>,
    router: &Arc<Mutex<Option<hub_net::HubRouter>>>,
    listened: &mut bool,
) -> Result<(), Reason> {
    if app
        .store()
        .local_identity()
        .map_err(|_| Reason::ActivationFailed)?
        .is_none()
    {
        words::restore(words::Opportunity {
            app,
            keys,
            status,
            mode,
            owner,
            cancel,
            sender,
            transport,
            router,
            listened,
        })
        .await?;
    }
    if !owned(app, owner, cancel) {
        return Err(Reason::ActivationFailed);
    }
    let identity = app
        .activate_local_account()
        .map_err(|_| Reason::ActivationFailed)?
        .ok_or(Reason::ActivationFailed)?;
    if status.phase != Phase::Activating || !status.retrying {
        set_phase(app, owner, cancel, sender, status, Phase::Activating)?;
    }
    if identity.account_id() != status.account_id
        || identity.device_id() != status.device_id
        || identity.device_generation() != status.device_generation
        || identity.iroh_endpoint_id() != status.endpoint_id
    {
        return Err(Reason::InvalidHistory);
    }
    let vault = keys
        .device
        .duplicate()
        .map_err(|_| Reason::ActivationFailed)?;
    let unlocked = crate::local_device::validate_unlocked(identity, vault)
        .map_err(|_| Reason::ActivationFailed)?;
    let node = unlocked
        .bind(mode)
        .await
        .map_err(|_| Reason::ActivationFailed)?;
    *transport.lock().unwrap_or_else(PoisonError::into_inner) = Some(node.endpoint().clone());
    let result = async {
        let prepared = node
            .prepare_local_hub_card(app, unix_now_ms_saturating())
            .map_err(|_| Reason::ActivationFailed)?;
        if let Err(error) = node
            .publish_local_hub_card(app, &prepared, unix_now_ms_saturating())
            .await
        {
            if error.authority_refresh_required() {
                super::root_reconcile::refresh_initialized_history(
                    app,
                    keys,
                    identity,
                    node.endpoint(),
                    owner,
                    cancel,
                )
                .await?;
            }
            return Err(Reason::MailboxUnavailable);
        }
        let inbox = crate::MailboxInbox::new(
            Arc::clone(app),
            status.account_id,
            node.shared_signing_device(),
        );
        inbox
            .fetch(node.endpoint())
            .await
            .map_err(|_| Reason::MailboxUnavailable)?;
        if !owned(app, owner, cancel) {
            return Err(Reason::ActivationFailed);
        }
        let pending = app
            .store()
            .pending_restore_material()
            .map_err(|_| Reason::ActivationFailed)?
            .ok_or(Reason::ActivationFailed)?;
        let unlocked =
            if pending.device_vault().protector_kind() == VaultProtectorKind::PasswordArgon2id {
                Some(
                    crate::local_device::validate_unlocked(
                        identity,
                        keys.device
                            .duplicate()
                            .map_err(|_| Reason::ActivationFailed)?,
                    )
                    .map_err(|_| Reason::ActivationFailed)?,
                )
            } else {
                None
            };
        *status = with_owned(app, owner, cancel, || {
            if let Some(unlocked) = unlocked {
                app.replace_app_password_open(Some(unlocked));
            }
            app.store()
                .complete_account_restore(status.attempt_generation)
        })?;
        app.open_restore_backup_search(unix_now_ms_saturating());
        Ok(())
    }
    .await;
    node.shutdown().await;
    transport
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if result.is_ok() && owned(app, owner, cancel) {
        publish(app, sender, status.clone(), owner, cancel);
    }
    result
}
