use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use data_encoding::HEXLOWER;
use hub_core::ids::AccountId;
use hub_crypto::{
    DeviceVaultSession, RootVaultSession, UnlockThrottle, VaultError, VaultPassword,
    VaultProtectorKind, VaultRecord, VaultRecordKind,
};

use crate::{
    Store, StoreError, StoreResult,
    durable_fs::{MoveFileMode, move_file, sync_parent},
};

const VAULT_DIR: &str = "vault";
const MAGIC: &[u8; 8] = b"HUBVST1\0";
const FORMAT_VERSION: u16 = 1;
const HEADER_BYTES: usize = 8 + 2 + 8 + 4 + 2;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_VAULT_RECORD_BYTES: usize = 16 * 1024;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_THROTTLE_BYTES: usize = 64;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_BUNDLE_BYTES: usize = HEADER_BYTES + MAX_VAULT_RECORD_BYTES + MAX_THROTTLE_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaultKey {
    pub account_id: AccountId,
    pub kind: VaultRecordKind,
}

impl VaultKey {
    #[must_use]
    pub const fn new(account_id: AccountId, kind: VaultRecordKind) -> Self {
        Self { account_id, kind }
    }
}

/// Test-only: root and device payloads this store unlocked, so a test counts
/// only its own store's unlocks however many threads they run on.
#[cfg(feature = "test-support")]
#[derive(Default)]
pub(crate) struct VaultOpenCounts {
    root: std::sync::atomic::AtomicUsize,
    device: std::sync::atomic::AtomicUsize,
}

#[cfg(feature = "test-support")]
impl VaultOpenCounts {
    fn note(&self, root: bool) {
        let counter = if root { &self.root } else { &self.device };
        counter.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    fn counts(&self) -> (usize, usize) {
        (
            self.root.load(std::sync::atomic::Ordering::Acquire),
            self.device.load(std::sync::atomic::Ordering::Acquire),
        )
    }

    fn reset(&self) {
        self.root.store(0, std::sync::atomic::Ordering::Release);
        self.device.store(0, std::sync::atomic::Ordering::Release);
    }
}

#[derive(Clone, Debug)]
pub struct VaultSnapshot {
    pub(crate) revision: u64,
    pub(crate) record: VaultRecord,
    pub(crate) throttle: UnlockThrottle,
}

impl VaultSnapshot {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.record.account_id()
    }

    #[must_use]
    pub fn kind(&self) -> VaultRecordKind {
        self.record.kind()
    }

    #[must_use]
    pub fn protector_kind(&self) -> VaultProtectorKind {
        self.record.protector_kind()
    }

    #[must_use]
    pub const fn throttle(&self) -> UnlockThrottle {
        self.throttle
    }

    #[must_use]
    pub const fn record(&self) -> &VaultRecord {
        &self.record
    }
}

#[derive(Debug, thiserror::Error)]
pub enum VaultAccessError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Vault(#[from] VaultError),
}

store_error_from_redb!(VaultAccessError);

pub struct VaultRepository<'store> {
    store: &'store Store,
}

