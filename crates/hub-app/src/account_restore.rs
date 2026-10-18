//! Recovery-word restore is distinct from creating a new account.
//! Pending credentials establish no active local identity or governance authority.

use hub_core::ids::{AccountId, DeviceId, IrohEndpointId};
use hub_crypto::{
    DeviceVaultSession, RootVaultSession, VaultPassword, VaultProtectorKind, VaultRecordKind,
};
use hub_store::VaultKey;
pub(crate) mod backup_search;
pub(crate) mod friends;
mod root_reconcile;
mod runtime;
pub(crate) mod service;
pub use backup_search::RestoreBackupSearchStatus;
pub use runtime::{AccountRestoreError, AccountRestoreLocalHandoff, AccountRestoreRuntime};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

pub(crate) struct RestoreCredentials {
    pub(crate) root: RootVaultSession,
    pub(crate) device: DeviceVaultSession,
    pub(crate) nonce: [u8; 32],
}

fn authorize_restored_device(
    keys: &RestoreCredentials,
    endpoint_id: IrohEndpointId,
    inbox: hub_core::ids::MailboxInboxId,
    parents: hub_core::governance::GovernanceRefs,
    height: u64,
    history: &hub_core::manifest_authority::ManifestAuthorityCommitment,
) -> Result<
    (
        hub_core::governance::GovernanceEnvelope,
        hub_core::governance::GovernanceEnvelope,
    ),
    hub_crypto::CryptoError,
