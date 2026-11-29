//! The data folder's data-at-rest key (ADR 0067): one random key per data folder, sealed by the
//! OS keystore in the `data-key` file beside the database, and opened before anything else in the
//! folder is read.
//!
//! - [`unlock_or_create`] opens the key (or makes the first one) and keeps it for the process.
//!   The app calls it before the store opens, off the UI thread.
//! - [`for_data_dir`] is what every reader of the folder uses: the key kept for this folder, or,
//!   when nothing opened it yet, the same unlock run to completion on a thread of its own.
//! - A folder whose `data-key` is missing gets a new key: whatever the folder held before is
//!   unreadable under it, and the opens that follow fail as damaged (Start fresh). A keystore
//!   that refuses the key is never answered with a new key.

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use hub_crypto::{
    DataAtRestKey, OsEntropy, VaultError, VaultRecord, VaultRecordKind, vault::DATA_KEY_ACCOUNT,
};

use crate::{StoreError, StoreResult, VaultKey, vault::VaultSnapshot};

/// The keystore-sealed key file in the data folder.
pub const DATA_KEY_FILE: &str = "data-key";

const KEY: VaultKey = VaultKey::new(DATA_KEY_ACCOUNT, VaultRecordKind::DataKey);

struct Opened {
    folder: PathBuf,
    /// The exact record bytes the key came from; `None` for a test key that has no file.
    record: Option<Vec<u8>>,
    key: DataAtRestKey,
}

static OPENED: Mutex<Vec<Opened>> = Mutex::new(Vec::new());

fn folder_id(data_dir: &Path) -> PathBuf {
    std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
}

fn record_bytes(record: &VaultRecord) -> StoreResult<Vec<u8>> {
    record.encode().map_err(StoreError::VaultCodec)
}

fn keep(data_dir: &Path, record: Option<Vec<u8>>, key: &DataAtRestKey) {
    let folder = folder_id(data_dir);
    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    opened.retain(|entry| entry.folder != folder);
    opened.push(Opened {
        folder,
        record,
        key: key.clone(),
    });
}

