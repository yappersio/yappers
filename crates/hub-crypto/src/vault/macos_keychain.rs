use std::collections::BTreeMap;

use zeroize::Zeroizing;

use super::VaultError;

const SERVICE: &str = "io.yappers.app.vault-dek.v1";
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
// Security.framework errSecItemNotFound (security-framework-sys 2.17.0 base.rs).
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

fn map_delete_generic_password_error(status: i32) -> Result<(), VaultError> {
    if status == ERR_SEC_ITEM_NOT_FOUND {
        Ok(())
    } else {
        Err(VaultError::ProtectorUnavailable)
    }
}

fn map_add_generic_password_error(status: i32) -> VaultError {
    if status == ERR_SEC_DUPLICATE_ITEM {
        VaultError::ProtectionFailed
    } else {
        VaultError::ProtectorUnavailable
    }
}

pub(super) trait MacOsDekStore: Send + Sync {
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError>;
    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError>;
    async fn load_optional(
        &self,
        locator: [u8; 16],
    ) -> Result<Option<Zeroizing<[u8; 32]>>, VaultError>;
    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError>;
}

/// The keychain items behind [`CachedDekStore`], one per locator.
pub(super) trait KeychainItems: Send + Sync {
    async fn add(&self, locator: [u8; 16], dek: Zeroizing<[u8; 32]>) -> Result<(), VaultError>;
    async fn read(&self, locator: [u8; 16]) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError>;
    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError>;
}

/// Keeps every DEK this process stored or read, so each keychain item is read at most once per
/// process: the login keychain asks for the user's password on every read by a build the item
/// does not trust. Every keychain call runs under the one lock, so two first opens of a vault
/// still read its item once. Entries live only in memory and are zeroized when deleted.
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
    /// on drop, and a later open reads its keychain item again. An account
    /// switch calls this so the key of the account that left is not kept.
    pub(super) async fn purge(&self) {
        self.deks.lock().await.clear();
    }
}

impl<K: KeychainItems> MacOsDekStore for CachedDekStore<K> {
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError> {
        let mut deks = self.deks.lock().await;
        self.keychain.add(locator, Zeroizing::new(*dek)).await?;
        deks.insert(locator, Zeroizing::new(*dek));
        Ok(())
    }

    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        self.load_optional(locator)
            .await?
            .ok_or(VaultError::ProtectorUnavailable)
    }

    async fn load_optional(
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

    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError> {
        let mut deks = self.deks.lock().await;
        // The DEK leaves memory even if the keychain refuses: a later open reads it again.
        deks.remove(&locator);
        self.keychain.delete(locator).await
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) static SYSTEM_DEK_STORE: CachedDekStore<SystemKeychain> =
    CachedDekStore::new(SystemKeychain);

/// Drops the process's cached system DEKs (see [`CachedDekStore::purge`]).
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub async fn purge_system_dek_cache() {
    SYSTEM_DEK_STORE.purge().await;
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) struct SystemKeychain;

#[cfg(any(target_os = "macos", target_os = "ios"))]
impl KeychainItems for SystemKeychain {
    async fn add(&self, locator: [u8; 16], dek: Zeroizing<[u8; 32]>) -> Result<(), VaultError> {
        let account = locator_hex(locator);
        blocking(move || {
            let added = match keychain() {
                Keychain::DataProtection { access_group } => {
                    add_device_only_password(&account, access_group, dek.as_slice())
                }
                #[cfg(target_os = "macos")]
                Keychain::Login => security_framework::os::macos::keychain::SecKeychain::default()
                    .and_then(|login| {
                        login.add_generic_password(SERVICE, &account, dek.as_slice())
                    }),
            };
            added.map_err(|error| map_add_generic_password_error(error.code()))
        })
        .await
    }

    async fn read(&self, locator: [u8; 16]) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        let account = locator_hex(locator);
        blocking(move || {
            let read = match keychain() {
                Keychain::DataProtection { access_group } => {
                    security_framework::passwords::generic_password(device_only_password_options(
                        &account,
                        access_group,
                    ))
                }
                #[cfg(target_os = "macos")]
                Keychain::Login => {
                    security_framework::passwords::get_generic_password(SERVICE, &account)
                }
            };
            match read {
                Ok(value) => Ok(Some(Zeroizing::new(value))),
                Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
                Err(_) => Err(VaultError::ProtectorUnavailable),
            }
        })
        .await
    }

    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError> {
        let account = locator_hex(locator);
        blocking(move || {
            let deleted = match keychain() {
                Keychain::DataProtection { access_group } => {
                    security_framework::passwords::delete_generic_password_options(
                        device_only_password_options(&account, access_group),
                    )
                }
                #[cfg(target_os = "macos")]
                Keychain::Login => {
                    security_framework::passwords::delete_generic_password(SERVICE, &account)
                }
            };
            deleted.or_else(|error| map_delete_generic_password_error(error.code()))
        })
        .await
    }
}

