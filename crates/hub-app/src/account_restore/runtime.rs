//! One cancellable owner of a durable pending restore; retries never create authority.
use super::*;
use hub_core::restore_locator::RESTORE_LOCATOR_LIFETIME_MS;
use hub_core::time::unix_now_ms_saturating;
use hub_core::{
    governance::GovernanceRefs, ids::MailboxRequestId, mailbox_recovery::RecoveryReadUnsigned,
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{EndpointMode, IrohEndpoint, MailboxClient, RecoveryReadError};
use hub_store::{AccountRestoreJournalPhase as Phase, AccountRestoreJournalReason as Reason};
use std::time::Duration;
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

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
        mailbox: &crate::DefaultMailboxRoute,
    ) -> Result<Self, AccountRestoreError> {
        super::root_reconcile::start(app, mode, mailbox).await
    }
    /// Opens both password-protected credentials through their real repositories.
    pub async fn start_root_reconcile_with_password(
        app: Arc<crate::HubApp>,
        mode: EndpointMode,
        mailbox: &crate::DefaultMailboxRoute,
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
        Self::start_root_reconcile_with_root_password(app, mode, mailbox, password, now_ms).await
    }
    /// The device must already be unlocked; the root credential may use a different password.
    pub async fn start_root_reconcile_with_root_password(
        app: Arc<crate::HubApp>,
        mode: EndpointMode,
        mailbox: &crate::DefaultMailboxRoute,
        root_password: VaultPassword,
        now_ms: u64,
    ) -> Result<Self, AccountRestoreError> {
        super::root_reconcile::start_with_root_password(app, mode, mailbox, root_password, now_ms)
            .await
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
        mailbox: &crate::DefaultMailboxRoute,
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
            mailbox.clone(),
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
        mailbox: &crate::DefaultMailboxRoute,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<Self, AccountRestoreError> {
        app.unlock_app_password(password, now_ms).await?;
        Self::start(app, mode, mailbox).await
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
    mailbox: crate::DefaultMailboxRoute,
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
                &mailbox,
                owner,
                &cancel,
                &sender,
                &transport,
                &router,
                &mut listened,
            ) => result,
        };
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
                    Duration::from_secs(
                        2_u64
                            .saturating_mul(1_u64 << failures.saturating_sub(1).min(8))
                            .min(300),
                    )
                };
                let at = unix_now_ms_saturating()
                    .saturating_add(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX));
                if !owned(&app, owner, &cancel) {
                    break;
                }
                let permanent = super::AccountRestoreReason::from(reason).is_permanent();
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

