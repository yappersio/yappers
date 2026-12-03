use hub_core::{
    codec::encode_canonical_body,
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, IrohEndpointId, ManifestId},
    manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_store::{
    MAX_MANIFEST_CANDIDATES_PER_ACCOUNT, MAX_MANIFEST_PAGE_RECORDS, ManifestPutOutcome,
    ManifestRepository, ManifestStoreError, Store,
};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, reduce_governance};
use redb::TableDefinition;

const MANIFEST_STATE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("manifest_state");
const MNEMONIC_A: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const MNEMONIC_B: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

fn manifest(account_id: AccountId, generation: u32) -> DeviceManifest {
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        generation,
        governance_heads: GovernanceRefs::new(Vec::new()).expect("governance heads"),
        active_devices: ActiveDevices::new(Vec::new()).expect("active devices"),
        // Every generation, including multiples of 256, needs a distinct nonzero inbox id.
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).expect("manifest id"),
        id_body,
    }
}

#[test]
fn put_get_and_idempotence_survive_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let validated = validated_manifest(MNEMONIC_A, 1);
    let value = validated.manifest().clone();
    let account_id = value.id_body.account_id;
    let store = Store::open(Some(temp.path())).expect("store");
    let repository = ManifestRepository::new(&store);
    assert_eq!(
        repository.put_trusted(&validated).expect("insert"),
        ManifestPutOutcome::Inserted
    );
    assert_eq!(
        repository.put_trusted(&validated).expect("idempotent put"),
        ManifestPutOutcome::AlreadyPresent
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        ManifestRepository::new(&reopened)
            .get_trusted(account_id, value.manifest_id)
            .expect("get"),
        Some(value)
    );
}

