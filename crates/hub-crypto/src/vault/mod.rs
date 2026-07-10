//! Versioned encrypted records for root and daily device secrets.
//!
//! Persistence is owned by `hub-store`; this module owns record validation,
//! protection, unlock throttling state, and secret lifetimes.

mod password;
mod record;

#[cfg(test)]
mod tests;

#[cfg(windows)]
mod dpapi;

#[cfg(not(windows))]
mod dpapi {
    use zeroize::Zeroizing;

    use super::VaultError;

    pub(super) fn protect(_: &[u8], _: &[u8]) -> Result<Vec<u8>, VaultError> {
        Err(VaultError::ProtectorUnavailable)
    }

    pub(super) fn unprotect(_: &[u8], _: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        Err(VaultError::ProtectorUnavailable)
    }
}

use std::fmt;

use hub_core::ids::{AccountId, DeviceId};
use secrecy::SecretString;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    provider::{open_payload, seal_payload},
};

use record::ProtectorRecordV1;
pub use record::{VaultProtectorKindV1, VaultRecordKindV1, VaultRecordV1};

const PAYLOAD_AAD_DOMAIN: &[u8] = b"hub.vault-payload-aad.v1";
const PASSWORD_WRAP_AAD_DOMAIN: &[u8] = b"hub.vault-password-wrap-aad.v1";
const DPAPI_ENTROPY_DOMAIN: &[u8] = b"hub.vault-dpapi-entropy.v1";
const CURRENT_MEMORY_KIB: u32 = 65_536;
const CURRENT_ITERATIONS: u32 = 3;
const CURRENT_PARALLELISM: u32 = 4;
const MAX_MEMORY_KIB: u32 = 262_144;
const MAX_ITERATIONS: u32 = 10;
const MAX_PARALLELISM: u32 = 16;
const FIRST_FAILURE_DELAY_MS: u64 = 250;
const MAX_FAILURE_DELAY_MS: u64 = 300_000;
const THROTTLE_MAGIC: &[u8; 8] = b"HUBTHR1\0";
const MAX_THROTTLE_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordKdfParamsV1 {
    memory_kib: u32,
    iterations: u32,
    parallelism: u32,
}

impl PasswordKdfParamsV1 {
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

    fn validate_bounded(self) -> Result<(), VaultError> {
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

    fn requires_upgrade(self) -> bool {
        self.memory_kib < Self::CURRENT.memory_kib
            || self.iterations < Self::CURRENT.iterations
            || self.parallelism < Self::CURRENT.parallelism
    }

    fn upgrade_target(self) -> Self {
        Self {
            memory_kib: self.memory_kib.max(Self::CURRENT.memory_kib),
            iterations: self.iterations.max(Self::CURRENT.iterations),
            parallelism: self.parallelism.max(Self::CURRENT.parallelism),
        }
    }
}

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
pub struct UnlockThrottleV1 {
    version: u16,
    consecutive_failures: u32,
    retry_not_before_ms: u64,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct UnlockThrottleWireV1 {
    version: u16,
    consecutive_failures: u32,
    retry_not_before_ms: u64,
}

impl Default for UnlockThrottleV1 {
    fn default() -> Self {
        Self {
            version: 1,
            consecutive_failures: 0,
            retry_not_before_ms: 0,
        }
    }
}

impl UnlockThrottleV1 {
    #[must_use]
    pub fn consecutive_failures(self) -> u32 {
        self.consecutive_failures
    }

    #[must_use]
    pub fn retry_not_before_ms(self) -> u64 {
        self.retry_not_before_ms
    }

    pub fn ensure_allowed(self, now_ms: u64) -> Result<(), VaultError> {
        if self.version != 1 {
            return Err(VaultError::InvalidRecord);
        }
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
        let wire = UnlockThrottleWireV1::from(self);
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
        let (wire, trailing) = postcard::take_from_bytes::<UnlockThrottleWireV1>(body)
            .map_err(|_| VaultError::InvalidRecord)?;
        if !trailing.is_empty() || wire.version != 1 {
            return Err(VaultError::InvalidRecord);
        }
        let canonical = postcard::to_allocvec(&wire).map_err(|_| VaultError::InvalidRecord)?;
        if canonical != body {
            return Err(VaultError::InvalidRecord);
        }
        Ok(Self::from(wire))
    }

