use hub_core::ids::{AccountId, DeviceId};
use zeroize::Zeroizing;

use crate::{
    AccountMnemonic, DeviceKeyBundle, DeviceRecoveryMaterial, EntropySource, IrohEndpointSecret,
    data_at_rest::DataAtRestKey,
    provider::{open_payload, seal_payload},
};

use super::{
    android_keystore::{self, AndroidDekStore, AndroidWrappedDek, PreparedAlias},
    dpapi, password,
    payload::{
        DATA_KEY_ACCOUNT, decode_data_key, decode_device_session, decode_root_session,
        dpapi_entropy, encode_data_key, encode_device_payload, encode_root_payload,
        password_wrap_aad, payload_aad, validate_plaintext,
    },
    record::{ProtectorRecord, VaultProtectorKind, VaultRecord, VaultRecordKind},
    types::{
        DeviceVaultSession, PasswordKdfParams, RootVaultSession, UnlockThrottle, VaultError,
        VaultPassword,
    },
};

#[cfg(any(test, target_os = "macos", target_os = "ios"))]
use super::macos_keychain::MacOsDekStore;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use super::macos_keychain::SYSTEM_DEK_STORE;

#[cfg(target_os = "linux")]
use super::linux_secret_service::{LinuxDekStore, SYSTEM_LINUX_DEK_STORE};

#[cfg(test)]
use super::payload::EncodedVaultPayload;

#[cfg(feature = "internal-test-hooks")]
static PLATFORM_DISCARDS: std::sync::Mutex<Vec<Vec<u8>>> = std::sync::Mutex::new(Vec::new());

/// Test hook: the encoded records whose platform credential was discarded
/// since the last reset.
#[cfg(feature = "internal-test-hooks")]
#[must_use]
pub fn platform_discard_calls_for_test() -> Vec<Vec<u8>> {
    PLATFORM_DISCARDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(feature = "internal-test-hooks")]
