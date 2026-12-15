//! The account part of a salvage: build an `AccountStateExport` body from the old folder and
//! adopt it through the existing backup adoption path.
//!
//! The preferred builder is the existing exporter over a working copy of the old store: it
//! already applies every field rule for profile, friends, Spaces, blocks and relationships.
//! When that copy cannot produce a complete view, the fallback carries the signed own
//! operations and the block index alone; adoption verifies each operation and the network
//! resync rebuilds the rest.

use std::{
    fs,
    path::{Path, PathBuf},
};

use hub_core::{
    account_state_export::{ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport, ExportPreferences},
    bounded::{BoundedString, BoundedVec},
    wire::WireVersion,
};
use hub_crypto::{OsEntropy, RootVaultSession};
use hub_store::salvage::account::read_account_rows;
use hub_store::salvage::dm::{SalvageDmError, SalvageDmReport, import_dm_history};

use crate::{AccountBackupAdoption, AccountBackupImportError, AccountStateExportError, HubApp};

/// Why the account body could not be built.
#[derive(Debug, thiserror::Error)]
pub enum SalvageAccountError {
    #[error(transparent)]
    Import(#[from] AccountBackupImportError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("the old account view could not be read")]
    Unreadable,
}

/// One built account body.
pub struct SalvageAccountBody {
    pub owner: hub_core::ids::AccountId,
    pub bytes: Vec<u8>,
    /// The fallback carried the signed operations only; the old derived view was incomplete.
    pub fallback: bool,
}

/// Builds the old account's export body. `copy_root` is the `salvage-work/old-account` folder;
/// the old source is only read to copy it.
pub fn build_account_body(
    source: &Path,
    copy_root: &Path,
    root: &RootVaultSession,
) -> Result<SalvageAccountBody, SalvageAccountError> {
    prepare_account_copy(source, copy_root)?;
    match export_from_copy(copy_root, root) {
        Ok(bytes) => Ok(SalvageAccountBody {
            owner: root.root().account_id(),
            bytes,
            fallback: false,
        }),
        Err(_) => fallback_body(copy_root.join("hub.redb")),
    }
}

/// Copies the files the old app needs to open its own store: the database, the identity marker
/// and the vault files. The old folder is not written.
fn prepare_account_copy(source: &Path, copy_root: &Path) -> std::io::Result<()> {
    fs::create_dir_all(copy_root)?;
    // The copy opens under the old folder's data-at-rest key (ADR 0067).
    hub_store::data_key::share_key(source, copy_root).map_err(std::io::Error::other)?;
    let copy_database = copy_root.join("hub.redb");
    if !copy_database.is_file() {
        // Prefer the reader's repaired copy when redb refused the original unmodified.
        let repaired = copy_root
            .parent()
            .map(|work| work.join("hub.redb"))
            .filter(|path| path.is_file());
        fs::copy(
            repaired.unwrap_or_else(|| source.join("hub.redb")),
            &copy_database,
        )?;
        fs::OpenOptions::new()
            .write(true)
            .open(&copy_database)?
            .sync_all()?;
    }
    let source_identity = source.join("identity.current");
    let copy_identity = copy_root.join("identity.current");
    if source_identity.is_file() && !copy_identity.is_file() {
        fs::copy(source_identity, &copy_identity)?;
    }
    let source_vault = source.join("vault");
    let copy_vault = copy_root.join("vault");
    if source_vault.is_dir() {
        fs::create_dir_all(&copy_vault)?;
        for entry in fs::read_dir(source_vault)? {
            let entry = entry?;
            let name = entry.file_name();
            if !name.to_string_lossy().ends_with(".vault") {
                continue;
            }
            let target = copy_vault.join(&name);
            if !target.is_file() {
                fs::copy(entry.path(), target)?;
            }
        }
    }
    Ok(())
}

fn export_from_copy(
    copy_root: &Path,
    root: &RootVaultSession,
) -> Result<Vec<u8>, SalvageAccountError> {
    // The old store is not this build's data: a panic in its open is damage to report, never a
    // reason to take the app down.
    let old = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        HubApp::open(Some(copy_root))
    }))
    .map_err(|_| SalvageAccountError::Unreadable)?
    .map_err(SalvageAccountError::Store)?;
    let pending = old
        .export_account_state(Some(root), empty_preferences(), &mut OsEntropy)
        .map_err(|error| match error {
            AccountStateExportError::Store(error) => SalvageAccountError::Store(error),
            _ => SalvageAccountError::Unreadable,
        })?;
    // The exporter returns its sealed backup file; adoption seals the plaintext body itself, so
    // take that exact body back out of the file the exporter just signed.
    root.open_account_backup(pending.bytes())
        .map(|body| body.to_vec())
        .map_err(|_| SalvageAccountError::Unreadable)
}

fn fallback_body(database_path: PathBuf) -> Result<SalvageAccountBody, SalvageAccountError> {
    let rows = read_account_rows(&database_path).ok_or(SalvageAccountError::Unreadable)?;
    let owner = rows.owner;
    let Some((carry, blocks)) = hub_store::salvage::account::bounded_rows(rows) else {
        return Err(SalvageAccountError::Unreadable);
    };
    let body = AccountStateExport {
        version: WireVersion::new(),
        owner,
        profile: None,
        photo: None,
        contacts: BoundedVec::new(Vec::new()).expect("an empty contact list fits"),
        contact_reachability: BoundedVec::new(Vec::new()).expect("an empty reachability list fits"),
        blocks,
        spaces: Default::default(),
        preferences: empty_preferences(),
        relationships: BoundedVec::new(Vec::new()).expect("an empty relationship list fits"),
        account_carry: carry,
        applied_checkpoint: None,
        omitted: Default::default(),
        origin_descriptors: BoundedVec::new(Vec::new()).expect("an empty origin list fits"),
        ext: Default::default(),
    };
    let bytes = hub_core::codec::encode_canonical_body(&body)
        .map_err(|_| SalvageAccountError::Unreadable)?;
    Ok(SalvageAccountBody {
        owner,
        bytes,
        fallback: true,
    })
}