    fn record_failure(&mut self, now_ms: u64) {
        if self.version != 1 {
            *self = Self::default();
        }
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let shift = self.consecutive_failures.saturating_sub(1).min(31);
        let delay = FIRST_FAILURE_DELAY_MS
            .saturating_mul(1_u64 << shift)
            .min(MAX_FAILURE_DELAY_MS);
        self.retry_not_before_ms = now_ms.saturating_add(delay);
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

impl From<UnlockThrottleV1> for UnlockThrottleWireV1 {
    fn from(state: UnlockThrottleV1) -> Self {
        Self {
            version: state.version,
            consecutive_failures: state.consecutive_failures,
            retry_not_before_ms: state.retry_not_before_ms,
        }
    }
}

impl From<UnlockThrottleWireV1> for UnlockThrottleV1 {
    fn from(state: UnlockThrottleWireV1) -> Self {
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
    pub password_fallback: bool,
    pub hardware_backed: bool,
    pub biometric_bound: bool,
}

#[must_use]
pub const fn vault_capabilities() -> VaultCapabilities {
    VaultCapabilities {
        windows_user_dpapi: cfg!(windows),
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
}

impl From<EntropyError> for VaultError {
    fn from(_: EntropyError) -> Self {
        Self::EntropyUnavailable
    }
}

pub struct RootVaultSession {
    mnemonic: AccountMnemonic,
    root: RootSigningKey,
}

impl RootVaultSession {
    #[must_use]
    pub fn root(&self) -> &RootSigningKey {
        &self.root
    }

    #[must_use]
    pub fn backup_words(&self) -> Zeroizing<String> {
        self.mnemonic.expose_words()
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
    device: DeviceKeyBundle,
}

impl DeviceVaultSession {
    #[must_use]
    pub fn device(&self) -> &DeviceKeyBundle {
        &self.device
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

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct RootPayloadV1 {
    version: u16,
    mnemonic: String,
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct DevicePayloadV1 {
    version: u16,
    device_id: [u8; 32],
    device_generation: u32,
    signing_seed: [u8; 32],
    encryption_secret: [u8; 32],
}

#[derive(Serialize)]
struct DevicePayloadRefV1<'a> {
    version: u16,
    device_id: [u8; 32],
    device_generation: u32,
    signing_seed: &'a [u8; 32],
    encryption_secret: &'a [u8; 32],
}

#[derive(Serialize)]
struct VaultContextV1 {
    version: u16,
    kind: VaultRecordKindV1,
    account_id: AccountId,
    protector_kind: VaultProtectorKindV1,
}

#[derive(Serialize)]
struct PasswordWrapContextV1 {
    context: VaultContextV1,
    params: PasswordKdfParamsV1,
    salt: [u8; 16],
}

impl VaultRecordV1 {
    pub fn seal_root_password(
        mnemonic: &AccountMnemonic,
        password: &VaultPassword,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let root = mnemonic
            .derive_root_signing_key()
            .map_err(|_| VaultError::InvalidPayload)?;
        let mut exposed = mnemonic.expose_words();
        let payload = RootPayloadV1 {
            version: 1,
            mnemonic: std::mem::take(&mut *exposed),
        };
        let plaintext = encode_secret(&payload)?;
        Self::seal_password_raw(
            VaultRecordKindV1::Root,
            root.account_id(),
            &plaintext,
            password,
            PasswordKdfParamsV1::CURRENT,
            entropy,
        )
    }

    pub fn seal_device_password(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        password: &VaultPassword,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let plaintext = encode_device_payload(device)?;
        Self::seal_password_raw(
            VaultRecordKindV1::Device,
            account_id,
            &plaintext,
            password,
            PasswordKdfParamsV1::CURRENT,
            entropy,
        )
    }

    pub fn seal_root_windows(
        mnemonic: &AccountMnemonic,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let root = mnemonic
            .derive_root_signing_key()
            .map_err(|_| VaultError::InvalidPayload)?;
        let mut exposed = mnemonic.expose_words();
        let payload = RootPayloadV1 {
            version: 1,
            mnemonic: std::mem::take(&mut *exposed),
        };
        let plaintext = encode_secret(&payload)?;
        Self::seal_windows_raw(
            VaultRecordKindV1::Root,
            root.account_id(),
            &plaintext,
            entropy,
        )
    }

    pub fn seal_device_windows(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let plaintext = encode_device_payload(device)?;
        Self::seal_windows_raw(VaultRecordKindV1::Device, account_id, &plaintext, entropy)
    }

    pub fn unlock_root_password(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottleV1,
        now_ms: u64,
    ) -> Result<RootVaultSession, VaultError> {
        self.require_kind(VaultRecordKindV1::Root)?;
        let plaintext = self.unlock_password_raw(password, throttle, now_ms)?;
        match decode_root_session(self.account_id, &plaintext) {
            Ok(session) => {
                throttle.reset();
                Ok(session)
            }
            Err(_) => {
                throttle.record_failure(now_ms);
                Err(VaultError::UnlockFailed)
            }
        }
    }

    pub fn unlock_device_password(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottleV1,
        now_ms: u64,
    ) -> Result<DeviceVaultSession, VaultError> {
        self.require_kind(VaultRecordKindV1::Device)?;
        let plaintext = self.unlock_password_raw(password, throttle, now_ms)?;
        match decode_device_session(&plaintext) {
            Ok(session) => {
                throttle.reset();
                Ok(session)
            }
            Err(_) => {
                throttle.record_failure(now_ms);
                Err(VaultError::UnlockFailed)
            }
        }
    }

    pub fn unlock_root_windows(&self) -> Result<RootVaultSession, VaultError> {
        self.require_kind(VaultRecordKindV1::Root)?;
        let plaintext = self.unlock_windows_raw()?;
        decode_root_session(self.account_id, &plaintext).map_err(|_| VaultError::UnlockFailed)
    }

    pub fn unlock_device_windows(&self) -> Result<DeviceVaultSession, VaultError> {
        self.require_kind(VaultRecordKindV1::Device)?;
        let plaintext = self.unlock_windows_raw()?;
        decode_device_session(&plaintext).map_err(|_| VaultError::UnlockFailed)
    }

    #[must_use]
    pub fn password_upgrade_required(&self) -> bool {
        match &self.protector {
            ProtectorRecordV1::PasswordArgon2id { params, .. } => params.requires_upgrade(),
            ProtectorRecordV1::WindowsUserDpapi { .. } => false,
        }
    }

    pub fn upgrade_password(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottleV1,
        now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<Option<Self>, VaultError> {
        if !self.password_upgrade_required() {
            return Ok(None);
        }
        let ProtectorRecordV1::PasswordArgon2id { params, .. } = &self.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        let plaintext = self.unlock_password_raw(password, throttle, now_ms)?;
        if validate_plaintext(self.kind, self.account_id, &plaintext).is_err() {
            throttle.record_failure(now_ms);
            return Err(VaultError::UnlockFailed);
        }
        throttle.reset();
        Self::seal_password_raw(
            self.kind,
            self.account_id,
            &plaintext,
            password,
            params.upgrade_target(),
            entropy,
        )
        .map(Some)
    }

    fn require_kind(&self, expected: VaultRecordKindV1) -> Result<(), VaultError> {
        self.validate()?;
        if self.kind == expected {
            Ok(())
        } else {
            Err(VaultError::WrongRecordKind)
        }
    }

    fn seal_password_raw(
        kind: VaultRecordKindV1,
        account_id: AccountId,
        plaintext: &[u8],
        password: &VaultPassword,
        params: PasswordKdfParamsV1,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        params.validate_bounded()?;
        let mut dek = Zeroizing::new([0_u8; 32]);
        let mut payload_nonce = [0_u8; 24];
        let mut salt = [0_u8; 16];
        let mut wrap_nonce = [0_u8; 24];
        entropy.fill(&mut dek[..])?;
        entropy.fill(&mut payload_nonce)?;
        entropy.fill(&mut salt)?;
        entropy.fill(&mut wrap_nonce)?;

        let protector_kind = VaultProtectorKindV1::PasswordArgon2id;
        let payload_ciphertext = seal_payload(
            &dek,
            &payload_nonce,
            plaintext,
            &payload_aad(kind, account_id, protector_kind)?,
        )
        .map_err(|_| VaultError::ProtectionFailed)?;
        let wrapping_key = password::derive_key(password, params, &salt)?;
        let wrapped = seal_payload(
            &wrapping_key,
            &wrap_nonce,
            &dek[..],
            &password_wrap_aad(kind, account_id, params, salt)?,
        )
        .map_err(|_| VaultError::ProtectionFailed)?;
        if wrapped.len() != 48 {
            return Err(VaultError::ProtectionFailed);
        }
        let record = Self {
            version: Self::VERSION,
            kind,
            account_id,
            payload_nonce,
            payload_ciphertext,
            protector: ProtectorRecordV1::PasswordArgon2id {
                params,
                salt,
                wrap_nonce,
                wrapped_dek: wrapped,
            },
        };
        record.validate()?;
        Ok(record)
    }

    fn seal_windows_raw(
        kind: VaultRecordKindV1,
        account_id: AccountId,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let mut dek = Zeroizing::new([0_u8; 32]);
        let mut payload_nonce = [0_u8; 24];
        entropy.fill(&mut dek[..])?;
        entropy.fill(&mut payload_nonce)?;
        let protector_kind = VaultProtectorKindV1::WindowsUserDpapi;
        let payload_ciphertext = seal_payload(
            &dek,
            &payload_nonce,
            plaintext,
            &payload_aad(kind, account_id, protector_kind)?,
        )
        .map_err(|_| VaultError::ProtectionFailed)?;
        let protected_dek = dpapi::protect(&dek[..], &dpapi_entropy(kind, account_id)?)?;
        let record = Self {
            version: Self::VERSION,
            kind,
            account_id,
            payload_nonce,
            payload_ciphertext,
            protector: ProtectorRecordV1::WindowsUserDpapi { protected_dek },
        };
        record.validate()?;
        Ok(record)
    }

    fn unlock_password_raw(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottleV1,
        now_ms: u64,
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        self.validate()?;
        throttle.ensure_allowed(now_ms)?;
        let ProtectorRecordV1::PasswordArgon2id {
            params,
            salt,
            wrap_nonce,
            wrapped_dek,
        } = &self.protector
        else {
            return Err(VaultError::ProtectorMismatch);
        };
        let wrapping_key = password::derive_key(password, *params, salt)?;
        let dek = match open_payload(
            &wrapping_key,
            wrap_nonce,
            wrapped_dek,
            &password_wrap_aad(self.kind, self.account_id, *params, *salt)?,
        ) {
            Ok(value) if value.len() == 32 => Zeroizing::new(value),
            _ => {
                throttle.record_failure(now_ms);
                return Err(VaultError::UnlockFailed);
            }
        };
        let mut dek_bytes = Zeroizing::new([0_u8; 32]);
        dek_bytes.copy_from_slice(&dek);
        match open_payload(
            &dek_bytes,
            &self.payload_nonce,
            &self.payload_ciphertext,
            &payload_aad(self.kind, self.account_id, self.protector_kind())?,
        ) {
            Ok(value) => Ok(Zeroizing::new(value)),
            Err(_) => {
                throttle.record_failure(now_ms);
                Err(VaultError::UnlockFailed)
            }
        }
    }

    fn unlock_windows_raw(&self) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        self.validate()?;
        let ProtectorRecordV1::WindowsUserDpapi { protected_dek } = &self.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        let dek = dpapi::unprotect(protected_dek, &dpapi_entropy(self.kind, self.account_id)?)?;
        if dek.len() != 32 {
            return Err(VaultError::UnlockFailed);
        }
        let mut dek_bytes = Zeroizing::new([0_u8; 32]);
        dek_bytes.copy_from_slice(&dek);
        open_payload(
            &dek_bytes,
            &self.payload_nonce,
            &self.payload_ciphertext,
            &payload_aad(self.kind, self.account_id, self.protector_kind())?,
        )
        .map(Zeroizing::new)
        .map_err(|_| VaultError::UnlockFailed)
    }
}

fn encode_device_payload(device: &DeviceKeyBundle) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let (signing_seed, encryption_secret) = device.secret_parts();
    encode_secret(&DevicePayloadRefV1 {
        version: 1,
        device_id: device.device_id().into_bytes(),
        device_generation: device.generation(),
        signing_seed: &signing_seed,
        encryption_secret: &encryption_secret,
    })
}

fn encode_secret<T: Serialize>(value: &T) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    postcard::to_allocvec(value)
        .map(Zeroizing::new)
        .map_err(|_| VaultError::InvalidPayload)
}

fn decode_root_session(
    account_id: AccountId,
    plaintext: &[u8],
) -> Result<RootVaultSession, VaultError> {
    let payload = decode_secret::<RootPayloadV1>(plaintext)?;
    if payload.version != 1 {
        return Err(VaultError::InvalidPayload);
    }
    let mnemonic =
        AccountMnemonic::import(&payload.mnemonic).map_err(|_| VaultError::InvalidPayload)?;
    let root = mnemonic
        .derive_root_signing_key()
        .map_err(|_| VaultError::InvalidPayload)?;
    if root.account_id() != account_id {
        return Err(VaultError::InvalidPayload);
    }
    Ok(RootVaultSession { mnemonic, root })
}

fn decode_device_session(plaintext: &[u8]) -> Result<DeviceVaultSession, VaultError> {
    let mut payload = decode_secret::<DevicePayloadV1>(plaintext)?;
    if payload.version != 1 {
        return Err(VaultError::InvalidPayload);
    }
    let device = DeviceKeyBundle::from_secret_parts(
        DeviceId::from_bytes(payload.device_id),
        payload.device_generation,
        Zeroizing::new(std::mem::take(&mut payload.signing_seed)),
        Zeroizing::new(std::mem::take(&mut payload.encryption_secret)),
    )
    .map_err(|_| VaultError::InvalidPayload)?;
    Ok(DeviceVaultSession { device })
}

fn validate_plaintext(
    kind: VaultRecordKindV1,
    account_id: AccountId,
    plaintext: &[u8],
) -> Result<(), VaultError> {
    match kind {
        VaultRecordKindV1::Root => decode_root_session(account_id, plaintext).map(|_| ()),
        VaultRecordKindV1::Device => decode_device_session(plaintext).map(|_| ()),
    }
}

fn decode_secret<T>(plaintext: &[u8]) -> Result<T, VaultError>
where
    T: DeserializeOwned + Serialize,
{
    let (payload, trailing) =
        postcard::take_from_bytes::<T>(plaintext).map_err(|_| VaultError::InvalidPayload)?;
    if !trailing.is_empty() {
        return Err(VaultError::InvalidPayload);
    }
    let canonical =
        Zeroizing::new(postcard::to_allocvec(&payload).map_err(|_| VaultError::InvalidPayload)?);
    if canonical.as_slice() != plaintext {
        return Err(VaultError::InvalidPayload);
    }
    Ok(payload)
}

fn payload_aad(
    kind: VaultRecordKindV1,
    account_id: AccountId,
    protector_kind: VaultProtectorKindV1,
) -> Result<Vec<u8>, VaultError> {
    encode_context(
        PAYLOAD_AAD_DOMAIN,
        &VaultContextV1 {
            version: VaultRecordV1::VERSION,
            kind,
            account_id,
            protector_kind,
        },
    )
}

fn password_wrap_aad(
    kind: VaultRecordKindV1,
    account_id: AccountId,
    params: PasswordKdfParamsV1,
    salt: [u8; 16],
) -> Result<Vec<u8>, VaultError> {
    encode_context(
        PASSWORD_WRAP_AAD_DOMAIN,
        &PasswordWrapContextV1 {
            context: VaultContextV1 {
                version: VaultRecordV1::VERSION,
                kind,
                account_id,
                protector_kind: VaultProtectorKindV1::PasswordArgon2id,
            },
            params,
            salt,
        },
    )
}

fn dpapi_entropy(kind: VaultRecordKindV1, account_id: AccountId) -> Result<Vec<u8>, VaultError> {
    encode_context(
        DPAPI_ENTROPY_DOMAIN,
        &VaultContextV1 {
            version: VaultRecordV1::VERSION,
            kind,
            account_id,
            protector_kind: VaultProtectorKindV1::WindowsUserDpapi,
        },
    )
}

fn encode_context<T: Serialize>(domain: &[u8], value: &T) -> Result<Vec<u8>, VaultError> {
    let encoded = postcard::to_allocvec(value).map_err(|_| VaultError::InvalidRecord)?;
    let mut context = Vec::with_capacity(domain.len() + encoded.len());
    context.extend_from_slice(domain);
    context.extend_from_slice(&encoded);
    Ok(context)
}
