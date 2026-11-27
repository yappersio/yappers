use hub_core::{
    ids::AccountId,
    manifest::{DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, RelayUrls},
    wire::WireVersion,
};

use super::*;
use super::{payload::encode_root_payload, types::MAX_MEMORY_KIB};
use crate::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey,
};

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

/// B3: an account switch drops the vault sessions it opened, and every
/// secret they hold zeroizes as it goes. The session markers are hand-written,
/// so the test asserts their real secret field types, not the markers
/// themselves: `RootVaultSession` holds `AccountMnemonic` and `RootSigningKey`,
/// `DeviceVaultSession` holds `DeviceKeyBundle` and `IrohEndpointSecret`.
#[test]
fn vault_sessions_zeroize_their_secrets_on_drop() {
    fn assert_zeroized<T: zeroize::ZeroizeOnDrop>() {}
    assert_zeroized::<AccountMnemonic>();
    assert_zeroized::<RootSigningKey>();
    assert_zeroized::<DeviceKeyBundle>();
    assert_zeroized::<IrohEndpointSecret>();
    assert_zeroized::<RootVaultSession>();
    assert_zeroized::<DeviceVaultSession>();
}

#[test]
fn raw_device_payload_decoding_cannot_manufacture_restore_provenance() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(44)).unwrap();
    let endpoint = crate::IrohEndpointSecret::from_bytes([45; 32]);
    let payload = super::payload::encode_device_payload(&device, &endpoint, None).unwrap();
    let session = decode_device_session(AccountId::from_bytes([44; 32]), payload.as_ref()).unwrap();
    assert!(session.opened_binding().is_none());
    assert!(
        session.duplicate().unwrap().opened_binding().is_none(),
        "duplicating decoded plaintext cannot create authenticated provenance"
    );
}

/// FC-05: a version field past this build's is good data from a newer app. Every vault format
/// answers the same typed "update the app", never corruption and never a fresh start.
#[test]
fn a_newer_vault_version_asks_for_an_update_in_every_format() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(46)).unwrap();
    let endpoint = crate::IrohEndpointSecret::from_bytes([47; 32]);
    let mut device_payload = super::payload::encode_device_payload(&device, &endpoint, None)
        .unwrap()
        .as_ref()
        .to_vec();
    device_payload[0] = 2;
    assert!(matches!(
        decode_device_session(AccountId::from_bytes([46; 32]), &device_payload),
        Err(VaultError::NeedsNewerApp(_))
    ));

    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let mut root_payload = encode_root_payload(&mnemonic).unwrap().as_ref().to_vec();
    root_payload[0] = 2;
    assert!(matches!(
        decode_root_session(
            mnemonic.derive_root_signing_key().unwrap().account_id(),
            &root_payload
        ),
        Err(VaultError::NeedsNewerApp(_))
    ));

    let encoded_throttle = UnlockThrottle::default().encode().unwrap();
    let mut throttle = encoded_throttle.to_vec();
    throttle[8] = 2;
    assert!(matches!(
        UnlockThrottle::decode(&throttle),
        Err(VaultError::NeedsNewerApp(_))
    ));
}

/// The 0.0.1 six-field device payload is pre-release data: it is refused as that generation
/// (Start fresh), never reported as a newer app and never opened.
#[test]
fn a_pre_baseline_device_payload_is_typed_as_older_not_newer() {
    let device = DeviceKeyBundle::generate(4, &mut PatternEntropy(50)).unwrap();
    let endpoint = crate::IrohEndpointSecret::from_bytes([51; 32]);
    let endpoint_bytes = endpoint.to_bytes();
    let (signing_seed, encryption_secret) = device.secret_parts();
    #[derive(serde::Serialize)]
    struct PreBaselineDevicePayload<'a> {
        version: u16,
        device_id: [u8; 32],
        device_generation: u32,
        signing_seed: &'a [u8; 32],
        encryption_secret: &'a [u8; 32],
        iroh_endpoint_secret: &'a [u8; 32],
    }
    let plaintext = postcard::to_allocvec(&PreBaselineDevicePayload {
        version: 1,
        device_id: device.device_id().into_bytes(),
        device_generation: device.generation(),
        signing_seed: &signing_seed,
        encryption_secret: &encryption_secret,
        iroh_endpoint_secret: &endpoint_bytes,
    })
    .unwrap();
    assert_eq!(
        decode_device_session(AccountId::from_bytes([50; 32]), &plaintext).unwrap_err(),
        VaultError::OlderFormat("a pre-release device vault payload")
    );
}

