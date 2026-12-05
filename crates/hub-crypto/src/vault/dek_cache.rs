//! The in-memory DEK cache in front of an OS keystore (macOS/iOS keychain, Linux Secret
//! Service), and the bounded retry of a keystore call the service did not answer.

use std::collections::BTreeMap;
#[cfg(any(test, target_os = "linux"))]
use std::time::Duration;

use zeroize::Zeroizing;

use super::VaultError;

/// The keystore items behind [`CachedDekStore`], one per locator.
pub(super) trait KeychainItems: Send + Sync {
    async fn add(&self, locator: [u8; 16], dek: Zeroizing<[u8; 32]>) -> Result<(), VaultError>;
    async fn read(&self, locator: [u8; 16]) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError>;
    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError>;
}

/// Keeps every DEK this process stored or read, so each keystore item is read at most once per
/// process: the macOS login keychain asks for the user's password on every read by a build the
/// item does not trust, and a busy Linux Secret Service refuses some calls. Every keystore call
/// runs under the one lock, so two first opens of a vault still read its item once. Entries live
/// only in memory, never on disk, and are zeroized when deleted or purged.
pub(super) struct CachedDekStore<K> {
    keychain: K,
    deks: tokio::sync::Mutex<BTreeMap<[u8; 16], Zeroizing<[u8; 32]>>>,
}

impl<K> CachedDekStore<K> {
    pub(super) const fn new(keychain: K) -> Self {
        Self {
            keychain,
            deks: tokio::sync::Mutex::const_new(BTreeMap::new()),
        }
    }

    /// Forgets every DEK this process cached; each `Zeroizing` entry zeroizes
    /// on drop, and a later open reads its keystore item again. An account
    /// switch calls this so the key of the account that left is not kept.
    pub(super) async fn purge(&self) {
        self.deks.lock().await.clear();
    }
}

impl<K: KeychainItems> CachedDekStore<K> {
    pub(super) async fn store_cached(
        &self,
        locator: [u8; 16],
        dek: &[u8; 32],
    ) -> Result<(), VaultError> {
        let mut deks = self.deks.lock().await;
        self.keychain.add(locator, Zeroizing::new(*dek)).await?;
        deks.insert(locator, Zeroizing::new(*dek));
        Ok(())
    }

    pub(super) async fn load_cached(
        &self,
        locator: [u8; 16],
    ) -> Result<Option<Zeroizing<[u8; 32]>>, VaultError> {
        let mut deks = self.deks.lock().await;
        if let Some(dek) = deks.get(&locator) {
            return Ok(Some(Zeroizing::new(**dek)));
        }
        let Some(dek) = self.keychain.read(locator).await? else {
            return Ok(None);
        };
        let dek: [u8; 32] = dek
            .as_slice()
            .try_into()
            .map_err(|_| VaultError::UnlockFailed)?;
        let dek = Zeroizing::new(dek);
        deks.insert(locator, Zeroizing::new(*dek));
        Ok(Some(dek))
    }

    pub(super) async fn delete_cached(&self, locator: [u8; 16]) -> Result<(), VaultError> {
        let mut deks = self.deks.lock().await;
        // The DEK leaves memory even if the keystore refuses: a later open reads it again.
        deks.remove(&locator);
        self.keychain.delete(locator).await
    }
}

/// A keystore call's failure: a `Transient` one (the service did not answer) is tried again.
#[cfg(any(test, target_os = "linux"))]
pub(super) enum KeystoreFailure {
    Transient(VaultError),
    Final(VaultError),
}

/// The waits before the second and third try of a transient keystore failure.
#[cfg(any(test, target_os = "linux"))]
const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(100), Duration::from_millis(400)];