impl<'store> VaultRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    #[cfg(feature = "test-support")]
    fn note_open(&self, root: bool) {
        self.store.vault_opens.note(root);
    }

    /// Test-only: how many root and device payloads this store unlocked.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn vault_open_counts_for_test(&self) -> (usize, usize) {
        self.store.vault_opens.counts()
    }

    #[cfg(feature = "test-support")]
    pub fn reset_vault_open_counts_for_test(&self) {
        self.store.vault_opens.reset();
    }

    pub(crate) fn has_any_records(&self) -> StoreResult<bool> {
        let directory = self.store.data_dir().join(VAULT_DIR);
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(source) => return Err(vault_io("read directory", &directory, source)),
        };
        for entry in entries {
            let entry = entry.map_err(|source| vault_io("read directory", &directory, source))?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(".vault"))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn create(
        &self,
        record: &VaultRecord,
        throttle: UnlockThrottle,
    ) -> StoreResult<VaultSnapshot> {
        let key = VaultKey::new(record.account_id(), record.kind());
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.path(key);
        if path.exists() {
            return Err(StoreError::VaultAlreadyExists);
        }
        let snapshot = VaultSnapshot {
            revision: 1,
            record: record.clone(),
            throttle,
        };
        persist_bundle(&path, &encode_bundle(key, &snapshot)?)?;
        Ok(snapshot)
    }

    pub fn load(&self, key: VaultKey) -> StoreResult<VaultSnapshot> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        load_bundle(&self.path(key), key)
    }

    pub fn contains_exact(&self, record: &VaultRecord) -> StoreResult<bool> {
        let key = VaultKey::new(record.account_id(), record.kind());
        match self.load(key) {
            Ok(snapshot) => Ok(snapshot.record.encode().map_err(StoreError::VaultCodec)?
                == record.encode().map_err(StoreError::VaultCodec)?),
            Err(StoreError::VaultNotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub fn unlock_root_password(
        &self,
        key: VaultKey,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<RootVaultSession, VaultAccessError> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.path(key);
        let current = load_bundle(&path, key)?;
        let mut throttle = current.throttle;
        #[cfg(feature = "test-support")]
        self.note_open(true);
        let result = current
            .record
            .unlock_root_password(password, &mut throttle, now_ms);
        persist_throttle_transition(&path, key, &current, throttle)?;
        result.map_err(VaultAccessError::Vault)
    }

    pub fn unlock_device_password(
        &self,
        key: VaultKey,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<DeviceVaultSession, VaultAccessError> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.path(key);
        let current = load_bundle(&path, key)?;
        let mut throttle = current.throttle;
        #[cfg(feature = "test-support")]
        self.note_open(false);
        let result = current
            .record
            .unlock_device_password(password, &mut throttle, now_ms);
        persist_throttle_transition(&path, key, &current, throttle)?;
        result.map_err(VaultAccessError::Vault)
    }

    /// The device vault's data key behind the app password, the attempt recorded in the vault's
    /// durable throttle as an unlock's is (see `VaultRecord::device_dek_with_password`).
    pub fn device_dek_with_password(
        &self,
        key: VaultKey,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<zeroize::Zeroizing<[u8; 32]>, VaultAccessError> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.path(key);
        let current = load_bundle(&path, key)?;
        let mut throttle = current.throttle;
        #[cfg(feature = "test-support")]
        self.note_open(false);
        let result = current
            .record
            .device_dek_with_password(password, &mut throttle, now_ms);
        persist_throttle_transition(&path, key, &current, throttle)?;
        result.map_err(VaultAccessError::Vault)
    }

    pub async fn unlock_root_platform_user(
        &self,
        key: VaultKey,
    ) -> Result<RootVaultSession, VaultAccessError> {
        let record = {
            let _guard = self
                .store
                .vault_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            load_bundle(&self.path(key), key)?.record
        };
        #[cfg(feature = "test-support")]
        self.note_open(true);
        record
            .unlock_root_platform_user()
            .await
            .map_err(VaultAccessError::Vault)
    }

    pub fn unlock_root_windows(&self, key: VaultKey) -> Result<RootVaultSession, VaultAccessError> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let record = load_bundle(&self.path(key), key)?;
        #[cfg(feature = "test-support")]
        self.note_open(true);
        record
            .record
            .unlock_root_windows()
            .map_err(VaultAccessError::Vault)
    }

    pub async fn unlock_device_platform_user(
        &self,
        key: VaultKey,
    ) -> Result<DeviceVaultSession, VaultAccessError> {
        let record = {
            let _guard = self
                .store
                .vault_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            load_bundle(&self.path(key), key)?.record
        };
        #[cfg(feature = "test-support")]
        self.note_open(false);
        record
            .unlock_device_platform_user()
            .await
            .map_err(VaultAccessError::Vault)
    }

    pub fn unlock_device_windows(
        &self,
        key: VaultKey,
    ) -> Result<DeviceVaultSession, VaultAccessError> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let record = load_bundle(&self.path(key), key)?;
        #[cfg(feature = "test-support")]
        self.note_open(false);
        record
            .record
            .unlock_device_windows()
            .map_err(VaultAccessError::Vault)
    }

    pub(crate) fn unlock_exact_device_windows(
        &self,
        key: VaultKey,
        expected: &VaultRecord,
    ) -> Result<Option<DeviceVaultSession>, VaultAccessError> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = load_bundle(&self.path(key), key)?;
        if current.record.encode()? != expected.encode()? {
            return Ok(None);
        }
        #[cfg(feature = "test-support")]
        self.note_open(false);
        current
            .record
            .unlock_device_windows()
            .map(Some)
            .map_err(VaultAccessError::Vault)
    }

    /// Unlocks the expected encrypted record only after matching the stored bytes.
    /// Callers must recheck their attempt/authority after the asynchronous unlock.
    pub async fn unlock_exact_device_platform_user(
        &self,
        key: VaultKey,
        expected: &VaultRecord,
    ) -> Result<Option<DeviceVaultSession>, VaultAccessError> {
        let record = {
            let _guard = self
                .store
                .vault_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let current = load_bundle(&self.path(key), key)?;
            if current.record.encode()? != expected.encode()? {
                return Ok(None);
            }
            current.record
        };
        #[cfg(feature = "test-support")]
        self.note_open(false);
        record
            .unlock_device_platform_user()
            .await
            .map(Some)
            .map_err(VaultAccessError::Vault)
    }

    /// Re-seals a vault under another protector (test round 1, T30: the app
    /// password): replaces `expected`'s record with `replacement`, which holds
    /// the same secrets, in one atomic file swap. The old record stays whole
    /// on disk until the new one is durable. Refused when the stored record is
    /// no longer `expected`'s, whatever happened to its unlock throttle
    /// meanwhile; the new protector starts with a fresh throttle.
    pub fn replace_exact(
        &self,
        expected: &VaultSnapshot,
        replacement: &VaultRecord,
    ) -> StoreResult<VaultSnapshot> {
        let key = VaultKey::new(expected.account_id(), expected.kind());
        validate_identity(key, replacement)?;
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.path(key);
        let current = load_bundle(&path, key)?;
        if current.record.encode().map_err(StoreError::VaultCodec)?
            != expected.record.encode().map_err(StoreError::VaultCodec)?
        {
            return Err(StoreError::VaultConflict {
                expected: expected.revision,
                actual: current.revision,
            });
        }
        let revision = current
            .revision
            .checked_add(1)
            .ok_or(StoreError::VaultCorrupt {
                reason: "vault revision overflow",
            })?;
        let next = VaultSnapshot {
            revision,
            record: replacement.clone(),
            throttle: UnlockThrottle::default(),
        };
        persist_bundle(&path, &encode_bundle(key, &next)?)?;
        Ok(next)
    }

    pub(crate) fn check_exact_pairing_device(&self, expected: &VaultRecord) -> StoreResult<()> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.check_pairing_device_unlocked(expected)
    }

    pub(crate) fn pairing_recovery_material(
        &self,
        expected: Option<&VaultRecord>,
    ) -> StoreResult<bool> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let directory = self.store.data_dir().join(VAULT_DIR);
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(vault_io("read pairing vault directory", &directory, error)),
        };
        let expected_path = expected
            .map(|record| self.path(VaultKey::new(record.account_id(), VaultRecordKind::Device)));
        let mut main_present = false;
        for entry in entries {
            let entry =
                entry.map_err(|error| vault_io("read pairing vault entry", &directory, error))?;
            let Some(record) = expected else {
                return Err(StoreError::IdentityInitConflict);
            };
            if record.kind() != VaultRecordKind::Device {
                return Err(StoreError::IdentityInitConflict);
            }
            let main = expected_path.as_ref().expect("expected pairing path");
            let path = entry.path();
            if (path != *main && path != main.with_extension("vault.tmp"))
                || !entry
                    .file_type()
                    .map_err(|error| vault_io("read pairing vault type", &path, error))?
                    .is_file()
            {
                return Err(StoreError::IdentityInitConflict);
            }
            let stored = load_bundle(
                &path,
                VaultKey::new(record.account_id(), VaultRecordKind::Device),
            )?;
            if stored.record.encode().map_err(StoreError::VaultCodec)?
                != record.encode().map_err(StoreError::VaultCodec)?
            {
                return Err(StoreError::IdentityInitConflict);
            }
            main_present |= path == *main;
        }
        Ok(main_present)
    }

    fn check_pairing_device_unlocked(&self, expected: &VaultRecord) -> StoreResult<()> {
        if expected.kind() != VaultRecordKind::Device {
            return Err(StoreError::IdentityInitConflict);
        }
        let key = VaultKey::new(expected.account_id(), VaultRecordKind::Device);
        let path = self.path(key);
        for target in [&path, &path.with_extension("vault.tmp")] {
            match load_bundle(target, key) {
                Ok(current)
                    if current.record.encode().map_err(StoreError::VaultCodec)?
                        == expected.encode().map_err(StoreError::VaultCodec)? => {}
                Err(StoreError::VaultNotFound) => {}
                Ok(_) => return Err(StoreError::IdentityInitConflict),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(crate) fn remove_exact_pairing_device(&self, expected: &VaultRecord) -> StoreResult<()> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.check_pairing_device_unlocked(expected)?;
        let path = self.path(VaultKey::new(
            expected.account_id(),
            VaultRecordKind::Device,
        ));
        for target in [&path, &path.with_extension("vault.tmp")] {
            match fs::remove_file(target) {
                Ok(()) => sync_parent(target.parent().expect("vault parent"))
                    .map_err(|error| vault_io("sync discarded vault", target, error))?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(vault_io("discard pairing vault", target, error)),
            }
        }
        Ok(())
    }

    /// Deletes `key`'s vault file and any staged copy of it. Only an
    /// abandoned restore that installed nothing calls this: no authority
    /// names the keys the file holds.
    pub(crate) fn remove_unauthorized(&self, key: VaultKey) -> StoreResult<()> {
        let _guard = self
            .store
            .vault_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.path(key);
        for target in [&path, &path.with_extension("vault.tmp")] {
            match fs::remove_file(target) {
                Ok(()) => sync_parent(target.parent().expect("vault parent"))
                    .map_err(|error| vault_io("sync removed vault", target, error))?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(vault_io("remove vault", target, error)),
            }
        }
        Ok(())
    }

    fn path(&self, key: VaultKey) -> PathBuf {
        let kind = match key.kind {
            VaultRecordKind::Root => "root",
            VaultRecordKind::Device => "device",
            VaultRecordKind::DataKey => "data-key",
        };
        self.store.data_dir().join(VAULT_DIR).join(format!(
            "{}.{}.vault",
            HEXLOWER.encode(key.account_id.as_bytes()),
            kind
        ))
    }
}

fn persist_throttle_transition(
    path: &Path,
    key: VaultKey,
    current: &VaultSnapshot,
    throttle: UnlockThrottle,
) -> StoreResult<()> {
    persist_transition(path, key, current, &current.record, throttle)
}

fn persist_transition(
    path: &Path,
    key: VaultKey,
    current: &VaultSnapshot,
    record: &VaultRecord,
    throttle: UnlockThrottle,
) -> StoreResult<()> {
    let current_record = current.record.encode().map_err(StoreError::VaultCodec)?;
    let record_changed = record.encode().map_err(StoreError::VaultCodec)? != current_record;
    if !record_changed && throttle == current.throttle {
        return Ok(());
    }
    let observed = load_bundle(path, key)?;
    let observed_record = observed.record.encode().map_err(StoreError::VaultCodec)?;
    if observed.revision != current.revision
        || observed_record != current_record
        || observed.throttle != current.throttle
    {
        return Err(StoreError::VaultConflict {
            expected: current.revision,
            actual: observed.revision,
        });
    }
    let revision = current
        .revision
        .checked_add(1)
        .ok_or(StoreError::VaultCorrupt {
            reason: "vault revision overflow",
        })?;
    let next = VaultSnapshot {
        revision,
        record: record.clone(),
        throttle,
    };
    persist_bundle(path, &encode_bundle(key, &next)?)
}

fn validate_identity(key: VaultKey, record: &VaultRecord) -> StoreResult<()> {
    if record.account_id() != key.account_id || record.kind() != key.kind {
        return Err(StoreError::VaultIdentityMismatch);
    }
    Ok(())
}

pub(crate) fn encode_bundle(key: VaultKey, snapshot: &VaultSnapshot) -> StoreResult<Vec<u8>> {
    validate_identity(key, &snapshot.record)?;
    let record = snapshot.record.encode().map_err(StoreError::VaultCodec)?;
    let throttle = snapshot.throttle.encode().map_err(StoreError::VaultCodec)?;
    let record_len = u32::try_from(record.len()).map_err(|_| StoreError::VaultCorrupt {
        reason: "vault record length overflow",
    })?;
    let throttle_len = u16::try_from(throttle.len()).map_err(|_| StoreError::VaultCorrupt {
        reason: "throttle length overflow",
    })?;
    let mut encoded = Vec::with_capacity(HEADER_BYTES + record.len() + throttle.len());
    encoded.extend_from_slice(MAGIC);
    encoded.extend_from_slice(&FORMAT_VERSION.to_be_bytes());
    encoded.extend_from_slice(&snapshot.revision.to_be_bytes());
    encoded.extend_from_slice(&record_len.to_be_bytes());
    encoded.extend_from_slice(&throttle_len.to_be_bytes());
    encoded.extend_from_slice(&record);
    encoded.extend_from_slice(&throttle);
    Ok(encoded)
}

/// Every vault record in `data_dir`, read without opening its store (test
/// round 1, T44: the deadhand wipe destroys the keys before any other file,
/// and a wipe cut short resumes at the next start, before the store opens).
/// A file that does not decode is skipped: it opens nothing. Without the
/// store's vault lock, the caller keeps other vault writers out itself.
pub fn read_vault_records(data_dir: &Path) -> StoreResult<Vec<VaultRecord>> {
    let directory = data_dir.join(VAULT_DIR);
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(vault_io("read directory", &directory, source)),
    };
    let mut records = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| vault_io("read directory", &directory, source))?;
        let is_vault = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with(".vault") || name.ends_with(".vault.tmp"));
        if !is_vault {
            continue;
        }
        let decoded = read_bundle(&entry.path()).and_then(|encoded| decode_bundle_body(&encoded));
        if let Ok(snapshot) = decoded {
            records.push(snapshot.record);
        }
    }
    Ok(records)
}