#[test]
fn candidate_removal_cannot_touch_same_key_in_trusted_store() {
    let temp = tempfile::tempdir().expect("tempdir");
    let validated = validated_manifest(MNEMONIC_A, 2);
    let value = validated.manifest().clone();
    let account_id = value.id_body.account_id;
    let store = Store::open(Some(temp.path())).expect("store");
    let repository = store.manifests();
    repository
        .put_trusted(&validated)
        .expect("put trusted manifest");

    assert!(
        !repository
            .remove_candidate(account_id, value.manifest_id)
            .expect("missing candidate")
    );
    assert_eq!(
        repository
            .get_trusted(account_id, value.manifest_id)
            .expect("trusted get"),
        Some(value.clone())
    );
    repository
        .put_candidate(&value)
        .expect("put candidate with same key");

    assert!(
        repository
            .remove_candidate(account_id, value.manifest_id)
            .expect("remove candidate")
    );
    assert!(
        !repository
            .remove_candidate(account_id, value.manifest_id)
            .unwrap()
    );
    assert!(
        repository
            .get_candidate(account_id, value.manifest_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        repository
            .get_trusted(account_id, value.manifest_id)
            .expect("trusted survives"),
        Some(value)
    );
}

#[test]
fn candidate_global_revision_survives_empty_state_and_prevents_aba() {
    let temp = tempfile::tempdir().unwrap();
    let account_id = AccountId::from_bytes([42; 32]);
    let candidate = manifest(account_id, 1);
    let store = Store::open(Some(temp.path())).unwrap();
    let repository = store.manifests();

    repository.put_candidate(&candidate).unwrap();
    assert_eq!(
        candidate_state(&store),
        (1, 1, persisted_value(&candidate).len() as u64)
    );
    assert!(
        repository
            .remove_candidate(account_id, candidate.manifest_id)
            .unwrap()
    );
    assert_eq!(candidate_state(&store), (2, 0, 0));
    repository.put_candidate(&candidate).unwrap();
    assert_eq!(candidate_state(&store).0, 3);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(candidate_state(&reopened).0, 3);
    assert_eq!(
        reopened
            .manifests()
            .get_candidate(account_id, candidate.manifest_id)
            .unwrap(),
        Some(candidate)
    );
}

#[test]
fn candidate_promotion_is_atomic_idempotent_and_durable() {
    let temp = tempfile::tempdir().expect("tempdir");
    let validated = validated_manifest(MNEMONIC_A, 8);
    let value = validated.manifest().clone();
    let account_id = value.id_body.account_id;
    let expected_bytes = persisted_value(&value).len();
    let store = Store::open(Some(temp.path())).expect("store");
    let repository = store.manifests();
    let start = repository.trusted_usage(account_id).expect("start usage");
    assert_eq!(start.records, 0);
    assert_eq!(start.stored_bytes, 0);
    repository.put_candidate(&value).expect("candidate insert");
    assert_eq!(repository.trusted_usage(account_id).unwrap(), start);

    assert_eq!(
        repository.promote_candidate(&validated).expect("promotion"),
        ManifestPutOutcome::Inserted
    );
    let promoted = repository
        .trusted_usage(account_id)
        .expect("promoted usage");
    assert_eq!(promoted.records, 1);
    assert_eq!(promoted.stored_bytes, expected_bytes);
    assert!(promoted > start);
    assert!(
        repository
            .get_candidate(account_id, value.manifest_id)
            .expect("candidate removed")
            .is_none()
    );
    assert_eq!(candidate_state(&store), (2, 0, 0));
    assert_eq!(
        repository
            .promote_candidate(&validated)
            .expect("idempotent promotion"),
        ManifestPutOutcome::AlreadyPresent
    );
    assert_eq!(repository.trusted_usage(account_id).unwrap(), promoted);
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let repository = reopened.manifests();
    assert_eq!(candidate_state(&reopened), (2, 0, 0));
    assert_eq!(
        repository
            .get_trusted(account_id, value.manifest_id)
            .expect("trusted after restart"),
        Some(value)
    );
    assert_eq!(repository.trusted_usage(account_id).unwrap(), promoted);
}

#[test]
fn promotion_without_candidate_inserts_trusted_manifest() {
    let temp = tempfile::tempdir().expect("tempdir");
    let validated = validated_manifest(MNEMONIC_B, 9);
    let value = validated.manifest().clone();
    let account_id = value.id_body.account_id;
    let store = Store::open(Some(temp.path())).expect("store");
    let repository = store.manifests();

    assert_eq!(
        repository
            .promote_candidate(&validated)
            .expect("candidate-absent promotion"),
        ManifestPutOutcome::Inserted
    );
    assert_eq!(
        repository
            .get_trusted(account_id, value.manifest_id)
            .expect("trusted get"),
        Some(value)
    );
}

/// The store-wide flood gate: once the store holds 200,000 trusted manifests, a stranger's
/// manifest is not stored, while the user's own account still is. A stranger flood therefore
/// cannot fill the disk, and it never costs the user's own manifests.
#[test]
fn a_full_store_refuses_a_strangers_manifest_but_never_the_local_accounts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (own, own_authorization) = validated_manifest_with_governance(MNEMONIC_A, 12);
    let stranger = validated_manifest(MNEMONIC_B, 13);
    let store = Store::open(Some(temp.path())).expect("store");
    store
        .governance()
        .merge_closure(
            std::slice::from_ref(&own_authorization),
            &[own_authorization.unsigned.governance_op_id],
        )
        .expect("local account governance");
    let database_path = store.database_path();
    drop(store);
    let database = hub_store::open_database_file(&database_path, false).expect("raw database");
    let write = database.begin_write().expect("write");
    {
        let value = manifest_state_value(200_000, 200_000 * 600);
        let mut state = write.open_table(MANIFEST_STATE).expect("manifest state");
        state
            .insert(b"global".as_slice(), value.as_slice())
            .expect("global manifest state");
    }
    write.commit().expect("commit fixture");
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert!(matches!(
        reopened.manifests().put_trusted(&stranger),
        Err(ManifestStoreError::ManifestQuotaExceeded)
    ));
    assert_eq!(
        reopened
            .manifests()
            .put_trusted(&own)
            .expect("own manifest"),
        ManifestPutOutcome::Inserted
    );
}

/// Never-brick L5: the per-account count used to stop at 4,096 manifests, about 1,365 pair and
/// remove cycles of one account, after which that account's next device could not be trusted.
/// The local account holding twice that many still takes its next manifest.
#[test]
fn an_account_past_twice_the_old_manifest_count_still_takes_its_next_manifest() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (validated, authorization) = validated_manifest_with_governance(MNEMONIC_A, 11);
    let value = validated.manifest().clone();
    let account_id = value.id_body.account_id;
    let store = Store::open(Some(temp.path())).expect("store");
    store
        .governance()
        .merge_closure(
            std::slice::from_ref(&authorization),
            &[authorization.unsigned.governance_op_id],
        )
        .expect("local account governance");
    let database_path = store.database_path();
    drop(store);
    let old_cap = 4_096_usize;
    let database = hub_store::open_database_file(&database_path, false).expect("raw database");
    let write = database.begin_write().expect("write");
    insert_manifest_state(&write, account_id, 2 * old_cap + 1, (2 * old_cap + 1) * 600);
    write.commit().expect("commit fixture");
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        reopened
            .manifests()
            .put_trusted(&validated)
            .expect("trusted"),
        ManifestPutOutcome::Inserted
    );
    assert!(
        reopened
            .manifests()
            .get_trusted(account_id, value.manifest_id)
            .expect("read")
            .is_some()
    );
}

