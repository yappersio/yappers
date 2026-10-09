use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use zeroize::Zeroizing;

use super::{record::ProtectorRecord, *};
use crate::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    provider::{open_payload, seal_payload},
};

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

// This fake exercises the native boundary contract using the existing Rust
// primitive. AES-GCM itself is tested by the native provider's tests.
#[derive(Default)]
struct FakeStore {
    keys: Mutex<HashMap<[u8; 32], Zeroizing<[u8; 32]>>>,
    fail_wrap: AtomicBool,
    fail_unwrap: AtomicBool,
    fail_contains: AtomicBool,
}

impl AndroidDekStore for FakeStore {
    fn wrap(
        &self,
        locator: [u8; 32],
        dek: &[u8; 32],
        aad: &[u8],
    ) -> Result<AndroidWrappedDek, VaultError> {
        let mut keys = self.keys.lock().unwrap();
        if keys.contains_key(&locator) {
            return Err(VaultError::ProtectionFailed);
        }
        keys.insert(locator, Zeroizing::new([0x83; 32]));
        if self.fail_wrap.load(Ordering::SeqCst) {
            keys.remove(&locator);
            return Err(VaultError::ProtectionFailed);
        }
        let nonce = [locator[0]; 12];
        let mut expanded = [0; 24];
        expanded[..12].copy_from_slice(&nonce);
        let ciphertext = seal_payload(keys.get(&locator).unwrap(), &expanded, dek, aad)
            .map_err(|_| VaultError::ProtectionFailed)?
            .try_into()
            .unwrap();
        Ok(AndroidWrappedDek { nonce, ciphertext })
    }

    fn unwrap(
        &self,
        locator: [u8; 32],
        wrapped: &AndroidWrappedDek,
        aad: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        if self.fail_unwrap.load(Ordering::SeqCst) {
            return Err(VaultError::UnlockFailed);
        }
        let keys = self.keys.lock().unwrap();
        let key = keys.get(&locator).ok_or(VaultError::UnlockFailed)?;
        let mut expanded = [0; 24];
        expanded[..12].copy_from_slice(&wrapped.nonce);
        let plaintext = Zeroizing::new(
            open_payload(key, &expanded, &wrapped.ciphertext, aad)
                .map_err(|_| VaultError::UnlockFailed)?,
        );
        Ok(Zeroizing::new(
            plaintext
                .as_slice()
                .try_into()
                .map_err(|_| VaultError::UnlockFailed)?,
        ))
    }

    fn delete(&self, locator: [u8; 32]) -> Result<(), VaultError> {
        self.keys.lock().unwrap().remove(&locator);
        Ok(())
    }

    fn contains(&self, locator: [u8; 32]) -> Result<bool, VaultError> {
        if self.fail_contains.load(Ordering::SeqCst) {
            return Err(VaultError::ProtectorUnavailable);
        }
        Ok(self.keys.lock().unwrap().contains_key(&locator))
    }
}

fn mnemonic() -> AccountMnemonic {
    AccountMnemonic::import(WORDS).unwrap()
}