fn empty_preferences() -> ExportPreferences {
    ExportPreferences {
        language: BoundedString::new("en".to_owned()).expect("two letters fit"),
        theme: BoundedString::new("system".to_owned()).expect("six letters fit"),
        requests_with_code: None,
        requests_from_spaces: None,
        protect_trusted_friends: None,
        nicknames: Default::default(),
        spaces: Default::default(),
        desktop_documents: Default::default(),
        ext: Default::default(),
    }
}

impl HubApp {
    /// Imports the old DM archive through the shared copied-history admission, one batch at a
    /// time. Read cursors are hints; clears and tombstones keep cleared history out.
    #[expect(
        clippy::too_many_arguments,
        reason = "one import names its source, account, two devices, clock, cancel hook and progress"
    )]
    pub fn salvage_import_dm_history(
        &self,
        database_path: &Path,
        expected_account: hub_core::ids::AccountId,
        old_device: &hub_crypto::DeviceKeyBundle,
        new_device: &hub_crypto::DeviceKeyBundle,
        now_ms: u64,
        cancelled: impl Fn() -> bool,
        progress: impl FnMut(&SalvageDmReport),
    ) -> Result<SalvageDmReport, SalvageDmError> {
        import_dm_history(
            self.store(),
            database_path,
            expected_account,
            old_device,
            new_device,
            now_ms,
            cancelled,
            progress,
        )
    }

    /// Seals a built account body and adopts it through the ordinary backup path. `restore`
    /// selects the restore journal; a resumed or already-populated store merges instead.
    pub fn salvage_adopt_account_body(
        &self,
        root: &RootVaultSession,
        body: &[u8],
        restore: bool,
    ) -> Result<AccountBackupAdoption, AccountBackupImportError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountBackupImportError::NoAccount)?;
        let owner = identity.account_id();
        if root.root().account_id() != owner {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        let version = self
            .store()
            .own_account_backup_versions()
            .reserve(owner, identity.device_id())?;
        let mut entropy = OsEntropy;
        let blob =
            root.seal_account_backup(version, ACCOUNT_STATE_EXPORT_SCHEMA, body, &mut entropy)?;
        if !restore {
            return self.merge_account_backup(root, &blob);
        }
        let (adoption, decision) = self.adopt_settings_account_backup(root, &blob)?;
        if !self.finish_account_backup_reviewed(&decision)? {
            return Err(AccountBackupImportError::Changed);
        }
        Ok(adoption)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::account_state_export::AccountStateExport;
    use hub_core::codec::decode_canonical_body;
    use hub_crypto::{VaultPassword, VaultRecordKind};
    use hub_store::VaultKey;

    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    /// The exporter returns a sealed backup file. The adoption seals its own file, so the builder
    /// must hand it the canonical plaintext body, never that file: a nested envelope is Malformed.
    #[test]
    fn the_built_body_is_the_plaintext_account_state_its_adoption_accepts() {
        let old_dir = tempfile::tempdir().unwrap();
        let old_password = VaultPassword::new("salvage-body-test");
        let old = HubApp::open(Some(old_dir.path())).unwrap();
        let crate::AccountInitializationOutcome::Ready(initialized) = old
            .create_seeded_account_fixture(
                WORDS,
                crate::InitialVaultProtector::Password(&old_password),
            )
            .unwrap()
        else {
            panic!("a fresh store must create an account");
        };
        let identity = initialized.identity();
        let root = old
            .store()
            .vault()
            .unlock_root_password(
                VaultKey::new(identity.account_id(), VaultRecordKind::Root),
                &old_password,
                1,
            )
            .unwrap();
        drop(old);
        let body = build_account_body(
            old_dir.path(),
            &old_dir.path().join("work").join("old-account"),
            &root,
        )
        .unwrap();
        assert!(!body.fallback, "the readable copy must export its view");
        assert_eq!(body.owner, identity.account_id());
        let decoded = decode_canonical_body::<AccountStateExport>(&body.bytes).unwrap();
        assert_eq!(decoded.owner, identity.account_id());

        // The same words opened a fresh device of the same account; the old body adopts into it.
        let new_dir = tempfile::tempdir().unwrap();
        let new = HubApp::open(Some(new_dir.path())).unwrap();
        let crate::AccountInitializationOutcome::Ready(new_identity) = new
            .create_seeded_account_fixture(
                WORDS,
                crate::InitialVaultProtector::Password(&VaultPassword::new("salvage-new-device")),
            )
            .unwrap()
        else {
            panic!("a fresh store must create an account");
        };
        assert_eq!(new_identity.identity().account_id(), identity.account_id());
        let adoption = new
            .salvage_adopt_account_body(&root, &body.bytes, true)
            .expect("the built body adopts");
        assert_eq!(adoption.owner, identity.account_id());
        assert!(
            new.pending_account_backup_adoption().unwrap().is_none(),
            "salvage must finish its own reviewed import before reporting success"
        );
        new.salvage_adopt_account_body(&root, &body.bytes, false)
            .unwrap();
        assert!(new.pending_account_backup_adoption().unwrap().is_none());
    }
}
