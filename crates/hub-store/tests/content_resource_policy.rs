use hub_store::{
    ContentResourceConditionPolicy, ContentResourcePolicy, ContentResourcePolicyStoreError,
    MAX_CONTENT_CIPHERTEXT_BYTES_TOTAL, MAX_CONTENT_LEASES_PER_CONTENT, MAX_CONTENT_PIN_RECORDS,
    Store, StoreError,
};
use redb::{ReadableTable, TableDefinition};

fn enabled_policy() -> ContentResourcePolicy {
    ContentResourcePolicy {
        enabled: true,
        paused: false,
        max_disk_bytes: MAX_CONTENT_CIPHERTEXT_BYTES_TOTAL / 2,
        max_content_count: (MAX_CONTENT_PIN_RECORDS / 2) as u32,
        max_serve_concurrency: 4,
        max_upload_bytes_per_second: 8 * 1024 * 1024,
        network_condition: ContentResourceConditionPolicy::AllowUnknown,
        battery_condition: ContentResourceConditionPolicy::AllowConstrained,
        retention_ms: 2 * 24 * 60 * 60 * 1_000,
    }
}

/// Test round 1, T38 (owner, 2026-09-29: "on, with sensible limits").
#[test]
fn default_is_revision_zero_and_on_with_sensible_limits() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();

    let record = store.content_resource_policy().get().unwrap();

    assert_eq!(record.revision, 0);
    assert!(record.policy.enabled);
    assert!(!record.policy.paused);
    assert_eq!(record.policy.max_disk_bytes, 2 * 1024 * 1024 * 1024);
    assert_eq!(record.policy.max_serve_concurrency, 2);
    assert_eq!(record.policy.max_upload_bytes_per_second, 1024 * 1024);
    assert_eq!(
        record.policy.network_condition,
        ContentResourceConditionPolicy::AllowUnknown
    );
    assert_eq!(
        record.policy.battery_condition,
        ContentResourceConditionPolicy::AllowUnknown
    );
    assert_eq!(record.policy.retention_ms, 30 * 24 * 60 * 60 * 1_000);
    record.policy.validate().unwrap();
}

#[test]
fn replacement_survives_restart_and_increments_revision() {
    let temp = tempfile::tempdir().unwrap();
    let policy = enabled_policy();
    let store = Store::open(Some(temp.path())).unwrap();

    let first = store.content_resource_policy().replace(0, policy).unwrap();
    assert_eq!(first.revision, 1);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(reopened.content_resource_policy().get().unwrap(), first);

    let mut paused = policy;
    paused.paused = true;
    let second = reopened
        .content_resource_policy()
        .replace(first.revision, paused)
        .unwrap();
    assert_eq!(second.revision, 2);
    assert_eq!(reopened.content_resource_policy().get().unwrap(), second);
}

#[test]
fn startup_audit_rejects_singleton_under_wrong_key() {
    const CONTENT_RESOURCE_POLICY: TableDefinition<&str, &[u8]> =
        TableDefinition::new("content_resource_policy");

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .content_resource_policy()
        .replace(0, enabled_policy())
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    let mut table = write.open_table(CONTENT_RESOURCE_POLICY).unwrap();
    let value = table.get("local").unwrap().unwrap().value().to_vec();
    table.remove("local").unwrap();
    table.insert("not-local", value.as_slice()).unwrap();
    drop(table);
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("content resource policy audit failed"))
    ));
}

#[test]
fn stale_replace_conflicts_without_mutating_policy() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let first = store
        .content_resource_policy()
        .replace(0, enabled_policy())
        .unwrap();
    let mut stale = enabled_policy();
    stale.paused = true;

    assert!(matches!(
        store.content_resource_policy().replace(0, stale),
        Err(ContentResourcePolicyStoreError::Conflict {
            expected: 0,
            actual: 1
        })
    ));
    assert_eq!(store.content_resource_policy().get().unwrap(), first);
}

#[test]
fn policy_rejects_values_above_content_quotas() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut invalid = Vec::new();

    let mut disk = enabled_policy();
    disk.max_disk_bytes = MAX_CONTENT_CIPHERTEXT_BYTES_TOTAL + 1;
    invalid.push(disk);

    let mut count = enabled_policy();
    count.max_content_count = MAX_CONTENT_PIN_RECORDS as u32 + 1;
    invalid.push(count);

    let mut concurrency = enabled_policy();
    concurrency.max_serve_concurrency = MAX_CONTENT_LEASES_PER_CONTENT as u16 + 1;
    invalid.push(concurrency);

    let mut upload = enabled_policy();
    upload.max_upload_bytes_per_second = MAX_CONTENT_CIPHERTEXT_BYTES_TOTAL + 1;
    invalid.push(upload);

    for policy in invalid {
        assert!(matches!(
            store.content_resource_policy().replace(0, policy),
            Err(ContentResourcePolicyStoreError::InvalidPolicy { .. })
        ));
    }
    assert_eq!(store.content_resource_policy().get().unwrap().revision, 0);
}