/// A version-2 record whose protector variant this build does not know is still good data from
/// a newer app: the version is read before the closed protector enum, and the file is untouched.
#[test]
fn a_newer_record_with_an_unknown_protector_asks_for_an_update() {
    let password = VaultPassword::new("right password");
    let record = low_cost_root_record(&password, &mut PatternEntropy(52));
    let mut newer = record.encode().unwrap();
    assert!(
        record.payload_ciphertext.len() < 128,
        "the test assumes a one-byte ciphertext length prefix"
    );
    let protector_offset = 8 + 1 + 1 + 32 + 24 + 1 + record.payload_ciphertext.len();
    newer[8] = 2;
    newer[protector_offset] = 9;
    let untouched = newer.clone();
    assert!(matches!(
        VaultRecord::decode(&newer),
        Err(VaultError::NeedsNewerApp(_))
    ));
    assert_eq!(newer, untouched, "decoding never rewrites the record bytes");
}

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
            ext: Default::default(),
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
fn duplicated_device_session_holds_the_same_secrets_independently() {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account_id = mnemonic.derive_root_signing_key().unwrap().account_id();
    let password = VaultPassword::new("duplicate password");
    let mut entropy = PatternEntropy(7);
    let device = DeviceKeyBundle::generate(3, &mut entropy).unwrap();
    let endpoint_secret = crate::IrohEndpointSecret::from_bytes([9; 32]);
    let record = VaultRecord::seal_device_password(
        account_id,
        &device,
        &endpoint_secret,
        &password,
        &mut entropy,
    )
    .unwrap();
    let session = record
        .unlock_device_password(&password, &mut UnlockThrottle::default(), 1_000)
        .unwrap();

    let copy = session.duplicate().unwrap();
    session.lock();
    assert_eq!(copy.device().device_id(), device.device_id());
    assert_eq!(copy.device().generation(), 3);
    assert_eq!(
        copy.device().signing_key().public_key(),
        device.signing_key().public_key()
    );
    assert_eq!(
        copy.device().encryption_key().public_key(),
        device.encryption_key().public_key()
    );
    assert_eq!(&*copy.iroh_endpoint_secret().to_bytes(), &[9; 32]);
    copy.lock();
}

#[test]
fn a_root_copy_for_an_action_starts_its_own_unlock_clock() {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let password = VaultPassword::new("action root password");
    let record =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut PatternEntropy(12)).unwrap();
    let mut session = record
        .unlock_root_password(&password, &mut UnlockThrottle::default(), 1_000)
        .unwrap();
    session.backdate_unlock_for_test(std::time::Duration::from_secs(61));
    let copy = session.duplicate_for_action().unwrap();
    assert!(copy.unlocked_elapsed() < std::time::Duration::from_secs(60));
    assert!(session.unlocked_elapsed() >= std::time::Duration::from_secs(61));
    assert_eq!(copy.root().account_id(), session.root().account_id());
    session.lock();
    copy.lock();
}

#[test]
fn duplicated_root_session_preserves_the_unlock_deadline() {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let password = VaultPassword::new("duplicate root password");
    let record =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut PatternEntropy(11)).unwrap();
    let session = record
        .unlock_root_password(&password, &mut UnlockThrottle::default(), 1_000)
        .unwrap();

    let copy = session.duplicate().unwrap();
    assert_eq!(copy.unlocked_at, session.unlocked_at);
    assert_eq!(copy.root().account_id(), session.root().account_id());
    session.lock();
    copy.lock();
}

/// M6: a backoff stored while the clock ran far ahead never locks the owner out for longer than
/// the failures it counts allow, once the clock is back.
#[test]
fn a_far_future_backoff_is_clamped_to_one_delay_from_now() {
    let password = VaultPassword::new("right password");
    let wrong = VaultPassword::new("wrong password");
    let mut entropy = PatternEntropy(30);
    let record = low_cost_root_record(&password, &mut entropy);
    let mut throttle = UnlockThrottle::default();
    // The wrong entry happens while the clock reads the year 2096.
    let ahead = 4_000_000_000_000;
    assert_eq!(
        record
            .unlock_root_password(&wrong, &mut throttle, ahead)
            .unwrap_err(),
        VaultError::UnlockFailed
    );
    throttle = UnlockThrottle::decode(&throttle.encode().unwrap()).unwrap();
    assert_eq!(throttle.retry_not_before_ms(1_000), 1_250);
    // The first attempt after the clock is back pins the wait to one backoff from then, and the
    // persisted throttle keeps it there.
    assert_eq!(
        record
            .unlock_root_password(&password, &mut throttle, 1_000)
            .unwrap_err(),
        VaultError::UnlockThrottled { retry_at_ms: 1_250 }
    );
    throttle = UnlockThrottle::decode(&throttle.encode().unwrap()).unwrap();
    assert_eq!(throttle.retry_not_before_ms(1_249), 1_250);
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
}