/// Keychain calls block, so they run off the async executor's workers.
#[cfg(any(target_os = "macos", target_os = "ios"))]
async fn blocking<T: Send + 'static>(
    call: impl FnOnce() -> Result<T, VaultError> + Send + 'static,
) -> Result<T, VaultError> {
    tokio::task::spawn_blocking(call)
        .await
        .map_err(|_| VaultError::ProtectorUnavailable)?
}

/// Where this process keeps its DEKs. iOS has only the data protection keychain. A macOS build
/// signed with a keychain access group (`docs/operations/macos-signing.md`) uses it too, and it
/// never asks for a password. A macOS build without one, such as an unsigned local build, can
/// reach only the login keychain, which asks once per item for every new build.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[derive(Clone, Copy)]
enum Keychain {
    DataProtection {
        access_group: Option<&'static str>,
    },
    #[cfg(target_os = "macos")]
    Login,
}

#[cfg(target_os = "ios")]
fn keychain() -> Keychain {
    Keychain::DataProtection { access_group: None }
}

#[cfg(target_os = "macos")]
fn keychain() -> Keychain {
    static ACCESS_GROUP: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    match ACCESS_GROUP.get_or_init(entitled_access_group) {
        Some(group) => Keychain::DataProtection {
            access_group: Some(group),
        },
        None => Keychain::Login,
    }
}

