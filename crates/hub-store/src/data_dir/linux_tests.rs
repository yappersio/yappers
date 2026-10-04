use std::io;

use hub_core::{governance::GovernanceRefs, ids::MailboxInboxId};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    UnlockThrottle, VaultPassword, VaultRecord, VaultRecordKind,
};

use super::*;
use crate::{InitialIdentity, LocalIdentity, Store, VaultKey};

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const OTHER_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn install_identity(directory: &Path, seed: u8, words: &str) -> LocalIdentity {
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    let mut entropy = PatternEntropy(seed);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let endpoint = IrohEndpointSecret::from_bytes([seed.wrapping_add(1); 32]);
    let authorization = root
        .authorize_device(
            &device,
            endpoint.endpoint_id(),
            MailboxInboxId::from_bytes([seed.wrapping_add(3); 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let password = VaultPassword::new("data-dir-migration-test");
    let root_vault = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
    let device_vault = VaultRecord::seal_device_password(
        root.account_id(),
        &device,
        &endpoint,
        &password,
        &mut entropy,
    )
    .unwrap();
    let identity = InitialIdentity::new(root_vault, device_vault, authorization).unwrap();
    let store = Store::open(Some(directory)).unwrap();
    store.install_initial_identity(&identity).unwrap();
    store.local_identity().unwrap().unwrap()
}

fn assert_identity(directory: &Path, expected: LocalIdentity) {
    let store = Store::open(Some(directory)).unwrap();
    assert_eq!(store.local_identity().unwrap(), Some(expected));
    for kind in [VaultRecordKind::Root, VaultRecordKind::Device] {
        let snapshot = store
            .vault()
            .load(VaultKey::new(expected.account_id(), kind))
            .unwrap();
        assert_eq!(snapshot.account_id(), expected.account_id());
        assert_eq!(snapshot.kind(), kind);
        assert_eq!(snapshot.revision(), 1);
        assert_eq!(snapshot.throttle(), UnlockThrottle::default());
    }
}

fn resolve(xdg: Option<&Path>, home: Option<&Path>, cwd: &Path) -> StoreResult<PathBuf> {
    linux_default_data_dir_with_legacy(xdg, home, Some(cwd), |from, to| fs::rename(from, to))
}

fn assert_native_migration_choice(chosen: &Path, legacy: &Path, preferred: &Path, state: &str) {
    if cfg!(windows) {
        // Windows refuses to rename a directory containing its locked migration file.
        assert_eq!(chosen, legacy);
        assert!(legacy.exists());
        assert!(!preferred.join(state).exists());
    } else {
        assert_eq!(chosen, preferred);
        assert!(!legacy.exists());
    }
}

#[test]
fn linux_data_dir_ignores_empty_and_relative_xdg() {
    let home = tempfile::tempdir().unwrap();
    let expected = home.path().join(".local/share/iroh-hub");
    for xdg in [None, Some(Path::new("")), Some(Path::new("relative/data"))] {
        assert_eq!(
            linux_default_data_dir(xdg, Some(home.path())).unwrap(),
            expected
        );
    }
}

#[test]
fn linux_data_dir_uses_absolute_xdg() {
    let base = tempfile::tempdir().unwrap();
    assert_eq!(
        linux_default_data_dir(Some(base.path()), None).unwrap(),
        base.path().join("iroh-hub")
    );
}

#[test]
fn linux_data_dir_without_absolute_home_never_uses_cwd() {
    for home in [None, Some(Path::new("")), Some(Path::new("relative/home"))] {
        assert_eq!(
            linux_default_data_dir(None, home).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}

#[test]
fn linux_default_migration_preserves_installed_identity_and_both_vaults() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let expected = install_identity(&legacy, 81, WORDS);
    let vaults = crate::read_vault_records(&legacy).unwrap();
    let chosen = resolve(Some(xdg.path()), None, cwd.path()).unwrap();
    assert_native_migration_choice(&chosen, &legacy, &xdg.path().join("iroh-hub"), "hub.redb");
    assert_identity(&chosen, expected);
    let migrated = crate::read_vault_records(&chosen).unwrap();
    assert_eq!(migrated.len(), vaults.len());
    for original in vaults {
        assert!(
            migrated
                .iter()
                .any(|record| record.encode() == original.encode())
        );
    }
}

#[test]
fn linux_default_migration_replaces_only_an_empty_target_directory() {
    let cwd = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let expected = install_identity(&legacy, 82, WORDS);
    let preferred = home.path().join(".local/share/iroh-hub");
    fs::create_dir_all(&preferred).unwrap();
    let chosen = resolve(None, Some(home.path()), cwd.path()).unwrap();
    assert_native_migration_choice(&chosen, &legacy, &preferred, "hub.redb");
    assert_identity(&chosen, expected);
}

#[test]
fn linux_default_conflict_preserves_both_accounts_and_selects_new_store() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let preferred = xdg.path().join("iroh-hub");
    let old = install_identity(&legacy, 83, WORDS);
    let new = install_identity(&preferred, 84, OTHER_WORDS);
    assert_eq!(
        resolve(Some(xdg.path()), None, cwd.path()).unwrap(),
        preferred
    );
    assert_identity(&legacy, old);
    assert_identity(&preferred, new);
}

#[test]
fn linux_default_conflict_notice_preserves_selected_path_and_both_identities() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let preferred = xdg.path().join("iroh-hub");
    let old = install_identity(&legacy, 101, WORDS);
    let new = install_identity(&preferred, 102, OTHER_WORDS);
    let (chosen, notice) = linux_default_data_dir_with_legacy_notice(
        Some(xdg.path()),
        None,
        Some(cwd.path()),
        |_, _| panic!("a conflict must not rename either store"),
    )
    .unwrap();
    assert_eq!(chosen, preferred);
    assert_eq!(
        notice,
        Some(DataDirNotice::LegacyStoreAlsoPresent {
            legacy_dir: legacy.clone()
        })
    );
    assert_identity(&legacy, old);
    assert_identity(&preferred, new);
}

#[test]
fn linux_default_empty_legacy_has_no_notice_and_does_not_move_anything() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    fs::create_dir(cwd.path().join(".hub-data")).unwrap();
    let (chosen, notice) = linux_default_data_dir_with_legacy_notice(
        Some(xdg.path()),
        None,
        Some(cwd.path()),
        |_, _| panic!("an empty directory is not an old store"),
    )
    .unwrap();
    assert_eq!(chosen, xdg.path().join("iroh-hub"));
    assert_eq!(notice, None);
    assert!(!chosen.exists());
}

#[test]
fn explicit_resolver_with_notice_is_silent_and_keeps_the_existing_identity() {
    let root = tempfile::tempdir().unwrap();
    let expected = install_identity(root.path(), 103, WORDS);
    let resolved = DataDir::resolve_with_notice(Some(root.path())).unwrap();
    assert_eq!(
        resolved.data_dir.path(),
        fs::canonicalize(root.path()).unwrap()
    );
    assert_eq!(resolved.notice, None);
    assert_identity(root.path(), expected);
}

#[test]
fn linux_default_notice_retains_the_race_winner_without_overwriting_legacy() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let old = install_identity(&legacy, 104, WORDS);
    let preferred = xdg.path().join("iroh-hub");
    let mut fresh = None;
    let (chosen, notice) = linux_default_data_dir_with_legacy_notice(
        Some(xdg.path()),
        None,
        Some(cwd.path()),
        |_, to| {
            fresh = Some(install_identity(to, 105, OTHER_WORDS));
            Err(io::Error::from(io::ErrorKind::AlreadyExists))
        },
    )
    .unwrap();
    assert_eq!(chosen, preferred);
    assert_eq!(
        notice,
        Some(DataDirNotice::LegacyStoreAlsoPresent {
            legacy_dir: legacy.clone()
        })
    );
    assert_identity(&legacy, old);
    assert_identity(&preferred, fresh.unwrap());
}