#[test]
fn wrong_password_and_authenticated_payload_damage_have_distinct_failures() {
    let password = VaultPassword::new("right password");
    let wrong = VaultPassword::new("wrong password");
    let mut entropy = PatternEntropy(20);
    let record = low_cost_root_record(&password, &mut entropy);
    let mut throttle = UnlockThrottle::default();

    assert_eq!(
        record
            .unlock_root_password(&wrong, &mut throttle, 1_000)
            .unwrap_err(),
        VaultError::UnlockFailed
    );
    assert_eq!(throttle.consecutive_failures(), 1);
    assert_eq!(throttle.retry_not_before_ms(1_000), 1_250);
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
    tampered.validate().unwrap();
    assert_eq!(
        tampered
            .unlock_root_password(&password, &mut throttle, 2_000)
            .unwrap_err(),
        VaultError::InvalidPayload
    );
    assert_eq!(throttle, UnlockThrottle::default());
    assert_eq!(
        tampered
            .unlock_root_password(&wrong, &mut throttle, 2_000)
            .unwrap_err(),
        VaultError::UnlockFailed
    );
    assert_eq!(throttle.consecutive_failures(), 1);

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
    // A record a newer app wrote decodes far enough to name its version: good data to update
    // for, not damage.
    let mut newer = record.encode().unwrap();
    newer[8] = 2;
    assert!(matches!(
        VaultRecord::decode(&newer),
        Err(VaultError::NeedsNewerApp(_))
    ));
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
        VaultError::InvalidPayload
    );
    assert_eq!(malformed_throttle.consecutive_failures(), 0);
}

#[test]
fn password_params_over_the_bound_are_refused() {
    let password = VaultPassword::new("fixture password");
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
    assert_eq!(throttle.retry_not_before_ms(1_000), 301_000);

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
    async fn load_optional(
        &self,
        locator: [u8; 16],
    ) -> Result<Option<Zeroizing<[u8; 32]>>, VaultError> {
        if let Some(error) = *self.load_error.lock().unwrap() {
            return Err(error);
        }
        Ok(self
            .values
            .lock()
            .unwrap()
            .get(&locator)
            .copied()
            .map(Zeroizing::new))
    }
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
    let plaintext = super::payload::encode_device_payload(&device, &endpoint_secret, None).unwrap();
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
    let unlocked = decode_device_session(account_id, &plaintext).unwrap();
    assert_eq!(unlocked.device().device_id(), device.device_id());
    assert_eq!(&*unlocked.iroh_endpoint_secret().to_bytes(), &[91; 32]);
    unlocked.lock();

    let mut tampered = device_record.clone();
    tampered.payload_ciphertext[0] ^= 1;
    // The keystore released its key, so a payload that fails authentication is damaged bytes.
    assert_eq!(
        tampered.unlock_linux_raw_with(&store).await,
        Err(VaultError::InvalidPayload)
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
    post_write_error: Mutex<Option<VaultError>>,
    load_error: Mutex<Option<VaultError>>,
    delete_error: Mutex<Option<VaultError>>,
}

#[tokio::test]
async fn ios_device_keychain_reuses_record_format_and_missing_cleanup_is_idempotent() {
    let store = MemoryMacOsDekStore::default();
    let account = AccountId::from_bytes([201; 32]);
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(202)).unwrap();
    let endpoint = crate::IrohEndpointSecret::from_bytes([203; 32]);
    let prepared = VaultRecord::prepare_device_macos_for_test(
        account,
        &device,
        &endpoint,
        &mut PatternEntropy(204),
    )
    .unwrap();
    assert_eq!(
        prepared.record().protector_kind(),
        VaultProtectorKind::MacOsUserKeychain
    );
    let encoded = prepared.record().encode().unwrap();
    let record = prepared.publish_macos_with(&store).await.unwrap().commit();
    assert_eq!(record.encode().unwrap(), encoded);
    let decoded = VaultRecord::decode(&encoded).unwrap();
    let plaintext = decoded.unlock_macos_raw_with(&store).await.unwrap();
    assert_eq!(
        decode_device_session(account, &plaintext)
            .unwrap()
            .device()
            .device_id(),
        device.device_id()
    );
    decoded
        .discard_device_macos_credential_with(account, device.device_id(), 1, &store)
        .await
        .unwrap();
    decoded
        .discard_device_macos_credential_with(account, device.device_id(), 1, &store)
        .await
        .unwrap();
    assert!(store.values.lock().unwrap().is_empty());
}