> {
    use hub_core::governance::{DeviceActivatedPayload, DeviceAuthorizedPayload, GovernanceRefs};
    let device = keys.device.device();
    let authorization = keys.root.root().authorize_pending_device_payload(
        DeviceAuthorizedPayload {
            version: hub_core::wire::WireVersion::new(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: endpoint_id,
            mailbox_inbox_id: inbox,
        },
        parents,
        height,
    )?;
    let activation = device.signing_key().activate_device(
        DeviceActivatedPayload {
            version: hub_core::wire::WireVersion::new(),
            account_id: authorization.unsigned.id_body.account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            authorization_op_id: authorization.unsigned.governance_op_id,
            bootstrap_hash: hub_core::governance::derive_device_restore_install_hash(
                &authorization,
                history,
            )
            .map_err(|_| hub_crypto::CryptoError::CanonicalTranscriptFailed)?,
        },
        GovernanceRefs::new(vec![authorization.unsigned.governance_op_id])
            .map_err(|_| hub_crypto::CryptoError::InvalidProtocolBody)?,
        height
            .checked_add(1)
            .ok_or(hub_crypto::CryptoError::InvalidProtocolBody)?,
    )?;
    Ok((authorization, activation))
}

pub(crate) struct AccountRestoreServiceOwner {
    generation: u64,
    identity: hub_store::LocalIdentity,
    nonce: [u8; 32],
    cancel: tokio_util::sync::CancellationToken,
}

#[derive(Default)]
pub(crate) struct AccountRestoreState {
    credentials: Mutex<Option<Arc<RestoreCredentials>>>,
    root_reconcile_requested: AtomicBool,
    pub(crate) owner: AtomicU64,
    pub(crate) cancel: Mutex<Option<tokio_util::sync::CancellationToken>>,
    pub(crate) transient: Mutex<Option<(u64, AccountRestoreStatus)>>,
    service: Mutex<Option<AccountRestoreServiceOwner>>,
    /// #32: the trusted-friend backup search after Ready.
    pub(crate) search: backup_search::SearchState,
}

impl AccountRestoreState {
    pub(crate) fn clear_credentials(&self) {
        self.credentials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
    pub(crate) fn credentials(&self, nonce: [u8; 32]) -> Option<Arc<RestoreCredentials>> {
        self.credentials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|keys| keys.nonce == nonce)
            .cloned()
    }
}

impl crate::HubApp {
    pub(crate) async fn remember_initial_restore_password(
        &self,
        pending: &hub_store::PendingAccountRestore,
        password: &VaultPassword,
    ) -> Result<(), crate::AppPasswordError> {
        let owner = self.account_restore.owner.load(Ordering::Acquire);
        let root = pending
            .root_vault()
            .unlock_root_platform_user()
            .await
            .map_err(crate::AppPasswordError::Vault)?;
        let device = pending
            .device_vault()
            .unlock_device_password(password, &mut hub_crypto::UnlockThrottle::default(), 0)
            .map_err(crate::AppPasswordError::Vault)?;
        self.install_restore_credentials(pending, root, device, owner)
    }

    /// Pending restore credentials are App-owned; a UI lock cancels their owner before clearing them.
    pub fn lock_pending_account_restore(&self) {
        let mut slot = self
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let generation = self.account_restore.owner.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(cancel) = slot.take() {
            cancel.cancel();
        }
        if let Some(service) = self
            .account_restore
            .service
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            service.cancel.cancel();
        }
        self.account_restore
            .credentials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Ok(Some(status)) = self.store().pending_account_restore()
            && status.phase != hub_store::AccountRestoreJournalPhase::Ready
            && self.account_restore.owner.load(Ordering::Acquire) == generation
        {
            let _ = self.store().update_account_restore(
                status.attempt_generation,
                status.phase,
                status.reason,
                status.retry_at_ms,
                false,
            );
        }
    }

    /// Drops a staged restore that installed nothing, so this device can
    /// start over: wrong recovery words, or history no mailbox or friend ever
    /// answered. The restore owner stops first. Refused once the restore
    /// installed authority. The dropped vaults' keystore credentials are
    /// discarded only after the journal is gone; one left behind by a crash
    /// opens nothing.
    pub async fn abandon_account_restore(&self) -> Result<(), AccountRestoreError> {
        self.lock_pending_account_restore();
        let dropped = {
            let slot = self
                .account_restore
                .cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if slot.as_ref().is_some_and(|owner| !owner.is_cancelled()) {
                return Err(AccountRestoreError::Busy);
            }
            self.store().abandon_account_restore()?
        };
        self.account_restore.clear_credentials();
        for record in [dropped.root_vault(), dropped.device_vault()] {
            let _ = record.discard_platform_credential().await;
        }
        Ok(())
    }

    pub(crate) fn restore_password_is_open(&self, nonce: [u8; 32]) -> bool {
        self.account_restore.credentials(nonce).is_some()
    }

    pub(crate) async fn unlock_restore_password(
        &self,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<(), crate::AppPasswordError> {
        let owner = self.account_restore.owner.load(Ordering::Acquire);
        let pending = self
            .store()
            .pending_restore_material()
            .map_err(crate::AppPasswordError::Store)?
            .ok_or(crate::AppPasswordError::AccountNotInitialized)?;
        let account = pending.status().account_id;
        let root_key = VaultKey::new(account, VaultRecordKind::Root);
        let device_key = VaultKey::new(account, VaultRecordKind::Device);
        self.require_restore_vaults(&pending)?;
        let store = Arc::clone(&self.store);
        let root_password =
            pending.root_vault().protector_kind() == VaultProtectorKind::PasswordArgon2id;
        let device_password =
            pending.device_vault().protector_kind() == VaultProtectorKind::PasswordArgon2id;
        let (root, device) = crate::app_password::blocking(move || {
            let root = if root_password {
                Some(
                    store
                        .vault()
                        .unlock_root_password(root_key, &password, now_ms),
                )
            } else {
                None
            };
            let device = if device_password {
                Some(
                    store
                        .vault()
                        .unlock_device_password(device_key, &password, now_ms),
                )
            } else {
                None
            };
            (root, device)
        })
        .await?;
        let root = match root {
            Some(root) => root.map_err(|error| self.password_unlock_error(root_key, error))?,
            None => self
                .store()
                .vault()
                .unlock_root_platform_user(root_key)
                .await
                .map_err(|error| self.password_unlock_error(root_key, error))?,
        };
        let device = match device {
            Some(device) => {
                device.map_err(|error| self.password_unlock_error(device_key, error))?
            }
            None => self
                .store()
                .vault()
                .unlock_exact_device_platform_user(device_key, pending.device_vault())
                .await
                .map_err(|error| self.password_unlock_error(device_key, error))?
                .ok_or(crate::AppPasswordError::Conflict)?,
        };
        self.install_restore_credentials(&pending, root, device, owner)
    }

    fn require_restore_vaults(
        &self,
        pending: &hub_store::PendingAccountRestore,
    ) -> Result<(), crate::AppPasswordError> {
        for (kind, expected) in [
            (VaultRecordKind::Root, pending.root_vault()),
            (VaultRecordKind::Device, pending.device_vault()),
        ] {
            let actual = self
                .store()
                .vault()
                .load(VaultKey::new(pending.status().account_id, kind))
                .map_err(crate::AppPasswordError::Store)?;
            if actual
                .record()
                .encode()
                .map_err(crate::AppPasswordError::Vault)?
                != expected.encode().map_err(crate::AppPasswordError::Vault)?
            {
                return Err(crate::AppPasswordError::Conflict);
            }
        }
        Ok(())
    }

    fn install_restore_credentials(
        &self,
        pending: &hub_store::PendingAccountRestore,
        root: RootVaultSession,
        device: DeviceVaultSession,
        owner: u64,
    ) -> Result<(), crate::AppPasswordError> {
        self.require_restore_vaults(pending)?;
        let current = self
            .store()
            .pending_restore_material()
            .map_err(crate::AppPasswordError::Store)?
            .ok_or(crate::AppPasswordError::Conflict)?;
        if current.nonce() != pending.nonce()
            || root.root().account_id() != pending.status().account_id
            || device.device().device_id() != pending.status().device_id
            || device.device().generation() != pending.status().device_generation
            || crate::local_device::iroh_secret(device.iroh_endpoint_secret())
                .public()
                .as_bytes()
                != pending.status().endpoint_id.as_bytes()
        {
            return Err(crate::AppPasswordError::Conflict);
        }
        let mut credentials = self
            .account_restore
            .credentials
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.account_restore.owner.load(Ordering::Acquire) != owner {
            return Err(crate::AppPasswordError::Conflict);
        }
        *credentials = Some(Arc::new(RestoreCredentials {
            root,
            device,
            nonce: pending.nonce(),
        }));
        Ok(())
    }

    pub(crate) async fn open_platform_restore_credentials(
        &self,
        pending: &hub_store::PendingAccountRestore,
    ) -> Result<Arc<RestoreCredentials>, crate::AppPasswordError> {
        let owner = self.account_restore.owner.load(Ordering::Acquire);
        if let Some(keys) = self.account_restore.credentials(pending.nonce()) {
            return Ok(keys);
        }
        if pending.root_vault().protector_kind() == VaultProtectorKind::PasswordArgon2id
            || pending.device_vault().protector_kind() == VaultProtectorKind::PasswordArgon2id
        {
            return Err(crate::AppPasswordError::CurrentRequired);
        }
        self.require_restore_vaults(pending)?;
        let root_key = VaultKey::new(pending.status().account_id, VaultRecordKind::Root);
        let device_key = VaultKey::new(pending.status().account_id, VaultRecordKind::Device);
        let root = self
            .store()
            .vault()
            .unlock_root_platform_user(root_key)
            .await
            .map_err(|error| self.password_unlock_error(root_key, error))?;
        let device = self
            .store()
            .vault()
            .unlock_exact_device_platform_user(device_key, pending.device_vault())
            .await
            .map_err(|error| self.password_unlock_error(device_key, error))?
            .ok_or(crate::AppPasswordError::Conflict)?;
        self.install_restore_credentials(pending, root, device, owner)?;
        self.account_restore
            .credentials(pending.nonce())
            .ok_or(crate::AppPasswordError::Conflict)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountRestorePhase {
    Pending,
    FetchingHistory,
    AuthorizingDevice,
    Activating,
    Ready,
    Incomplete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountRestoreReason {
    MailboxUnavailable,
    HistoryNotFound,
    Unsupported,
    InvalidHistory,
    DiscoveryUnavailable,
    ActivationFailed,
    /// The account already has the most active devices: remove one from another device first.
    DeviceLimit,
}

impl AccountRestoreReason {
    /// #3: a reason another attempt of the same restore cannot change: its driver stops, and
    /// the next network start or unlock begins a new one.
    #[must_use]
    pub const fn is_permanent(self) -> bool {
        matches!(
            self,
            Self::DeviceLimit | Self::Unsupported | Self::InvalidHistory
        )
    }
}

impl From<hub_store::AccountRestoreJournalReason> for AccountRestoreReason {
    fn from(reason: hub_store::AccountRestoreJournalReason) -> Self {
        use hub_store::AccountRestoreJournalReason as Reason;
        match reason {
            Reason::MailboxUnavailable => Self::MailboxUnavailable,
            Reason::HistoryNotFound => Self::HistoryNotFound,
            Reason::Unsupported => Self::Unsupported,
            Reason::InvalidHistory => Self::InvalidHistory,
            Reason::DiscoveryUnavailable => Self::DiscoveryUnavailable,
            Reason::ActivationFailed => Self::ActivationFailed,
            Reason::DeviceLimit => Self::DeviceLimit,
        }
    }
}

/// Safe native projection of the durable restore journal and its owned retry attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRestoreStatus {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub endpoint_id: IrohEndpointId,
    pub attempt_generation: u64,
    pub phase: AccountRestorePhase,
    pub reason: Option<AccountRestoreReason>,
    pub retry_at_ms: Option<u64>,
    /// True only while a generation-bound restore driver owns the retry.
    pub retrying: bool,
}

#[derive(Debug)]
pub enum AccountRestoreOutcome {
    Pending(AccountRestoreStatus),
    Ready(crate::InitializedAccount),
    RecoveryRequired {
        account: crate::InitializedAccount,
        error: crate::LocalAccountActivationError,
    },
}

impl AccountRestoreOutcome {
    #[must_use]
    pub const fn account(&self) -> Option<&crate::InitializedAccount> {
        match self {
            Self::Pending(_) => None,
            Self::Ready(account) | Self::RecoveryRequired { account, .. } => Some(account),
        }
    }

    #[must_use]
    pub const fn pending(&self) -> Option<&AccountRestoreStatus> {
        match self {
            Self::Pending(status) => Some(status),
            _ => None,
        }
    }

    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }
}

impl From<hub_store::AccountRestoreJournalStatus> for AccountRestoreStatus {
    fn from(status: hub_store::AccountRestoreJournalStatus) -> Self {
        use hub_store::AccountRestoreJournalPhase as Phase;
        Self {
            account_id: status.account_id,
            device_id: status.device_id,
            device_generation: status.device_generation,
            endpoint_id: status.endpoint_id,
            attempt_generation: status.attempt_generation,
            phase: match status.phase {
                Phase::Pending => AccountRestorePhase::Pending,
                Phase::FetchingHistory => AccountRestorePhase::FetchingHistory,
                Phase::AuthorizingDevice => AccountRestorePhase::AuthorizingDevice,
                Phase::Activating => AccountRestorePhase::Activating,
                Phase::Ready => AccountRestorePhase::Ready,
                Phase::Incomplete => AccountRestorePhase::Incomplete,
            },
            reason: status.reason.map(Into::into),
            retry_at_ms: status.retry_at_ms,
            retrying: status.retrying,
        }
    }
}

impl crate::HubApp {
    /// Resolver rejection is a repair trigger, never evidence of recovered authority.
    /// Exact registration epoch, including after its owned task has joined.
    pub fn account_restore_owner_is_current(&self, owner: u64) -> bool {
        self.account_restore.owner.load(Ordering::Acquire) == owner
    }
    pub fn root_reconcile_restore_requested(&self) -> bool {
        self.account_restore
            .root_reconcile_requested
            .load(Ordering::Acquire)
    }
    pub(crate) fn request_root_reconcile_restore(&self, identity: hub_store::LocalIdentity) {
        if identity.kind() == hub_store::LocalIdentityKind::Root {
            if !self
                .account_restore
                .root_reconcile_requested
                .swap(true, Ordering::AcqRel)
            {
                let _ = self.publish_state_invalidation(
                    identity.account_id(),
                    [crate::StateInvalidationScope::NetworkRoutes],
                );
            }
        }
    }
    pub fn account_restore_status(&self) -> hub_store::StoreResult<Option<AccountRestoreStatus>> {
        // Same order as lock, service registration and service commits.
        let slot = self
            .account_restore
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let generation = self.account_restore.owner.load(Ordering::Acquire);
        let driver_live = slot.as_ref().is_some_and(|owner| !owner.is_cancelled());
        if let Some((owner, status)) = self
            .account_restore
            .transient
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && *owner == generation
        {
            let mut status = status.clone();
            status.retrying &= driver_live;
            return Ok(Some(status));
        }
        let Some(journal) = self.store().pending_account_restore()? else {
            return Ok(None);
        };
        let mut projected: AccountRestoreStatus = journal.into();
        let service = self
            .account_restore
            .service
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let service_live = if let Some(service) = service.as_ref()
            && service.generation == generation
            && !service.cancel.is_cancelled()
            && service.identity.account_id() == projected.account_id
            && service.identity.device_id() == projected.device_id
            && service.identity.device_generation() == projected.device_generation
            && service.identity.iroh_endpoint_id() == projected.endpoint_id
            && let Some(pending) = self.store().pending_restore_material()?
            && pending.nonce() == service.nonce
            && let Some(keys) = self.account_restore.credentials(service.nonce)
            && let Some(binding) = keys.device.opened_binding()
        {
            let vault = self
                .store()
                .vault()
                .load(VaultKey::new(projected.account_id, VaultRecordKind::Device))?;
            binding.matches_record(pending.device_vault())
                && binding.matches_record(vault.record())
                && binding.device_id() == projected.device_id
                && binding.generation() == projected.device_generation
                && binding.endpoint_id() == projected.endpoint_id
        } else {
            false
        };
        projected.retrying &= driver_live || service_live;
        Ok(Some(projected))
    }
}

#[cfg(test)]
mod reason_tests {
    use super::AccountRestoreReason as Reason;

    /// #3: only a reason no retry of the same restore can change stops its driver.
    #[test]
    fn only_a_reason_no_retry_changes_stops_the_restore() {
        for reason in [
            Reason::DeviceLimit,
            Reason::Unsupported,
            Reason::InvalidHistory,
        ] {
            assert!(reason.is_permanent(), "{reason:?}");
        }
        for reason in [
            Reason::MailboxUnavailable,
            Reason::HistoryNotFound,
            Reason::DiscoveryUnavailable,
            Reason::ActivationFailed,
        ] {
            assert!(!reason.is_permanent(), "{reason:?}");
        }
    }
}