/// The vault file `key` names in `data_dir`, without opening the store.
#[must_use]
pub(crate) fn salvage_vault_path(data_dir: &Path, key: VaultKey) -> PathBuf {
    let kind = match key.kind {
        VaultRecordKind::Root => "root",
        VaultRecordKind::Device => "device",
        VaultRecordKind::DataKey => "data-key",
    };
    data_dir.join(VAULT_DIR).join(format!(
        "{}.{}.vault",
        HEXLOWER.encode(key.account_id.as_bytes()),
        kind
    ))
}

/// Unlocks one old root vault for salvage, carrying its durable password throttle into
/// `work_dir` so repeated wrong attempts are refused. The old folder is only read.
pub(crate) fn salvage_unlock_root_password(
    source_dir: &Path,
    work_dir: &Path,
    key: VaultKey,
    password: &VaultPassword,
    now_ms: u64,
) -> Result<RootVaultSession, VaultAccessError> {
    salvage_unlock_password(source_dir, work_dir, key, |record, throttle| {
        record.unlock_root_password(password, throttle, now_ms)
    })
}

/// Unlocks one old device vault for salvage, carrying its throttle as the root unlock does.
pub(crate) fn salvage_unlock_device_password(
    source_dir: &Path,
    work_dir: &Path,
    key: VaultKey,
    password: &VaultPassword,
    now_ms: u64,
) -> Result<DeviceVaultSession, VaultAccessError> {
    salvage_unlock_password(source_dir, work_dir, key, |record, throttle| {
        record.unlock_device_password(password, throttle, now_ms)
    })
}