#[tokio::test]
async fn android_root_device_roundtrip_preserves_journal_record() {
    let store = Arc::new(FakeStore::default());
    let mnemonic = mnemonic();
    let account = mnemonic.derive_root_signing_key().unwrap().account_id();
    let prepared =
        VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(1), store.clone()).unwrap();
    let journal = prepared.record().encode().unwrap();
    let root = prepared.publish().await.unwrap().commit();
    assert_eq!(journal, root.encode().unwrap());
    assert_eq!(
        root.unlock_root_android_with(store.as_ref())
            .unwrap()
            .root()
            .account_id(),
        account
    );
    assert_eq!(root.protector_kind(), VaultProtectorKind::AndroidKeystore);
    assert!(!root.password_upgrade_required());
    let device = DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap();
    let endpoint = IrohEndpointSecret::from_bytes([8; 32]);
    let prepared = VaultRecord::prepare_device_android_with(
        account,
        &device,
        &endpoint,
        &mut Entropy(20),
        store.clone(),
    )
    .unwrap();
    let journal = prepared.record().encode().unwrap();
    let record = prepared.publish().await.unwrap().commit();
    assert_eq!(journal, record.encode().unwrap());
    let decoded = VaultRecord::decode(&journal).unwrap();
    let session = decoded.unlock_device_android_with(store.as_ref()).unwrap();
    assert_eq!(session.device().device_id(), device.device_id());
    assert_eq!(*session.iroh_endpoint_secret().to_bytes(), [8; 32]);
    assert!(
        decoded
            .discard_device_android_credential_with(account, device.device_id(), 2, store.as_ref())
            .is_err()
    );
    decoded
        .discard_device_android_credential_with(account, device.device_id(), 1, store.as_ref())
        .unwrap();
    assert!(decoded.unlock_device_android_with(store.as_ref()).is_err());
    root.discard_android_credential_with(store.as_ref())
        .unwrap();
    assert!(store.keys.lock().unwrap().is_empty());
}

#[tokio::test]
async fn android_tamper_swap_truncation_and_missing_fail_closed() {
    let store = Arc::new(FakeStore::default());
    let mnemonic = mnemonic();
    let root = VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(30), store.clone())
        .unwrap()
        .publish()
        .await
        .unwrap()
        .commit();
    let other = VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(40), store.clone())
        .unwrap()
        .publish()
        .await
        .unwrap()
        .commit();
    for mutation in 0..8 {
        let mut bad = root.clone();
        match mutation {
            0 => bad.account_id = hub_core::ids::AccountId::from_bytes([5; 32]),
            1 => bad.kind = VaultRecordKind::Device,
            2 => bad.version = 2,
            3 => bad.payload_ciphertext[0] ^= 1,
            4 => bad.payload_nonce[0] ^= 1,
            5 => {
                if let ProtectorRecord::AndroidKeystore { credential_id, .. } = &mut bad.protector {
                    credential_id[0] ^= 1;
                }
            }
            6 => {
                if let ProtectorRecord::AndroidKeystore { wrap_nonce, .. } = &mut bad.protector {
                    wrap_nonce[0] ^= 1;
                }
            }
            _ => {
                if let ProtectorRecord::AndroidKeystore { wrapped_dek, .. } = &mut bad.protector {
                    wrapped_dek[0] ^= 1;
                }
            }
        }
        assert!(
            bad.unlock_root_android_with(store.as_ref()).is_err(),
            "mutation {mutation}"
        );
    }
    let mut swapped = root.clone();
    swapped.protector = other.protector.clone();
    assert!(swapped.unlock_root_android_with(store.as_ref()).is_err());
    let mut truncated = root.clone();
    if let ProtectorRecord::AndroidKeystore { wrapped_dek, .. } = &mut truncated.protector {
        wrapped_dek.pop();
    }
    assert!(truncated.encode().is_err());
    let bytes = root.encode().unwrap();
    for length in [0, 8, bytes.len() - 1] {
        assert!(VaultRecord::decode(&bytes[..length]).is_err());
    }
    root.discard_android_credential_with(store.as_ref())
        .unwrap();
    assert!(root.unlock_root_android_with(store.as_ref()).is_err());
}