pub fn reset_platform_discard_calls_for_test() {
    PLATFORM_DISCARDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

#[must_use = "a pending platform vault record must be committed or discarded"]
pub struct PendingPlatformVaultRecord {
    record: VaultRecord,
}

/// Exact encrypted record prepared before publication. Android wrapping creates
/// its native alias during preparation; a guard deletes abandoned aliases.
/// The caller must journal `record()` durably before calling `publish()`, except for a
/// record that seals nothing yet when it is published (the data folder's data key, whose
/// record without a credential would refuse every start).
#[must_use = "journal the prepared record before publishing its credential"]
pub struct PreparedPlatformVaultRecord {
    record: VaultRecord,
    dek: Option<Zeroizing<[u8; 32]>>,
    android_alias: Option<PreparedAlias>,
}

struct AndroidPreparedMaterial {
    kind: VaultRecordKind,
    account_id: AccountId,
    dek: Zeroizing<[u8; 32]>,
    payload_nonce: [u8; 24],
    payload_ciphertext: Vec<u8>,
    credential_id: [u8; 32],
}

impl PreparedPlatformVaultRecord {
    #[must_use]
    pub fn record(&self) -> &VaultRecord {
        &self.record
    }

    pub async fn publish(mut self) -> Result<PendingPlatformVaultRecord, VaultError> {
        match &self.record.protector {
            ProtectorRecord::AndroidKeystore { .. } => {
                let alias = self
                    .android_alias
                    .as_mut()
                    .ok_or(VaultError::ProtectorUnavailable)?;
                #[cfg(any(test, target_os = "android"))]
                let actual = {
                    let record = self.record.clone();
                    android_keystore::blocking(alias.store.clone(), move |store| {
                        record.unwrap_android_dek_with(store.as_ref())
                    })
                    .await?
                };
                #[cfg(not(any(test, target_os = "android")))]
                let actual = self.record.unwrap_android_dek_with(alias.store.as_ref())?;
                if actual.as_slice()
                    != self
                        .dek
                        .as_ref()
                        .ok_or(VaultError::InvalidRecord)?
                        .as_slice()
                {
                    return Err(VaultError::UnlockFailed);
                }
                alias.published = true;
            }
            ProtectorRecord::WindowsUserDpapi { .. } if cfg!(windows) => {}
            #[cfg(target_os = "linux")]
            ProtectorRecord::LinuxSecretService { credential_id } => {
                SYSTEM_LINUX_DEK_STORE
                    .store_cached(
                        *credential_id,
                        self.dek.as_ref().ok_or(VaultError::InvalidRecord)?,
                    )
                    .await?;
            }
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            ProtectorRecord::MacOsUserKeychain { credential_id } => {
                SYSTEM_DEK_STORE
                    .store(
                        *credential_id,
                        self.dek.as_ref().ok_or(VaultError::InvalidRecord)?,
                    )
                    .await?;
            }
            _ => return Err(VaultError::ProtectorUnavailable),
        }
        // Dropping the prepared DEK wipes it on success, failure and cancellation.
        drop(self.dek);
        Ok(PendingPlatformVaultRecord {
            record: self.record,
        })
    }

    #[cfg(test)]
    pub(super) async fn publish_macos_with(
        self,
        store: &impl MacOsDekStore,
    ) -> Result<PendingPlatformVaultRecord, VaultError> {
        let ProtectorRecord::MacOsUserKeychain { credential_id } = self.record.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        store
            .store(
                credential_id,
                self.dek.as_ref().ok_or(VaultError::InvalidRecord)?,
            )
            .await?;
        Ok(PendingPlatformVaultRecord {
            record: self.record,
        })
    }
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
    #[cfg(any(test, target_os = "android"))]
    pub async fn prepare_root_android_with_async(
        mnemonic: &AccountMnemonic,
        entropy: &mut impl EntropySource,
        store: std::sync::Arc<dyn AndroidDekStore>,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        let root = mnemonic
            .derive_root_signing_key()
            .map_err(|_| VaultError::InvalidPayload)?;
        let plaintext = encode_root_payload(mnemonic)?;
        let material = Self::prepare_android_material(
            VaultRecordKind::Root,
            root.account_id(),
            plaintext.as_ref(),
            entropy,
        )?;
        drop(plaintext);
        android_keystore::blocking(store, move |store| Self::finish_android(material, store)).await
    }

    #[cfg(any(test, target_os = "android"))]
    pub async fn prepare_device_android_with_async(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        endpoint: &IrohEndpointSecret,
        entropy: &mut impl EntropySource,
        store: std::sync::Arc<dyn AndroidDekStore>,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        Self::prepare_device_android_with_async_recovery(
            account_id, device, endpoint, None, entropy, store,
        )
        .await
    }

    #[cfg(any(test, target_os = "android"))]
    #[allow(clippy::too_many_arguments)]
    pub async fn prepare_device_android_with_async_recovery(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        endpoint: &IrohEndpointSecret,
        recovery: Option<&DeviceRecoveryMaterial>,
        entropy: &mut impl EntropySource,
        store: std::sync::Arc<dyn AndroidDekStore>,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        let plaintext = encode_device_payload(device, endpoint, recovery)?;
        let material = Self::prepare_android_material(
            VaultRecordKind::Device,
            account_id,
            plaintext.as_ref(),
            entropy,
        )?;
        drop(plaintext);
        android_keystore::blocking(store, move |store| Self::finish_android(material, store)).await
    }

    /// Native wrapping creates the alias during preparation; abandoned preparations
    /// delete it. Journal the exact returned record before publish/commit.
    pub fn prepare_root_android_with(
        mnemonic: &AccountMnemonic,
        entropy: &mut impl EntropySource,
        store: std::sync::Arc<dyn AndroidDekStore>,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        let root = mnemonic
            .derive_root_signing_key()
            .map_err(|_| VaultError::InvalidPayload)?;
        let plaintext = encode_root_payload(mnemonic)?;
        Self::prepare_android_raw(
            VaultRecordKind::Root,
            root.account_id(),
            plaintext.as_ref(),
            entropy,
            store,
        )
    }

    pub fn prepare_device_android_with(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        endpoint: &IrohEndpointSecret,
        entropy: &mut impl EntropySource,
        store: std::sync::Arc<dyn AndroidDekStore>,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        Self::prepare_device_android_with_recovery(
            account_id, device, endpoint, None, entropy, store,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_device_android_with_recovery(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        endpoint: &IrohEndpointSecret,
        recovery: Option<&DeviceRecoveryMaterial>,
        entropy: &mut impl EntropySource,
        store: std::sync::Arc<dyn AndroidDekStore>,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        let plaintext = encode_device_payload(device, endpoint, recovery)?;
        Self::prepare_android_raw(
            VaultRecordKind::Device,
            account_id,
            plaintext.as_ref(),
            entropy,
            store,
        )
    }

    fn prepare_android_raw(
        kind: VaultRecordKind,
        account_id: AccountId,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
        store: std::sync::Arc<dyn AndroidDekStore>,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        let material = Self::prepare_android_material(kind, account_id, plaintext, entropy)?;
        Self::finish_android(material, store)
    }

    fn prepare_android_material(
        kind: VaultRecordKind,
        account_id: AccountId,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
    ) -> Result<AndroidPreparedMaterial, VaultError> {
        let mut dek = Zeroizing::new([0; 32]);
        let mut payload_nonce = [0; 24];
        let mut credential_id = [0; 32];
        entropy.fill(&mut dek[..])?;
        entropy.fill(&mut payload_nonce)?;
        entropy.fill(&mut credential_id)?;
        if credential_id == [0; 32] {
            return Err(VaultError::ProtectionFailed);
        }
        let payload_ciphertext = seal_payload(
            &dek,
            &payload_nonce,
            plaintext,
            &payload_aad(kind, account_id, VaultProtectorKind::AndroidKeystore)?,
        )
        .map_err(|_| VaultError::ProtectionFailed)?;
        Ok(AndroidPreparedMaterial {
            kind,
            account_id,
            dek,
            payload_nonce,
            payload_ciphertext,
            credential_id,
        })
    }

    fn finish_android(
        material: AndroidPreparedMaterial,
        store: std::sync::Arc<dyn AndroidDekStore>,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        let AndroidPreparedMaterial {
            kind,
            account_id,
            dek,
            payload_nonce,
            payload_ciphertext,
            credential_id,
        } = material;
        let aad = android_keystore::wrap_aad(Self::VERSION, kind, account_id, credential_id);
        // Native wrap must clean up its own partially-created key on failure.
        let wrapped = store.wrap(credential_id, &dek, &aad)?;
        let guard = PreparedAlias {
            store,
            locator: credential_id,
            published: false,
        };
        let record = Self {
            version: Self::VERSION,
            kind,
            account_id,
            payload_nonce,
            payload_ciphertext,
            protector: ProtectorRecord::AndroidKeystore {
                credential_id,
                wrap_nonce: wrapped.nonce,
                wrapped_dek: wrapped.ciphertext.to_vec(),
            },
        };
        record.validate()?;
        Ok(PreparedPlatformVaultRecord {
            record,
            dek: Some(dek),
            android_alias: Some(guard),
        })
    }

    fn unwrap_android_dek_with(
        &self,
        store: &dyn AndroidDekStore,
    ) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        self.validate()?;
        let ProtectorRecord::AndroidKeystore {
            credential_id,
            wrap_nonce,
            wrapped_dek,
        } = &self.protector
        else {
            return Err(VaultError::ProtectorMismatch);
        };
        let wrapped = AndroidWrappedDek {
            nonce: *wrap_nonce,
            ciphertext: wrapped_dek
                .as_slice()
                .try_into()
                .map_err(|_| VaultError::InvalidRecord)?,
        };
        store.unwrap(
            *credential_id,
            &wrapped,
            &android_keystore::wrap_aad(self.version, self.kind, self.account_id, *credential_id),
        )
    }

    fn unlock_android_raw_with(
        &self,
        store: &dyn AndroidDekStore,
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let dek = self.unwrap_android_dek_with(store)?;
        open_payload(
            &dek,
            &self.payload_nonce,
            &self.payload_ciphertext,
            &payload_aad(self.kind, self.account_id, self.protector_kind())?,
        )
        .map(Zeroizing::new)
        // The keystore released its key and the sealed payload still failed its
        // authentication: the bytes are damaged, not the keystore.
        .map_err(|_| VaultError::InvalidPayload)
    }

    pub fn unlock_root_android_with(
        &self,
        store: &dyn AndroidDekStore,
    ) -> Result<RootVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Root)?;
        let plaintext = self.unlock_android_raw_with(store)?;
        decode_root_session(self.account_id, &plaintext).map_err(|_| VaultError::UnlockFailed)
    }

    pub fn unlock_device_android_with(
        &self,
        store: &dyn AndroidDekStore,
    ) -> Result<DeviceVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Device)?;
        let plaintext = self.unlock_android_raw_with(store)?;
        decode_device_session(self.account_id, &plaintext)
            .map_err(Self::device_payload_error)?
            .bind_opened_record(self)
    }

    pub fn discard_android_credential_with(
        &self,
        store: &dyn AndroidDekStore,
    ) -> Result<(), VaultError> {
        self.validate()?;
        let ProtectorRecord::AndroidKeystore { credential_id, .. } = self.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        // An absent alias is already clean, as a missing Linux secret is: an
        // unpublished prepare's guard may delete it while its record stays on disk.
        if !store.contains(credential_id)? {
            return Ok(());
        }
        // Persisted records are untrusted deletion requests. Authenticate both
        // layers and the role/account-bound plaintext before touching the alias.
        // A present but invalidated native key fails closed here.
        let plaintext = self.unlock_android_raw_with(store)?;
        validate_plaintext(self.kind, self.account_id, &plaintext)
            .map_err(|_| VaultError::UnlockFailed)?;
        store.delete(credential_id)
    }

    pub async fn seal_root_platform_user(
        mnemonic: &AccountMnemonic,
        entropy: &mut impl EntropySource,
    ) -> Result<PendingPlatformVaultRecord, VaultError> {
        #[cfg(target_os = "android")]
        {
            Self::prepare_root_android_with_async(
                mnemonic,
                entropy,
                android_keystore::system_store()?,
            )
            .await?
            .publish()
            .await
        }
        #[cfg(windows)]
        {
            Self::seal_root_windows(mnemonic, entropy)
                .map(|record| PendingPlatformVaultRecord { record })
        }
        #[cfg(target_os = "linux")]
        {
            Self::seal_root_linux_with(mnemonic, entropy, &SYSTEM_LINUX_DEK_STORE)
                .await
                .map(|record| PendingPlatformVaultRecord { record })
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            Self::seal_root_macos_with(mnemonic, entropy, &SYSTEM_DEK_STORE)
                .await
                .map(|record| PendingPlatformVaultRecord { record })
        }
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "android"
        )))]
        {
            let _ = (mnemonic, entropy);
            Err(VaultError::ProtectorUnavailable)
        }
    }

    /// Prepares the root's platform sealing without publishing its keystore
    /// credential, so the app-password swap can journal the exact record
    /// first (SEC-2). The caller must publish before swapping it in.
    pub async fn prepare_root_platform_user_async(
        mnemonic: &AccountMnemonic,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        #[cfg(target_os = "android")]
        {
            Self::prepare_root_android_with_async(
                mnemonic,
                entropy,
                android_keystore::system_store()?,
            )
            .await
        }
        #[cfg(not(target_os = "android"))]
        {
            Self::prepare_root_platform_user(mnemonic, entropy)
        }
    }

    pub fn prepare_root_platform_user(
        mnemonic: &AccountMnemonic,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        #[cfg(target_os = "android")]
        {
            Self::prepare_root_android_with(mnemonic, entropy, android_keystore::system_store()?)
        }
        #[cfg(windows)]
        {
            Self::seal_root_windows(mnemonic, entropy).map(|record| PreparedPlatformVaultRecord {
                record,
                dek: None,
                android_alias: None,
            })
        }
        #[cfg(target_os = "linux")]
        {
            let root = mnemonic
                .derive_root_signing_key()
                .map_err(|_| VaultError::InvalidPayload)?;
            let plaintext = encode_root_payload(mnemonic)?;
            Self::prepare_external_raw(
                VaultRecordKind::Root,
                root.account_id(),
                plaintext.as_ref(),
                entropy,
                VaultProtectorKind::LinuxSecretService,
            )
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            let root = mnemonic
                .derive_root_signing_key()
                .map_err(|_| VaultError::InvalidPayload)?;
            let plaintext = encode_root_payload(mnemonic)?;
            Self::prepare_external_raw(
                VaultRecordKind::Root,
                root.account_id(),
                plaintext.as_ref(),
                entropy,
                VaultProtectorKind::MacOsUserKeychain,
            )
        }
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "android"
        )))]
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
        Self::prepare_device_platform_user_async(account_id, device, iroh_endpoint_secret, entropy)
            .await?
            .publish()
            .await
    }

    /// Seals a device vault that holds the account root, with the root-derived
    /// material in its payload (SEC-2).
    pub async fn seal_device_platform_user_with_recovery(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        recovery: &DeviceRecoveryMaterial,
        entropy: &mut impl EntropySource,
    ) -> Result<PendingPlatformVaultRecord, VaultError> {
        Self::prepare_device_platform_user_async_with_recovery(
            account_id,
            device,
            iroh_endpoint_secret,
            Some(recovery),
            entropy,
        )
        .await?
        .publish()
        .await
    }

    /// Async preparation offloads Android's synchronous JNI bridge. Call this
    /// entry point from async application code, before journaling the record.
    pub async fn prepare_device_platform_user_async(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        Self::prepare_device_platform_user_async_with_recovery(
            account_id,
            device,
            iroh_endpoint_secret,
            None,
            entropy,
        )
        .await
    }

    pub async fn prepare_device_platform_user_async_with_recovery(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        recovery: Option<&DeviceRecoveryMaterial>,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        #[cfg(target_os = "android")]
        {
            Self::prepare_device_android_with_async_recovery(
                account_id,
                device,
                iroh_endpoint_secret,
                recovery,
                entropy,
                android_keystore::system_store()?,
            )
            .await
        }
        #[cfg(not(target_os = "android"))]
        {
            Self::prepare_device_platform_user_with_recovery(
                account_id,
                device,
                iroh_endpoint_secret,
                recovery,
                entropy,
            )
        }
    }

    /// Synchronous compatibility seam. Async application callers should use
    /// `prepare_device_platform_user_async` to avoid blocking on native JNI.
    pub fn prepare_device_platform_user(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        Self::prepare_device_platform_user_with_recovery(
            account_id,
            device,
            iroh_endpoint_secret,
            None,
            entropy,
        )
    }

    pub fn prepare_device_platform_user_with_recovery(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        recovery: Option<&DeviceRecoveryMaterial>,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        #[cfg(target_os = "android")]
        {
            Self::prepare_device_android_with_recovery(
                account_id,
                device,
                iroh_endpoint_secret,
                recovery,
                entropy,
                android_keystore::system_store()?,
            )
        }
        #[cfg(windows)]
        {
            Self::seal_device_windows_with_recovery(
                account_id,
                device,
                iroh_endpoint_secret,
                recovery,
                entropy,
            )
            .map(|record| PreparedPlatformVaultRecord {
                record,
                dek: None,
                android_alias: None,
            })
        }
        #[cfg(target_os = "linux")]
        {
            let plaintext = encode_device_payload(device, iroh_endpoint_secret, recovery)?;
            Self::prepare_external_raw(
                VaultRecordKind::Device,
                account_id,
                plaintext.as_ref(),
                entropy,
                VaultProtectorKind::LinuxSecretService,
            )
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            let plaintext = encode_device_payload(device, iroh_endpoint_secret, recovery)?;
            Self::prepare_external_raw(
                VaultRecordKind::Device,
                account_id,
                plaintext.as_ref(),
                entropy,
                VaultProtectorKind::MacOsUserKeychain,
            )
        }
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "android"
        )))]
        {
            let _ = (account_id, device, iroh_endpoint_secret, recovery, entropy);
            Err(VaultError::ProtectorUnavailable)
        }
    }

    /// Deletes only a validated device record's local external credential.
    /// An unavailable/non-local protector is never reported as cleaned up.
    pub async fn discard_device_platform_user_credential(
        &self,
        expected_account_id: AccountId,
        expected_device_id: DeviceId,
        expected_generation: u32,
    ) -> Result<(), VaultError> {
        self.require_device_account(expected_account_id)?;
        if expected_device_id.as_bytes() == &[0; 32] || expected_generation == 0 {
            return Err(VaultError::InvalidRecord);
        }
        match self.protector {
            #[cfg(target_os = "android")]
            ProtectorRecord::AndroidKeystore { .. } => {
                let record = self.clone();
                android_keystore::blocking(android_keystore::system_store()?, move |store| {
                    record.discard_device_android_credential_with(
                        expected_account_id,
                        expected_device_id,
                        expected_generation,
                        store.as_ref(),
                    )
                })
                .await
            }
            #[cfg(windows)]
            ProtectorRecord::WindowsUserDpapi { .. } => {
                let plaintext = self.unlock_windows_raw()?;
                self.validate_cleanup_device(&plaintext, expected_device_id, expected_generation)
            }
            #[cfg(target_os = "linux")]
            ProtectorRecord::LinuxSecretService { credential_id } => {
                let Some(dek) = SYSTEM_LINUX_DEK_STORE.load_cached(credential_id).await? else {
                    return Ok(());
                };
                self.authenticate_cleanup_device(&dek, expected_device_id, expected_generation)?;
                SYSTEM_LINUX_DEK_STORE.delete_cached(credential_id).await
            }
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            ProtectorRecord::MacOsUserKeychain { .. } => {
                self.discard_device_macos_credential_with(
                    expected_account_id,
                    expected_device_id,
                    expected_generation,
                    &SYSTEM_DEK_STORE,
                )
                .await
            }
            _ => Err(VaultError::ProtectorUnavailable),
        }
    }

    fn require_device_account(&self, expected_account_id: AccountId) -> Result<(), VaultError> {
        self.require_kind(VaultRecordKind::Device)?;
        if self.account_id != expected_account_id || expected_account_id.as_bytes() == &[0; 32] {
            return Err(VaultError::InvalidRecord);
        }
        Ok(())
    }

    pub fn discard_device_android_credential_with(
        &self,
        expected_account_id: AccountId,
        expected_device_id: DeviceId,
        expected_generation: u32,
        store: &dyn AndroidDekStore,
    ) -> Result<(), VaultError> {
        self.require_device_account(expected_account_id)?;
        if expected_device_id.as_bytes() == &[0; 32] || expected_generation == 0 {
            return Err(VaultError::InvalidRecord);
        }
        let ProtectorRecord::AndroidKeystore { credential_id, .. } = self.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        if !store.contains(credential_id)? {
            return Ok(());
        }
        // Authenticate the sealed device identity before destroying its alias.
        let plaintext = self.unlock_android_raw_with(store)?;
        self.validate_cleanup_device(&plaintext, expected_device_id, expected_generation)?;
        self.discard_android_credential_with(store)
    }

    #[cfg(any(test, target_os = "linux", target_os = "macos", target_os = "ios"))]
    fn authenticate_cleanup_device(
        &self,
        dek: &[u8; 32],
        device_id: DeviceId,
        generation: u32,
    ) -> Result<(), VaultError> {
        let plaintext = Zeroizing::new(
            open_payload(
                dek,
                &self.payload_nonce,
                &self.payload_ciphertext,
                &payload_aad(self.kind, self.account_id, self.protector_kind())?,
            )
            .map_err(|_| VaultError::UnlockFailed)?,
        );
        self.validate_cleanup_device(&plaintext, device_id, generation)
    }

    fn validate_cleanup_device(
        &self,
        plaintext: &[u8],
        device_id: DeviceId,
        generation: u32,
    ) -> Result<(), VaultError> {
        let session = decode_device_session(self.account_id, plaintext)
            .map_err(|_| VaultError::UnlockFailed)?;
        if session.device().device_id() != device_id || session.device().generation() != generation
        {
            return Err(VaultError::UnlockFailed);
        }
        Ok(())
    }

    pub async fn unlock_root_platform_user(&self) -> Result<RootVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Root)?;
        #[cfg(target_os = "android")]
        {
            let record = self.clone();
            android_keystore::blocking(android_keystore::system_store()?, move |store| {
                record.unlock_root_android_with(store.as_ref())
            })
            .await
        }
        #[cfg(windows)]
        {
            self.unlock_root_windows()
        }
        #[cfg(target_os = "linux")]
        {
            let plaintext = self.unlock_linux_raw_with(&SYSTEM_LINUX_DEK_STORE).await?;
            decode_root_session(self.account_id, &plaintext).map_err(|_| VaultError::UnlockFailed)
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            let plaintext = self.unlock_macos_raw_with(&SYSTEM_DEK_STORE).await?;
            decode_root_session(self.account_id, &plaintext).map_err(|_| VaultError::UnlockFailed)
        }
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "android"
        )))]
        Err(VaultError::ProtectorUnavailable)
    }

    pub async fn unlock_device_platform_user(&self) -> Result<DeviceVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Device)?;
        #[cfg(target_os = "android")]
        {
            let record = self.clone();
            android_keystore::blocking(android_keystore::system_store()?, move |store| {
                record.unlock_device_android_with(store.as_ref())
            })
            .await
        }
        #[cfg(windows)]
        {
            self.unlock_device_windows()
        }
        #[cfg(target_os = "linux")]
        {
            let plaintext = self.unlock_linux_raw_with(&SYSTEM_LINUX_DEK_STORE).await?;
            decode_device_session(self.account_id, &plaintext)
                .map_err(Self::device_payload_error)?
                .bind_opened_record(self)
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            let plaintext = self.unlock_macos_raw_with(&SYSTEM_DEK_STORE).await?;
            decode_device_session(self.account_id, &plaintext)
                .map_err(Self::device_payload_error)?
                .bind_opened_record(self)
        }
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "android"
        )))]
        Err(VaultError::ProtectorUnavailable)
    }

    /// Deletes the OS keystore credential this record names, whichever
    /// secret it seals (test round 1, T44: the deadhand wipe destroys the keys
    /// before the files). A record no keystore protects names none.
    pub async fn discard_platform_credential(&self) -> Result<(), VaultError> {
        self.discard_external_credential().await
    }

    async fn discard_external_credential(&self) -> Result<(), VaultError> {
        self.validate()?;
        #[cfg(feature = "internal-test-hooks")]
        if let Ok(encoded) = self.encode() {
            PLATFORM_DISCARDS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(encoded);
        }
        #[cfg(target_os = "android")]
        if matches!(self.protector, ProtectorRecord::AndroidKeystore { .. }) {
            let record = self.clone();
            return android_keystore::blocking(android_keystore::system_store()?, move |store| {
                record.discard_android_credential_with(store.as_ref())
            })
            .await;
        }
        #[cfg(target_os = "linux")]
        if let ProtectorRecord::LinuxSecretService { credential_id } = self.protector {
            SYSTEM_LINUX_DEK_STORE.delete_cached(credential_id).await?;
            return Ok(());
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let ProtectorRecord::MacOsUserKeychain { credential_id } = self.protector {
            SYSTEM_DEK_STORE.delete(credential_id).await?;
            return Ok(());
        }
        match self.protector {
            ProtectorRecord::LinuxSecretService { .. }
            | ProtectorRecord::MacOsUserKeychain { .. }
            | ProtectorRecord::AndroidKeystore { .. } => Err(VaultError::ProtectorUnavailable),
            _ => Ok(()),
        }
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
        Self::seal_device_password_with_recovery(
            account_id,
            device,
            iroh_endpoint_secret,
            None,
            password,
            entropy,
        )
    }

    /// Seals a password-protected device vault that holds the account root,
    /// carrying the root-derived material in its payload (SEC-2).
    pub fn seal_device_password_with_recovery(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        recovery: Option<&DeviceRecoveryMaterial>,
        password: &VaultPassword,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let plaintext = encode_device_payload(device, iroh_endpoint_secret, recovery)?;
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
        Self::seal_device_windows_with_recovery(
            account_id,
            device,
            iroh_endpoint_secret,
            None,
            entropy,
        )
    }

    pub fn seal_device_windows_with_recovery(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        iroh_endpoint_secret: &IrohEndpointSecret,
        recovery: Option<&DeviceRecoveryMaterial>,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let plaintext = encode_device_payload(device, iroh_endpoint_secret, recovery)?;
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
            Err(_) => Err(VaultError::InvalidPayload),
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
        match decode_device_session(self.account_id, &plaintext) {
            Ok(session) => {
                throttle.reset();
                session.bind_opened_record(self)
            }
            Err(error) => Err(Self::device_payload_error(error)),
        }
    }

    /// The device vault's data key, behind the app password and its throttle exactly as
    /// [`Self::unlock_device_password`] (the payload must open and decode with it). Used once, to
    /// wrap the key a second time under a biometric-bound platform key; the caller never stores
    /// it unwrapped.
    pub fn device_dek_with_password(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottle,
        now_ms: u64,
    ) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        self.require_kind(VaultRecordKind::Device)?;
        let dek = self.password_dek(password, throttle, now_ms)?;
        match self.open_with_dek(&dek).and_then(|plaintext| {
            decode_device_session(self.account_id, &plaintext)
                .map_err(Self::device_unlock_payload_error)
        }) {
            Ok(_) => {
                throttle.reset();
                Ok(dek)
            }
            Err(_) => Err(VaultError::InvalidPayload),
        }
    }

    /// Opens a password-sealed device vault with its data key, as the biometric unlock hands it
    /// back. A wrong key fails as a wrong password does, without touching the password throttle
    /// (the platform's biometric lockout counts those attempts).
    pub fn unlock_device_with_dek(&self, dek: &[u8; 32]) -> Result<DeviceVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Device)?;
        if !matches!(self.protector, ProtectorRecord::PasswordArgon2id { .. }) {
            return Err(VaultError::ProtectorMismatch);
        }
        let plaintext = self.open_with_dek(dek)?;
        decode_device_session(self.account_id, &plaintext)
            .map_err(Self::device_unlock_payload_error)?
            .bind_opened_record(self)
    }

    /// What a biometric wrap of this record's data key is bound to: any re-seal changes it.
    pub fn biometric_binding(&self) -> Result<[u8; 32], VaultError> {
        Ok(blake3::derive_key(
            "hub.device-vault-biometric-binding.v1",
            &self.encode()?,
        ))
    }

    fn open_with_dek(&self, dek: &[u8; 32]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        open_payload(
            dek,
            &self.payload_nonce,
            &self.payload_ciphertext,
            &payload_aad(self.kind, self.account_id, self.protector_kind())?,
        )
        .map(Zeroizing::new)
        // The keystore released its key and the sealed payload still failed its
        // authentication: the bytes are damaged, not the keystore.
        .map_err(|_| VaultError::InvalidPayload)
    }

    pub fn unlock_root_windows(&self) -> Result<RootVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Root)?;
        let plaintext = self.unlock_windows_raw()?;
        decode_root_session(self.account_id, &plaintext).map_err(|_| VaultError::UnlockFailed)
    }

    pub fn unlock_device_windows(&self) -> Result<DeviceVaultSession, VaultError> {
        self.require_kind(VaultRecordKind::Device)?;
        let plaintext = self.unlock_windows_raw()?;
        decode_device_session(self.account_id, &plaintext)
            .map_err(Self::device_payload_error)?
            .bind_opened_record(self)
    }

    /// A device payload this build can name as older or newer stays typed; any
    /// other decode failure means the opened bytes are not a device payload.
    fn device_payload_error(error: VaultError) -> VaultError {
        match error {
            error @ (VaultError::OlderFormat(_) | VaultError::NeedsNewerApp(_)) => error,
            _ => VaultError::InvalidPayload,
        }
    }

    /// [`Self::device_payload_error`] for an unlock that answers a wrong key
    /// with `UnlockFailed`.
    fn device_unlock_payload_error(error: VaultError) -> VaultError {
        match error {
            error @ (VaultError::OlderFormat(_) | VaultError::NeedsNewerApp(_)) => error,
            _ => VaultError::UnlockFailed,
        }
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

    #[cfg(any(test, target_os = "linux", target_os = "macos", target_os = "ios"))]
    fn prepare_external_raw(
        kind: VaultRecordKind,
        account_id: AccountId,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
        protector_kind: VaultProtectorKind,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        let mut dek = Zeroizing::new([0_u8; 32]);
        let mut payload_nonce = [0_u8; 24];
        let mut credential_id = [0_u8; 16];
        entropy.fill(&mut dek[..])?;
        entropy.fill(&mut payload_nonce)?;
        entropy.fill(&mut credential_id)?;
        let protector = match protector_kind {
            VaultProtectorKind::LinuxSecretService => {
                ProtectorRecord::LinuxSecretService { credential_id }
            }
            VaultProtectorKind::MacOsUserKeychain => {
                ProtectorRecord::MacOsUserKeychain { credential_id }
            }
            _ => return Err(VaultError::ProtectorMismatch),
        };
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
            protector,
        };
        record.validate()?;
        Ok(PreparedPlatformVaultRecord {
            record,
            dek: Some(dek),
            android_alias: None,
        })
    }

    #[cfg(test)]
    pub(super) fn prepare_device_macos_for_test(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        endpoint: &IrohEndpointSecret,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        let plaintext = encode_device_payload(device, endpoint, None)?;
        Self::prepare_external_raw(
            VaultRecordKind::Device,
            account_id,
            plaintext.as_ref(),
            entropy,
            VaultProtectorKind::MacOsUserKeychain,
        )
    }

    #[cfg(any(test, target_os = "macos", target_os = "ios"))]
    pub(super) async fn discard_device_macos_credential_with(
        &self,
        expected_account_id: AccountId,
        expected_device_id: DeviceId,
        expected_generation: u32,
        store: &impl MacOsDekStore,
    ) -> Result<(), VaultError> {
        self.require_device_account(expected_account_id)?;
        if expected_device_id.as_bytes() == &[0; 32] || expected_generation == 0 {
            return Err(VaultError::InvalidRecord);
        }
        let ProtectorRecord::MacOsUserKeychain { credential_id } = self.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        let Some(dek) = store.load_optional(credential_id).await? else {
            return Ok(());
        };
        self.authenticate_cleanup_device(&dek, expected_device_id, expected_generation)?;
        store.delete(credential_id).await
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

    #[cfg(any(test, target_os = "macos", target_os = "ios"))]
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

    #[cfg(any(test, target_os = "macos", target_os = "ios"))]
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
        let dek_bytes = self.password_dek(password, throttle, now_ms)?;
        match open_payload(
            &dek_bytes,
            &self.payload_nonce,
            &self.payload_ciphertext,
            &payload_aad(self.kind, self.account_id, self.protector_kind())?,
        ) {
            Ok(value) => Ok(Zeroizing::new(value)),
            Err(_) => Err(VaultError::InvalidPayload),
        }
    }

    /// The data key the app password wraps; a wrong password records a failure.
    fn password_dek(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottle,
        now_ms: u64,
    ) -> Result<Zeroizing<[u8; 32]>, VaultError> {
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
        Ok(dek_bytes)
    }

    fn unlock_windows_raw(&self) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        self.validate()?;
        let ProtectorRecord::WindowsUserDpapi { protected_dek } = &self.protector else {
            return Err(VaultError::ProtectorMismatch);
        };
        let dek = dpapi::unprotect(protected_dek, &dpapi_entropy(self.kind, self.account_id)?)?;
        if dek.len() != 32 {
            return Err(VaultError::InvalidRecord);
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
        // The keystore released its key and the sealed payload still failed its
        // authentication: the bytes are damaged, not the keystore.
        .map_err(|_| VaultError::InvalidPayload)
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
        // The keystore released its key and the sealed payload still failed its
        // authentication: the bytes are damaged, not the keystore.
        .map_err(|_| VaultError::InvalidPayload)
    }

    #[cfg(any(test, target_os = "macos", target_os = "ios"))]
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
        // The keystore released its key and the sealed payload still failed its
        // authentication: the bytes are damaged, not the keystore.
        .map_err(|_| VaultError::InvalidPayload)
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