fn salvage_unlock_password<T>(
    source_dir: &Path,
    work_dir: &Path,
    key: VaultKey,
    unlock: impl FnOnce(&VaultRecord, &mut UnlockThrottle) -> Result<T, VaultError>,
) -> Result<T, VaultAccessError> {
    let source_path = salvage_vault_path(source_dir, key);
    let work_path = salvage_vault_path(work_dir, key);
    let current = match load_bundle(&work_path, key) {
        Ok(snapshot) => snapshot,
        Err(StoreError::VaultNotFound) => load_bundle(&source_path, key)?,
        Err(error) => return Err(error.into()),
    };
    let mut throttle = current.throttle;
    let result = unlock(&current.record, &mut throttle);
    if throttle != current.throttle {
        if let Some(parent) = work_path.parent() {
            fs::create_dir_all(parent).map_err(|source| vault_io("create", parent, source))?;
        }
        let revision = current
            .revision
            .checked_add(1)
            .ok_or(StoreError::VaultCorrupt {
                reason: "vault revision overflow",
            })?;
        persist_bundle(
            &work_path,
            &encode_bundle(
                key,
                &VaultSnapshot {
                    revision,
                    record: current.record.clone(),
                    throttle,
                },
            )?,
        )?;
    }
    result.map_err(VaultAccessError::Vault)
}