#[tokio::test]
async fn android_tampered_cleanup_cannot_delete_existing_alias() {
    let store = Arc::new(FakeStore::default());
    let mnemonic = mnemonic();
    let root = VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(90), store.clone())
        .unwrap()
        .publish()
        .await
        .unwrap()
        .commit();
    let other = VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(100), store.clone())
        .unwrap()
        .publish()
        .await
        .unwrap()
        .commit();
    for mutation in 0..5 {
        let mut bad = root.clone();
        match mutation {
            0 => bad.account_id = hub_core::ids::AccountId::from_bytes([9; 32]),
            1 => {
                let ProtectorRecord::AndroidKeystore {
                    credential_id: other_id,
                    ..
                } = other.protector
                else {
                    panic!("wrong protector");
                };
                if let ProtectorRecord::AndroidKeystore { credential_id, .. } = &mut bad.protector {
                    *credential_id = other_id;
                }
            }
            2 => {
                if let ProtectorRecord::AndroidKeystore { wrapped_dek, .. } = &mut bad.protector {
                    wrapped_dek[0] ^= 1;
                }
            }
            3 => bad.payload_ciphertext[0] ^= 1,
            _ => bad.protector = other.protector.clone(),
        }
        assert!(
            bad.discard_android_credential_with(store.as_ref()).is_err(),
            "cleanup mutation {mutation}"
        );
        assert_eq!(store.keys.lock().unwrap().len(), 2);
        assert!(root.unlock_root_android_with(store.as_ref()).is_ok());
        assert!(other.unlock_root_android_with(store.as_ref()).is_ok());
    }
    root.discard_android_credential_with(store.as_ref())
        .unwrap();
    // The alias is gone, so a repeated discard is already clean and touches nothing.
    root.discard_android_credential_with(store.as_ref())
        .unwrap();
    assert_eq!(store.keys.lock().unwrap().len(), 1);
    other
        .discard_android_credential_with(store.as_ref())
        .unwrap();
    assert!(store.keys.lock().unwrap().is_empty());
}

#[tokio::test]
async fn android_failed_creation_publication_and_abandonment_cleanup() {
    let store = Arc::new(FakeStore::default());
    let mnemonic = mnemonic();
    store.fail_wrap.store(true, Ordering::SeqCst);
    assert!(
        VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(50), store.clone()).is_err()
    );
    assert!(store.keys.lock().unwrap().is_empty());
    store.fail_wrap.store(false, Ordering::SeqCst);
    let abandoned =
        VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(60), store.clone()).unwrap();
    drop(abandoned);
    assert!(store.keys.lock().unwrap().is_empty());
    let prepared =
        VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(70), store.clone()).unwrap();
    store.fail_unwrap.store(true, Ordering::SeqCst);
    assert!(prepared.publish().await.is_err());
    assert!(store.keys.lock().unwrap().is_empty());
}

#[tokio::test]
async fn android_discard_of_a_journaled_record_without_its_alias_is_already_clean() {
    let store = Arc::new(FakeStore::default());
    let account = mnemonic().derive_root_signing_key().unwrap().account_id();
    let device = DeviceKeyBundle::generate(1, &mut Entropy(120)).unwrap();
    let endpoint = IrohEndpointSecret::from_bytes([8; 32]);
    let prepared = VaultRecord::prepare_device_android_with(
        account,
        &device,
        &endpoint,
        &mut Entropy(130),
        store.clone(),
    )
    .unwrap();
    // The record reaches disk first; then publication fails and the guard drops the alias.
    let journal = VaultRecord::decode(&prepared.record().encode().unwrap()).unwrap();
    store.fail_unwrap.store(true, Ordering::SeqCst);
    assert!(prepared.publish().await.is_err());
    store.fail_unwrap.store(false, Ordering::SeqCst);
    assert!(store.keys.lock().unwrap().is_empty());
    assert!(journal.unlock_device_android_with(store.as_ref()).is_err());
    // A failed Keystore query is not an absent alias.
    store.fail_contains.store(true, Ordering::SeqCst);
    assert!(matches!(
        journal.discard_device_android_credential_with(
            account,
            device.device_id(),
            1,
            store.as_ref(),
        ),
        Err(VaultError::ProtectorUnavailable)
    ));
    assert!(matches!(
        journal.discard_android_credential_with(store.as_ref()),
        Err(VaultError::ProtectorUnavailable)
    ));
    store.fail_contains.store(false, Ordering::SeqCst);
    journal
        .discard_device_android_credential_with(account, device.device_id(), 1, store.as_ref())
        .unwrap();
    journal
        .discard_android_credential_with(store.as_ref())
        .unwrap();
}

