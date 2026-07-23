use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses, ManifestIdBody,
        RelayUrls, TransportBinding, TransportBindingUnsigned, derive_manifest_id,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion, X25519PublicKey},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_store::{
    MAX_MANIFEST_CANDIDATES_PER_ACCOUNT, MAX_MANIFEST_PAGE_RECORDS, ManifestPutOutcome,
    ManifestRepository, ManifestStoreError, Store, StoreError,
};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, reduce_governance};
use redb::{ReadableTable, TableDefinition};

const MANIFESTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("manifests");
const MANIFEST_STATE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("manifest_state");
const MANIFEST_CANDIDATE_STATE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("manifest_candidate_state");
const MNEMONIC_A: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const MNEMONIC_B: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

fn manifest(account_id: AccountId, generation: u32) -> DeviceManifest {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation,
        governance_heads: GovernanceRefs::new(Vec::new()).expect("governance heads"),
        active_devices: ActiveDevices::new(Vec::new()).expect("active devices"),
        mailbox_inbox_id: MailboxInboxId::from_bytes([generation as u8; 32]),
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
fn startup_rejects_invalid_candidate_global_state() {
    for corruption in ["missing", "mismatch", "impossible-parity"] {
        let temp = tempfile::tempdir().unwrap();
        let candidate = manifest(AccountId::from_bytes([43; 32]), 1);
        let store = Store::open(Some(temp.path())).unwrap();
        store.manifests().put_candidate(&candidate).unwrap();
        if corruption == "impossible-parity" {
            store
                .manifests()
                .remove_candidate(candidate.id_body.account_id, candidate.manifest_id)
                .unwrap();
        }
        let path = store.database_path();
        drop(store);

        let database = redb::Database::open(&path).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut states = write.open_table(MANIFEST_CANDIDATE_STATE).unwrap();
            match corruption {
                "missing" => {
                    states.remove(b"global".as_slice()).unwrap();
                }
                "mismatch" => {
                    let value =
                        candidate_state_value(2, 2, persisted_value(&candidate).len() as u64);
                    states
                        .insert(b"global".as_slice(), value.as_slice())
                        .unwrap();
                }
                "impossible-parity" => {
                    states.remove(b"global".as_slice()).unwrap();
                    let value = candidate_state_value(1, 0, 0);
                    states
                        .insert(b"global".as_slice(), value.as_slice())
                        .unwrap();
                }
                _ => unreachable!(),
            }
        }
        write.commit().unwrap();
        drop(database);

        let expected = match corruption {
            "impossible-parity" => "manifest candidate state is invalid",
            _ => "manifest candidate state mismatches rows",
        };
        assert!(
            matches!(Store::open(Some(temp.path())), Err(StoreError::Corrupt(message)) if message == expected),
            "{corruption}"
        );
    }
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

    let database = redb::Database::open(&database_path).expect("raw database");
    let write = database.begin_write().expect("write");
    let mut stored_bytes = 0_usize;
    {
        let mut trusted = write.open_table(MANIFESTS).expect("trusted manifests");
        for generation in 1..=hub_store::MAX_MANIFESTS_PER_ACCOUNT as u32 {
            let occupied = manifest(account_id, generation);
            let key = manifest_key(account_id, occupied.manifest_id);
            let encoded = persisted_value(&occupied);
            stored_bytes += encoded.len();
            trusted
                .insert(key.as_slice(), encoded.as_slice())
                .expect("quota fixture");
        }
    }
    insert_manifest_state(
        &write,
        account_id,
        hub_store::MAX_MANIFESTS_PER_ACCOUNT,
        stored_bytes,
    );
    write.commit().expect("commit quota fixture");
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let repository = reopened.manifests();
    let before = repository.trusted_usage(account_id).expect("before usage");
    assert_eq!(before.records, hub_store::MAX_MANIFESTS_PER_ACCOUNT);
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
fn page_byte_budget_returns_continuation_without_losing_rows() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account_id = AccountId::from_bytes([13; 32]);
    let store = Store::open(Some(temp.path())).expect("store");
    let database_path = store.database_path();
    drop(store);

    let mut rows = Vec::new();
    let mut stored_bytes = 0_usize;
    for generation in 1..=MAX_MANIFEST_PAGE_RECORDS as u32 {
        let value = large_manifest(account_id, generation);
        let encoded = persisted_value(&value);
        stored_bytes += encoded.len();
        rows.push((value, encoded));
        if stored_bytes > 17 * 1024 * 1024 {
            break;
        }
    }
    assert!(stored_bytes > 16 * 1024 * 1024);
    assert!(rows.len() <= MAX_MANIFEST_PAGE_RECORDS);

    let database = redb::Database::open(&database_path).expect("raw database");
    let write = database.begin_write().expect("write");
    {
        let mut table = write.open_table(MANIFESTS).expect("manifests");
        for (value, encoded) in &rows {
            let key = manifest_key(account_id, value.manifest_id);
            table
                .insert(key.as_slice(), encoded.as_slice())
                .expect("insert trusted row");
        }
    }
    insert_manifest_state(&write, account_id, rows.len(), stored_bytes);
    write.commit().expect("commit");
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let repository = reopened.manifests();
    let first = repository
        .list_trusted_page(account_id, None, MAX_MANIFEST_PAGE_RECORDS)
        .expect("first byte-bounded page");
    assert!(!first.manifests.is_empty());
    assert!(first.manifests.len() < rows.len());
    let cursor = first.next_manifest_id.expect("byte continuation");
    let second = repository
        .list_trusted_page(account_id, Some(cursor), MAX_MANIFEST_PAGE_RECORDS)
        .expect("continued page");
    assert_eq!(second.next_manifest_id, None);

    let mut actual = first
        .manifests
        .into_iter()
        .chain(second.manifests)
        .map(|value| value.manifest_id)
        .collect::<Vec<_>>();
    let mut expected = rows
        .into_iter()
        .map(|(value, _)| value.manifest_id)
        .collect::<Vec<_>>();
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected);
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