/// Runs `call` up to three times while it fails transiently, as other apps do with a busy
/// Secret Service; a final failure or the third transient one is returned as is.
#[cfg(any(test, target_os = "linux"))]
pub(super) async fn retry_transient<T, F, Fut>(mut call: F) -> Result<T, VaultError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, KeystoreFailure>>,
{
    let mut delays = RETRY_DELAYS.iter();
    loop {
        match call().await {
            Ok(value) => return Ok(value),
            Err(KeystoreFailure::Final(error)) => return Err(error),
            Err(KeystoreFailure::Transient(error)) => match delays.next() {
                Some(delay) => tokio::time::sleep(*delay).await,
                None => return Err(error),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    /// Counts keychain reads; `read` yields first so concurrent loads can interleave.
    #[derive(Default)]
    struct CountingKeychain {
        items: Mutex<BTreeMap<[u8; 16], Vec<u8>>>,
        reads: AtomicUsize,
        refuse_delete: bool,
    }

    impl KeychainItems for CountingKeychain {
        async fn add(&self, locator: [u8; 16], dek: Zeroizing<[u8; 32]>) -> Result<(), VaultError> {
            let mut items = self.items.lock().unwrap();
            if items.contains_key(&locator) {
                return Err(VaultError::ProtectionFailed);
            }
            items.insert(locator, dek.to_vec());
            Ok(())
        }

        async fn read(&self, locator: [u8; 16]) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
            tokio::task::yield_now().await;
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .items
                .lock()
                .unwrap()
                .get(&locator)
                .cloned()
                .map(Zeroizing::new))
        }

        async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError> {
            if self.refuse_delete {
                return Err(VaultError::ProtectorUnavailable);
            }
            self.items.lock().unwrap().remove(&locator);
            Ok(())
        }
    }

    fn reads(store: &CachedDekStore<CountingKeychain>) -> usize {
        store.keychain.reads.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn stored_dek_opens_without_reading_the_keychain() {
        let store = CachedDekStore::new(CountingKeychain::default());
        store.store_cached([1; 16], &[7; 32]).await.unwrap();
        assert_eq!(*store.load_cached([1; 16]).await.unwrap().unwrap(), [7; 32]);
        assert_eq!(*store.load_cached([1; 16]).await.unwrap().unwrap(), [7; 32]);
        assert_eq!(reads(&store), 0);
    }

    #[tokio::test]
    async fn existing_dek_is_read_once_per_process() {
        let keychain = CountingKeychain::default();
        keychain.items.lock().unwrap().insert([2; 16], vec![9; 32]);
        let store = CachedDekStore::new(keychain);
        for _ in 0..3 {
            assert_eq!(*store.load_cached([2; 16]).await.unwrap().unwrap(), [9; 32]);
        }
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn concurrent_first_opens_read_the_keychain_once() {
        let keychain = CountingKeychain::default();
        keychain.items.lock().unwrap().insert([3; 16], vec![5; 32]);
        let store = CachedDekStore::new(keychain);
        let (first, second, third) = tokio::join!(
            store.load_cached([3; 16]),
            store.load_cached([3; 16]),
            store.load_cached([3; 16])
        );
        for dek in [first, second, third] {
            assert_eq!(*dek.unwrap().unwrap(), [5; 32]);
        }
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn missing_or_malformed_items_are_not_kept() {
        let keychain = CountingKeychain::default();
        keychain.items.lock().unwrap().insert([4; 16], vec![1; 31]);
        let store = CachedDekStore::new(keychain);
        assert_eq!(store.load_cached([5; 16]).await, Ok(None));
        assert_eq!(store.load_cached([5; 16]).await, Ok(None));
        assert_eq!(
            store.load_cached([4; 16]).await,
            Err(VaultError::UnlockFailed)
        );
        assert_eq!(
            store.load_cached([4; 16]).await,
            Err(VaultError::UnlockFailed)
        );
        assert_eq!(reads(&store), 4);
    }

    #[tokio::test]
    async fn purge_forgets_every_cached_dek() {
        let store = CachedDekStore::new(CountingKeychain::default());
        store.store_cached([9; 16], &[7; 32]).await.unwrap();
        assert_eq!(reads(&store), 0);
        store.purge().await;
        assert_eq!(*store.load_cached([9; 16]).await.unwrap().unwrap(), [7; 32]);
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn delete_forgets_the_dek() {
        let store = CachedDekStore::new(CountingKeychain::default());
        store.store_cached([6; 16], &[3; 32]).await.unwrap();
        store.delete_cached([6; 16]).await.unwrap();
        assert_eq!(store.load_cached([6; 16]).await, Ok(None));
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn refused_delete_still_forgets_the_dek() {
        let store = CachedDekStore::new(CountingKeychain {
            refuse_delete: true,
            ..CountingKeychain::default()
        });
        store.store_cached([7; 16], &[4; 32]).await.unwrap();
        assert_eq!(
            store.delete_cached([7; 16]).await,
            Err(VaultError::ProtectorUnavailable)
        );
        assert_eq!(*store.load_cached([7; 16]).await.unwrap().unwrap(), [4; 32]);
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn refused_store_keeps_nothing() {
        let keychain = CountingKeychain::default();
        keychain.items.lock().unwrap().insert([8; 16], vec![2; 32]);
        let store = CachedDekStore::new(keychain);
        assert_eq!(
            store.store_cached([8; 16], &[6; 32]).await,
            Err(VaultError::ProtectionFailed)
        );
        assert_eq!(*store.load_cached([8; 16]).await.unwrap().unwrap(), [2; 32]);
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn transient_failures_are_tried_three_times() {
        let calls = AtomicUsize::new(0);
        let result: Result<u8, _> = retry_transient(|| async {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(KeystoreFailure::Transient(VaultError::ProtectorUnavailable))
        })
        .await;
        assert_eq!(result, Err(VaultError::ProtectorUnavailable));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_transient_failure_then_success_succeeds() {
        let calls = AtomicUsize::new(0);
        let result = retry_transient(|| async {
            if calls.fetch_add(1, Ordering::SeqCst) < 2 {
                Err(KeystoreFailure::Transient(VaultError::ProtectorUnavailable))
            } else {
                Ok(7_u8)
            }
        })
        .await;
        assert_eq!(result, Ok(7));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_final_failure_is_not_tried_again() {
        let calls = AtomicUsize::new(0);
        let result: Result<u8, _> = retry_transient(|| async {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(KeystoreFailure::Final(VaultError::UnlockFailed))
        })
        .await;
        assert_eq!(result, Err(VaultError::UnlockFailed));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