impl MacOsDekStore for MemoryMacOsDekStore {
    async fn load_optional(
        &self,
        locator: [u8; 16],
    ) -> Result<Option<Zeroizing<[u8; 32]>>, VaultError> {
        if let Some(error) = *self.load_error.lock().unwrap() {
            return Err(error);
        }
        Ok(self
            .values
            .lock()
            .unwrap()
            .get(&locator)
            .copied()
            .map(Zeroizing::new))
    }
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError> {
        if let Some(error) = *self.store_error.lock().unwrap() {
            return Err(error);
        }
        let mut values = self.values.lock().unwrap();
        if values.contains_key(&locator) {
            return Err(VaultError::ProtectionFailed);
        }
        values.insert(locator, *dek);
        if let Some(error) = *self.post_write_error.lock().unwrap() {
            return Err(error);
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
        if let Some(error) = *self.delete_error.lock().unwrap() {
            return Err(error);
        }
        self.values.lock().unwrap().remove(&locator);
        Ok(())
    }
}

#[tokio::test]
async fn prepared_device_vault_journals_exact_bytes_before_credential_publication() {
    let store = MemoryMacOsDekStore::default();
    let account = AccountId::from_bytes([71; 32]);
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(72)).unwrap();
    let endpoint = crate::IrohEndpointSecret::from_bytes([73; 32]);
    let prepared = VaultRecord::prepare_device_macos_for_test(
        account,
        &device,
        &endpoint,
        &mut PatternEntropy(74),
    )
    .unwrap();
    let journal = prepared.record().encode().unwrap();
    assert!(store.values.lock().unwrap().is_empty());
    let decoded = VaultRecord::decode(&journal).unwrap();
    let pending = prepared.publish_macos_with(&store).await.unwrap();
    assert_eq!(pending.record().encode().unwrap(), journal);
    let legacy_store = MemoryMacOsDekStore::default();
    let plaintext = super::payload::encode_device_payload(&device, &endpoint, None).unwrap();
    let legacy = VaultRecord::seal_macos_raw_with(
        VaultRecordKind::Device,
        account,
        plaintext.as_ref(),
        &mut PatternEntropy(74),
        &legacy_store,
    )
    .await
    .unwrap();
    assert_eq!(
        legacy.encode().unwrap(),
        journal,
        "prepare preserves the existing record and AAD bytes"
    );
    let plaintext = decoded.unlock_macos_raw_with(&store).await.unwrap();
    let session = decode_device_session(account, &plaintext).unwrap();
    assert_eq!(session.device().device_id(), device.device_id());
    assert_eq!(&*session.iroh_endpoint_secret().to_bytes(), &[73; 32]);
    session.lock();

    assert_eq!(
        decoded
            .discard_device_macos_credential_with(
                AccountId::from_bytes([75; 32]),
                device.device_id(),
                device.generation(),
                &store
            )
            .await,
        Err(VaultError::InvalidRecord)
    );
    assert_eq!(store.values.lock().unwrap().len(), 1);
    let mut wrong_kind = decoded.clone();
    wrong_kind.kind = VaultRecordKind::Root;
    assert_eq!(
        wrong_kind
            .discard_device_macos_credential_with(
                account,
                device.device_id(),
                device.generation(),
                &store
            )
            .await,
        Err(VaultError::WrongRecordKind)
    );
    assert_eq!(store.values.lock().unwrap().len(), 1);
    *store.delete_error.lock().unwrap() = Some(VaultError::ProtectorUnavailable);
    assert_eq!(
        decoded
            .discard_device_macos_credential_with(
                account,
                device.device_id(),
                device.generation(),
                &store
            )
            .await,
        Err(VaultError::ProtectorUnavailable)
    );
    assert_eq!(store.values.lock().unwrap().len(), 1);
    *store.delete_error.lock().unwrap() = None;
    decoded
        .discard_device_macos_credential_with(
            account,
            device.device_id(),
            device.generation(),
            &store,
        )
        .await
        .unwrap();
    decoded
        .discard_device_macos_credential_with(
            account,
            device.device_id(),
            device.generation(),
            &store,
        )
        .await
        .unwrap();
    assert!(store.values.lock().unwrap().is_empty());
    #[cfg(not(target_os = "macos"))]
    assert_eq!(
        decoded
            .discard_device_platform_user_credential(
                account,
                device.device_id(),
                device.generation()
            )
            .await,
        Err(VaultError::ProtectorUnavailable)
    );
}