#[test]
fn corrupt_value_is_rejected_and_never_overwritten() {
    let temp = tempfile::tempdir().expect("tempdir");
    let validated = validated_manifest(MNEMONIC_A, 7);
    let value = validated.manifest().clone();
    let account_id = value.id_body.account_id;
    let corrupt = manifest(account_id, 2);
    let store = Store::open(Some(temp.path())).expect("store");
    let database_path = store.database_path();
    ManifestRepository::new(&store)
        .put_trusted(&validated)
        .expect("initial put");
    drop(store);

    let database = redb::Database::open(&database_path).expect("raw database");
    let write = database.begin_write().expect("write");
    {
        let mut table = write.open_table(MANIFESTS).expect("manifests");
        let key = manifest_key(account_id, corrupt.manifest_id);
        table
            .insert(key.as_slice(), [0_u8, 1, 0].as_slice())
            .expect("corrupt");
    }
    write.commit().expect("commit");
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("trusted manifest value is invalid"))
    ));
}

#[test]
fn key_account_mismatch_is_typed_corruption() {
    let temp = tempfile::tempdir().expect("tempdir");
    let stored_account = AccountId::from_bytes([6; 32]);
    let body_account = AccountId::from_bytes([7; 32]);
    let value = manifest(body_account, 1);
    let store = Store::open(Some(temp.path())).expect("store");
    let database_path = store.database_path();
    drop(store);

    let canonical = encode_canonical_body(&value).expect("canonical");
    let mut encoded = Vec::with_capacity(6 + canonical.len());
    encoded.extend_from_slice(&1_u16.to_be_bytes());
    encoded.extend_from_slice(&(canonical.len() as u32).to_be_bytes());
    encoded.extend_from_slice(&canonical);
    let database = redb::Database::open(&database_path).expect("raw database");
    let write = database.begin_write().expect("write");
    {
        let mut table = write.open_table(MANIFESTS).expect("manifests");
        let key = manifest_key(stored_account, value.manifest_id);
        table
            .insert(key.as_slice(), encoded.as_slice())
            .expect("mismatched value");
    }
    write.commit().expect("commit");
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("trusted manifest value is invalid"))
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
    value.extend_from_slice(&blake3::derive_key("hub.trusted-manifest-state.v1", &value));
    value
}

fn candidate_state(store: &Store) -> (u64, u64, u64) {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(MANIFEST_CANDIDATE_STATE).unwrap();
    let value = table.get(b"global".as_slice()).unwrap().unwrap();
    (
        u64::from_be_bytes(value.value()[2..10].try_into().unwrap()),
        u64::from_be_bytes(value.value()[10..18].try_into().unwrap()),
        u64::from_be_bytes(value.value()[18..26].try_into().unwrap()),
    )
}

