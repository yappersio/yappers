use hub_crypto::{EntropyError, EntropySource, VaultPassword, VaultRecordKind};
use hub_store::{AccountViewCheckpointStoreError, Store, VaultKey};
use hub_viewbase::validate_complete_governance;

use super::*;
use crate::account_view_publication::VIEW_PUBLICATION_ATTEMPTS;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn password_account_creation_installs_exact_device_and_endpoint() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("account-init-test");
    let outcome = app
        .create_account_with_entropy(
            InitialVaultProtector::Password(&password),
            &mut PatternEntropy(1),
        )
        .unwrap();
    assert!(outcome.is_ready());
    let account = outcome.account();
    assert!(!account.has_backup_words());

    let identity = account.identity();
    assert!(app.account_backup_pending(identity.account_id()).unwrap());
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(identity.account_id(), VaultRecordKind::Root),
            &password,
            1,
        )
        .unwrap();
    assert_eq!(root.root().account_id(), identity.account_id());
    let device = app
        .store()
        .vault()
        .unlock_device_password(
            VaultKey::new(identity.account_id(), VaultRecordKind::Device),
            &password,
            1,
        )
        .unwrap();
    assert_eq!(device.device().device_id(), identity.device_id());
    assert_eq!(device.device().generation(), identity.device_generation());
    assert_eq!(
        endpoint_id(device.iroh_endpoint_secret()),
        identity.iroh_endpoint_id()
    );
    drop(root);
    drop(device);
    drop(outcome);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(reopened.activate_local_account().unwrap(), Some(identity));
}

#[cfg(windows)]
#[test]
fn seeded_fresh_account_uses_windows_vault_without_reexporting_words() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let expected = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
        .account_id();
    let outcome = app
        .create_seeded_account_with_entropy(
            MNEMONIC,
            InitialVaultProtector::WindowsUser,
            &mut PatternEntropy(31),
        )
        .unwrap();
    assert!(outcome.is_ready());
    let identity = outcome.account().identity();
    assert_eq!(identity.account_id(), expected);
    assert!(!outcome.account().has_backup_words());

    let root = app
        .store()
        .vault()
        .unlock_root_windows(VaultKey::new(expected, VaultRecordKind::Root))
        .unwrap();
    assert_eq!(&*root.backup_words(), MNEMONIC);
    let device = app
        .store()
        .vault()
        .unlock_device_windows(VaultKey::new(expected, VaultRecordKind::Device))
        .unwrap();
    assert_eq!(
        endpoint_id(device.iroh_endpoint_secret()),
        identity.iroh_endpoint_id()
    );
}

#[test]
fn activate_account_retries_transient_candidate_changed_below_retry_limit() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("activation-retry-below-limit");
    let outcome = app
        .create_account_with_entropy(
            InitialVaultProtector::Password(&password),
            &mut PatternEntropy(101),
        )
        .unwrap();
    let identity = outcome.account().identity();
    let account_id = identity.account_id();

    // A concurrent account-view writer that loses the compare-and-swap race
    // `VIEW_PUBLICATION_ATTEMPTS - 1` times in a row is still
    // transient: the bounded retry in `rebuild_account_view_with_candidate_retry`
    // must absorb it and activation must still succeed.
    let _forced = force_activation_candidate_changed(account_id, VIEW_PUBLICATION_ATTEMPTS - 1);
    assert_eq!(app.activate_local_account().unwrap(), Some(identity));
}

#[test]
fn activate_account_fails_typed_after_candidate_changed_retry_limit() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("activation-retry-exhausted");
    let outcome = app
        .create_account_with_entropy(
            InitialVaultProtector::Password(&password),
            &mut PatternEntropy(111),
        )
        .unwrap();
    let account_id = outcome.account().identity().account_id();

    // A conflict that persists for every bounded attempt is no longer
    // transient and must still surface as a typed error, not loop forever or
    // panic.
    let _forced = force_activation_candidate_changed(account_id, VIEW_PUBLICATION_ATTEMPTS);
    let error = app.activate_local_account().unwrap_err();
    assert!(matches!(
        error,
        LocalAccountActivationError::View(ref boxed)
            if matches!(
                boxed.as_ref(),
                RebuildAccountViewError::Store(AccountViewCheckpointStoreError::CandidateChanged)
            )
    ));
}

#[test]
fn existing_identity_rejects_second_account_initialization() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("account-init-conflict");
    app.create_seeded_account_with_entropy(
        MNEMONIC,
        InitialVaultProtector::Password(&password),
        &mut PatternEntropy(61),
    )
    .unwrap();
    let error = app
        .create_account_with_entropy(
            InitialVaultProtector::Password(&password),
            &mut PatternEntropy(81),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        AccountInitializationError::Store(StoreError::IdentityInitConflict)
    ));
}

#[test]
fn independent_same_seed_starts_form_distinct_devices_on_one_convergent_genesis() {
    let first_directory = tempfile::tempdir().unwrap();
    let second_directory = tempfile::tempdir().unwrap();
    let first = HubApp::open(Some(first_directory.path())).unwrap();
    let second = HubApp::open(Some(second_directory.path())).unwrap();
    let password = VaultPassword::new("same-seed-genesis");

    let first_identity = first
        .create_seeded_account_with_entropy(
            MNEMONIC,
            InitialVaultProtector::Password(&password),
            &mut PatternEntropy(11),
        )
        .unwrap()
        .account()
        .identity();
    let second_identity = second
        .create_seeded_account_with_entropy(
            MNEMONIC,
            InitialVaultProtector::Password(&password),
            &mut PatternEntropy(91),
        )
        .unwrap()
        .account()
        .identity();

    assert_eq!(first_identity.account_id(), second_identity.account_id());
    assert_ne!(first_identity.device_id(), second_identity.device_id());
    assert_ne!(
        first_identity.iroh_endpoint_id(),
        second_identity.iroh_endpoint_id()
    );

    let account_id = first_identity.account_id();
    let first_page = first
        .store()
        .governance()
        .load_page(account_id, None, 2)
        .unwrap();
    let second_page = second
        .store()
        .governance()
        .load_page(account_id, None, 2)
        .unwrap();
    let operations = [
        first_page.operations[0].clone(),
        second_page.operations[0].clone(),
    ];
    let complete = validate_complete_governance(account_id, &operations).unwrap();
    let manifest = complete.authority_snapshot().unwrap();

    assert_eq!(
        manifest.manifest().id_body.mailbox_inbox_id,
        AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_recovery_material()
            .unwrap()
            .mailbox_inbox_id()
    );
    let active = manifest.manifest().id_body.active_devices.as_slice();
    assert_eq!(active.len(), 2);
    assert!(active.iter().any(|entry| {
        entry.device_id == first_identity.device_id()
            && entry.iroh_endpoint_id == first_identity.iroh_endpoint_id()
    }));
    assert!(active.iter().any(|entry| {
        entry.device_id == second_identity.device_id()
            && entry.iroh_endpoint_id == second_identity.iroh_endpoint_id()
    }));

    let merge_directory = tempfile::tempdir().unwrap();
    let merge_store = Store::open(Some(merge_directory.path())).unwrap();
    merge_store
        .governance()
        .merge_closure(&operations, &complete.reduction().governance_heads)
        .unwrap();
    assert_eq!(
        merge_store.governance().frontier(account_id).unwrap(),
        complete.reduction().governance_heads
    );
}