#[tokio::test]
async fn prepared_device_vault_publication_failure_preserves_journal_cleanup_identity() {
    let store = MemoryMacOsDekStore::default();
    let account = AccountId::from_bytes([81; 32]);
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(82)).unwrap();
    let endpoint = crate::IrohEndpointSecret::from_bytes([83; 32]);
    let prepared = VaultRecord::prepare_device_macos_for_test(
        account,
        &device,
        &endpoint,
        &mut PatternEntropy(84),
    )
    .unwrap();
    let journal = prepared.record().encode().unwrap();
    *store.store_error.lock().unwrap() = Some(VaultError::ProtectionFailed);
    assert!(matches!(
        prepared.publish_macos_with(&store).await,
        Err(VaultError::ProtectionFailed)
    ));
    assert!(store.values.lock().unwrap().is_empty());
    let record = VaultRecord::decode(&journal).unwrap();
    record
        .discard_device_macos_credential_with(
            account,
            device.device_id(),
            device.generation(),
            &store,
        )
        .await
        .unwrap();
    assert_eq!(record.encode().unwrap(), journal);
}

#[tokio::test]
async fn prepared_device_vault_post_write_failure_is_cleaned_from_exact_journal() {
    let store = MemoryMacOsDekStore::default();
    let account = AccountId::from_bytes([141; 32]);
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(142)).unwrap();
    let endpoint = crate::IrohEndpointSecret::from_bytes([143; 32]);
    let prepared = VaultRecord::prepare_device_macos_for_test(
        account,
        &device,
        &endpoint,
        &mut PatternEntropy(144),
    )
    .unwrap();
    let journal = prepared.record().encode().unwrap();
    assert!(store.values.lock().unwrap().is_empty());
    *store.post_write_error.lock().unwrap() = Some(VaultError::ProtectorUnavailable);
    assert!(matches!(
        prepared.publish_macos_with(&store).await,
        Err(VaultError::ProtectorUnavailable)
    ));
    let record = VaultRecord::decode(&journal).unwrap();
    let ProtectorRecord::MacOsUserKeychain { credential_id } = record.protector else {
        unreachable!()
    };
    assert_eq!(store.values.lock().unwrap().len(), 1);
    assert!(store.values.lock().unwrap().contains_key(&credential_id));
    let plaintext = record.unlock_macos_raw_with(&store).await.unwrap();
    let session = decode_device_session(account, &plaintext).unwrap();
    assert_eq!(session.device().device_id(), device.device_id());
    session.lock();
    for _ in 0..2 {
        record
            .discard_device_macos_credential_with(
                account,
                device.device_id(),
                device.generation(),
                &store,
            )
            .await
            .unwrap();
        assert!(store.values.lock().unwrap().is_empty());
        assert_eq!(record.encode().unwrap(), journal);
    }
}