#[test]
fn linux_default_rename_failure_opens_the_installed_identity_in_place() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let expected = install_identity(&legacy, 85, WORDS);
    let chosen =
        linux_default_data_dir_with_legacy(Some(xdg.path()), None, Some(cwd.path()), |_, _| {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        })
        .unwrap();
    assert_eq!(chosen, legacy);
    assert!(!xdg.path().join("iroh-hub").exists());
    assert_identity(&chosen, expected);
}

#[test]
fn linux_default_blocked_parent_keeps_old_store_and_unrelated_file() {
    let cwd = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let expected = install_identity(&legacy, 86, WORDS);
    let blocked = base.path().join("blocked");
    fs::write(&blocked, b"keep").unwrap();
    assert_eq!(resolve(Some(&blocked), None, cwd.path()).unwrap(), legacy);
    assert_eq!(fs::read(&blocked).unwrap(), b"keep");
    assert_identity(&legacy, expected);
}

#[test]
fn linux_default_missing_or_relative_home_reopens_existing_account() {
    let cwd = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let expected = install_identity(&legacy, 87, WORDS);
    for home in [None, Some(Path::new("")), Some(Path::new("relative/home"))] {
        assert_eq!(resolve(None, home, cwd.path()).unwrap(), legacy);
        assert_identity(&legacy, expected);
    }
}

