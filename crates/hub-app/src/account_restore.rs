//! Recovery-word restore is distinct from creating a new account.
//! Pending credentials establish no active local identity or governance authority.

use hub_core::ids::{AccountId, DeviceId, IrohEndpointId};
use hub_crypto::{
    DeviceVaultSession, RootVaultSession, VaultPassword, VaultProtectorKind, VaultRecordKind,
};
use hub_store::VaultKey;
pub(crate) mod backup_anchor;
pub(crate) mod backup_search;
pub(crate) mod friends;
pub(crate) mod history_asks;
mod mailbox;
mod parked_record;
pub(crate) mod relink;
mod root_reconcile;
mod runtime;
pub(crate) mod service;
pub(crate) mod sibling_locator;
pub(crate) mod spaces;
pub use backup_search::{
    BackupMergeReview, RestoreAskPhase, RestoreBackupAction, RestoreBackupAskOutcome,
    RestoreBackupPreview, RestoreBackupSearchStatus,
};
pub use relink::RestoreAnsweredFriend;
pub use runtime::{AccountRestoreError, AccountRestoreLocalHandoff, AccountRestoreRuntime};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

/// Failures in a row after which an automatic restore slows to [`SLOW_RESTORE_RETRY`]. It never
/// stops by count: only a permanent reason ends it, so an outage of any length heals by itself
/// once the network is back (never-brick R13).
///
/// bound: object -- a failure streak before the slow retry; only a permanent reason ends an
/// automatic restore (R13).
const MAX_AUTOMATIC_RESTORE_ATTEMPTS: u32 = 12;
/// How often an automatic restore past [`MAX_AUTOMATIC_RESTORE_ATTEMPTS`] tries again.
const SLOW_RESTORE_RETRY: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// The wait before the next automatic restore attempt after `failures` in a row: `quick`
/// (the loop's own backoff) up to the slow-down, then [`SLOW_RESTORE_RETRY`].
pub(crate) fn automatic_restore_delay(
    failures: u32,
    quick: impl FnOnce(u32) -> std::time::Duration,
) -> std::time::Duration {
    if failures >= MAX_AUTOMATIC_RESTORE_ATTEMPTS {
        SLOW_RESTORE_RETRY
    } else {
        quick(failures)
    }
}

pub(crate) struct RestoreCredentials {
    pub(crate) root: RootVaultSession,
    pub(crate) device: DeviceVaultSession,
    pub(crate) nonce: [u8; 32],
}