/// Unlocks one old root vault with the OS keystore, as this same user.
#[cfg(windows)]
pub(crate) fn salvage_unlock_root_windows(
    source_dir: &Path,
    key: VaultKey,
) -> Result<RootVaultSession, VaultAccessError> {
    let record = load_bundle(&salvage_vault_path(source_dir, key), key)?.record;
    record
        .unlock_root_windows()
        .map_err(VaultAccessError::Vault)
}

/// Unlocks one old root vault with the platform key store (keychain, secret service or
/// keystore).
#[cfg(not(windows))]
pub(crate) async fn salvage_unlock_root_platform_user(
    source_dir: &Path,
    key: VaultKey,
) -> Result<RootVaultSession, VaultAccessError> {
    let record = load_bundle(&salvage_vault_path(source_dir, key), key)?.record;
    record
        .unlock_root_platform_user()
        .await
        .map_err(VaultAccessError::Vault)
}

/// Unlocks one old device vault with the OS keystore, as this same user.
#[cfg(windows)]
pub(crate) fn salvage_unlock_device_windows(
    source_dir: &Path,
    key: VaultKey,
) -> Result<DeviceVaultSession, VaultAccessError> {
    let record = load_bundle(&salvage_vault_path(source_dir, key), key)?.record;
    record
        .unlock_device_windows()
        .map_err(VaultAccessError::Vault)
}

