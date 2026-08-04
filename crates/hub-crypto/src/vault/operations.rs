use hub_core::ids::AccountId;
use zeroize::Zeroizing;

use crate::{
    AccountMnemonic, DeviceKeyBundle, EntropySource, IrohEndpointSecret,
    provider::{open_payload, seal_payload},
};

use super::{
    dpapi, password,
    payload::{
        decode_device_session, decode_root_session, dpapi_entropy, encode_device_payload,
        encode_root_payload, password_wrap_aad, payload_aad, validate_plaintext,
    },
    record::{ProtectorRecord, VaultProtectorKind, VaultRecord, VaultRecordKind},
    types::{
        DeviceVaultSession, PasswordKdfParams, RootVaultSession, UnlockThrottle, VaultError,
        VaultPassword,
    },
};

#[cfg(any(test, target_os = "macos"))]
use super::macos_keychain::MacOsDekStore;
#[cfg(target_os = "macos")]
use super::macos_keychain::SystemMacOsDekStore;

#[cfg(target_os = "linux")]
use super::linux_secret_service::{LinuxDekStore, SystemLinuxDekStore};

#[cfg(test)]
use super::payload::EncodedVaultPayload;

#[must_use = "a pending platform vault record must be committed or discarded"]
pub struct PendingPlatformVaultRecord {
    record: VaultRecord,
}

impl PendingPlatformVaultRecord {
    #[must_use]
    pub fn record(&self) -> &VaultRecord {
        &self.record
    }

    #[must_use]
    pub fn commit(self) -> VaultRecord {
        self.record
    }

    pub async fn discard(self) -> Result<(), VaultError> {
        self.record.discard_external_credential().await
    }
}

impl VaultRecord {
    pub async fn seal_root_platform_user(
        mnemonic: &AccountMnemonic,
        entropy: &mut impl EntropySource,
    ) -> Result<PendingPlatformVaultRecord, VaultError> {
        #[cfg(windows)]
        {
            return Self::seal_root_windows(mnemonic, entropy)
                .map(|record| PendingPlatformVaultRecord { record });
        }
        #[cfg(target_os = "linux")]
        {
            return Self::seal_root_linux_with(mnemonic, entropy, &SystemLinuxDekStore)
                .await
                .map(|record| PendingPlatformVaultRecord { record });
        }
        #[cfg(target_os = "macos")]
        {
            return Self::seal_root_macos_with(mnemonic, entropy, &SystemMacOsDekStore)
                .await
                .map(|record| PendingPlatformVaultRecord { record });
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = (mnemonic, entropy);
            Err(VaultError::ProtectorUnavailable)
        }
    }

    pub async fn seal_device_platform_user(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        entropy: &mut impl EntropySource,
    ) -> Result<PendingPlatformVaultRecord, VaultError> {
        #[cfg(windows)]
        {
            return Self::seal_device_windows(account_id, device, iroh_endpoint_secret, entropy)
                .map(|record| PendingPlatformVaultRecord { record });
        }
        #[cfg(target_os = "linux")]
        {
            let plaintext = encode_device_payload(device, iroh_endpoint_secret)?;
            return Self::seal_linux_raw_with(
                VaultRecordKind::Device,
                account_id,
                plaintext.as_ref(),
                entropy,
                &SystemLinuxDekStore,
            )
            .await
            .map(|record| PendingPlatformVaultRecord { record });
        }
        #[cfg(target_os = "macos")]
        {
            let plaintext = encode_device_payload(device, iroh_endpoint_secret)?;
            return Self::seal_macos_raw_with(
                VaultRecordKind::Device,
                account_id,
                plaintext.as_ref(),
                entropy,
                &SystemMacOsDekStore,
            )
            .await
            .map(|record| PendingPlatformVaultRecord { record });
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = (account_id, device, iroh_endpoint_secret, entropy);
            Err(VaultError::ProtectorUnavailable)
        }
    }

