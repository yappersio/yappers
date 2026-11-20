//! One cancellable owner of a durable pending restore; retries never create authority.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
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

mod activation;
mod context;
use context::Attempt;
mod owner;
use owner::{owned, publish, set_phase, with_owned};
mod words;
mod words_install;

mod error;
pub use error::AccountRestoreError;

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
    /// Journal progress associated with this locally validated activation witness.
    #[must_use]
    pub fn status(&self) -> &AccountRestoreStatus {
        &self.status
    }

    #[must_use]
    /// Original application owner generation required by the native handoff.
    pub const fn owner_generation(&self) -> u64 {
        self.owner_generation
    }
}

/// Owns one cancellable restore task and its local progress/activation handoff.
pub struct AccountRestoreRuntime {
    app: Option<std::sync::Weak<crate::HubApp>>,
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
    status: watch::Receiver<AccountRestoreStatus>,
    owner_generation: u64,
    root_reconcile: bool,
    #[cfg(any(all(test, windows), feature = "scale-lab"))]
    transport: Option<Arc<Mutex<Option<IrohEndpoint>>>>,
}

impl AccountRestoreRuntime {
    /// Starts encrypted reconciliation for an already installed root identity.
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

    /// Transfers the initialized root task into the shared lifecycle handle.
    pub(super) fn from_root_reconcile(
        cancel: CancellationToken,
        task: JoinHandle<()>,
        status: watch::Receiver<AccountRestoreStatus>,
        owner_generation: u64,
        #[cfg(any(all(test, windows), feature = "scale-lab"))] transport: Arc<
            Mutex<Option<IrohEndpoint>>,
        >,
    ) -> Self {
        Self {
            cancel,
            task: Some(task),
            status,
            owner_generation,
            root_reconcile: true,
            app: None,
            #[cfg(any(all(test, windows), feature = "scale-lab"))]
            transport: Some(transport),
        }
    }
    /// Opens a pending journal and starts its sole restore owner on configured services.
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
        let task = tokio::spawn(owner::run(owner::Input {
            app,
            keys,
            status: initial,
            mode,
            owner: owner_generation,
            cancel: cancel.clone(),
            sender,
            transport: Arc::clone(&transport),
        }));
        Ok(Self {
            cancel,
            task: Some(task),
            status,
            owner_generation,
            root_reconcile: false,
            app: Some(handoff_app),
            #[cfg(any(all(test, windows), feature = "scale-lab"))]
            transport: Some(transport),
        })
    }

    /// Unlocks the journal's password-protected credentials before starting its owner.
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
    /// Watches local journal progress; no update is remote delivery evidence.
    pub fn subscribe(&self) -> watch::Receiver<AccountRestoreStatus> {
        self.status.clone()
    }
    #[must_use]
    /// Returns the latest local journal observation.
    pub fn status(&self) -> AccountRestoreStatus {
        self.status.borrow().clone()
    }
    #[must_use]
    /// Existing application generation fencing this task and its native handoff.
    pub const fn owner_generation(&self) -> u64 {
        self.owner_generation
    }
    #[must_use]
    /// Whether this handle reconciles an already installed root identity.
    pub const fn is_root_reconcile(&self) -> bool {
        self.root_reconcile
    }

    /// Captures the existing owned transport for isolated lab address lookup.
    #[cfg(feature = "scale-lab")]
    #[doc(hidden)]
    pub fn active_endpoint_for_lab(&self) -> Option<IrohEndpoint> {
        self.transport
            .as_ref()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[cfg(all(test, windows))]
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

    /// Cancels and joins the task before its endpoint and credential owner are dropped.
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
        // Network repair belongs to the account runtime after handoff.
        Ok(activated)
    }
}

impl Drop for AccountRestoreRuntime {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

mod locator;
pub(super) use locator::publish_locator;