/// Unlocks one old device vault with the platform key store.
#[cfg(not(windows))]
pub(crate) async fn salvage_unlock_device_platform_user(
    source_dir: &Path,
    key: VaultKey,
) -> Result<DeviceVaultSession, VaultAccessError> {
    let record = load_bundle(&salvage_vault_path(source_dir, key), key)?.record;
    record
        .unlock_device_platform_user()
        .await
        .map_err(VaultAccessError::Vault)
}

/// Deletes `data_dir`'s vault files, whatever they hold (test round 1, T44:
/// the deadhand wipe). Nothing there is read first; see
/// [`read_vault_records`].
pub fn remove_vault_directory(data_dir: &Path) -> StoreResult<()> {
    let directory = data_dir.join(VAULT_DIR);
    match fs::remove_dir_all(&directory) {
        Ok(()) => {
            sync_parent(data_dir).map_err(|source| vault_io("sync directory", data_dir, source))
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(vault_io("remove directory", &directory, source)),
    }
}

pub(crate) fn load_bundle(path: &Path, key: VaultKey) -> StoreResult<VaultSnapshot> {
    decode_bundle(key, &read_bundle(path)?)
}

/// Reads at most one byte past the size limit: the decoder tells a newer bundle (whose header it
/// reads first) from an oversized one.
fn read_bundle(path: &Path) -> StoreResult<Vec<u8>> {
    let file = File::open(path).map_err(|source| {
        if source.kind() == std::io::ErrorKind::NotFound {
            StoreError::VaultNotFound
        } else {
            vault_io("open", path, source)
        }
    })?;
    let mut encoded = Vec::new();
    file.take(MAX_BUNDLE_BYTES as u64 + 1)
        .read_to_end(&mut encoded)
        .map_err(|source| vault_io("read", path, source))?;
    Ok(encoded)
}

fn decode_bundle(key: VaultKey, encoded: &[u8]) -> StoreResult<VaultSnapshot> {
    let snapshot = decode_bundle_body(encoded)?;
    validate_identity(key, &snapshot.record)?;
    Ok(snapshot)
}

fn decode_bundle_body(encoded: &[u8]) -> StoreResult<VaultSnapshot> {
    if encoded.len() < 10 || &encoded[..8] != MAGIC {
        return Err(StoreError::VaultCorrupt {
            reason: "invalid vault bundle header",
        });
    }
    // The version is the bundle's reader level: a newer app's bundle is good data this build
    // cannot read, never a damaged vault, whatever its length.
    let version = u16::from_be_bytes(encoded[8..10].try_into().expect("fixed slice"));
    if version > FORMAT_VERSION {
        return Err(StoreError::NeedsNewerApp("a vault file"));
    }
    if version != FORMAT_VERSION || encoded.len() < HEADER_BYTES || encoded.len() > MAX_BUNDLE_BYTES
    {
        return Err(StoreError::VaultCorrupt {
            reason: "invalid vault bundle header",
        });
    }
    let revision = u64::from_be_bytes(encoded[10..18].try_into().expect("fixed slice"));
    if revision == 0 {
        return Err(StoreError::VaultCorrupt {
            reason: "zero vault revision",
        });
    }
    let record_len = u32::from_be_bytes(encoded[18..22].try_into().expect("fixed slice")) as usize;
    let throttle_len =
        u16::from_be_bytes(encoded[22..24].try_into().expect("fixed slice")) as usize;
    if record_len > MAX_VAULT_RECORD_BYTES || throttle_len > MAX_THROTTLE_BYTES {
        return Err(StoreError::VaultCorrupt {
            reason: "vault component exceeds size limit",
        });
    }
    let record_end = HEADER_BYTES
        .checked_add(record_len)
        .ok_or(StoreError::VaultCorrupt {
            reason: "vault component length overflow",
        })?;
    let expected_len = record_end
        .checked_add(throttle_len)
        .ok_or(StoreError::VaultCorrupt {
            reason: "vault bundle length overflow",
        })?;
    if expected_len != encoded.len() {
        return Err(StoreError::VaultCorrupt {
            reason: "vault bundle length mismatch",
        });
    }
    let record =
        VaultRecord::decode(&encoded[HEADER_BYTES..record_end]).map_err(StoreError::VaultCodec)?;
    let throttle =
        UnlockThrottle::decode(&encoded[record_end..]).map_err(StoreError::VaultCodec)?;
    Ok(VaultSnapshot {
        revision,
        record,
        throttle,
    })
}

pub(crate) fn persist_bundle(path: &Path, encoded: &[u8]) -> StoreResult<()> {
    persist_bundle_with_hook(path, encoded, |_stage| {
        #[cfg(test)]
        if _stage == AtomicWriteStage::Replaced
            && FAIL_AFTER_REPLACE.with(|fail| fail.replace(false))
        {
            return Err(vault_io(
                "injected fault",
                path,
                std::io::Error::other("injected fault after the replace"),
            ));
        }
        Ok(())
    })
}

#[cfg(test)]
thread_local! {
    /// Test fault: the next [`persist_bundle`] on this thread fails after its replace landed,
    /// as a directory sync that fails does.
    pub(crate) static FAIL_AFTER_REPLACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AtomicWriteStage {
    TempSynced,
    Replaced,
}

fn persist_bundle_with_hook(
    path: &Path,
    encoded: &[u8],
    mut hook: impl FnMut(AtomicWriteStage) -> StoreResult<()>,
) -> StoreResult<()> {
    let parent = path.parent().expect("vault path has parent");
    crate::data_dir::create_private_dir_all(parent)
        .map_err(|source| vault_io("create directory", parent, source))?;
    let temp = path.with_extension("vault.tmp");
    match fs::remove_file(&temp) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(vault_io("remove stale temp", &temp, source)),
    }
    let result = (|| {
        let mut file = crate::data_dir::private_file_options()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|source| vault_io("create temp", &temp, source))?;
        file.write_all(encoded)
            .map_err(|source| vault_io("write temp", &temp, source))?;
        file.sync_all()
            .map_err(|source| vault_io("sync temp", &temp, source))?;
        drop(file);
        hook(AtomicWriteStage::TempSynced)?;
        move_file(&temp, path, MoveFileMode::ReplaceExisting)
            .map_err(|source| vault_io("atomic replace", path, source))?;
        hook(AtomicWriteStage::Replaced)?;
        sync_parent(parent).map_err(|source| vault_io("sync directory", parent, source))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn vault_io(operation: &'static str, path: &Path, source: std::io::Error) -> StoreError {
    StoreError::VaultIo {
        operation,
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use hub_crypto::{AccountMnemonic, OsEntropy, VaultPassword};

    use super::*;

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn injected_atomic_write_windows_expose_complete_old_or_new_bundle() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mnemonic = AccountMnemonic::import(PHRASE).expect("mnemonic");
        let password = VaultPassword::new("fault password");
        let old = VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy)
            .expect("old record");
        let new = VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy)
            .expect("new record");
        let key = VaultKey::new(old.account_id(), old.kind());
        let store = Store::open(Some(temp.path())).expect("store");
        let current = store
            .vault()
            .create(&old, UnlockThrottle::default())
            .expect("create");
        let path = store.vault().path(key);
        let replacement = VaultSnapshot {
            revision: 2,
            record: new.clone(),
            throttle: UnlockThrottle::default(),
        };
        let encoded = encode_bundle(key, &replacement).expect("encode replacement");

        let before_replace = persist_bundle_with_hook(&path, &encoded, |stage| {
            if stage == AtomicWriteStage::TempSynced {
                return Err(fault_error(&path));
            }
            Ok(())
        });
        assert!(before_replace.is_err());
        let visible = store.vault().load(key).expect("old visible");
        assert_eq!(visible.revision, current.revision);
        assert_eq!(visible.record.encode().unwrap(), old.encode().unwrap());

        let after_replace = persist_bundle_with_hook(&path, &encoded, |stage| {
            if stage == AtomicWriteStage::Replaced {
                return Err(fault_error(&path));
            }
            Ok(())
        });
        assert!(after_replace.is_err());
        let visible = store.vault().load(key).expect("new visible");
        assert_eq!(visible.revision, 2);
        assert_eq!(visible.record.encode().unwrap(), new.encode().unwrap());
    }

    #[test]
    fn vault_file_names_are_the_lowercase_hex_account_id() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let mut account = [0xab_u8; 32];
        account[31] = 0x01;
        let key = VaultKey::new(AccountId::from_bytes(account), VaultRecordKind::Root);
        let path = store.vault().path(key);
        let expected = format!("{}01.root.vault", "ab".repeat(31));
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(expected.as_str())
        );
    }

    #[test]
    fn replace_exact_swaps_the_record_and_refuses_a_stale_expectation() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mnemonic = AccountMnemonic::import(PHRASE).expect("mnemonic");
        let old_password = VaultPassword::new("old password");
        let new_password = VaultPassword::new("new password");
        let old = VaultRecord::seal_root_password(&mnemonic, &old_password, &mut OsEntropy)
            .expect("old record");
        let new = VaultRecord::seal_root_password(&mnemonic, &new_password, &mut OsEntropy)
            .expect("new record");
        let key = VaultKey::new(old.account_id(), old.kind());
        let store = Store::open(Some(temp.path())).expect("store");
        let vault = store.vault();
        let created = vault
            .create(&old, UnlockThrottle::default())
            .expect("create");
        assert!(matches!(
            vault.unlock_root_password(key, &new_password, 1_000),
            Err(VaultAccessError::Vault(VaultError::UnlockFailed))
        ));
        let throttled = vault.load(key).expect("throttled");
        assert_eq!(throttled.throttle().consecutive_failures(), 1);

        // A throttle change since `created` was read does not make it stale.
        let replaced = vault.replace_exact(&created, &new).expect("replace");
        assert_eq!(replaced.revision(), throttled.revision() + 1);
        assert_eq!(replaced.throttle(), UnlockThrottle::default());
        assert!(vault.contains_exact(&new).expect("contains new"));
        vault
            .unlock_root_password(key, &new_password, 1_000)
            .expect("new password unlocks")
            .lock();

        assert!(matches!(
            vault.replace_exact(&created, &old),
            Err(StoreError::VaultConflict { .. })
        ));
        assert!(vault.contains_exact(&new).expect("new kept"));
    }

    #[test]
    fn vault_records_are_read_and_removed_without_opening_the_store() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mnemonic = AccountMnemonic::import(PHRASE).expect("mnemonic");
        let password = VaultPassword::new("wipe password");
        let record =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy).expect("record");
        {
            let store = Store::open(Some(temp.path())).expect("store");
            store
                .vault()
                .create(&record, UnlockThrottle::default())
                .expect("create");
        }
        let torn = temp.path().join(VAULT_DIR).join("torn.vault");
        fs::write(torn, b"not a vault").expect("torn file");

        let records = read_vault_records(temp.path()).expect("read");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].encode().unwrap(), record.encode().unwrap());
        remove_vault_directory(temp.path()).expect("remove");
        assert!(!temp.path().join(VAULT_DIR).exists());
        assert!(
            read_vault_records(temp.path())
                .expect("read none")
                .is_empty()
        );
        remove_vault_directory(temp.path()).expect("remove again");
    }

    fn fault_error(path: &Path) -> StoreError {
        StoreError::VaultIo {
            operation: "injected fault",
            path: path.to_path_buf(),
            source: std::io::Error::other("injected fault"),
        }
    }
}