#[test]
fn android_duplicate_locator_preserves_existing_key_and_tags_are_appended() {
    let store = Arc::new(FakeStore::default());
    let mnemonic = mnemonic();
    let prepared =
        VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(80), store.clone()).unwrap();
    assert!(
        VaultRecord::prepare_root_android_with(&mnemonic, &mut Entropy(80), store.clone()).is_err()
    );
    assert_eq!(store.keys.lock().unwrap().len(), 1);
    drop(prepared);
    assert!(store.keys.lock().unwrap().is_empty());
    for (kind, tag) in [
        (VaultProtectorKind::WindowsUserDpapi, 0),
        (VaultProtectorKind::PasswordArgon2id, 1),
        (VaultProtectorKind::LinuxSecretService, 2),
        (VaultProtectorKind::MacOsUserKeychain, 3),
        (VaultProtectorKind::AndroidKeystore, 4),
    ] {
        assert_eq!(postcard::to_allocvec(&kind).unwrap(), vec![tag]);
    }
}

#[test]
fn android_default_provider_is_unavailable_before_registration() {
    assert!(matches!(
        super::android_keystore::system_store(),
        Err(VaultError::ProtectorUnavailable)
    ));
}

struct BlockingFakeStore {
    inner: FakeStore,
    started: tokio::sync::Notify,
    deleted: tokio::sync::Notify,
    released: Mutex<bool>,
    wake: std::sync::Condvar,
}

impl BlockingFakeStore {
    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.wake.notify_all();
    }
}

impl AndroidDekStore for BlockingFakeStore {
    fn requires_blocking(&self) -> bool {
        true
    }
    fn wrap(
        &self,
        locator: [u8; 32],
        dek: &[u8; 32],
        aad: &[u8],
    ) -> Result<AndroidWrappedDek, VaultError> {
        self.started.notify_one();
        let mut released = self.released.lock().unwrap();
        while !*released {
            released = self.wake.wait(released).unwrap();
        }
        drop(released);
        self.inner.wrap(locator, dek, aad)
    }
    fn unwrap(
        &self,
        locator: [u8; 32],
        wrapped: &AndroidWrappedDek,
        aad: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        self.inner.unwrap(locator, wrapped, aad)
    }
    fn delete(&self, locator: [u8; 32]) -> Result<(), VaultError> {
        self.inner.delete(locator)?;
        self.deleted.notify_one();
        Ok(())
    }
    fn contains(&self, locator: [u8; 32]) -> Result<bool, VaultError> {
        self.inner.contains(locator)
    }
}

#[tokio::test(flavor = "current_thread")]
async fn android_async_prepare_timeout_cleans_late_native_key() {
    let store = Arc::new(BlockingFakeStore {
        inner: FakeStore::default(),
        started: tokio::sync::Notify::new(),
        deleted: tokio::sync::Notify::new(),
        released: Mutex::new(false),
        wake: std::sync::Condvar::new(),
    });
    // Never leave a blocked worker behind if a test assertion unwinds.
    struct ReleaseOnDrop(Arc<BlockingFakeStore>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.release();
        }
    }
    let _release = ReleaseOnDrop(store.clone());
    let mnemonic = mnemonic();
    let mut entropy = Entropy(110);
    let mut preparation = Box::pin(VaultRecord::prepare_root_android_with_async(
        &mnemonic,
        &mut entropy,
        store.clone(),
    ));
    tokio::select! {
        _ = store.started.notified() => {},
        _ = &mut preparation => panic!("native wrap must remain blocked"),
    }
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), preparation)
            .await
            .is_err()
    );
    assert!(store.inner.keys.lock().unwrap().is_empty());
    store.release();
    tokio::time::timeout(std::time::Duration::from_secs(2), store.deleted.notified())
        .await
        .expect("the abandoned late prepare must delete its new native alias");
    assert!(store.inner.keys.lock().unwrap().is_empty());
}
