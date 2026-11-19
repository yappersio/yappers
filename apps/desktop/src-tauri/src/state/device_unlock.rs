use hub_core::sync::LockExt;
use std::sync::atomic::Ordering;

use hub_app::UnlockedLocalDevice;
use hub_core::ids::{AccountId, DeviceId};

#[cfg(test)]
use super::enter_network_operation_gate;
use super::{DesktopState, DesktopStateError, StartupAccount, map_device_unlock_error};

/// The session/account/device binding a command captures before releasing
/// `self.operations` to unlock the local device vault.
/// `unlock_local_device_platform_user` is a synchronous DPAPI call on
/// Windows, but on Linux (Secret Service) and macOS (Keychain) it can show a
/// user prompt and block indefinitely; no lock may be held while it runs. The binding is revalidated (via
/// `device_binding_is_current`) once the lock that will commit the mutation is
/// reacquired, so a session switch, account change, or shutdown that raced the
/// prompt can never be silently committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DeviceUnlockBinding {
    session_id: u64,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
}

/// The local device a synchronous device-authorized write signs with (code review C23): unlocked
/// with no lock held, then held under `operations` with its binding rechecked. It derefs to the
/// device; dropping it locks the device, then releases `operations`, in that order (fields drop
/// in declaration order), so the write commits under the lock that checked the binding.
pub(super) struct BoundDevice<'a> {
    device: UnlockedLocalDevice,
    _operation: tokio::sync::RwLockWriteGuard<'a, ()>,
}

impl std::ops::Deref for BoundDevice<'_> {
    type Target = UnlockedLocalDevice;

    fn deref(&self) -> &UnlockedLocalDevice {
        &self.device
    }
}

/// A read's binding: as [`BoundDevice`], but sharing `operations` with other reads while the
/// query runs. Dropping it locks the device, then releases the shared lock.
pub(super) struct BoundReadDevice<'a> {
    device: UnlockedLocalDevice,
    _operation: tokio::sync::RwLockReadGuard<'a, ()>,
}

impl std::ops::Deref for BoundReadDevice<'_> {
    type Target = UnlockedLocalDevice;

    fn deref(&self) -> &UnlockedLocalDevice {
        &self.device
    }
}

