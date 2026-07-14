use hub_core::{
    domain::{ProfileDisplayName, ProfileText},
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    profile_card::ProfileCardUnsigned,
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, CryptographicallyVerifiedProfileCard, DeviceKeyBundle, EntropyError,
    EntropySource, RootSigningKey, verify_profile_card,
};
use hub_store::{ProfileCachePutOutcome, ProfileCacheStoreError, Store, StoreError};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, reduce_governance};
use redb::{ReadableTable, TableDefinition};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    governance: RootGovernanceEnvelope,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = device(10);
        let governance = root
            .authorize_device(
                &device,
                binding(root.account_id(), &device, 40),
                MailboxInboxId::from_bytes([30; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        Self {
            root,
            device,
            governance,
        }
    }

    fn profile(
        &self,
        revision: u64,
        display_name: &str,
        issued_at_ms: u64,
    ) -> (ValidatedManifest, CryptographicallyVerifiedProfileCard) {
        let operations = [self.governance.clone()];
        let manifest = reduce_governance(self.root.account_id(), &operations)
            .unwrap()
            .manifest
            .unwrap();
        let card = self
            .device
            .sign_profile_card(ProfileCardUnsigned {
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                profile_revision: revision,
                display_name: ProfileDisplayName::new(display_name.to_owned()).unwrap(),
                about: Some(ProfileText::new("math and machines".to_owned()).unwrap()),
                status: None,
                small_avatar: None,
                issued_at_ms,
            })
            .unwrap();
        let verified = verify_profile_card(&card, &manifest).unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        let validated = catalog.validated_manifest(manifest.manifest_id).unwrap();
        (validated, verified)
    }
}

#[test]
fn signed_profile_cache_survives_restart_and_searches_normalized_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let (manifest, profile) = fixture.profile(1, "Ａda   Lovelace", 100);
    let account_id = fixture.root.account_id();

    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        store
            .profile_cache()
            .put(account_id, &manifest, &profile, 200)
            .unwrap(),
        ProfileCachePutOutcome::Inserted
    );
    let results = store
        .profile_cache()
        .search(account_id, "ada l", 50)
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].card(), profile.card());
    assert_eq!(results[0].cached_at_ms(), 200);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .profile_cache()
            .get(account_id, account_id)
            .unwrap()
            .unwrap()
            .card(),
        profile.card()
    );
}

#[test]
fn profile_revision_rollback_and_same_revision_conflict_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let account_id = fixture.root.account_id();
    let store = Store::open(Some(temp.path())).unwrap();
    let (manifest, current) = fixture.profile(2, "Ada", 200);
    store
        .profile_cache()
        .put(account_id, &manifest, &current, 300)
        .unwrap();

    let (manifest, same_profile_new_attestation) = fixture.profile(2, "Ada", 999);
    assert_eq!(
        store
            .profile_cache()
            .put(account_id, &manifest, &same_profile_new_attestation, 400)
            .unwrap(),
        ProfileCachePutOutcome::AlreadyPresent
    );

    let (manifest, stale) = fixture.profile(1, "Ada", 300);
    assert!(matches!(
        store
            .profile_cache()
            .put(account_id, &manifest, &stale, 400),
        Err(ProfileCacheStoreError::StaleProfile)
    ));
    let (manifest, conflict) = fixture.profile(2, "Mallory", 300);
    assert!(matches!(
        store
            .profile_cache()
            .put(account_id, &manifest, &conflict, 400),
        Err(ProfileCacheStoreError::ConflictingProfile)
    ));
}

#[test]
fn profile_search_privacy() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let (manifest, profile) = fixture.profile(1, "Ada", 100);
    let store = Store::open(Some(temp.path())).unwrap();
    let unknown_owner = AccountId::from_bytes([99; 32]);

    assert!(matches!(
        store
            .profile_cache()
            .put(unknown_owner, &manifest, &profile, 200,),
        Err(ProfileCacheStoreError::ProfileNotVisible)
    ));
    assert!(
        store
            .profile_cache()
            .search(unknown_owner, "ada", 50)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn restart_rejects_corrupt_profile_search_index() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let account_id = fixture.root.account_id();
    let (manifest, profile) = fixture.profile(1, "Ada", 100);
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .profile_cache()
        .put(account_id, &manifest, &profile, 200)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut index = write
            .open_table(TableDefinition::<&[u8], &[u8]>::new("profile_search_index"))
            .unwrap();
        let key = index
            .iter()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .0
            .value()
            .to_vec();
        index.insert(key.as_slice(), &[2][..]).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt(_))
    ));
}

fn device(marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [
                [marker; 32],
                [marker.wrapping_add(1); 32],
                [marker.wrapping_add(2); 32],
            ],
            index: 0,
        },
    )
    .unwrap()
}

fn binding(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_marker: u8,
) -> hub_core::manifest::TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_marker; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}