fn authorize_restored_device(
    keys: &RestoreCredentials,
    endpoint_id: IrohEndpointId,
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
            ext: Default::default(),
            version: hub_core::wire::WireVersion::new(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: endpoint_id,
        },
        parents,
        height,
    )?;
    let activation = device.signing_key().activate_device(
        DeviceActivatedPayload {
            ext: Default::default(),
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
    keys: Arc<RestoreCredentials>,
    cancel: tokio_util::sync::CancellationToken,
}

#[derive(Default)]
pub(crate) struct AccountRestoreState {
    freshness_uncertain: AtomicBool,
    #[cfg(test)]
    pub(crate) fail_slot_admissions: AtomicU64,
    credentials: Mutex<Option<Arc<RestoreCredentials>>>,
    root_reconcile_requested: AtomicBool,
    pub(crate) owner: AtomicU64,
    pub(crate) cancel: Mutex<Option<tokio_util::sync::CancellationToken>>,
    pub(crate) transient: Mutex<Option<(u64, AccountRestoreStatus)>>,
    service: Mutex<Option<AccountRestoreServiceOwner>>,
    /// #32: the trusted-friend backup search after Ready.
    pub(crate) search: backup_search::SearchState,
    /// Cross-machine rank 20/38: the restore locator this restore last sealed, so the search
    /// after Ready continues it (same nonce, the friends' seal generation) for a friend that
    /// read the words phase's locator and answers after Ready.
    pub(crate) locator: Mutex<Option<backup_search::RestoreLocatorSeal>>,
    /// #179: the person chose "Start empty".
    pub(crate) start_empty: StartEmpty,
    /// REC-11: proven friends the restore met, for the backup search to re-link.
    pub(crate) proven_holders: relink::ProvenHolders,
    /// RT-12: the newest backup version this restore learned of.
    pub(crate) backup_anchor: backup_anchor::BackupAnchor,
    /// Rank 35: the Spaces a words-only restore learns, and the directory's republish debounce.
    pub(crate) spaces: spaces::SpaceRecoveryState,
    /// A4: the sibling a words-only restore found through the sibling locator, for the sibling
    /// sync's first dial ([`HubApp::sibling_dial_hint`]).
    pub(crate) sibling: Mutex<Option<hub_core::sibling_locator::SiblingLocator>>,
}

/// #179: "Start empty" -- the person enters as soon as the account's verified authority is
/// installed, instead of waiting for friends' histories, backup copies and the mailbox inbox.
/// It never replaces the verified frontier: with no complete history from any source the
/// restore keeps waiting, and nothing is signed or published.
pub(crate) struct StartEmpty(tokio::sync::watch::Sender<bool>);

impl Default for StartEmpty {
    fn default() -> Self {
        Self(tokio::sync::watch::Sender::new(false))
    }
}

impl StartEmpty {
    pub(crate) fn requested(&self) -> bool {
        *self.0.borrow()
    }
    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<bool> {
        self.0.subscribe()
    }
    fn set(&self, requested: bool) {
        self.0
            .send_if_modified(|current| std::mem::replace(current, requested) != requested);
    }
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
        let root = if pending.root_vault().protector_kind() == VaultProtectorKind::PasswordArgon2id
        {
            pending.root_vault().unlock_root_password(
                password,
                &mut hub_crypto::UnlockThrottle::default(),
                0,
            )
        } else {
            pending.root_vault().unlock_root_platform_user().await
        }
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
        self.account_restore.start_empty.set(false);
        self.account_restore
            .proven_holders
            .clear(self.store().data_dir());
        self.account_restore
            .backup_anchor
            .clear(self.store().data_dir());
        // The Spaces its recovery record named were kept before any identity existed.
        spaces::clear(self);
        for record in [dropped.root_vault(), dropped.device_vault()] {
            let _ = record.discard_platform_credential().await;
        }
        Ok(())
    }

    /// #179 "Start empty": enter this account as soon as its verified authority is installed,
    /// with empty local data. A pending restore stops waiting for friends' histories and
    /// backup copies once a complete verified history is in hand, retries at once, and its
    /// embedder hands off locally once the device is authorized
    /// ([`Self::account_restore_start_empty_requested`]); the mailbox inbox, a device holding
    /// data and a trusted friend's copy then sync in through the normal paths. After Ready the
    /// backup search stops holding the person. Found copies wait for review,
    /// and this device's backups stay held back so no empty backup ever
    /// replaces a richer copy a friend holds (it is never marked a fresh start).
    /// Returns false if the window could not be read or saved. The request
    /// remains unacknowledged in that case.
    pub fn start_account_restore_empty(&self) -> bool {
        if !self.background_restore_backup_search() {
            return false;
        }
        self.account_restore.start_empty.set(true);
        true
    }

    /// Whether the person chose "Start empty" for the current restore.
    /// #182: when this device was restored from the words, while its search file says so; the
    /// one-line history hint reads it and nothing else does.
    #[must_use]
    pub fn account_restored_at_ms(&self) -> Option<u64> {
        backup_search::restored_at_ms(self)
    }

    pub fn account_restore_start_empty_requested(&self) -> bool {
        self.account_restore.start_empty.requested()
    }

    /// Changes to [`Self::account_restore_start_empty_requested`].
    pub fn subscribe_account_restore_start_empty(&self) -> tokio::sync::watch::Receiver<bool> {
        self.account_restore.start_empty.subscribe()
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
            Some(root) => {
                root.map_err(|error| self.password_unlock_error(root_key, error, now_ms))?
            }
            None => self
                .store()
                .vault()
                .unlock_root_platform_user(root_key)
                .await
                .map_err(|error| self.password_unlock_error(root_key, error, now_ms))?,
        };
        let device = match device {
            Some(device) => {
                device.map_err(|error| self.password_unlock_error(device_key, error, now_ms))?
            }
            None => self
                .store()
                .vault()
                .unlock_exact_device_platform_user(device_key, pending.device_vault())
                .await
                .map_err(|error| self.password_unlock_error(device_key, error, now_ms))?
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
            .map_err(|error| {
                self.password_unlock_error(
                    root_key,
                    error,
                    hub_core::time::unix_now_ms_saturating(),
                )
            })?;
        let device = self
            .store()
            .vault()
            .unlock_exact_device_platform_user(device_key, pending.device_vault())
            .await
            .map_err(|error| {
                self.password_unlock_error(
                    device_key,
                    error,
                    hub_core::time::unix_now_ms_saturating(),
                )
            })?
            .ok_or(crate::AppPasswordError::Conflict)?;
        self.install_restore_credentials(pending, root, device, owner)?;
        self.account_restore
            .credentials(pending.nonce())
            .ok_or(crate::AppPasswordError::Conflict)
    }
}