/// R04: a running build holds the legacy store (it could not be moved, or a
/// move is in progress). A second launch resolves that same path, so the
/// single-instance handoff finds the running window instead of failing with
/// `DataDirLocked`; nothing is moved.
#[test]
fn linux_default_running_build_resolves_its_store_in_place_for_handoff() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let store = Store::open(Some(&legacy)).unwrap();
    assert_eq!(resolve(Some(xdg.path()), None, cwd.path()).unwrap(), legacy);
    assert!(legacy.join("hub.redb").exists());
    assert!(!xdg.path().join("iroh-hub").exists());
    drop(store);
}

#[test]
fn linux_default_preserves_partial_identity_vault_and_pending_state() {
    for name in [
        "vault",
        "identity.current",
        "identity-init.pending",
        "paired-identity.pending",
        "pairing-attempt.current",
    ] {
        let cwd = tempfile::tempdir().unwrap();
        let xdg = tempfile::tempdir().unwrap();
        let legacy = cwd.path().join(".hub-data");
        fs::create_dir_all(&legacy).unwrap();
        if name == "vault" {
            fs::create_dir(legacy.join(name)).unwrap();
            fs::write(legacy.join(name).join("recovery.vault"), b"owned state").unwrap();
        } else {
            fs::write(legacy.join(name), b"owned state").unwrap();
        }
        let chosen = resolve(Some(xdg.path()), None, cwd.path()).unwrap();
        assert!(chosen.join(name).exists());
        assert_native_migration_choice(&chosen, &legacy, &xdg.path().join("iroh-hub"), name);
    }
}

#[test]
fn linux_default_metadata_error_never_creates_a_fresh_store() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    fs::write(cwd.path().join(".hub-data"), b"not a directory").unwrap();
    assert!(resolve(Some(xdg.path()), None, cwd.path()).is_err());
    assert!(!xdg.path().join("iroh-hub").exists());
}

#[test]
fn linux_default_fresh_choice_creates_nothing_until_store_open() {
    let cwd = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let chosen = resolve(None, Some(home.path()), cwd.path()).unwrap();
    assert_eq!(chosen, home.path().join(".local/share/iroh-hub"));
    assert!(!chosen.exists());
    assert!(!cwd.path().join(".hub-data").exists());
}

#[test]
fn linux_default_nonempty_target_is_never_replaced() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let expected = install_identity(&legacy, 88, WORDS);
    let preferred = xdg.path().join("iroh-hub");
    fs::create_dir(&preferred).unwrap();
    fs::write(preferred.join("unrelated.txt"), b"keep").unwrap();
    assert_eq!(resolve(Some(xdg.path()), None, cwd.path()).unwrap(), legacy);
    assert_eq!(fs::read(preferred.join("unrelated.txt")).unwrap(), b"keep");
    assert_identity(&legacy, expected);
}

#[test]
fn linux_default_store_created_during_rename_wins_without_overwriting_old_account() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let old = install_identity(&legacy, 89, WORDS);
    let preferred = xdg.path().join("iroh-hub");
    let mut new = None;
    let chosen =
        linux_default_data_dir_with_legacy(Some(xdg.path()), None, Some(cwd.path()), |_, to| {
            new = Some(install_identity(to, 90, OTHER_WORDS));
            Err(io::Error::from(io::ErrorKind::AlreadyExists))
        })
        .unwrap();
    assert_eq!(chosen, preferred);
    assert_identity(&legacy, old);
    assert_identity(&preferred, new.unwrap());
}

#[test]
fn explicit_store_override_does_not_migrate_the_legacy_default() {
    let cwd = tempfile::tempdir().unwrap();
    let explicit = tempfile::tempdir().unwrap();
    let legacy = cwd.path().join(".hub-data");
    let expected = install_identity(&legacy, 91, WORDS);
    let store = Store::open(Some(explicit.path())).unwrap();
    assert_eq!(store.data_dir(), fs::canonicalize(explicit.path()).unwrap());
    assert_eq!(store.local_identity().unwrap(), None);
    drop(store);
    assert_identity(&legacy, expected);
}

#[cfg(unix)]
#[test]
fn linux_default_keeps_a_linked_legacy_store_in_place() {
    let cwd = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let actual = tempfile::tempdir().unwrap();
    let expected = install_identity(actual.path(), 92, WORDS);
    let legacy = cwd.path().join(".hub-data");
    std::os::unix::fs::symlink(actual.path(), &legacy).unwrap();
    assert_eq!(resolve(Some(xdg.path()), None, cwd.path()).unwrap(), legacy);
    assert!(
        fs::symlink_metadata(&legacy)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(!xdg.path().join("iroh-hub").exists());
    assert_identity(&legacy, expected);
}