/// The first group of this process's `keychain-access-groups` entitlement, which a signature
/// carries only with a provisioning profile that grants it.
#[cfg(target_os = "macos")]
fn entitled_access_group() -> Option<String> {
    use objc2_core_foundation::{CFArray, CFRetained, CFString, CFType};
    use objc2_security::SecTask;

    // SAFETY: `None` is the default allocator.
    let task = unsafe { SecTask::from_self(None) }?;
    let entitlement = CFString::from_static_str("keychain-access-groups");
    // SAFETY: a null error pointer is allowed.
    let groups = unsafe { task.value_for_entitlement(&entitlement, std::ptr::null_mut()) }?
        .downcast::<CFArray>()
        .ok()?;
    // SAFETY: a CFArray holds CoreFoundation objects.
    let groups = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(groups) };
    let group = groups.get(0)?.downcast::<CFString>().ok()?;
    Some(group.to_string())
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn locator_hex(locator: [u8; 16]) -> String {
    data_encoding::HEXLOWER.encode(&locator)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn device_only_password_options(
    account: &str,
    access_group: Option<&str>,
) -> security_framework::passwords::PasswordOptions {
    let mut options =
        security_framework::passwords::PasswordOptions::new_generic_password(SERVICE, account);
    options.use_protected_keychain();
    options.set_access_synchronized(Some(false));
    if let Some(group) = access_group {
        options.set_access_group(group);
    }
    options
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn add_device_only_password(
    account: &str,
    access_group: Option<&str>,
    dek: &[u8],
) -> security_framework::base::Result<()> {
    use core_foundation::{
        base::{CFType, TCFType},
        data::CFData,
        dictionary::CFDictionary,
        string::CFString,
    };
    use security_framework::access_control::{ProtectionMode, SecAccessControl};
    use security_framework_sys::item::kSecValueData;

    let mut options = device_only_password_options(account, access_group);
    options.set_access_control(SecAccessControl::create_with_protection(
        Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),
        0,
    )?);
    // SecItemAdd keeps a duplicate locator from replacing its existing DEK.
    #[allow(deprecated)]
    {
        options.query.push((
            unsafe { CFString::wrap_under_get_rule(kSecValueData) },
            CFData::from_buffer(dek).into_CFType(),
        ));
        security_framework::item::add_item(
            CFDictionary::<CFString, CFType>::from_CFType_pairs(&options.query).into_untyped(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    #[test]
    fn service_name_is_fixed_and_metadata_free() {
        assert_eq!(SERVICE, "io.yappers.app.vault-dek.v1");
    }

    #[test]
    fn duplicate_item_status_maps_to_protection_failure() {
        assert_eq!(
            map_add_generic_password_error(ERR_SEC_DUPLICATE_ITEM),
            VaultError::ProtectionFailed
        );
        assert_eq!(
            map_add_generic_password_error(-25300),
            VaultError::ProtectorUnavailable
        );
    }

    #[test]
    fn credential_delete_treats_only_missing_item_as_success() {
        assert_eq!(
            map_delete_generic_password_error(ERR_SEC_ITEM_NOT_FOUND),
            Ok(())
        );
        for status in [ERR_SEC_DUPLICATE_ITEM, -25293, -25308] {
            assert_eq!(
                map_delete_generic_password_error(status),
                Err(VaultError::ProtectorUnavailable)
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn locator_is_canonical_lowercase_hex() {
        assert_eq!(locator_hex([0xab; 16]), "abababababababababababababababab");
    }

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
        store.store([1; 16], &[7; 32]).await.unwrap();
        assert_eq!(*store.load([1; 16]).await.unwrap(), [7; 32]);
        assert_eq!(*store.load([1; 16]).await.unwrap(), [7; 32]);
        assert_eq!(reads(&store), 0);
    }

    #[tokio::test]
    async fn existing_dek_is_read_once_per_process() {
        let keychain = CountingKeychain::default();
        keychain.items.lock().unwrap().insert([2; 16], vec![9; 32]);
        let store = CachedDekStore::new(keychain);
        for _ in 0..3 {
            assert_eq!(*store.load([2; 16]).await.unwrap(), [9; 32]);
        }
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn concurrent_first_opens_read_the_keychain_once() {
        let keychain = CountingKeychain::default();
        keychain.items.lock().unwrap().insert([3; 16], vec![5; 32]);
        let store = CachedDekStore::new(keychain);
        let (first, second, third) = tokio::join!(
            store.load([3; 16]),
            store.load([3; 16]),
            store.load([3; 16])
        );
        for dek in [first, second, third] {
            assert_eq!(*dek.unwrap(), [5; 32]);
        }
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn missing_or_malformed_items_are_not_kept() {
        let keychain = CountingKeychain::default();
        keychain.items.lock().unwrap().insert([4; 16], vec![1; 31]);
        let store = CachedDekStore::new(keychain);
        assert_eq!(store.load_optional([5; 16]).await, Ok(None));
        assert_eq!(store.load_optional([5; 16]).await, Ok(None));
        assert_eq!(
            store.load([5; 16]).await,
            Err(VaultError::ProtectorUnavailable)
        );
        assert_eq!(store.load([4; 16]).await, Err(VaultError::UnlockFailed));
        assert_eq!(store.load([4; 16]).await, Err(VaultError::UnlockFailed));
        assert_eq!(reads(&store), 5);
    }

    #[tokio::test]
    async fn purge_forgets_every_cached_dek() {
        let store = CachedDekStore::new(CountingKeychain::default());
        store.store([9; 16], &[7; 32]).await.unwrap();
        assert_eq!(reads(&store), 0);
        store.purge().await;
        assert_eq!(*store.load([9; 16]).await.unwrap(), [7; 32]);
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn delete_forgets_the_dek() {
        let store = CachedDekStore::new(CountingKeychain::default());
        store.store([6; 16], &[3; 32]).await.unwrap();
        store.delete([6; 16]).await.unwrap();
        assert_eq!(store.load_optional([6; 16]).await, Ok(None));
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn refused_delete_still_forgets_the_dek() {
        let store = CachedDekStore::new(CountingKeychain {
            refuse_delete: true,
            ..CountingKeychain::default()
        });
        store.store([7; 16], &[4; 32]).await.unwrap();
        assert_eq!(
            store.delete([7; 16]).await,
            Err(VaultError::ProtectorUnavailable)
        );
        assert_eq!(*store.load([7; 16]).await.unwrap(), [4; 32]);
        assert_eq!(reads(&store), 1);
    }

    #[tokio::test]
    async fn refused_store_keeps_nothing() {
        let keychain = CountingKeychain::default();
        keychain.items.lock().unwrap().insert([8; 16], vec![2; 32]);
        let store = CachedDekStore::new(keychain);
        assert_eq!(
            store.store([8; 16], &[6; 32]).await,
            Err(VaultError::ProtectionFailed)
        );
        assert_eq!(*store.load([8; 16]).await.unwrap(), [2; 32]);
        assert_eq!(reads(&store), 1);
    }
}