#[tokio::test]
async fn device_credential_cleanup_authenticates_ciphertext_and_exact_device_before_deletion() {
    let store = MemoryMacOsDekStore::default();
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account = mnemonic.derive_root_signing_key().unwrap().account_id();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(122)).unwrap();
    let endpoint = crate::IrohEndpointSecret::from_bytes([123; 32]);
    let root = VaultRecord::seal_root_macos_with(&mnemonic, &mut PatternEntropy(124), &store)
        .await
        .unwrap();
    let ProtectorRecord::MacOsUserKeychain {
        credential_id: root_id,
    } = root.protector
    else {
        unreachable!()
    };
    let root_dek = store.values.lock().unwrap()[&root_id];
    let mut relabeled = root.clone();
    relabeled.kind = VaultRecordKind::Device;
    assert_eq!(
        relabeled
            .discard_device_macos_credential_with(account, device.device_id(), 1, &store)
            .await,
        Err(VaultError::UnlockFailed)
    );
    assert_eq!(store.values.lock().unwrap()[&root_id], root_dek);

    let record = VaultRecord::prepare_device_macos_for_test(
        account,
        &device,
        &endpoint,
        &mut PatternEntropy(128),
    )
    .unwrap()
    .publish_macos_with(&store)
    .await
    .unwrap()
    .commit();
    let ProtectorRecord::MacOsUserKeychain { credential_id } = record.protector else {
        unreachable!()
    };
    let original = store.values.lock().unwrap()[&credential_id];
    for (device_id, generation) in [
        (hub_core::ids::DeviceId::from_bytes([1; 32]), 1),
        (device.device_id(), 2),
    ] {
        assert_eq!(
            record
                .discard_device_macos_credential_with(account, device_id, generation, &store)
                .await,
            Err(VaultError::UnlockFailed)
        );
        assert_eq!(store.values.lock().unwrap()[&credential_id], original);
    }
    let mut wrong_account = record.clone();
    wrong_account.account_id = AccountId::from_bytes([130; 32]);
    assert_eq!(
        wrong_account
            .discard_device_macos_credential_with(
                wrong_account.account_id,
                device.device_id(),
                1,
                &store
            )
            .await,
        Err(VaultError::UnlockFailed)
    );
    assert_eq!(store.values.lock().unwrap()[&credential_id], original);
    store
        .values
        .lock()
        .unwrap()
        .insert(credential_id, [131; 32]);
    assert_eq!(
        record
            .discard_device_macos_credential_with(account, device.device_id(), 1, &store)
            .await,
        Err(VaultError::UnlockFailed)
    );
    assert_eq!(store.values.lock().unwrap()[&credential_id], [131; 32]);
    let mut collision = record.clone();
    collision.protector = root.protector.clone();
    assert_eq!(
        collision
            .discard_device_macos_credential_with(account, device.device_id(), 1, &store)
            .await,
        Err(VaultError::UnlockFailed)
    );
    assert_eq!(store.values.lock().unwrap()[&root_id], root_dek);
    store.values.lock().unwrap().insert(credential_id, original);
    *store.load_error.lock().unwrap() = Some(VaultError::ProtectorUnavailable);
    assert_eq!(
        record
            .discard_device_macos_credential_with(account, device.device_id(), 1, &store)
            .await,
        Err(VaultError::ProtectorUnavailable)
    );
    assert_eq!(store.values.lock().unwrap()[&credential_id], original);
    *store.load_error.lock().unwrap() = None;
    let mut password = record.clone();
    password.protector = ProtectorRecord::PasswordArgon2id {
        params: PasswordKdfParams::CURRENT,
        salt: [0; 16],
        wrap_nonce: [0; 24],
        wrapped_dek: vec![0; 48],
    };
    assert_eq!(
        password
            .discard_device_platform_user_credential(account, device.device_id(), 1)
            .await,
        Err(VaultError::ProtectorUnavailable)
    );
    assert_eq!(store.values.lock().unwrap()[&credential_id], original);
    record
        .discard_device_macos_credential_with(account, device.device_id(), 1, &store)
        .await
        .unwrap();
    record
        .discard_device_macos_credential_with(account, device.device_id(), 1, &store)
        .await
        .unwrap();
    assert_eq!(store.values.lock().unwrap()[&root_id], root_dek);
}

#[cfg(windows)]
#[tokio::test]
async fn windows_prepared_device_vault_publishes_exact_record_without_external_credential() {
    let account = AccountId::from_bytes([91; 32]);
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(92)).unwrap();
    let endpoint = crate::IrohEndpointSecret::from_bytes([93; 32]);
    let prepared = VaultRecord::prepare_device_platform_user(
        account,
        &device,
        &endpoint,
        &mut PatternEntropy(94),
    )
    .unwrap();
    let bytes = prepared.record().encode().unwrap();
    let pending = prepared.publish().await.unwrap();
    assert_eq!(pending.record().encode().unwrap(), bytes);
    let record = pending.commit();
    let session = record.unlock_device_platform_user().await.unwrap();
    assert_eq!(session.device().device_id(), device.device_id());
    session.lock();
    record
        .discard_device_platform_user_credential(account, device.device_id(), device.generation())
        .await
        .unwrap();
    record
        .discard_device_platform_user_credential(account, device.device_id(), device.generation())
        .await
        .unwrap();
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
    // The keychain released a key that does not authenticate the sealed payload: the payload is
    // damaged, not the keychain (T1).
    assert_eq!(
        root_record.unlock_macos_raw_with(&store).await,
        Err(VaultError::InvalidPayload)
    );
    store
        .values
        .lock()
        .unwrap()
        .insert(credential_id, original_dek);

    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let endpoint_secret = crate::IrohEndpointSecret::from_bytes([111; 32]);
    let plaintext = super::payload::encode_device_payload(&device, &endpoint_secret, None).unwrap();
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
    let unlocked = decode_device_session(account_id, &plaintext).unwrap();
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
    // A discarded keychain item is missing, not a damaged payload (T1: Retry first).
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