impl DeviceVaultSession {
    /// Seals this session's exact secrets (including its recovery material)
    /// under `password`.
    pub fn seal_password(
        &self,
        account_id: AccountId,
        password: &VaultPassword,
        entropy: &mut impl EntropySource,
    ) -> Result<VaultRecord, VaultError> {
        VaultRecord::seal_device_password_with_recovery(
            account_id,
            &self.device,
            &self.iroh_endpoint_secret,
            self.recovery.as_ref(),
            password,
            entropy,
        )
    }

    /// Seals this session's exact secrets (including its recovery material)
    /// to the platform keystore.
    pub fn prepare_platform_user(
        &self,
        account_id: AccountId,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        VaultRecord::prepare_device_platform_user_with_recovery(
            account_id,
            &self.device,
            &self.iroh_endpoint_secret,
            self.recovery.as_ref(),
            entropy,
        )
    }

    pub async fn prepare_platform_user_async(
        &self,
        account_id: AccountId,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        VaultRecord::prepare_device_platform_user_async_with_recovery(
            account_id,
            &self.device,
            &self.iroh_endpoint_secret,
            self.recovery.as_ref(),
            entropy,
        )
        .await
    }

    #[cfg(windows)]
    pub fn seal_windows(
        &self,
        account_id: AccountId,
        entropy: &mut impl EntropySource,
    ) -> Result<VaultRecord, VaultError> {
        VaultRecord::seal_device_windows_with_recovery(
            account_id,
            &self.device,
            &self.iroh_endpoint_secret,
            self.recovery.as_ref(),
            entropy,
        )
    }
}