fn candidate_state_value(revision: u64, records: u64, stored_bytes: u64) -> Vec<u8> {
    let mut value = Vec::with_capacity(58);
    value.extend_from_slice(&1_u16.to_be_bytes());
    value.extend_from_slice(&revision.to_be_bytes());
    value.extend_from_slice(&records.to_be_bytes());
    value.extend_from_slice(&stored_bytes.to_be_bytes());
    value.extend_from_slice(&blake3::derive_key(
        "hub.manifest-candidate-state.v1",
        &value,
    ));
    value
}

fn manifest_key(account_id: AccountId, manifest_id: ManifestId) -> Vec<u8> {
    let mut key = Vec::with_capacity(AccountId::BYTE_LEN + ManifestId::BYTE_LEN);
    key.extend_from_slice(account_id.as_bytes());
    key.extend_from_slice(manifest_id.as_bytes());
    key
}

fn persisted_value(manifest: &DeviceManifest) -> Vec<u8> {
    let canonical = encode_canonical_body(manifest).expect("canonical");
    let mut encoded = Vec::with_capacity(6 + canonical.len());
    encoded.extend_from_slice(&1_u16.to_be_bytes());
    encoded.extend_from_slice(&(canonical.len() as u32).to_be_bytes());
    encoded.extend_from_slice(&canonical);
    encoded
}

fn large_manifest(account_id: AccountId, generation: u32) -> DeviceManifest {
    let active_devices = (1_u8..=32)
        .map(|marker| {
            let device_id = DeviceId::from_bytes([marker; 32]);
            let direct_addresses = (0..8)
                .map(|index| {
                    BoundedString::new(format!("{index:03}{}", "a".repeat(253)))
                        .expect("direct address")
                })
                .collect();
            let relay_urls = (0..4)
                .map(|index| {
                    BoundedString::new(format!("{index:03}{}", "b".repeat(509))).expect("relay URL")
                })
                .collect();
            ActiveDeviceEntry {
                device_id,
                device_generation: 1,
                signing_public_key: Ed25519PublicKey::from_bytes([marker; 32]),
                encryption_public_key: X25519PublicKey::from_bytes([marker.wrapping_add(64); 32]),
                transport_binding: TransportBinding {
                    version: WireVersion::new(),
                    unsigned: TransportBindingUnsigned {
                        version: WireVersion::new(),
                        account_id,
                        device_id,
                        device_generation: 1,
                        iroh_endpoint_id: IrohEndpointId::from_bytes(
                            [marker.wrapping_add(128); 32],
                        ),
                        addressing_generation: 1,
                        direct_addresses: DirectAddresses::new(direct_addresses)
                            .expect("direct addresses"),
                        relay_urls: RelayUrls::new(relay_urls).expect("relay URLs"),
                    },
                    device_signature: Ed25519Signature::from_bytes([marker; 64]),
                },
            }
        })
        .collect();
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation,
        governance_heads: GovernanceRefs::new(Vec::new()).expect("governance heads"),
        active_devices: ActiveDevices::new(active_devices).expect("active devices"),
        mailbox_inbox_id: MailboxInboxId::from_bytes(
            generation
                .to_be_bytes()
                .repeat(8)
                .try_into()
                .expect("mailbox id"),
        ),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).expect("manifest id"),
        id_body,
    }
}

fn validated_manifest(mnemonic: &str, marker: u8) -> ValidatedManifest {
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
    let binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([marker.wrapping_add(150); 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(vec![
                BoundedString::new(format!("127.0.0.1:{}", 4000 + u16::from(marker)))
                    .expect("direct address"),
            ])
            .expect("direct addresses"),
            relay_urls: RelayUrls::new(Vec::new()).expect("relay URLs"),
        })
        .expect("transport binding");
    let operation: RootGovernanceEnvelope = root
        .authorize_device(
            &device,
            binding,
            MailboxInboxId::from_bytes([marker.wrapping_add(200); 32]),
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
        .validate_and_insert(&manifest, &[operation])
        .expect("validated manifest");
    catalog
        .validated_manifest(manifest.manifest_id)
        .expect("opaque capability")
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
