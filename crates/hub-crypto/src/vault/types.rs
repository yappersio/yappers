use std::{
    fmt,
    time::{Duration, Instant},
};

use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::{
    AccountMnemonic, AccountRecoveryMaterial, CryptoError, DeviceKeyBundle, EntropyError,
    IrohEndpointSecret, RootSigningKey,
};

pub(super) const CURRENT_MEMORY_KIB: u32 = 65_536;
pub(super) const CURRENT_ITERATIONS: u32 = 3;
pub(super) const CURRENT_PARALLELISM: u32 = 4;
pub(super) const MAX_MEMORY_KIB: u32 = 262_144;
const MAX_ITERATIONS: u32 = 10;
const MAX_PARALLELISM: u32 = 16;
const FIRST_FAILURE_DELAY_MS: u64 = 250;
const MAX_FAILURE_DELAY_MS: u64 = 300_000;
const THROTTLE_MAGIC: &[u8; 8] = b"HUBTHR1\0";
const MAX_THROTTLE_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordKdfParams {
    pub(super) memory_kib: u32,
    pub(super) iterations: u32,
    pub(super) parallelism: u32,
}

impl PasswordKdfParams {
    pub const CURRENT: Self = Self {
        memory_kib: CURRENT_MEMORY_KIB,
        iterations: CURRENT_ITERATIONS,
        parallelism: CURRENT_PARALLELISM,
    };

    #[must_use]
    pub fn memory_kib(self) -> u32 {
        self.memory_kib
    }

    #[must_use]
    pub fn iterations(self) -> u32 {
        self.iterations
    }

    #[must_use]
    pub fn parallelism(self) -> u32 {
        self.parallelism
    }