    pub async fn unlock_root_platform_user(&self) -> Result<RootVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Root)?;
        #[cfg(windows)]
        {
            return self.unlock_root_windows();
        }
        #[cfg(target_os = "linux")]
        {
            let plaintext = self.unlock_linux_raw_with(&SystemLinuxDekStore).await?;
            decode_root_session(self.account_id, &plaintext).map_err(|_| VaultError::UnlockFailed)
        }
        #[cfg(target_os = "macos")]
        {
            let plaintext = self.unlock_macos_raw_with(&SystemMacOsDekStore).await?;
            return decode_root_session(self.account_id, &plaintext)
                .map_err(|_| VaultError::UnlockFailed);
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        Err(VaultError::ProtectorUnavailable)
    }

    pub async fn unlock_device_platform_user(&self) -> Result<DeviceVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Device)?;
        #[cfg(windows)]
        {
            return self.unlock_device_windows();
        }
        #[cfg(target_os = "linux")]
        {
            let plaintext = self.unlock_linux_raw_with(&SystemLinuxDekStore).await?;
            decode_device_session(&plaintext).map_err(|_| VaultError::UnlockFailed)
        }
        #[cfg(target_os = "macos")]
        {
            let plaintext = self.unlock_macos_raw_with(&SystemMacOsDekStore).await?;
            return decode_device_session(&plaintext).map_err(|_| VaultError::UnlockFailed);
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        Err(VaultError::ProtectorUnavailable)
    }

    async fn discard_external_credential(&self) -> Result<(), VaultError> {
        self.validate()?;
        #[cfg(target_os = "linux")]
        if let ProtectorRecord::LinuxSecretService { credential_id } = self.protector {
            SystemLinuxDekStore.delete(credential_id).await?;
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if let ProtectorRecord::MacOsUserKeychain { credential_id } = self.protector {
            SystemMacOsDekStore.delete(credential_id).await?;
            return Ok(());
        }
        Ok(())
    }

    pub fn seal_root_password(
        mnemonic: &AccountMnemonic,
        password: &VaultPassword,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let root = mnemonic
            .derive_root_signing_key()
            .map_err(|_| VaultError::InvalidPayload)?;
        let plaintext = encode_root_payload(mnemonic)?;
        Self::seal_password_raw(
            VaultRecordKind::Root,
            root.account_id(),
            plaintext.as_ref(),
            password,
            PasswordKdfParams::CURRENT,
            entropy,
        )
    }

    pub fn seal_device_password(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        password: &VaultPassword,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let plaintext = encode_device_payload(device, iroh_endpoint_secret)?;
        Self::seal_password_raw(
            VaultRecordKind::Device,
            account_id,
            plaintext.as_ref(),
            password,
            PasswordKdfParams::CURRENT,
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
        let plaintext = encode_root_payload(mnemonic)?;
        Self::seal_windows_raw(
            VaultRecordKind::Root,
            root.account_id(),
            plaintext.as_ref(),
            entropy,
        )
    }

    pub fn seal_device_windows(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let plaintext = encode_device_payload(device, iroh_endpoint_secret)?;
        Self::seal_windows_raw(
            VaultRecordKind::Device,
            account_id,
            plaintext.as_ref(),
            entropy,
        )
    }

    pub fn unlock_root_password(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottle,
        now_ms: u64,
    ) -> Result<RootVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Root)?;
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
        throttle: &mut UnlockThrottle,
        now_ms: u64,
    ) -> Result<DeviceVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Device)?;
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
        self.require_kind(VaultRecordKind::Root)?;
        let plaintext = self.unlock_windows_raw()?;
        decode_root_session(self.account_id, &plaintext).map_err(|_| VaultError::UnlockFailed)
    }

    pub fn unlock_device_windows(&self) -> Result<DeviceVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Device)?;
        let plaintext = self.unlock_windows_raw()?;
        decode_device_session(&plaintext).map_err(|_| VaultError::UnlockFailed)
    }

    #[must_use]
    pub fn password_upgrade_required(&self) -> bool {
        match &self.protector {
            ProtectorRecord::PasswordArgon2id { params, .. } => params.requires_upgrade(),
            ProtectorRecord::WindowsUserDpapi { .. }
            | ProtectorRecord::LinuxSecretService { .. }
            | ProtectorRecord::MacOsUserKeychain { .. } => false,
        }
    }

    pub fn upgrade_password(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottle,
        now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<Option<Self>, VaultError> {
        if !self.password_upgrade_required() {
            return Ok(None);
        }
        let ProtectorRecord::PasswordArgon2id { params, .. } = &self.protector else {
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

    fn require_kind(&self, expected: VaultRecordKind) -> Result<(), VaultError> {
        self.validate()?;
        if self.kind == expected {
            Ok(())
        } else {
            Err(VaultError::WrongRecordKind)
        }
    }

    #[cfg(test)]
    pub(super) fn seal_password_payload_for_test(
        kind: VaultRecordKind,
        account_id: AccountId,
        plaintext: &EncodedVaultPayload,
        password: &VaultPassword,
        params: PasswordKdfParams,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        Self::seal_password_raw(
            kind,
            account_id,
            plaintext.as_ref(),
            password,
            params,
            entropy,
        )
    }

    fn seal_password_raw(
        kind: VaultRecordKind,
        account_id: AccountId,
        plaintext: &[u8],
        password: &VaultPassword,
        params: PasswordKdfParams,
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

        let protector_kind = VaultProtectorKind::PasswordArgon2id;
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
            protector: ProtectorRecord::PasswordArgon2id {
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
        kind: VaultRecordKind,
        account_id: AccountId,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let mut dek = Zeroizing::new([0_u8; 32]);
        let mut payload_nonce = [0_u8; 24];
        entropy.fill(&mut dek[..])?;
        entropy.fill(&mut payload_nonce)?;
        let protector_kind = VaultProtectorKind::WindowsUserDpapi;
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
            protector: ProtectorRecord::WindowsUserDpapi { protected_dek },
        };
        record.validate()?;
        Ok(record)
    }

    #[cfg(target_os = "linux")]
    pub(super) async fn seal_root_linux_with(
        mnemonic: &AccountMnemonic,
        entropy: &mut impl EntropySource,
        store: &impl LinuxDekStore,
    ) -> Result<Self, VaultError> {
        let root = mnemonic
            .derive_root_signing_key()
            .map_err(|_| VaultError::InvalidPayload)?;
        let plaintext = encode_root_payload(mnemonic)?;
        Self::seal_linux_raw_with(
            VaultRecordKind::Root,
            root.account_id(),
            plaintext.as_ref(),
            entropy,
            store,
        )
        .await
    }

    #[cfg(target_os = "linux")]
    pub(super) async fn seal_linux_raw_with(
        kind: VaultRecordKind,
        account_id: AccountId,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
        store: &impl LinuxDekStore,
    ) -> Result<Self, VaultError> {
        let mut dek = Zeroizing::new([0_u8; 32]);
        let mut payload_nonce = [0_u8; 24];
        let mut credential_id = [0_u8; 16];
        entropy.fill(&mut dek[..])?;
        entropy.fill(&mut payload_nonce)?;
        entropy.fill(&mut credential_id)?;
        let protector_kind = VaultProtectorKind::LinuxSecretService;
        let payload_ciphertext = seal_payload(
            &dek,
            &payload_nonce,
            plaintext,
            &payload_aad(kind, account_id, protector_kind)?,
        )
        .map_err(|_| VaultError::ProtectionFailed)?;
        let record = Self {
            version: Self::VERSION,
            kind,
            account_id,
            payload_nonce,
            payload_ciphertext,
            protector: ProtectorRecord::LinuxSecretService { credential_id },
        };
        record.validate()?;
        store.store(credential_id, &dek).await?;
        Ok(record)
    }

    #[cfg(any(test, target_os = "macos"))]
    pub(super) async fn seal_root_macos_with(
        mnemonic: &AccountMnemonic,
        entropy: &mut impl EntropySource,
        store: &impl MacOsDekStore,
    ) -> Result<Self, VaultError> {
        let root = mnemonic
            .derive_root_signing_key()
            .map_err(|_| VaultError::InvalidPayload)?;
        let plaintext = encode_root_payload(mnemonic)?;
        Self::seal_macos_raw_with(
            VaultRecordKind::Root,
            root.account_id(),
            plaintext.as_ref(),
            entropy,
            store,
        )
        .await
    }

    #[cfg(any(test, target_os = "macos"))]
    pub(super) async fn seal_macos_raw_with(
        kind: VaultRecordKind,
        account_id: AccountId,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
        store: &impl MacOsDekStore,
    ) -> Result<Self, VaultError> {
        let mut dek = Zeroizing::new([0_u8; 32]);
        let mut payload_nonce = [0_u8; 24];
        let mut credential_id = [0_u8; 16];
        entropy.fill(&mut dek[..])?;
        entropy.fill(&mut payload_nonce)?;
        entropy.fill(&mut credential_id)?;
        let protector_kind = VaultProtectorKind::MacOsUserKeychain;
        let payload_ciphertext = seal_payload(
            &dek,
            &payload_nonce,
            plaintext,
            &payload_aad(kind, account_id, protector_kind)?,
        )
        .map_err(|_| VaultError::ProtectionFailed)?;
        let record = Self {
            version: Self::VERSION,
            kind,
            account_id,
            payload_nonce,
            payload_ciphertext,
            protector: ProtectorRecord::MacOsUserKeychain { credential_id },
        };
        record.validate()?;
        store.store(credential_id, &dek).await?;
        Ok(record)
    }

    fn unlock_password_raw(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottle,
        now_ms: u64,
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        self.validate()?;
        throttle.ensure_allowed(now_ms)?;
        let ProtectorRecord::PasswordArgon2id {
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
        let ProtectorRecord::WindowsUserDpapi { protected_dek } = &self.protector else {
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

    #[cfg(target_os = "linux")]
    pub(super) async fn unlock_linux_raw_with(
        &self,
        store: &impl LinuxDekStore,
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        self.validate()?;
        let ProtectorRecord::LinuxSecretService { credential_id } = self.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        let dek = store.load(credential_id).await?;
        open_payload(
            &dek,
            &self.payload_nonce,
            &self.payload_ciphertext,
            &payload_aad(self.kind, self.account_id, self.protector_kind())?,
        )
        .map(Zeroizing::new)
        .map_err(|_| VaultError::UnlockFailed)
    }

    #[cfg(any(test, target_os = "macos"))]
    pub(super) async fn unlock_macos_raw_with(
        &self,
        store: &impl MacOsDekStore,
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        self.validate()?;
        let ProtectorRecord::MacOsUserKeychain { credential_id } = self.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        let dek = store.load(credential_id).await?;
        open_payload(
            &dek,
            &self.payload_nonce,
            &self.payload_ciphertext,
            &payload_aad(self.kind, self.account_id, self.protector_kind())?,
        )
        .map(Zeroizing::new)
        .map_err(|_| VaultError::UnlockFailed)
    }

    #[cfg(test)]
    pub(super) async fn discard_macos_credential_with(
        &self,
        store: &impl MacOsDekStore,
    ) -> Result<(), VaultError> {
        self.validate()?;
        let ProtectorRecord::MacOsUserKeychain { credential_id } = self.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        store.delete(credential_id).await
    }
}
