use hub_core::{
    ids::AccountId,
    manifest::{DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, RelayUrls},
    wire::WireVersion,
};

use super::*;
use super::{
    payload::encode_root_payload,
    types::{CURRENT_ITERATIONS, CURRENT_MEMORY_KIB, CURRENT_PARALLELISM, MAX_MEMORY_KIB},
};
use crate::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};

use std::{collections::HashMap, sync::Mutex};

use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
use super::linux_secret_service::LinuxDekStore;
use super::{
    macos_keychain::MacOsDekStore,
    payload::{decode_device_session, decode_root_session},
    record::ProtectorRecord,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const LEGACY_VAULT_FIXTURE: &str =
    include_str!("../../../../testdata/crypto-v1/vault-password-legacy-v1.hex");

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct FailAtEntropy {
    fail_at: usize,
    calls: usize,
}

impl EntropySource for FailAtEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        if self.calls == self.fail_at {
            return Err(EntropyError::Unavailable);
        }
        self.calls += 1;
        destination.fill(self.calls as u8);
        Ok(())
    }
}

#[test]
fn password_root_and_device_records_round_trip_with_explicit_lock_sessions() {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account_id = mnemonic.derive_root_signing_key().unwrap().account_id();
    let password = VaultPassword::new("correct horse battery staple");
    let mut entropy = PatternEntropy(1);
    let root_record = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
    assert_eq!(root_record.kind(), VaultRecordKind::Root);
    assert_eq!(root_record.account_id(), account_id);
    assert_eq!(
        root_record.protector_kind(),
        VaultProtectorKind::PasswordArgon2id
    );
    assert!(!root_record.password_upgrade_required());
    let encoded = root_record.encode().unwrap();
    assert!(
        !encoded
            .windows(MNEMONIC.len())
            .any(|window| window == MNEMONIC.as_bytes())
    );
    assert!(
        !encoded
            .windows("correct horse battery staple".len())
            .any(|window| window == b"correct horse battery staple")
    );
    let decoded = VaultRecord::decode(&encoded).unwrap();
    assert_eq!(decoded.encode().unwrap(), encoded);
    assert!(!format!("{decoded:?}").contains("correct horse"));
    assert!(!format!("{decoded:?}").contains("abandon abandon"));

    let mut throttle = UnlockThrottle::default();
    let root_session = decoded
        .unlock_root_password(&password, &mut throttle, 1_000)
        .unwrap();
    assert_eq!(root_session.root().account_id(), account_id);
    assert_eq!(&*root_session.backup_words(), MNEMONIC);
    assert!(!format!("{root_session:?}").contains("abandon"));
    root_session.lock();

    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let endpoint_secret = crate::IrohEndpointSecret::from_bytes([42; 32]);
    let device_record = VaultRecord::seal_device_password(
        account_id,
        &device,
        &endpoint_secret,
        &password,
        &mut entropy,
    )
    .unwrap();
    let device_session = device_record
        .unlock_device_password(&password, &mut throttle, 2_000)
        .unwrap();
    assert_eq!(device_session.device().device_id(), device.device_id());
    assert_eq!(
        device_session.device().signing_key().public_key(),
        device.signing_key().public_key()
    );
    assert_eq!(
        device_session.device().encryption_key().public_key(),
        device.encryption_key().public_key()
    );
    assert_eq!(
        &*device_session.iroh_endpoint_secret().to_bytes(),
        &[42; 32]
    );
    let route = device_session
        .device()
        .sign_device_route(DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device_session.device().device_id(),
            device_generation: device_session.device().generation(),
            route_generation: 1,
            issued_at_ms: 1_000,
            expires_at_ms: 2_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    crate::verify_device_route_signature(
        device_session.device().signing_key().public_key(),
        &route,
    )
    .unwrap();
    assert_eq!(
        device_record
            .unlock_root_password(&password, &mut throttle, 3_000)
            .unwrap_err(),
        VaultError::WrongRecordKind
    );
    device_session.lock();
}

#[test]
fn wrong_password_tamper_and_record_substitution_fail_closed_with_throttle() {
    let password = VaultPassword::new("right password");
    let wrong = VaultPassword::new("wrong password");
    let mut entropy = PatternEntropy(20);
    let record = legacy_root_record(&password, &mut entropy);
    let mut throttle = UnlockThrottle::default();

    assert_eq!(
        record
            .unlock_root_password(&wrong, &mut throttle, 1_000)
            .unwrap_err(),
        VaultError::UnlockFailed
    );
    assert_eq!(throttle.consecutive_failures(), 1);
    assert_eq!(throttle.retry_not_before_ms(), 1_250);
    let persisted_throttle = throttle.encode().unwrap();
    throttle = UnlockThrottle::decode(&persisted_throttle).unwrap();
    assert_eq!(
        record
            .unlock_root_password(&password, &mut throttle, 1_249)
            .unwrap_err(),
        VaultError::UnlockThrottled { retry_at_ms: 1_250 }
    );
    record
        .unlock_root_password(&password, &mut throttle, 1_250)
        .unwrap()
        .lock();
    assert_eq!(throttle, UnlockThrottle::default());

    let mut tampered = record.clone();
    tampered.payload_ciphertext[0] ^= 1;
    assert_eq!(
        tampered
            .unlock_root_password(&password, &mut throttle, 2_000)
            .unwrap_err(),
        VaultError::UnlockFailed
    );

    let mut substituted = record.clone();
    substituted.account_id = AccountId::from_bytes([99; 32]);
    let mut fresh_throttle = UnlockThrottle::default();
    assert_eq!(
        substituted
            .unlock_root_password(&password, &mut fresh_throttle, 3_000)
            .unwrap_err(),
        VaultError::UnlockFailed
    );

    let mut trailing = record.encode().unwrap();
    trailing.push(0);
    assert_eq!(
        VaultRecord::decode(&trailing).unwrap_err(),
        VaultError::InvalidRecord
    );

    let mut wrong_version = record.clone();
    wrong_version.version = 2;
    assert_eq!(
        wrong_version.encode().unwrap_err(),
        VaultError::InvalidRecord
    );
    let mut oversized = record.clone();
    oversized.payload_ciphertext.resize(4 * 1024 + 1, 0);
    assert_eq!(oversized.encode().unwrap_err(), VaultError::InvalidRecord);
    assert_eq!(
        VaultRecord::decode(&vec![0; 16 * 1024 + 1]).unwrap_err(),
        VaultError::InvalidRecord
    );

    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account_id = mnemonic.derive_root_signing_key().unwrap().account_id();
    let mut malformed_plaintext = encode_root_payload(&mnemonic).unwrap();
    malformed_plaintext.push_for_test(0);
    let malformed = VaultRecord::seal_password_payload_for_test(
        VaultRecordKind::Root,
        account_id,
        &malformed_plaintext,
        &password,
        PasswordKdfParams {
            memory_kib: 8 * 1024,
            iterations: 1,
            parallelism: 1,
        },
        &mut PatternEntropy(35),
    )
    .unwrap();
    let mut malformed_throttle = UnlockThrottle::default();
    assert_eq!(
        malformed
            .unlock_root_password(&password, &mut malformed_throttle, 4_000)
            .unwrap_err(),
        VaultError::UnlockFailed
    );
    assert_eq!(malformed_throttle.consecutive_failures(), 1);
}

#[test]
fn legacy_password_params_upgrade_without_downgrading_stronger_dimensions() {
    let password = VaultPassword::new("fixture password");
    let mut entropy = PatternEntropy(50);
    let fixture_bytes = data_encoding::HEXLOWER
        .decode(LEGACY_VAULT_FIXTURE.trim().as_bytes())
        .unwrap();
    let legacy = VaultRecord::decode(&fixture_bytes).unwrap();
    let regenerated = legacy_root_record(&password, &mut PatternEntropy(0xa0));
    assert_eq!(regenerated.encode().unwrap(), fixture_bytes);
    assert!(legacy.password_upgrade_required());
    let mut throttle = UnlockThrottle::default();
    let upgraded = legacy
        .upgrade_password(&password, &mut throttle, 10_000, &mut entropy)
        .unwrap()
        .unwrap();
    assert!(!upgraded.password_upgrade_required());
    legacy
        .unlock_root_password(&password, &mut UnlockThrottle::default(), 10_500)
        .unwrap()
        .lock();
    upgraded
        .unlock_root_password(&password, &mut throttle, 11_000)
        .unwrap()
        .lock();

    let stronger = PasswordKdfParams {
        memory_kib: CURRENT_MEMORY_KIB + 1,
        iterations: CURRENT_ITERATIONS + 1,
        parallelism: CURRENT_PARALLELISM + 1,
    };
    assert!(!stronger.requires_upgrade());
    assert_eq!(stronger.upgrade_target(), stronger);

    let invalid = PasswordKdfParams {
        memory_kib: MAX_MEMORY_KIB + 1,
        iterations: 1,
        parallelism: 1,
    };
    assert_eq!(
        password::derive_key(&password, invalid, &[0; 16]).unwrap_err(),
        VaultError::InvalidRecord
    );
}

#[test]
fn throttle_is_exponential_capped_and_entropy_failures_propagate() {
    let mut throttle = UnlockThrottle::default();
    for failure in 1..=40 {
        throttle.record_failure(1_000);
        assert_eq!(throttle.consecutive_failures(), failure);
    }
    assert_eq!(throttle.retry_not_before_ms(), 301_000);

    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let password = VaultPassword::new("entropy password");
    for fail_at in 0..4 {
        let mut entropy = FailAtEntropy { fail_at, calls: 0 };
        assert_eq!(
            VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap_err(),
            VaultError::EntropyUnavailable
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_user_dpapi_round_trips_without_hardware_or_biometric_claims() {
    let capabilities = vault_capabilities();
    assert!(capabilities.windows_user_dpapi);
    assert!(!capabilities.macos_user_keychain);
    assert!(capabilities.password_fallback);
    assert!(!capabilities.hardware_backed);
    assert!(!capabilities.biometric_bound);

    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account_id = mnemonic.derive_root_signing_key().unwrap().account_id();
    let mut entropy = PatternEntropy(80);
    let root_record = VaultRecord::seal_root_windows(&mnemonic, &mut entropy).unwrap();
    assert_eq!(
        root_record.protector_kind(),
        VaultProtectorKind::WindowsUserDpapi
    );
    root_record.unlock_root_windows().unwrap().lock();

    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let endpoint_secret = crate::IrohEndpointSecret::from_bytes([81; 32]);
    let device_record =
        VaultRecord::seal_device_windows(account_id, &device, &endpoint_secret, &mut entropy)
            .unwrap();
    let unlocked = device_record.unlock_device_windows().unwrap();
    assert_eq!(unlocked.device().device_id(), device.device_id());
    assert_eq!(&*unlocked.iroh_endpoint_secret().to_bytes(), &[81; 32]);
    unlocked.lock();

    let mut throttle = UnlockThrottle::default();
    assert_eq!(
        root_record
            .unlock_root_password(
                &VaultPassword::new("not a dpapi credential"),
                &mut throttle,
                0,
            )
            .unwrap_err(),
        VaultError::ProtectorMismatch
    );
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct MemoryLinuxDekStore {
    values: Mutex<HashMap<[u8; 16], [u8; 32]>>,
    store_error: Mutex<Option<VaultError>>,
    load_error: Mutex<Option<VaultError>>,
}

#[cfg(target_os = "linux")]
impl LinuxDekStore for MemoryLinuxDekStore {
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError> {
        if let Some(error) = *self.store_error.lock().unwrap() {
            return Err(error);
        }
        let mut values = self.values.lock().unwrap();
        if values.insert(locator, *dek).is_some() {
            return Err(VaultError::ProtectionFailed);
        }
        Ok(())
    }

    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        if let Some(error) = *self.load_error.lock().unwrap() {
            return Err(error);
        }
        self.values
            .lock()
            .unwrap()
            .get(&locator)
            .copied()
            .map(Zeroizing::new)
            .ok_or(VaultError::UnlockFailed)
    }

    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError> {
        self.values
            .lock()
            .unwrap()
            .remove(&locator)
            .map(|_| ())
            .ok_or(VaultError::ProtectionFailed)
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_secret_service_records_are_bounded_and_fail_closed() {
    let capabilities = vault_capabilities();
    assert!(capabilities.linux_secret_service);
    assert!(!capabilities.macos_user_keychain);
    assert!(capabilities.password_fallback);
    assert!(!capabilities.hardware_backed);
    assert!(!capabilities.biometric_bound);

    let store = MemoryLinuxDekStore::default();
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account_id = mnemonic.derive_root_signing_key().unwrap().account_id();
    let mut entropy = PatternEntropy(90);
    let root_record = VaultRecord::seal_root_linux_with(&mnemonic, &mut entropy, &store)
        .await
        .unwrap();
    assert_eq!(
        root_record.protector_kind(),
        VaultProtectorKind::LinuxSecretService
    );
    let encoded = root_record.encode().unwrap();
    assert!(
        !encoded
            .windows(MNEMONIC.len())
            .any(|bytes| bytes == MNEMONIC.as_bytes())
    );
    let decoded = VaultRecord::decode(&encoded).unwrap();
    let plaintext = decoded.unlock_linux_raw_with(&store).await.unwrap();
    let root = decode_root_session(account_id, &plaintext).unwrap();
    assert_eq!(&*root.backup_words(), MNEMONIC);
    root.lock();

    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let endpoint_secret = crate::IrohEndpointSecret::from_bytes([91; 32]);
    let plaintext = super::payload::encode_device_payload(&device, &endpoint_secret).unwrap();
    let device_record = VaultRecord::seal_linux_raw_with(
        VaultRecordKind::Device,
        account_id,
        plaintext.as_ref(),
        &mut entropy,
        &store,
    )
    .await
    .unwrap();
    let plaintext = device_record.unlock_linux_raw_with(&store).await.unwrap();
    let unlocked = decode_device_session(&plaintext).unwrap();
    assert_eq!(unlocked.device().device_id(), device.device_id());
    assert_eq!(&*unlocked.iroh_endpoint_secret().to_bytes(), &[91; 32]);
    unlocked.lock();

    let mut tampered = device_record.clone();
    tampered.payload_ciphertext[0] ^= 1;
    assert_eq!(
        tampered.unlock_linux_raw_with(&store).await,
        Err(VaultError::UnlockFailed)
    );
    *store.load_error.lock().unwrap() = Some(VaultError::ProtectorUnavailable);
    assert_eq!(
        root_record.unlock_linux_raw_with(&store).await,
        Err(VaultError::ProtectorUnavailable)
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_secret_service_write_failure_returns_no_record() {
    let store = MemoryLinuxDekStore::default();
    *store.store_error.lock().unwrap() = Some(VaultError::ProtectionFailed);
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    assert!(matches!(
        VaultRecord::seal_root_linux_with(&mnemonic, &mut PatternEntropy(100), &store).await,
        Err(VaultError::ProtectionFailed)
    ));
}

#[derive(Default)]
struct MemoryMacOsDekStore {
    values: Mutex<HashMap<[u8; 16], [u8; 32]>>,
    store_error: Mutex<Option<VaultError>>,
    load_error: Mutex<Option<VaultError>>,
}

impl MacOsDekStore for MemoryMacOsDekStore {
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError> {
        if let Some(error) = *self.store_error.lock().unwrap() {
            return Err(error);
        }
        let mut values = self.values.lock().unwrap();
        if values.contains_key(&locator) {
            return Err(VaultError::ProtectionFailed);
        }
        values.insert(locator, *dek);
        Ok(())
    }

    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        if let Some(error) = *self.load_error.lock().unwrap() {
            return Err(error);
        }
        self.values
            .lock()
            .unwrap()
            .get(&locator)
            .copied()
            .map(Zeroizing::new)
            .ok_or(VaultError::UnlockFailed)
    }

    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError> {
        self.values
            .lock()
            .unwrap()
            .remove(&locator)
            .map(|_| ())
            .ok_or(VaultError::ProtectionFailed)
    }
}

#[tokio::test]
async fn macos_keychain_records_are_bounded_fail_closed_and_discardable() {
    let store = MemoryMacOsDekStore::default();
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account_id = mnemonic.derive_root_signing_key().unwrap().account_id();
    let mut entropy = PatternEntropy(110);
    let root_record = VaultRecord::seal_root_macos_with(&mnemonic, &mut entropy, &store)
        .await
        .unwrap();
    assert_eq!(
        root_record.protector_kind(),
        VaultProtectorKind::MacOsUserKeychain
    );
    let encoded = root_record.encode().unwrap();
    assert!(
        !encoded
            .windows(MNEMONIC.len())
            .any(|bytes| bytes == MNEMONIC.as_bytes())
    );
    let decoded = VaultRecord::decode(&encoded).unwrap();
    let plaintext = decoded.unlock_macos_raw_with(&store).await.unwrap();
    let root = decode_root_session(account_id, &plaintext).unwrap();
    assert_eq!(&*root.backup_words(), MNEMONIC);
    root.lock();

    let ProtectorRecord::MacOsUserKeychain { credential_id } = root_record.protector else {
        panic!("expected macOS Keychain protector");
    };
    let original_dek = store.values.lock().unwrap()[&credential_id];
    store
        .values
        .lock()
        .unwrap()
        .insert(credential_id, [0xff; 32]);
    assert_eq!(
        root_record.unlock_macos_raw_with(&store).await,
        Err(VaultError::UnlockFailed)
    );
    store
        .values
        .lock()
        .unwrap()
        .insert(credential_id, original_dek);

    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let endpoint_secret = crate::IrohEndpointSecret::from_bytes([111; 32]);
    let plaintext = super::payload::encode_device_payload(&device, &endpoint_secret).unwrap();
    let device_record = VaultRecord::seal_macos_raw_with(
        VaultRecordKind::Device,
        account_id,
        plaintext.as_ref(),
        &mut entropy,
        &store,
    )
    .await
    .unwrap();
    let plaintext = device_record.unlock_macos_raw_with(&store).await.unwrap();
    let unlocked = decode_device_session(&plaintext).unwrap();
    assert_eq!(unlocked.device().device_id(), device.device_id());
    assert_eq!(&*unlocked.iroh_endpoint_secret().to_bytes(), &[111; 32]);
    unlocked.lock();

    *store.load_error.lock().unwrap() = Some(VaultError::ProtectorUnavailable);
    assert_eq!(
        root_record.unlock_macos_raw_with(&store).await,
        Err(VaultError::ProtectorUnavailable)
    );
    *store.load_error.lock().unwrap() = None;
    root_record
        .discard_macos_credential_with(&store)
        .await
        .unwrap();
    assert_eq!(
        root_record.unlock_macos_raw_with(&store).await,
        Err(VaultError::UnlockFailed)
    );
    device_record
        .discard_macos_credential_with(&store)
        .await
        .unwrap();
    assert!(store.values.lock().unwrap().is_empty());
}

#[tokio::test]
async fn macos_keychain_write_failure_returns_no_record() {
    let store = MemoryMacOsDekStore::default();
    *store.store_error.lock().unwrap() = Some(VaultError::ProtectionFailed);
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    assert!(matches!(
        VaultRecord::seal_root_macos_with(&mnemonic, &mut PatternEntropy(112), &store).await,
        Err(VaultError::ProtectionFailed)
    ));
    assert!(store.values.lock().unwrap().is_empty());
}

#[tokio::test]
async fn macos_keychain_duplicate_locator_preserves_existing_dek() {
    let store = MemoryMacOsDekStore::default();
    let locator = [114; 16];
    let existing_dek = [0xa5; 32];
    store.values.lock().unwrap().insert(locator, existing_dek);
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();

    assert!(matches!(
        VaultRecord::seal_root_macos_with(&mnemonic, &mut PatternEntropy(112), &store).await,
        Err(VaultError::ProtectionFailed)
    ));
    assert_eq!(store.values.lock().unwrap()[&locator], existing_dek);
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires an unlocked desktop Secret Service collection"]
async fn real_linux_secret_service_round_trip() {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let mut entropy = crate::OsEntropy;
    let pending = VaultRecord::seal_root_platform_user(&mnemonic, &mut entropy)
        .await
        .unwrap();
    let result = pending
        .record()
        .unlock_root_platform_user()
        .await
        .map(|root| {
            assert_eq!(&*root.backup_words(), MNEMONIC);
            root.lock();
        });
    let cleanup = pending.discard().await;
    cleanup.unwrap();
    result.unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires an unlocked interactive macOS login Keychain"]
async fn real_macos_keychain_round_trip() {
    let capabilities = vault_capabilities();
    assert!(capabilities.macos_user_keychain);
    assert!(!capabilities.windows_user_dpapi);
    assert!(!capabilities.linux_secret_service);
    assert!(capabilities.password_fallback);
    assert!(!capabilities.hardware_backed);
    assert!(!capabilities.biometric_bound);

    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let mut entropy = crate::OsEntropy;
    let pending = VaultRecord::seal_root_platform_user(&mnemonic, &mut entropy)
        .await
        .unwrap();
    let result = pending
        .record()
        .unlock_root_platform_user()
        .await
        .map(|root| {
            assert_eq!(&*root.backup_words(), MNEMONIC);
            root.lock();
        });
    pending.discard().await.unwrap();
    result.unwrap();
}

fn legacy_root_record(password: &VaultPassword, entropy: &mut impl EntropySource) -> VaultRecord {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account_id = mnemonic.derive_root_signing_key().unwrap().account_id();
    let plaintext = encode_root_payload(&mnemonic).unwrap();
    VaultRecord::seal_password_payload_for_test(
        VaultRecordKind::Root,
        account_id,
        &plaintext,
        password,
        PasswordKdfParams {
            memory_kib: 8 * 1024,
            iterations: 1,
            parallelism: 1,
        },
        entropy,
    )
    .unwrap()
}