/// The record in `data_dir/data-key`, if one is there and decodes.
fn load_record(data_dir: &Path) -> StoreResult<Option<VaultRecord>> {
    match crate::vault::load_bundle(&data_dir.join(DATA_KEY_FILE), KEY) {
        Ok(snapshot) => Ok(Some(snapshot.record)),
        Err(StoreError::VaultNotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The data-key record of `data_dir`, read without opening anything: the deadhand wipe discards
/// its keystore credential with the vault's.
pub fn read_data_key_record(data_dir: &Path) -> Option<VaultRecord> {
    load_record(data_dir).ok().flatten()
}

/// Opens `data_dir`'s key with the OS keystore, or seals a new one when the folder has none, and
/// keeps it for this process.
pub async fn unlock_or_create(data_dir: &Path) -> StoreResult<DataAtRestKey> {
    if let Some(record) = load_record(data_dir)? {
        // A folder this process already opened (a headless server's password open) keeps its
        // key while the file is unchanged; the keystore is never asked for it again.
        if let Some(key) = kept(data_dir, Some(&record_bytes(&record)?)) {
            return Ok(key);
        }
        let key = record
            .unlock_data_key_platform_user()
            .await
            .map_err(StoreError::DataKey)?;
        keep(data_dir, Some(record_bytes(&record)?), &key);
        return Ok(key);
    }
    // A test folder some store already opened under a memory key keeps it.
    #[cfg(any(test, feature = "test-support"))]
    {
        let folder = folder_id(data_dir);
        let opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = opened
            .iter()
            .find(|entry| entry.folder == folder && entry.record.is_none())
        {
            return Ok(entry.key.clone());
        }
    }
    let key = DataAtRestKey::generate(&mut OsEntropy)
        .map_err(|_| StoreError::DataKey(VaultError::EntropyUnavailable))?;
    let prepared = VaultRecord::prepare_data_key_platform_user_async(&key, &mut OsEntropy)
        .await
        .map_err(StoreError::DataKey)?;
    crate::data_dir::create_private_dir_all(data_dir).map_err(StoreError::DataDir)?;
    let path = data_dir.join(DATA_KEY_FILE);
    // Unlike a device vault, the keystore credential exists before the record is on disk. A
    // crash between the two then leaves no `data-key`, and the next start seals a new key
    // over a folder nothing was written to yet; the other order would leave a record whose
    // credential never existed, which every start refuses. A credential a crash leaves
    // behind seals a key that never sealed anything.
    let pending = prepared.publish().await.map_err(StoreError::DataKey)?;
    let snapshot = VaultSnapshot {
        revision: 1,
        record: pending.record().clone(),
        throttle: hub_crypto::UnlockThrottle::default(),
    };
    let persisted = crate::vault::encode_bundle(KEY, &snapshot)
        .and_then(|encoded| crate::vault::persist_bundle(&path, &encoded));
    if let Err(error) = persisted {
        // The write can fail after its replace landed (a directory sync that fails). The
        // credential goes only once no file names it; a file that stays keeps its credential
        // and opens at the next start, its key having sealed nothing.
        match std::fs::remove_file(&path) {
            Ok(()) => {
                let _ = pending.discard().await;
            }
            Err(remove) if remove.kind() == std::io::ErrorKind::NotFound => {
                let _ = pending.discard().await;
            }
            Err(_) => {
                let _ = pending.commit();
            }
        }
        return Err(error);
    }
    let record = pending.commit();
    keep(data_dir, Some(record_bytes(&record)?), &key);
    Ok(key)
}

/// The key kept for `data_dir` when it was opened from exactly `record`.
fn kept(data_dir: &Path, record: Option<&Vec<u8>>) -> Option<DataAtRestKey> {
    let folder = folder_id(data_dir);
    let opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    opened
        .iter()
        .find(|entry| entry.folder == folder && entry.record.as_ref() == record)
        .map(|entry| entry.key.clone())
}

/// Opens `data_dir`'s key sealed under `password`, or seals a new one under it when the folder
/// has none, and keeps it for this process: a headless server, where no OS keystore runs. The
/// password lives outside the folder (the operator's key file or passphrase). A folder whose
/// key the keystore seals is refused here, as a wrong password is.
pub fn unlock_or_create_with_password(
    data_dir: &Path,
    password: &hub_crypto::VaultPassword,
) -> StoreResult<DataAtRestKey> {
    let path = data_dir.join(DATA_KEY_FILE);
    let now_ms = hub_core::time::unix_now_ms_saturating();
    match crate::vault::load_bundle(&path, KEY) {
        Ok(mut snapshot) => {
            let opened =
                snapshot
                    .record
                    .unlock_data_key_password(password, &mut snapshot.throttle, now_ms);
            match opened {
                Ok(key) => {
                    keep(data_dir, Some(record_bytes(&snapshot.record)?), &key);
                    Ok(key)
                }
                Err(error) => {
                    // The backoff a wrong password earned survives a restart, as a vault's does.
                    snapshot.revision = snapshot.revision.saturating_add(1);
                    crate::vault::persist_bundle(
                        &path,
                        &crate::vault::encode_bundle(KEY, &snapshot)?,
                    )?;
                    Err(StoreError::DataKey(error))
                }
            }
        }
        Err(StoreError::VaultNotFound) => {
            let key = DataAtRestKey::generate(&mut OsEntropy)
                .map_err(|_| StoreError::DataKey(VaultError::EntropyUnavailable))?;
            let record = VaultRecord::seal_data_key_password(&key, password, &mut OsEntropy)
                .map_err(StoreError::DataKey)?;
            crate::data_dir::create_private_dir_all(data_dir).map_err(StoreError::DataDir)?;
            let snapshot = VaultSnapshot {
                revision: 1,
                record,
                throttle: hub_crypto::UnlockThrottle::default(),
            };
            crate::vault::persist_bundle(&path, &crate::vault::encode_bundle(KEY, &snapshot)?)?;
            keep(data_dir, Some(record_bytes(&snapshot.record)?), &key);
            Ok(key)
        }
        Err(error) => Err(error),
    }
}

/// The key of `data_dir`: the one kept for it while its `data-key` file is unchanged, or the
/// result of [`unlock_or_create`] run on its own thread.
pub fn for_data_dir(data_dir: &Path) -> StoreResult<DataAtRestKey> {
    let on_disk = load_record(data_dir)?
        .map(|record| record_bytes(&record))
        .transpose()?;
    {
        let folder = folder_id(data_dir);
        let opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = opened.iter().find(|entry| entry.folder == folder)
            && (entry.record == on_disk || (entry.record.is_none() && on_disk.is_none()))
        {
            return Ok(entry.key.clone());
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    if on_disk.is_none() {
        // Test builds keep a folder's key in memory only: no test touches the OS keystore
        // unless it calls `unlock_or_create` itself.
        let key = DataAtRestKey::generate(&mut OsEntropy)
            .map_err(|_| StoreError::DataKey(VaultError::EntropyUnavailable))?;
        keep(data_dir, None, &key);
        return Ok(key);
    }
    let folder = data_dir.to_path_buf();
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(StoreError::DataDir)?;
                runtime.block_on(unlock_or_create(&folder))
            })
            .join()
            .unwrap_or(Err(StoreError::DataKey(VaultError::ProtectorUnavailable)))
    })
}

/// Gives the folder `to` the key of the folder `from`: a copy of `from`'s database in `to` (a
/// salvage work folder) then opens under it. The `data-key` file is copied with it, so the same
/// keystore credential opens it in a later process too.
pub fn share_key(from: &Path, to: &Path) -> StoreResult<()> {
    let key = for_data_dir(from)?;
    let file = from.join(DATA_KEY_FILE);
    if file.is_file() {
        crate::data_dir::create_private_dir_all(to).map_err(StoreError::DataDir)?;
        std::fs::copy(&file, to.join(DATA_KEY_FILE)).map_err(StoreError::DataDir)?;
    }
    let on_disk = load_record(to)?
        .map(|record| record_bytes(&record))
        .transpose()?;
    keep(to, on_disk, &key);
    Ok(())
}

/// The sealed document `name` in `data_dir` (ADR 0067: the folder's document key, the name
/// bound as its purpose); `None` when it is missing or does not open, which callers treat as a
/// fresh document.
pub fn read_document(data_dir: &Path, name: &str) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    let key = for_data_dir(data_dir).ok()?;
    key.sealed_files(hub_crypto::DataPurpose::JsonDocs)
        .read(&data_dir.join(name), name)
        .ok()
        .flatten()
}

