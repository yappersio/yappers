use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    VaultPassword, VaultRecord, VaultRecordKind,
};

use super::*;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const OTHER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn initial_identity_installs_vaults_and_authority_across_restart() {
    let directory = tempfile::tempdir().unwrap();
    let (identity, account_id) = identity(10);
    let operation_id = identity.authorization.unsigned.governance_op_id;
    let manifest_id;
    {
        let store = Store::open(Some(directory.path())).unwrap();
        let manifest = store.install_initial_identity(&identity).unwrap();
        manifest_id = manifest.manifest_id;
        assert!(!directory.path().join(JOURNAL_FILE).exists());
        assert_vaults(&store, account_id);
        assert_eq!(
            store.governance().frontier(account_id).unwrap(),
            vec![operation_id]
        );
        assert_eq!(
            store
                .manifests()
                .get_trusted(account_id, manifest_id)
                .unwrap(),
            Some(manifest.clone())
        );
        let local = store.local_identity().unwrap().unwrap();
        let device = manifest.id_body.active_devices.as_slice().first().unwrap();
        assert_eq!(local.account_id(), account_id);
        assert_eq!(local.device_id(), device.device_id);
        assert_eq!(local.device_generation(), device.device_generation);
        assert_eq!(local.governance_op_id(), operation_id);
        assert_eq!(local.manifest_id(), manifest_id);
        assert_eq!(
            local.iroh_endpoint_id(),
            device.transport_binding.unsigned.iroh_endpoint_id
        );
    }
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_vaults(&reopened, account_id);
    assert_eq!(
        reopened.governance().frontier(account_id).unwrap(),
        vec![operation_id]
    );
    assert!(
        reopened
            .manifests()
            .get_trusted(account_id, manifest_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reopened.local_identity().unwrap().unwrap().manifest_id(),
        manifest_id
    );
}

#[test]
fn restart_recovers_after_only_root_vault_was_published() {
    let directory = tempfile::tempdir().unwrap();
    let (identity, account_id) = identity(30);
    let operation_id = identity.authorization.unsigned.governance_op_id;
    {
        let store = Store::open(Some(directory.path())).unwrap();
        stage_journal(store.data_dir(), &encode_journal(&identity).unwrap()).unwrap();
        ensure_vault(&store, &identity.root_vault).unwrap();
        assert!(
            store
                .vault()
                .load(VaultKey::new(account_id, VaultRecordKind::Device))
                .is_err()
        );
    }
    let recovered = Store::open(Some(directory.path())).unwrap();
    assert!(!directory.path().join(JOURNAL_FILE).exists());
    assert_vaults(&recovered, account_id);
    assert_eq!(
        recovered.governance().frontier(account_id).unwrap(),
        vec![operation_id]
    );
}

#[test]
fn conflicting_initial_identity_fails_before_writing_journal() {
    let directory = tempfile::tempdir().unwrap();
    let (first, account_id) = identity(50);
    let (second, second_account) = identity(70);
    assert_eq!(second_account, account_id);
    let store = Store::open(Some(directory.path())).unwrap();
    store.install_initial_identity(&first).unwrap();
    assert!(matches!(
        store.install_initial_identity(&second),
        Err(StoreError::IdentityInitConflict)
    ));
    assert!(!directory.path().join(JOURNAL_FILE).exists());
}

#[test]
fn initialized_data_directory_rejects_a_different_account() {
    let directory = tempfile::tempdir().unwrap();
    let (first, first_account) = identity(72);
    let (second, second_account) = identity_with_mnemonic(82, OTHER_MNEMONIC);
    assert_ne!(first_account, second_account);
    let store = Store::open(Some(directory.path())).unwrap();
    store.install_initial_identity(&first).unwrap();
    assert!(matches!(
        store.install_initial_identity(&second),
        Err(StoreError::IdentityInitConflict)
    ));
    assert_eq!(
        store.local_identity().unwrap().unwrap().account_id(),
        first_account
    );
    assert!(!directory.path().join(JOURNAL_FILE).exists());
}

#[test]
fn corrupted_local_identity_marker_blocks_restart() {
    let directory = tempfile::tempdir().unwrap();
    let (identity, _) = identity(84);
    {
        let store = Store::open(Some(directory.path())).unwrap();
        store.install_initial_identity(&identity).unwrap();
    }
    let path = directory.path().join(marker::MARKER_FILE);
    let mut encoded = std::fs::read(&path).unwrap();
    let last = encoded.last_mut().unwrap();
    *last ^= 0xff;
    std::fs::write(path, encoded).unwrap();
    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::IdentityInitCorrupt(_))
    ));
}

#[test]
fn missing_local_identity_marker_blocks_account_access_and_reinitialization() {
    let directory = tempfile::tempdir().unwrap();
    let (first, _) = identity(86);
    let (second, _) = identity_with_mnemonic(88, OTHER_MNEMONIC);
    {
        let store = Store::open(Some(directory.path())).unwrap();
        store.install_initial_identity(&first).unwrap();
    }
    std::fs::remove_file(directory.path().join(marker::MARKER_FILE)).unwrap();
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert!(matches!(
        reopened.local_identity(),
        Err(StoreError::IdentityInitCorrupt(
            "local identity marker is missing"
        ))
    ));
    assert!(matches!(
        reopened.install_initial_identity(&second),
        Err(StoreError::IdentityInitConflict)
    ));
    assert!(!directory.path().join(JOURNAL_FILE).exists());
}

#[test]
fn corrupted_pending_journal_blocks_restart_without_partial_authority() {
    let directory = tempfile::tempdir().unwrap();
    let (identity, account_id) = identity(90);
    {
        let store = Store::open(Some(directory.path())).unwrap();
        stage_journal(store.data_dir(), &encode_journal(&identity).unwrap()).unwrap();
        let path = directory.path().join(JOURNAL_FILE);
        let mut encoded = std::fs::read(&path).unwrap();
        let last = encoded.last_mut().unwrap();
        *last ^= 0xff;
        std::fs::write(path, encoded).unwrap();
        assert!(store.governance().frontier(account_id).unwrap().is_empty());
    }
    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::IdentityInitCorrupt(_)) | Err(StoreError::VaultCodec(_))
    ));
}

fn identity(seed: u8) -> (InitialIdentity, AccountId) {
    identity_with_mnemonic(seed, MNEMONIC)
}

fn identity_with_mnemonic(seed: u8, words: &str) -> (InitialIdentity, AccountId) {
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    let account_id = root.account_id();
    let mut entropy = PatternEntropy(seed);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let endpoint_secret = IrohEndpointSecret::from_bytes([seed.wrapping_add(1); 32]);
    let binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([seed.wrapping_add(2); 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let authorization = root
        .authorize_device(
            &device,
            binding,
            MailboxInboxId::from_bytes([seed.wrapping_add(3); 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let password = VaultPassword::new("identity-init-test");
    let root_vault = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
    let device_vault = VaultRecord::seal_device_password(
        account_id,
        &device,
        &endpoint_secret,
        &password,
        &mut entropy,
    )
    .unwrap();
    (
        InitialIdentity::new(root_vault, device_vault, authorization).unwrap(),
        account_id,
    )
}

fn assert_vaults(store: &Store, account_id: AccountId) {
    for kind in [VaultRecordKind::Root, VaultRecordKind::Device] {
        let snapshot = store.vault().load(VaultKey::new(account_id, kind)).unwrap();
        assert_eq!(snapshot.revision(), 1);
        assert_eq!(snapshot.kind(), kind);
        assert_eq!(snapshot.throttle(), UnlockThrottle::default());
    }
}