#[test]
fn failed_promotion_keeps_candidate_and_trusted_store_unchanged() {
    let temp = tempfile::tempdir().expect("tempdir");
    let validated = validated_manifest(MNEMONIC_A, 10);
    let value = validated.manifest().clone();
    let account_id = value.id_body.account_id;
    let store = Store::open(Some(temp.path())).expect("store");
    store.manifests().put_candidate(&value).expect("candidate");
    let database_path = store.database_path();
    drop(store);

    // The per-account count is the reachability ceiling (never-brick L5): a fixture states it
    // through the usage row instead of materializing a million manifests.
    let database = hub_store::open_database_file(&database_path, false).expect("raw database");
    let write = database.begin_write().expect("write");
    insert_manifest_state(
        &write,
        account_id,
        hub_store::MAX_MANIFESTS_PER_ACCOUNT,
        hub_store::MAX_MANIFESTS_PER_ACCOUNT * 64,
    );
    write.commit().expect("commit quota fixture");
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let repository = reopened.manifests();
    let before = repository.trusted_usage(account_id).expect("before usage");
    assert!(matches!(
        repository.promote_candidate(&validated),
        Err(ManifestStoreError::ManifestQuotaExceeded)
    ));
    assert_eq!(repository.trusted_usage(account_id).unwrap(), before);
    assert!(
        repository
            .get_trusted(account_id, value.manifest_id)
            .expect("trusted absent")
            .is_none()
    );
    assert_eq!(
        repository
            .get_candidate(account_id, value.manifest_id)
            .expect("candidate retained"),
        Some(value)
    );
}

#[test]
fn candidate_flood_cannot_consume_trusted_capacity() {
    let temp = tempfile::tempdir().expect("tempdir");
    let validated = validated_manifest(MNEMONIC_A, 3);
    let trusted = validated.manifest().clone();
    let account_id = trusted.id_body.account_id;
    let store = Store::open(Some(temp.path())).expect("store");
    let repository = store.manifests();
    for generation in 1..=MAX_MANIFEST_CANDIDATES_PER_ACCOUNT as u32 {
        repository
            .put_candidate(&manifest(account_id, generation))
            .expect("candidate within quota");
    }
    let overflow = manifest(account_id, MAX_MANIFEST_CANDIDATES_PER_ACCOUNT as u32 + 1);
    assert!(matches!(
        repository.put_candidate(&overflow),
        Err(ManifestStoreError::CandidateQuotaExceeded)
    ));
    let first = repository
        .list_candidate_page(account_id, None, MAX_MANIFEST_PAGE_RECORDS)
        .expect("first candidate page");
    assert_eq!(first.manifests.len(), MAX_MANIFEST_PAGE_RECORDS);
    let second = repository
        .list_candidate_page(
            account_id,
            first.next_manifest_id,
            MAX_MANIFEST_PAGE_RECORDS,
        )
        .expect("second candidate page");
    assert_eq!(
        first.manifests.len() + second.manifests.len(),
        MAX_MANIFEST_CANDIDATES_PER_ACCOUNT
    );
    assert_eq!(second.next_manifest_id, None);

    assert_eq!(
        repository
            .put_trusted(&validated)
            .expect("trusted capacity remains isolated"),
        ManifestPutOutcome::Inserted
    );
    assert!(
        repository
            .get_candidate(account_id, overflow.manifest_id)
            .expect("candidate lookup")
            .is_none()
    );
    assert_eq!(
        repository
            .get_trusted(account_id, trusted.manifest_id)
            .expect("trusted lookup"),
        Some(trusted)
    );
}