/// The restore's phase and reason are the durable journal's own.
pub use hub_store::{
    AccountRestoreJournalPhase as AccountRestorePhase,
    AccountRestoreJournalReason as AccountRestoreReason,
};

/// #3: a reason another attempt of the same restore cannot change: its driver stops, and the
/// next network start or unlock begins a new one.
#[must_use]
pub const fn permanent_reason(reason: AccountRestoreReason) -> bool {
    matches!(
        reason,
        AccountRestoreReason::DeviceLimit
            | AccountRestoreReason::Unsupported
            | AccountRestoreReason::InvalidHistory
    )
}

/// How long a restore driver waits after its `failures`-th failure in a row: 2 s, doubling,
/// at most 300 s.
pub(crate) fn restore_retry_delay(failures: u32) -> std::time::Duration {
    std::time::Duration::from_secs(
        2_u64
            .saturating_mul(1_u64 << failures.saturating_sub(1).min(8))
            .min(300),
    )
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
        Self {
            account_id: status.account_id,
            device_id: status.device_id,
            device_generation: status.device_generation,
            endpoint_id: status.endpoint_id,
            attempt_generation: status.attempt_generation,
            phase: status.phase,
            reason: status.reason,
            retry_at_ms: status.retry_at_ms,
            retrying: status.retrying,
        }
    }
}

impl crate::HubApp {
    /// Exact registration epoch, including after its owned task has joined.
    pub fn account_restore_owner_is_current(&self, owner: u64) -> bool {
        self.account_restore.owner.load(Ordering::Acquire) == owner
    }
    /// A reached recovery source was incomplete in the latest initialized refresh.
    /// False is not proof that an unavailable store has no newer history (I26).
    pub fn account_restore_freshness_uncertain(&self) -> bool {
        self.account_restore
            .freshness_uncertain
            .load(Ordering::Acquire)
    }
    pub fn root_reconcile_restore_requested(&self) -> bool {
        self.account_restore
            .root_reconcile_requested
            .load(Ordering::Acquire)
    }
    /// Requests existing root recovery after an authenticated control fence.
    /// The hint grants no authority; the recovery owner verifies gathered evidence independently.
    pub(crate) fn request_root_reconcile_restore(&self, identity: hub_store::LocalIdentity) {
        if identity.kind() == hub_store::LocalIdentityKind::Root
            && !self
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
        // A service owns its credentials for its whole run. The App-held copy may be gone
        // before Ready, when the backup search installs a copy, is skipped or is declined.
        let service_live = if let Some(service) = service.as_ref()
            && service.generation == generation
            && !service.cancel.is_cancelled()
            && service.identity.account_id() == projected.account_id
            && service.identity.device_id() == projected.device_id
            && service.identity.device_generation() == projected.device_generation
            && service.identity.iroh_endpoint_id() == projected.endpoint_id
            && let Some(pending) = self.store().pending_restore_material()?
            && pending.nonce() == service.nonce
            && let Some(binding) = service.keys.device.opened_binding()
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
    use super::{AccountRestoreReason as Reason, permanent_reason};

    /// #3: only a reason no retry of the same restore can change stops its driver.
    #[test]
    fn only_a_reason_no_retry_changes_stops_the_restore() {
        for reason in [
            Reason::DeviceLimit,
            Reason::Unsupported,
            Reason::InvalidHistory,
        ] {
            assert!(permanent_reason(reason), "{reason:?}");
        }
        for reason in [
            Reason::MailboxUnavailable,
            Reason::HistoryNotFound,
            Reason::DiscoveryUnavailable,
            Reason::ActivationFailed,
        ] {
            assert!(!permanent_reason(reason), "{reason:?}");
        }
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    /// Never-brick R13: an automatic restore keeps a slow retry past any number of failures.
    #[test]
    fn an_automatic_restore_never_runs_out_of_attempts() {
        for failures in [
            MAX_AUTOMATIC_RESTORE_ATTEMPTS,
            2 * MAX_AUTOMATIC_RESTORE_ATTEMPTS + 1,
            u32::MAX,
        ] {
            assert_eq!(
                automatic_restore_delay(failures, restore_retry_delay),
                SLOW_RESTORE_RETRY
            );
        }
        assert_eq!(
            automatic_restore_delay(3, restore_retry_delay),
            restore_retry_delay(3)
        );
    }
}