fn low_cost_root_record(password: &VaultPassword, entropy: &mut impl EntropySource) -> VaultRecord {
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

#[tokio::test]
async fn a_record_no_keystore_protects_has_no_credential_to_discard() {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let password = VaultPassword::new("no keystore");
    let record =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut PatternEntropy(1)).unwrap();
    record.discard_platform_credential().await.unwrap();
    // Nothing the record holds was touched: it still opens.
    record
        .unlock_root_password(&password, &mut UnlockThrottle::default(), 0)
        .unwrap()
        .lock();
}

#[test]
fn a_device_vault_opens_with_its_data_key_and_never_with_another() {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account_id = mnemonic.derive_root_signing_key().unwrap().account_id();
    let password = VaultPassword::new("biometric password");
    let mut entropy = PatternEntropy(21);
    let device = DeviceKeyBundle::generate(2, &mut entropy).unwrap();
    let endpoint_secret = crate::IrohEndpointSecret::from_bytes([4; 32]);
    let record = VaultRecord::seal_device_password(
        account_id,
        &device,
        &endpoint_secret,
        &password,
        &mut entropy,
    )
    .unwrap();

    // A wrong password records a failure and gives no key.
    let mut throttle = UnlockThrottle::default();
    assert_eq!(
        record
            .device_dek_with_password(&VaultPassword::new("wrong"), &mut throttle, 1_000)
            .unwrap_err(),
        VaultError::UnlockFailed
    );
    assert!(throttle.retry_not_before_ms(1_000) > 0);

    let mut throttle = UnlockThrottle::default();
    let dek = record
        .device_dek_with_password(&password, &mut throttle, 2_000)
        .unwrap();
    let session = record.unlock_device_with_dek(&dek).unwrap();
    assert_eq!(session.device().device_id(), device.device_id());
    session.lock();

    let mut other = *dek;
    other[0] ^= 1;
    assert_eq!(
        record.unlock_device_with_dek(&other).unwrap_err(),
        VaultError::InvalidPayload
    );

    // A re-seal (a new password) changes the binding a biometric wrap is tied to.
    let resealed = VaultRecord::seal_device_password(
        account_id,
        &device,
        &endpoint_secret,
        &VaultPassword::new("new password"),
        &mut entropy,
    )
    .unwrap();
    assert_ne!(
        record.biometric_binding().unwrap(),
        resealed.biometric_binding().unwrap()
    );
    assert_eq!(
        resealed.unlock_device_with_dek(&dek).unwrap_err(),
        VaultError::InvalidPayload
    );
}

#[test]
fn a_password_sealed_data_key_opens_only_with_its_password() {
    let key = crate::DataAtRestKey::generate(&mut PatternEntropy(31)).unwrap();
    let password = VaultPassword::new("server key file");
    let record =
        VaultRecord::seal_data_key_password(&key, &password, &mut PatternEntropy(32)).unwrap();
    assert_eq!(
        record.protector_kind(),
        VaultProtectorKind::PasswordArgon2id
    );
    let encoded = record.encode().unwrap();
    let record = VaultRecord::decode(&encoded).unwrap();

    let mut throttle = UnlockThrottle::default();
    assert!(
        record
            .unlock_data_key_password(&VaultPassword::new("wrong"), &mut throttle, 1_000)
            .is_err()
    );
    assert!(throttle.retry_not_before_ms(1_000) > 0);

    let mut throttle = UnlockThrottle::default();
    let opened = record
        .unlock_data_key_password(&password, &mut throttle, 2_000)
        .unwrap();
    assert_eq!(opened.expose(), key.expose());
}