impl RootVaultSession {
    /// Seals this root's exact words under `password`.
    pub fn seal_password(
        &self,
        password: &VaultPassword,
        entropy: &mut impl EntropySource,
    ) -> Result<VaultRecord, VaultError> {
        VaultRecord::seal_root_password(&self.mnemonic, password, entropy)
    }

    pub async fn prepare_platform_user_async(
        &self,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        VaultRecord::prepare_root_platform_user_async(&self.mnemonic, entropy).await
    }

    #[cfg(windows)]
    pub fn seal_windows(
        &self,
        entropy: &mut impl EntropySource,
    ) -> Result<VaultRecord, VaultError> {
        VaultRecord::seal_root_windows(&self.mnemonic, entropy)
    }
}

/// The install's data-at-rest key, sealed by the platform keystore exactly as a device vault is
/// (ADR 0067). The app password never seals it: the store opens before that password is asked
/// for, and the app password keeps guarding the device keys.
impl VaultRecord {
    /// Seals `key` with this platform's keystore. Journal or write the record before
    /// `publish()`, as for a device vault.
    pub async fn prepare_data_key_platform_user_async(
        key: &DataAtRestKey,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedPlatformVaultRecord, VaultError> {
        let plaintext = encode_data_key(key)?;
        #[cfg(target_os = "android")]
        {
            let material = Self::prepare_android_material(
                VaultRecordKind::DataKey,
                DATA_KEY_ACCOUNT,
                plaintext.as_ref(),
                entropy,
            )?;
            drop(plaintext);
            android_keystore::blocking(android_keystore::system_store()?, move |store| {
                Self::finish_android(material, store)
            })
            .await
        }
        #[cfg(windows)]
        {
            Self::seal_windows_raw(
                VaultRecordKind::DataKey,
                DATA_KEY_ACCOUNT,
                plaintext.as_ref(),
                entropy,
            )
            .map(|record| PreparedPlatformVaultRecord {
                record,
                dek: None,
                android_alias: None,
            })
        }
        #[cfg(target_os = "linux")]
        {
            Self::prepare_external_raw(
                VaultRecordKind::DataKey,
                DATA_KEY_ACCOUNT,
                plaintext.as_ref(),
                entropy,
                VaultProtectorKind::LinuxSecretService,
            )
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            Self::prepare_external_raw(
                VaultRecordKind::DataKey,
                DATA_KEY_ACCOUNT,
                plaintext.as_ref(),
                entropy,
                VaultProtectorKind::MacOsUserKeychain,
            )
        }
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "android"
        )))]
        {
            let _ = (plaintext, entropy);
            Err(VaultError::ProtectorUnavailable)
        }
    }

    /// Seals `key` under `password` (Argon2id at the current parameters): what a headless
    /// server uses, where no OS keystore runs. The password comes from the operator's key file
    /// or passphrase, never from the data folder.
    pub fn seal_data_key_password(
        key: &DataAtRestKey,
        password: &VaultPassword,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let plaintext = encode_data_key(key)?;
        Self::seal_password_raw(
            VaultRecordKind::DataKey,
            DATA_KEY_ACCOUNT,
            plaintext.as_ref(),
            password,
            PasswordKdfParams::CURRENT,
            entropy,
        )
    }

    /// Opens the data-at-rest key [`Self::seal_data_key_password`] sealed. A wrong password
    /// backs the next attempt off through `throttle`.
    pub fn unlock_data_key_password(
        &self,
        password: &VaultPassword,
        throttle: &mut UnlockThrottle,
        now_ms: u64,
    ) -> Result<DataAtRestKey, VaultError> {
        self.require_kind(VaultRecordKind::DataKey)?;
        let plaintext = self.unlock_password_raw(password, throttle, now_ms)?;
        let key = decode_data_key(self.account_id, &plaintext)?;
        throttle.reset();
        Ok(key)
    }

    /// Opens the data-at-rest key this record seals with this platform's keystore.
    pub async fn unlock_data_key_platform_user(&self) -> Result<DataAtRestKey, VaultError> {
        self.require_kind(VaultRecordKind::DataKey)?;
        #[cfg(target_os = "android")]
        let plaintext = {
            let record = self.clone();
            android_keystore::blocking(android_keystore::system_store()?, move |store| {
                record.unlock_android_raw_with(store.as_ref())
            })
            .await?
        };
        #[cfg(windows)]
        let plaintext = self.unlock_windows_raw()?;
        #[cfg(target_os = "linux")]
        let plaintext = self.unlock_linux_raw_with(&SYSTEM_LINUX_DEK_STORE).await?;
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let plaintext = self.unlock_macos_raw_with(&SYSTEM_DEK_STORE).await?;
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "android"
        )))]
        let plaintext: Zeroizing<Vec<u8>> = return Err(VaultError::ProtectorUnavailable);
        decode_data_key(self.account_id, &plaintext)
    }
}