impl DesktopState {
    /// The guarded write's start (C23): unlocks the device outside every lock
    /// (`unlock_device_outside_operations`, `not_ready` as there), takes `operations` again and
    /// answers `stale()` when the binding moved meanwhile. For synchronous mutations only: a
    /// caller that awaits network or content work under the device keeps its own sequence.
    pub(super) async fn bind_device_for_write(
        &self,
        not_ready: DesktopStateError,
        stale: impl FnOnce() -> DesktopStateError,
    ) -> Result<BoundDevice<'_>, DesktopStateError> {
        let (device, binding) = self.unlock_device_outside_operations(not_ready).await?;
        let operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            return Err(stale());
        }
        Ok(BoundDevice {
            device,
            _operation: operation,
        })
    }

    /// [`Self::bind_device_for_write`] for a query: `operations` is taken on its read side, so
    /// other reads share it. The binding is revalidated exactly as a write's is.
    pub(super) async fn bind_device_for_read(
        &self,
        not_ready: DesktopStateError,
        stale: impl FnOnce() -> DesktopStateError,
    ) -> Result<BoundReadDevice<'_>, DesktopStateError> {
        let (device, binding) = self.unlock_device_outside_operations(not_ready).await?;
        let operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            return Err(stale());
        }
        Ok(BoundReadDevice {
            device,
            _operation: operation,
        })
    }

    /// Captures the session/account/device binding under a short
    /// `self.operations` acquisition. Shared by `unlock_device_outside_operations`
    /// and by callers (such as `enable_device_admin`) that unlock a different
    /// platform vault (the local root, not the device) and so cannot reuse
    /// the full helper below.
    ///
    /// `ready_account` returns exactly two errors: `StateUnavailable` (its
    /// own account-mutex poison case, propagated unchanged - it is not a
    /// not-ready case) or `FriendNetworkUnavailable` (not ready). Only the
    /// latter is remapped, to `not_ready` - the error the caller's pre-M09
    /// code surfaced for a no-account/not-ready state, so this introduces no
    /// observable error regression.
    pub(super) async fn capture_device_unlock_binding(
        &self,
        not_ready: DesktopStateError,
    ) -> Result<DeviceUnlockBinding, DesktopStateError> {
        let _operation = self.operations.read().await;
        let identity = match self.ready_account() {
            Ok(StartupAccount::Ready(identity)) => identity,
            Ok(_) => unreachable!("ready_account returned a non-ready account"),
            Err(DesktopStateError::FriendNetworkUnavailable) => return Err(not_ready),
            Err(other) => return Err(other),
        };
        Ok(DeviceUnlockBinding {
            session_id: self.session_id,
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
        })
    }

    /// Captures a [`DeviceUnlockBinding`] (see `capture_device_unlock_binding`
    /// for the `not_ready` mapping) and unlocks the local device vault with
    /// no lock held, mapping an unlock failure via `map_device_unlock_error`.
    ///
    /// Callers must reacquire `self.operations` before committing the
    /// mutation, call `device_binding_is_current` to revalidate, and on a
    /// mismatch call `device.lock()` before returning a typed error. Every
    /// path after a successful unlock - current or stale - must eventually
    /// call `device.lock()`.
    pub(super) async fn unlock_device_outside_operations(
        &self,
        not_ready: DesktopStateError,
    ) -> Result<(UnlockedLocalDevice, DeviceUnlockBinding), DesktopStateError> {
        let binding = self.capture_device_unlock_binding(not_ready).await?;
        #[cfg(test)]
        self.device_unlocks.fetch_add(1, Ordering::Relaxed);
        #[cfg(test)]
        enter_network_operation_gate(&self.device_unlock_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(map_device_unlock_error)?;
        // Mini app update and storage rows are sealed with this key. It lives in memory only;
        // every later webxdc read or write in this process needs it, and none may run without.
        self.app
            .store()
            .set_webxdc_storage_key(Some(hub_crypto::WebxdcStorageKey::for_device(
                device.signing_device(),
            )));
        Ok((device, binding))
    }

    /// True when `binding` (captured before an unlock ran with no lock held)
    /// and `device` (the local device it unlocked) both still match: the
    /// state is not shutting down, the session is unchanged, the unlocked
    /// device's own identity matches the binding, and the account is still
    /// ready with that same identity. Must be called under the same lock
    /// that will commit the mutation (or serve the query result).
    pub(super) fn device_binding_is_current(
        &self,
        binding: &DeviceUnlockBinding,
        device: &UnlockedLocalDevice,
    ) -> bool {
        if self.shutting_down.load(Ordering::Acquire) || self.session_id != binding.session_id {
            return false;
        }
        let identity = device.identity();
        if identity.account_id() != binding.account_id
            || identity.device_id() != binding.device_id
            || identity.device_generation() != binding.device_generation
        {
            return false;
        }
        matches!(
            *self.account.lock_unpoisoned(),
            StartupAccount::Ready(current)
                if current.account_id() == binding.account_id
                    && current.device_id() == binding.device_id
                    && current.device_generation() == binding.device_generation
        )
    }

    /// True when `binding` (captured before an unlock of a different platform
    /// vault, e.g. the local root) still matches the current state: not
    /// shutting down, same session, and the account still ready with the same
    /// identity. For callers that cannot use `device_binding_is_current`
    /// because they never receive an `UnlockedLocalDevice` (e.g.
    /// `enable_device_admin`, which imports the local root instead).
    pub(super) fn device_unlock_binding_is_current(&self, binding: &DeviceUnlockBinding) -> bool {
        if self.shutting_down.load(Ordering::Acquire) || self.session_id != binding.session_id {
            return false;
        }
        matches!(
            *self.account.lock_unpoisoned(),
            StartupAccount::Ready(current)
                if current.account_id() == binding.account_id
                    && current.device_id() == binding.device_id
                    && current.device_generation() == binding.device_generation
        )
    }
}