/// How fresh a fetched history is, for choosing among friends: its greatest governance height,
/// then its operation count. `None` for one that is not `account`'s complete governance under
/// its recovery inbox `inbox`.
fn history_rank(
    account: hub_core::ids::AccountId,
    inbox: hub_core::ids::MailboxInboxId,
    fetched: &hub_net::FetchedRecoveryClosure,
) -> Option<(u64, usize)> {
    hub_viewbase::validate_complete_governance(account, fetched.governance()).ok()?;
    if fetched.snapshot().manifest.id_body.mailbox_inbox_id != inbox {
        return None;
    }
    let height = fetched
        .governance()
        .iter()
        .map(|op| op.unsigned.id_body.logical_height)
        .max()?;
    Some((height, fetched.governance().len()))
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
    mailbox: &crate::DefaultMailboxRoute,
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
        *status = with_owned(app, owner, cancel, || {
            app.store().update_account_restore(
                status.attempt_generation,
                Phase::FetchingHistory,
                None,
                None,
                true,
            )
        })?;
        publish(app, sender, status.clone(), owner, cancel);
        let endpoint = hub_net::EndpointConfig::new(
            crate::local_device::iroh_secret(keys.device.iroh_endpoint_secret()),
            mode,
        )
        .bind()
        .await
        .map_err(|_| Reason::DiscoveryUnavailable)?;
        *transport.lock().unwrap_or_else(PoisonError::into_inner) = Some(endpoint.clone());
        let nonce = keys.nonce;
        let mut request_id = [0; 16];
        OsEntropy
            .fill(&mut request_id)
            .map_err(|_| Reason::InvalidHistory)?;
        let destination = mailbox.destination();
        let request = keys
            .root
            .root()
            .sign_recovery_read(RecoveryReadUnsigned {
                version: WireVersion::new(),
                request_id: MailboxRequestId::from_bytes(request_id),
                account_id: status.account_id,
                service_endpoint_id: IrohEndpointId::from_bytes(*destination.id.as_bytes()),
                claimant_endpoint_id: status.endpoint_id,
                nonce,
                expected: None,
                after: None,
                limit: 512,
                ext: Default::default(),
            })
            .map_err(|_| Reason::InvalidHistory)?;
        // P-ACCOUNT-BACKUP restore locators: everything friends need to find and prove
        // themselves to this restore comes from the recovery words.
        let secrets = Arc::new(
            keys.root
                .restore_rendezvous()
                .map_err(|_| Reason::InvalidHistory)?,
        );
        let (handler, mut candidates) =
            super::friends::RendezvousHandler::new(nonce, status.endpoint_id, Arc::clone(&secrets));
        // The restored device's own endpoint key serves only the rendezvous until the restore
        // ends; friends dialing it on anything else are told "not now", never "lacks it" (D7).
        let listener = hub_net::HubRouterBuilder::new(endpoint.clone())
            .accept_handler(hub_net::HubProtocol::RestoreRendezvous, handler)
            .map_err(|_| Reason::DiscoveryUnavailable)?
            .decline_unserved_protocols()
            .spawn()
            .map_err(|_| Reason::DiscoveryUnavailable)?;
        *router.lock().unwrap_or_else(PoisonError::into_inner) = Some(listener);
        // The locator goes out only once the mailbox failed in this attempt, and then keeps this
        // listener open for its whole lifetime: a friend's lookup may come at any point in it.
        let registry = super::friends::locator_registry(app, &endpoint, mode);
        let mut listen_until = None;
        let inbox = keys
            .root
            .recovery_material()
            .map_err(|_| Reason::InvalidHistory)?
            .mailbox_inbox_id();
        // A known friend can answer while an unreachable hosted endpoint is
        // still dialing. Candidate processing must not wait behind that dial.
        // Both sources retain their independent proof/endpoints and bounds.
        // #32: a restore always looks for its trusted friends' backup offers, not only once the
        // mailbox failed: the locator goes out at once, beside the mailbox read, and the search
        // after Ready keeps looking (`super::backup_search`).
        let mut early_locator = registry.clone().map(|registry| {
            let (secrets, endpoint, status) =
                (Arc::clone(&secrets), endpoint.clone(), status.clone());
            tokio::spawn(async move {
                publish_locator(
                    registry.as_ref(),
                    &secrets,
                    &endpoint,
                    mode,
                    (status.account_id, status.endpoint_id),
                    nonce,
                    RESTORE_LOCATOR_LIFETIME_MS,
                )
                .await
            })
        });
        let fetched = {
            let mailbox_client = MailboxClient::new();
            let mailbox_read =
                mailbox_client.fetch_recovery_closure(&endpoint, destination, &request);
            tokio::pin!(mailbox_read);
            let mut active = tokio::task::JoinSet::new();
            // #7: a friend's backup copy is fetched beside its history, never ahead of it, and
            // is not aborted with the history reads.
            let mut backups = tokio::task::JoinSet::new();
            let mut mailbox_error = None;
            let mut fallback_end = None;
            let mut candidates_closed = false;
            // The freshest verified friend history so far, and when the friends' grace window
            // after the first one ends: a former friend may serve an older history that still
            // verifies, so the newest one any friend serves in the window wins.
            let mut best: Option<((u64, usize), hub_net::FetchedRecoveryClosure)> = None;
            let mut grace_end = None;
            let result = loop {
                if candidates_closed && active.is_empty() && mailbox_error.is_some() {
                    break best.take().map_or(
                        Err(mailbox_error.unwrap_or(RecoveryReadError::Unavailable)),
                        |(_, history)| Ok(history),
                    );
                }
                let end = grace_end.or(fallback_end);
                tokio::select! {
                    // The mailbox's own history is preferred whenever it answers.
                    result = &mut mailbox_read, if mailbox_error.is_none() => match result {
                        Ok(history) => break Ok(history),
                        Err(error) => {
                            mailbox_error = Some(error);
                            let soonest = tokio::time::Instant::now() + FRIEND_FALLBACK_WINDOW;
                            fallback_end = Some(listen_until.map_or(
                                soonest,
                                |until: tokio::time::Instant| until.max(soonest),
                            ));
                        }
                    },
                    // #8: the locator the attempt published at its start is the one friends
                    // look up; the listener then stays open for its lifetime.
                    published = async { early_locator.as_mut().expect("guarded").await },
                    if early_locator.is_some() => {
                        early_locator = None;
                        listen_until = published.ok().flatten();
                        if let (Some(end), Some(until)) = (fallback_end.as_mut(), listen_until) {
                            *end = (*end).max(until);
                        }
                    },
                    candidate = candidates.recv(),
                    if !candidates_closed
                        && active.len() + usize::from(mailbox_error.is_none()) < 4 =>
                    {
                        let Some((candidate, _holder)) = candidate else {
                            candidates_closed = true;
                            continue;
                        };
                        let body = RecoveryReadUnsigned {
                            version: WireVersion::new(),
                            request_id: request.unsigned.request_id,
                            account_id: status.account_id,
                            service_endpoint_id: IrohEndpointId::from_bytes(
                                *candidate.id.as_bytes(),
                            ),
                            claimant_endpoint_id: status.endpoint_id,
                            nonce,
                            expected: None,
                            after: None,
                            limit: 512,
                            ext: Default::default(),
                        };
                        let signed = keys
                            .root
                            .root()
                            .sign_recovery_read(body)
                            .map_err(|_| Reason::InvalidHistory)?;
                        let endpoint = endpoint.clone();
                        let (backup_app, backup_keys, claimant) =
                            (Arc::clone(app), Arc::clone(keys), status.endpoint_id);
                        // P-ACCOUNT-BACKUP: the same friend may hold this account's backup; a
                        // verified copy waits in the adoption journal.
                        let (backup_endpoint, backup_candidate) =
                            (endpoint.clone(), candidate.clone());
                        backups.spawn(async move {
                            let _ = tokio::time::timeout(
                                FRIEND_FETCH_TIMEOUT,
                                crate::account_backup_buddies::retrieve_backup_for_restore(
                                    &backup_app,
                                    &backup_endpoint,
                                    backup_candidate,
                                    backup_keys.root.root(),
                                    claimant,
                                ),
                            )
                            .await;
                        });
                        active.spawn(async move {
                            tokio::time::timeout(
                                FRIEND_FETCH_TIMEOUT,
                                MailboxClient::new_friend_recovery().fetch_recovery_closure(
                                    &endpoint,
                                    candidate,
                                    &signed,
                                ),
                            )
                            .await
                            .unwrap_or(Err(RecoveryReadError::Unavailable))
                        });
                    },
                    result = active.join_next(), if !active.is_empty() => {
                        match result {
                            Some(Ok(Ok(history))) => {
                                match history_rank(status.account_id, inbox, &history) {
                                    Some(rank) => {
                                        if best.as_ref().is_none_or(|(held, _)| rank > *held) {
                                            best = Some((rank, history));
                                        }
                                        if grace_end.is_none() {
                                            let now = tokio::time::Instant::now();
                                            let mut until = now + FRIEND_HISTORY_GRACE;
                                            if let Some(listen) = listen_until {
                                                until = until.min(listen.max(now));
                                            }
                                            grace_end = Some(until);
                                        }
                                    }
                                    None => tracing::debug!(
                                        "friend recovery history is not this account's"
                                    ),
                                }
                            }
                            Some(Ok(Err(error))) => {
                                tracing::debug!(?error, "friend recovery history was not usable")
                            }
                            _ => {}
                        }
                    },
                    _ = async move {
                        match end {
                            Some(until) => tokio::time::sleep_until(until).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        if let Some((_, history)) = best.take() {
                            break Ok(history);
                        }
                        *listened = listen_until.is_some();
                        break Err(mailbox_error.unwrap_or(RecoveryReadError::Unavailable));
                    },
                }
            };
            active.abort_all();
            while active.join_next().await.is_some() {}
            // The endpoint closes next: a backup copy still coming gets a short while, and the
            // backup search after Ready finds one cut here.
            let _ = tokio::time::timeout(BACKUP_DRAIN, async {
                while backups.join_next().await.is_some() {}
            })
            .await;
            backups.abort_all();
            while backups.join_next().await.is_some() {}
            result
        }; // Dropping the losing read settles its owned request lease first.
        if let Some(early_locator) = early_locator {
            early_locator.abort();
        }
        let listener = router.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(listener) = listener {
            let _ = listener.shutdown().await;
        }
        endpoint.close().await;
        transport
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let fetched = fetched.map_err(|error| match error {
            RecoveryReadError::Unavailable => Reason::MailboxUnavailable,
            RecoveryReadError::HistoryNotFound => Reason::HistoryNotFound,
            RecoveryReadError::Incomplete => Reason::Unsupported,
            RecoveryReadError::SnapshotChanged => Reason::MailboxUnavailable,
            RecoveryReadError::InvalidHistory | RecoveryReadError::Limit => Reason::InvalidHistory,
        })?;
        if !owned(app, owner, cancel) {
            return Err(Reason::ActivationFailed);
        }
        let history = app
            .store()
            .prepare_account_restore_history(fetched.snapshot(), fetched.governance())
            .map_err(|_| Reason::InvalidHistory)?;
        let complete =
            hub_viewbase::validate_complete_governance(status.account_id, fetched.governance())
                .map_err(|_| Reason::InvalidHistory)?;
        if fetched.snapshot().manifest.id_body.mailbox_inbox_id
            != keys
                .root
                .recovery_material()
                .map_err(|_| Reason::InvalidHistory)?
                .mailbox_inbox_id()
        {
            return Err(Reason::InvalidHistory);
        }
        let height = fetched
            .governance()
            .iter()
            .map(|op| op.unsigned.id_body.logical_height)
            .max()
            .and_then(|height| height.checked_add(1))
            .ok_or(Reason::InvalidHistory)?;
        // The 32-device full-roster restore is out of scope: say so instead of failing later.
        if fetched.snapshot().manifest.id_body.active_devices.len()
            >= hub_core::limits::ACTIVE_DEVICES
        {
            return Err(Reason::DeviceLimit);
        }
        let (authorization, activation) = authorize_restored_device(
            keys,
            status.endpoint_id,
            fetched.snapshot().manifest.id_body.mailbox_inbox_id,
            GovernanceRefs::new(complete.reduction().governance_heads.as_slice().to_vec())
                .map_err(|_| Reason::InvalidHistory)?,
            height,
            &fetched.snapshot().commitment,
        )
        .map_err(|_| Reason::InvalidHistory)?;
        *status = with_owned(app, owner, cancel, || {
            app.store().update_account_restore(
                status.attempt_generation,
                Phase::AuthorizingDevice,
                None,
                None,
                true,
            )
        })?;
        publish(app, sender, status.clone(), owner, cancel);
        if !owned(app, owner, cancel) {
            return Err(Reason::ActivationFailed);
        }
        let binding = keys.device.opened_binding().ok_or(Reason::InvalidHistory)?;
        let finalized = with_owned(app, owner, cancel, || {
            app.store().finalize_account_restore(
                status.attempt_generation,
                &history,
                &authorization,
                &activation,
                binding,
                unix_now_ms_saturating(),
            )
        })?;
        *status = finalized.status;
        if !owned(app, owner, cancel) {
            return Err(Reason::ActivationFailed);
        }
        *status = with_owned(app, owner, cancel, || {
            app.store().update_account_restore(
                status.attempt_generation,
                Phase::Activating,
                None,
                None,
                true,
            )
        })?;
        publish(app, sender, status.clone(), owner, cancel);
    }
    if !owned(app, owner, cancel) {
        return Err(Reason::ActivationFailed);
    }
    let identity = app
        .activate_local_account()
        .map_err(|_| Reason::ActivationFailed)?
        .ok_or(Reason::ActivationFailed)?;
    if status.phase != Phase::Activating || !status.retrying {
        *status = with_owned(app, owner, cancel, || {
            app.store().update_account_restore(
                status.attempt_generation,
                Phase::Activating,
                None,
                None,
                true,
            )
        })?;
        publish(app, sender, status.clone(), owner, cancel);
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
            .prepare_local_hub_card(app, mailbox, unix_now_ms_saturating())
            .map_err(|_| Reason::ActivationFailed)?;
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
                super::root_reconcile::refresh_initialized_history(
                    app,
                    keys,
                    identity,
                    node.endpoint(),
                    mailbox,
                    owner,
                    cancel,
                )
                .await
                .map_err(|reason| match reason {
                    AccountRestoreReason::InvalidHistory => Reason::InvalidHistory,
                    AccountRestoreReason::HistoryNotFound => Reason::HistoryNotFound,
                    AccountRestoreReason::Unsupported => Reason::Unsupported,
                    AccountRestoreReason::DiscoveryUnavailable => Reason::DiscoveryUnavailable,
                    AccountRestoreReason::ActivationFailed => Reason::ActivationFailed,
                    AccountRestoreReason::DeviceLimit => Reason::DeviceLimit,
                    AccountRestoreReason::MailboxUnavailable => Reason::MailboxUnavailable,
                })?;
            }
            return Err(Reason::MailboxUnavailable);
        }
        let authority = app
            .current_manifest_authority(status.account_id)
            .map_err(|_| Reason::ActivationFailed)?;
        let inbox = crate::MailboxInbox::new_with_authority(
            Arc::clone(app),
            node.shared_signing_device(),
            authority,
        )
        .map_err(|_| Reason::ActivationFailed)?;
        let mut entropy = OsEntropy;
        let mut fetch = [0; 16];
        let mut ack = [0; 16];
        entropy
            .fill(&mut fetch)
            .map_err(|_| Reason::ActivationFailed)?;
        entropy
            .fill(&mut ack)
            .map_err(|_| Reason::ActivationFailed)?;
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