#[test]
fn pagination_is_stable_and_account_scoped() {
    let temp = tempfile::tempdir().expect("tempdir");
    let validated_a = validated_manifest(MNEMONIC_A, 4);
    let validated_b = validated_manifest(MNEMONIC_A, 5);
    let validated_foreign = validated_manifest(MNEMONIC_B, 6);
    let account_a = validated_a.manifest().id_body.account_id;
    let account_b = validated_foreign.manifest().id_body.account_id;
    let mut expected = [
        validated_a.manifest().clone(),
        validated_b.manifest().clone(),
    ];
    expected.sort_unstable_by_key(|value| value.manifest_id);
    let foreign = validated_foreign.manifest().clone();
    let store = Store::open(Some(temp.path())).expect("store");
    ManifestRepository::new(&store)
        .put_trusted(&validated_b)
        .expect("account manifest b");
    ManifestRepository::new(&store)
        .put_trusted(&validated_foreign)
        .expect("foreign");
    ManifestRepository::new(&store)
        .put_trusted(&validated_a)
        .expect("account manifest a");
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let repository = ManifestRepository::new(&reopened);
    let first = repository
        .list_trusted_page(account_a, None, 1)
        .expect("first page");
    assert_eq!(first.manifests, vec![expected[0].clone()]);
    let cursor = first.next_manifest_id.expect("continuation");
    let second = repository
        .list_trusted_page(account_a, Some(cursor), 1)
        .expect("second page");
    assert_eq!(second.manifests, vec![expected[1].clone()]);
    assert_eq!(second.next_manifest_id, None);
    assert_eq!(
        repository
            .list_trusted_page(account_b, None, 2)
            .expect("foreign page")
            .manifests,
        vec![foreign]
    );
    assert!(
        repository
            .get_trusted(account_a, ManifestId::from_bytes([9; 32]))
            .expect("missing")
            .is_none()
    );
}

#[test]
fn invalid_manifest_and_page_bounds_are_typed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account_id = AccountId::from_bytes([4; 32]);
    let store = Store::open(Some(temp.path())).expect("store");
    let repository = ManifestRepository::new(&store);
    let mut invalid = manifest(account_id, 1);
    invalid.manifest_id = ManifestId::from_bytes([0xff; 32]);
    assert!(matches!(
        repository.put_candidate(&invalid),
        Err(ManifestStoreError::InvalidManifest)
    ));
    assert!(matches!(
        repository.list_trusted_page(account_id, None, 0),
        Err(ManifestStoreError::InvalidPageRequest)
    ));
    assert!(matches!(
        repository.list_trusted_page(account_id, None, MAX_MANIFEST_PAGE_RECORDS + 1),
        Err(ManifestStoreError::InvalidPageRequest)
    ));
}

fn insert_manifest_state(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    records: usize,
    stored_bytes: usize,
) {
    let value = manifest_state_value(records as u64, stored_bytes as u64);
    let mut state = write.open_table(MANIFEST_STATE).expect("manifest state");
    state
        .insert(account_id.as_bytes().as_slice(), value.as_slice())
        .expect("account manifest state");
    state
        .insert(b"global".as_slice(), value.as_slice())
        .expect("global manifest state");
}

fn manifest_state_value(records: u64, stored_bytes: u64) -> Vec<u8> {
    let mut value = Vec::with_capacity(58);
    value.extend_from_slice(&1_u16.to_be_bytes());
    value.extend_from_slice(&1_u64.to_be_bytes());
    value.extend_from_slice(&records.to_be_bytes());
    value.extend_from_slice(&stored_bytes.to_be_bytes());
    value
}

fn candidate_state(store: &Store) -> (u64, u64, u64) {
    let usage = store.manifests().candidate_usage().unwrap();
    (usage.revision, usage.records, usage.stored_bytes)
}

fn persisted_value(manifest: &DeviceManifest) -> Vec<u8> {
    let canonical = encode_canonical_body(manifest).expect("canonical");
    let mut encoded = Vec::with_capacity(6 + canonical.len());
    encoded.extend_from_slice(&1_u16.to_be_bytes());
    encoded.extend_from_slice(&(canonical.len() as u32).to_be_bytes());
    encoded.extend_from_slice(&canonical);
    encoded
}

fn validated_manifest(mnemonic: &str, marker: u8) -> ValidatedManifest {
    validated_manifest_with_governance(mnemonic, marker).0
}

fn validated_manifest_with_governance(
    mnemonic: &str,
    marker: u8,
) -> (ValidatedManifest, GovernanceEnvelope) {
    let root: RootSigningKey = AccountMnemonic::import(mnemonic)
        .expect("mnemonic")
        .derive_root_signing_key()
        .expect("root");
    let device = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [
                [marker; 32],
                [marker.wrapping_add(50); 32],
                [marker.wrapping_add(100); 32],
            ],
            index: 0,
        },
    )
    .expect("device");
    let operation: GovernanceEnvelope = root
        .authorize_device(
            &device,
            IrohEndpointId::from_bytes([marker.wrapping_add(150); 32]),
            GovernanceRefs::new(Vec::new()).expect("parents"),
            0,
        )
        .expect("authorize device");
    let manifest = reduce_governance(root.account_id(), std::slice::from_ref(&operation))
        .expect("governance reduction")
        .manifest
        .expect("derived manifest");
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, std::slice::from_ref(&operation))
        .expect("validated manifest");
    (
        catalog
            .validated_manifest(manifest.manifest_id)
            .expect("opaque capability"),
        operation,
    )
}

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