    pub(super) fn validate_bounded(self) -> Result<(), VaultError> {
        if self.memory_kib < 8
            || self.iterations == 0
            || self.parallelism == 0
            || self.memory_kib < self.parallelism.saturating_mul(8)
            || self.memory_kib > MAX_MEMORY_KIB
            || self.iterations > MAX_ITERATIONS
            || self.parallelism > MAX_PARALLELISM
        {
            return Err(VaultError::InvalidRecord);
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct VaultPassword(pub(super) SecretString);

impl VaultPassword {
    #[must_use]
    pub fn new(password: impl Into<String>) -> Self {
        Self(SecretString::from(password.into()))
    }
}

impl fmt::Debug for VaultPassword {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("VaultPassword([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnlockThrottle {
    version: u16,
    consecutive_failures: u32,
    retry_not_before_ms: u64,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct UnlockThrottleWire {
    version: u16,
    consecutive_failures: u32,
    retry_not_before_ms: u64,
}

impl Default for UnlockThrottle {
    fn default() -> Self {
        Self {
            version: 1,
            consecutive_failures: 0,
            retry_not_before_ms: 0,
        }
    }
}

impl UnlockThrottle {
    #[must_use]
    pub fn consecutive_failures(self) -> u32 {
        self.consecutive_failures
    }

    /// When the next attempt is allowed, never later than one full backoff from `now_ms`: a
    /// stored time far ahead (a clock that was set forward, a copied vault) cannot lock the owner
    /// out for longer than the failures it counts.
    #[must_use]
    pub fn retry_not_before_ms(self, now_ms: u64) -> u64 {
        self.retry_not_before_ms
            .min(now_ms.saturating_add(delay_for(self.consecutive_failures)))
    }

    /// Refuses an attempt before the backoff ends. A stored time further ahead than one full
    /// backoff is pulled back to it here, and the caller persists the throttle after every
    /// attempt, so the wait it reports does not move with the clock.
    pub fn ensure_allowed(&mut self, now_ms: u64) -> Result<(), VaultError> {
        if self.version != 1 {
            return Err(VaultError::InvalidRecord);
        }
        self.retry_not_before_ms = self.retry_not_before_ms(now_ms);
        if now_ms < self.retry_not_before_ms {
            Err(VaultError::UnlockThrottled {
                retry_at_ms: self.retry_not_before_ms,
            })
        } else {
            Ok(())
        }
    }

    pub fn encode(self) -> Result<Vec<u8>, VaultError> {
        if self.version != 1 {
            return Err(VaultError::InvalidRecord);
        }
        let wire = UnlockThrottleWire::from(self);
        let body = postcard::to_allocvec(&wire).map_err(|_| VaultError::InvalidRecord)?;
        let mut encoded = Vec::with_capacity(THROTTLE_MAGIC.len() + body.len());
        encoded.extend_from_slice(THROTTLE_MAGIC);
        encoded.extend_from_slice(&body);
        Ok(encoded)
    }

    pub fn decode(encoded: &[u8]) -> Result<Self, VaultError> {
        if encoded.len() > MAX_THROTTLE_BYTES || !encoded.starts_with(THROTTLE_MAGIC) {
            return Err(VaultError::InvalidRecord);
        }
        let body = &encoded[THROTTLE_MAGIC.len()..];
        let (wire, trailing) = postcard::take_from_bytes::<UnlockThrottleWire>(body)
            .map_err(|_| VaultError::InvalidRecord)?;
        if wire.version > 1 {
            return Err(VaultError::NeedsNewerApp("a vault unlock throttle"));
        }
        if !trailing.is_empty() || wire.version != 1 {
            return Err(VaultError::InvalidRecord);
        }
        let canonical = postcard::to_allocvec(&wire).map_err(|_| VaultError::InvalidRecord)?;
        if canonical != body {
            return Err(VaultError::InvalidRecord);
        }
        Ok(Self::from(wire))
    }

    pub(super) fn record_failure(&mut self, now_ms: u64) {
        if self.version != 1 {
            *self = Self::default();
        }
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.retry_not_before_ms = now_ms.saturating_add(delay_for(self.consecutive_failures));
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The wait after `failures` wrong attempts in a row: none before the first, then doubling from
/// [`FIRST_FAILURE_DELAY_MS`] up to [`MAX_FAILURE_DELAY_MS`].
fn delay_for(failures: u32) -> u64 {
    if failures == 0 {
        return 0;
    }
    let shift = failures.saturating_sub(1).min(31);
    FIRST_FAILURE_DELAY_MS
        .saturating_mul(1_u64 << shift)
        .min(MAX_FAILURE_DELAY_MS)
}

impl From<UnlockThrottle> for UnlockThrottleWire {
    fn from(state: UnlockThrottle) -> Self {
        Self {
            version: state.version,
            consecutive_failures: state.consecutive_failures,
            retry_not_before_ms: state.retry_not_before_ms,
        }
    }
}

impl From<UnlockThrottleWire> for UnlockThrottle {
    fn from(state: UnlockThrottleWire) -> Self {
        Self {
            version: state.version,
            consecutive_failures: state.consecutive_failures,
            retry_not_before_ms: state.retry_not_before_ms,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaultCapabilities {
    pub windows_user_dpapi: bool,
    pub linux_secret_service: bool,
    pub macos_user_keychain: bool,
    pub ios_device_keychain: bool,
    pub android_keystore: bool,
    pub password_fallback: bool,
    pub hardware_backed: bool,
    pub biometric_bound: bool,
}

#[must_use]
pub const fn vault_capabilities() -> VaultCapabilities {
    VaultCapabilities {
        windows_user_dpapi: cfg!(windows),
        linux_secret_service: cfg!(target_os = "linux"),
        macos_user_keychain: cfg!(target_os = "macos"),
        ios_device_keychain: cfg!(target_os = "ios"),
        android_keystore: cfg!(target_os = "android"),
        password_fallback: true,
        hardware_backed: false,
        biometric_bound: false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VaultError {
    #[error("vault record is invalid")]
    InvalidRecord,
    #[error("vault record exceeds its size limit")]
    RecordTooLarge,
    #[error("vault record has the wrong secret role")]
    WrongRecordKind,
    #[error("vault record uses a different protector")]
    ProtectorMismatch,
    #[error("vault protector is unavailable")]
    ProtectorUnavailable,
    #[error("operating-system entropy is unavailable")]
    EntropyUnavailable,
    #[error("vault password derivation failed")]
    KdfFailed,
    #[error("vault protection operation failed")]
    ProtectionFailed,
    #[error("vault unlock failed")]
    UnlockFailed,
    #[error("vault unlock is throttled until {retry_at_ms}")]
    UnlockThrottled { retry_at_ms: u64 },
    #[error("vault plaintext is invalid")]
    InvalidPayload,
    /// An unreleased pre-baseline build wrote this payload in the 0.0.1 layout. The data is
    /// good pre-release data, so the desktop offers Start fresh rather than an app update.
    #[error("{0} was written by an older pre-release build; start fresh")]
    OlderFormat(&'static str),
    /// A newer app wrote this record, payload, throttle or journal in a format this build does
    /// not read. The data is good; updating the app opens it, and this build never rewrites it.
    #[error("{0} was written by a newer app; update the app to open it")]
    NeedsNewerApp(&'static str),
}

impl From<EntropyError> for VaultError {
    fn from(_: EntropyError) -> Self {
        Self::EntropyUnavailable
    }
}

pub struct RootVaultSession {
    pub(super) mnemonic: AccountMnemonic,
    pub(super) root: RootSigningKey,
    pub(super) unlocked_at: Instant,
}

// Both secret fields zeroize on drop; the marker makes that claim checkable.
impl ZeroizeOnDrop for RootVaultSession {}

// The real secret field types; the unlock time is not secret.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<AccountMnemonic>();
    zeroizes_on_drop::<RootSigningKey>();
};

impl RootVaultSession {
    #[must_use]
    pub fn root(&self) -> &RootSigningKey {
        &self.root
    }

    #[must_use]
    pub fn backup_words(&self) -> Zeroizing<String> {
        self.mnemonic.expose_words()
    }

    pub(crate) fn account_backup_key(&self) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.mnemonic.derive_account_backup_key()
    }
    pub fn recovery_material(&self) -> Result<AccountRecoveryMaterial, CryptoError> {
        self.mnemonic.derive_recovery_material()
    }

    /// The account's restore rendezvous secrets (`crate::restore_rendezvous`).
    pub fn restore_rendezvous(&self) -> Result<crate::RestoreRendezvousSecrets, CryptoError> {
        self.mnemonic.derive_restore_rendezvous()
    }

    /// An independent copy for a process that keeps a password-sealed root
    /// vault open after the app password was entered on a mobile target.
    pub fn duplicate(&self) -> Result<Self, VaultError> {
        let words = self.mnemonic.expose_words();
        let mnemonic =
            AccountMnemonic::import(words.as_str()).map_err(|_| VaultError::InvalidPayload)?;
        let root = mnemonic
            .derive_root_signing_key()
            .map_err(|_| VaultError::InvalidPayload)?;
        Ok(Self {
            mnemonic,
            root,
            unlocked_at: self.unlocked_at,
        })
    }

    /// An independent copy for one action taken from a root kept open: the same keys, with
    /// its own unlock time starting now, so the action's session limit counts from the
    /// moment it was handed out, not from when the root was first opened.
    pub fn duplicate_for_action(&self) -> Result<Self, VaultError> {
        let mut copy = self.duplicate()?;
        copy.unlocked_at = Instant::now();
        Ok(copy)
    }

    #[must_use]
    pub fn unlocked_elapsed(&self) -> Duration {
        self.unlocked_at.elapsed()
    }

    /// Test hook: the session reads as unlocked `by` earlier, as if its password had been
    /// typed then. Only test builds compile it.
    #[cfg(any(test, feature = "internal-test-hooks"))]
    pub fn backdate_unlock_for_test(&mut self, by: Duration) {
        self.unlocked_at = self.unlocked_at.checked_sub(by).unwrap_or(self.unlocked_at);
    }

    pub fn lock(self) {}
}

impl fmt::Debug for RootVaultSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RootVaultSession")
            .field("account_id", &self.root.account_id())
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}

pub struct DeviceVaultSession {
    pub(super) device: DeviceKeyBundle,
    pub(super) iroh_endpoint_secret: IrohEndpointSecret,
    /// The root-derived recovery material this device holds, when it holds
    /// the account root (SEC-2).
    pub(super) recovery: Option<crate::DeviceRecoveryMaterial>,
    pub(super) opened_binding: Option<OpenedDeviceVaultBinding>,
}

// The device and endpoint secrets zeroize on drop; the binding is public.
impl ZeroizeOnDrop for DeviceVaultSession {}

// The real secret field types; the optional public binding is not claimed.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<DeviceKeyBundle>();
    zeroizes_on_drop::<IrohEndpointSecret>();
};

/// Produced only after authenticating and decrypting one immutable vault record.
/// Mutable Store password throttling is not part of this provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedDeviceVaultBinding {
    account: hub_core::ids::AccountId,
    record_hash: [u8; 32],
    device: hub_core::ids::DeviceId,
    generation: u32,
    signing: hub_core::wire::Ed25519PublicKey,
    encryption: hub_core::wire::X25519PublicKey,
    endpoint: hub_core::ids::IrohEndpointId,
}
impl OpenedDeviceVaultBinding {
    pub fn matches_record(&self, record: &super::record::VaultRecord) -> bool {
        record.account_id() == self.account
            && record.kind() == super::record::VaultRecordKind::Device
            && record.encode().ok().is_some_and(|bytes| {
                blake3::derive_key("hub.opened-device-vault-binding.v1", &bytes) == self.record_hash
            })
    }
    pub fn device_id(&self) -> hub_core::ids::DeviceId {
        self.device
    }
    pub fn generation(&self) -> u32 {
        self.generation
    }
    pub fn signing_public_key(&self) -> hub_core::wire::Ed25519PublicKey {
        self.signing
    }
    pub fn encryption_public_key(&self) -> hub_core::wire::X25519PublicKey {
        self.encryption
    }
    pub fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.endpoint
    }
}

impl DeviceVaultSession {
    pub fn opened_binding(&self) -> Option<&OpenedDeviceVaultBinding> {
        self.opened_binding.as_ref()
    }
    pub(super) fn bind_opened_record(
        mut self,
        record: &super::record::VaultRecord,
    ) -> Result<Self, VaultError> {
        self.opened_binding = Some(OpenedDeviceVaultBinding {
            account: record.account_id(),
            record_hash: blake3::derive_key(
                "hub.opened-device-vault-binding.v1",
                &record.encode()?,
            ),
            device: self.device.device_id(),
            generation: self.device.generation(),
            signing: self.device.signing_key().public_key(),
            encryption: self.device.encryption_key().public_key(),
            endpoint: self.iroh_endpoint_secret.endpoint_id(),
        });
        Ok(self)
    }
    #[must_use]
    pub fn device(&self) -> &DeviceKeyBundle {
        &self.device
    }

    #[must_use]
    pub fn iroh_endpoint_secret(&self) -> &IrohEndpointSecret {
        &self.iroh_endpoint_secret
    }

    /// The root-derived material sealed into this device vault, if the device
    /// holds the account root.
    #[must_use]
    pub fn recovery_material(&self) -> Option<&crate::DeviceRecoveryMaterial> {
        self.recovery.as_ref()
    }

    /// Attaches the root-derived material a re-seal is about to store.
    #[must_use]
    pub fn with_recovery(mut self, recovery: crate::DeviceRecoveryMaterial) -> Self {
        self.recovery = Some(recovery);
        self
    }

    #[must_use]
    pub fn into_parts(self) -> (DeviceKeyBundle, IrohEndpointSecret) {
        (self.device, self.iroh_endpoint_secret)
    }

    /// An independent copy of these secrets, for a process that keeps a
    /// password-sealed device vault open in memory after one unlock (test
    /// round 1, T30: the app password).
    pub fn duplicate(&self) -> Result<Self, VaultError> {
        let (signing_seed, encryption_secret) = self.device.secret_parts();
        let device = DeviceKeyBundle::from_secret_parts(
            self.device.device_id(),
            self.device.generation(),
            signing_seed,
            encryption_secret,
        )
        .map_err(|_| VaultError::InvalidPayload)?;
        Ok(Self {
            device,
            recovery: self.recovery.clone(),
            opened_binding: self.opened_binding.clone(),
            iroh_endpoint_secret: IrohEndpointSecret::from_bytes(
                *self.iroh_endpoint_secret.to_bytes(),
            ),
        })
    }

    pub fn lock(self) {}
}

impl fmt::Debug for DeviceVaultSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceVaultSession")
            .field("device_id", &self.device.device_id())
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}

#[cfg(test)]
#[path = "../account_backup_tests.rs"]
mod account_backup_tests;