/// Seals `bytes` as the document `name` of `data_dir` and replaces the file atomically.
pub fn write_document(data_dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let key = for_data_dir(data_dir).map_err(std::io::Error::other)?;
    key.sealed_files(hub_crypto::DataPurpose::JsonDocs)
        .write(&data_dir.join(name), name, bytes)
}

/// Test-only: makes `key` the key of `data_dir` for this process, as a wrong-key open needs.
#[cfg(any(test, feature = "test-support"))]
pub fn use_key_for_test(data_dir: &Path, key: &DataAtRestKey) {
    let on_disk = load_record(data_dir)
        .ok()
        .flatten()
        .and_then(|record| record_bytes(&record).ok());
    keep(data_dir, on_disk, key);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_password_sealed_key_reopens_only_with_its_password_and_is_kept() {
        let directory = tempfile::tempdir().unwrap();
        let password = hub_crypto::VaultPassword::new("operator key file");
        let created = unlock_or_create_with_password(directory.path(), &password).unwrap();
        let file = std::fs::read(directory.path().join(DATA_KEY_FILE)).unwrap();
        let raw = created.subkey(hub_crypto::DataPurpose::DbPages);
        assert!(!file.windows(32).any(|window| window == &raw[..]));
        assert!(
            unlock_or_create_with_password(
                directory.path(),
                &hub_crypto::VaultPassword::new("wrong")
            )
            .is_err()
        );
        let reopened = unlock_or_create_with_password(directory.path(), &password);
        // The wrong entry backed the next one off; once the wait passes it opens.
        let reopened = match reopened {
            Ok(key) => key,
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_millis(1_100));
                unlock_or_create_with_password(directory.path(), &password).unwrap()
            }
        };
        assert_eq!(created.log_tag(b"id"), reopened.log_tag(b"id"));
        // Every later reader of the folder gets the kept key, the keystore never asked.
        assert_eq!(
            for_data_dir(directory.path()).unwrap().log_tag(b"id"),
            created.log_tag(b"id")
        );
        assert_eq!(
            unlock_or_create(directory.path())
                .await
                .unwrap()
                .log_tag(b"id"),
            created.log_tag(b"id")
        );
    }

    #[test]
    fn a_test_folder_keeps_one_key_until_told_otherwise() {
        let directory = tempfile::tempdir().unwrap();
        let first = for_data_dir(directory.path()).unwrap();
        let again = for_data_dir(directory.path()).unwrap();
        assert_eq!(first.log_tag(b"x"), again.log_tag(b"x"));
        let other = DataAtRestKey::generate(&mut OsEntropy).unwrap();
        use_key_for_test(directory.path(), &other);
        assert_eq!(
            for_data_dir(directory.path()).unwrap().log_tag(b"x"),
            other.log_tag(b"x")
        );
    }

    /// Review (brick-start): a write of a new `data-key` that fails after its replace landed
    /// (a directory sync that fails) leaves no file behind, since the credential it names is
    /// discarded with it; the next start seals a new key. A file left whose credential was
    /// discarded would be refused by every start on Linux and macOS.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_key_file_whose_write_failed_after_the_replace_is_not_left_behind() {
        let directory = tempfile::tempdir().unwrap();
        crate::vault::FAIL_AFTER_REPLACE.with(|fail| fail.set(true));
        assert!(unlock_or_create(directory.path()).await.is_err());
        assert!(
            !directory.path().join(DATA_KEY_FILE).exists(),
            "the key file went with its credential"
        );
        unlock_or_create(directory.path()).await.unwrap();
        assert!(directory.path().join(DATA_KEY_FILE).exists());
    }

    /// The real keystore path: Windows DPAPI needs no prompt, so the test runs there.
    #[cfg(windows)]
    #[tokio::test]
    async fn the_key_file_is_sealed_by_the_keystore_and_reopens() {
        let directory = tempfile::tempdir().unwrap();
        let created = unlock_or_create(directory.path()).await.unwrap();
        let file = std::fs::read(directory.path().join(DATA_KEY_FILE)).unwrap();
        let raw = created.subkey(hub_crypto::DataPurpose::DbPages);
        assert!(!file.windows(32).any(|window| window == &raw[..]));
        let reopened = unlock_or_create(directory.path()).await.unwrap();
        assert_eq!(created.log_tag(b"id"), reopened.log_tag(b"id"));
        assert_eq!(
            for_data_dir(directory.path()).unwrap().log_tag(b"id"),
            created.log_tag(b"id")
        );
        // A damaged key file fails to open; it is never replaced by a new key.
        let mut damaged = file.clone();
        let last = damaged.len() - 20;
        damaged[last] ^= 0xff;
        std::fs::write(directory.path().join(DATA_KEY_FILE), &damaged).unwrap();
        assert!(unlock_or_create(directory.path()).await.is_err());
        assert_eq!(
            std::fs::read(directory.path().join(DATA_KEY_FILE)).unwrap(),
            damaged
        );
    }
}
