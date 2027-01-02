use hub_store::{
    ContentResourceConditionPolicy, ContentResourcePolicy, ContentResourcePolicyStoreError,
    MAX_CONTENT_LEASES_PER_CONTENT, MAX_CONTENT_RESOURCE_COPY_COUNT,
    MAX_CONTENT_RESOURCE_DISK_BYTES, MAX_CONTENT_RESOURCE_UPLOAD_BYTES_PER_SECOND, Store,
    StoreTableState,
};
use redb::{ReadableTable, TableDefinition};

fn enabled_policy() -> ContentResourcePolicy {
    ContentResourcePolicy {
        enabled: true,
        paused: false,
        max_disk_bytes: 8 * 1024 * 1024 * 1024,
        max_content_count: MAX_CONTENT_RESOURCE_COPY_COUNT / 2,
        max_serve_concurrency: 4,
        max_upload_bytes_per_second: 8 * 1024 * 1024,
        network_condition: ContentResourceConditionPolicy::AllowUnknown,
        battery_condition: ContentResourceConditionPolicy::AllowConstrained,
    }
}

/// Test round 1, T38 (decision, 2026-09-29: "on, with sensible limits").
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
    assert_eq!(record.policy.max_content_count, 10_000);
    record.policy.validate().unwrap();
}

/// SO1: schema 132 stores only current policy fields. Neither retired layout
/// (zero or nonzero age bytes) is interpreted as the current record.
#[test]
fn current_record_omits_retired_bytes_and_refuses_both_retired_layouts() {
    const CONTENT_RESOURCE_POLICY: TableDefinition<&str, &[u8]> =
        TableDefinition::new("content_resource_policy");

    for age in [0, 30_u64 * 24 * 60 * 60 * 1_000] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .content_resource_policy()
            .replace(0, enabled_policy())
            .unwrap();
        let path = store.database_path();
        drop(store);

        let database = hub_store::open_database_file(path, false).unwrap();
        let write = database.begin_write().unwrap();
        let mut table = write.open_table(CONTENT_RESOURCE_POLICY).unwrap();
        let current = table.get("local").unwrap().unwrap().value().to_vec();
        assert_eq!(current.len(), 36 + 32);
        assert_eq!(
            current[36..],
            blake3::derive_key("hub.content-resource-policy-store.v1", &current[..36])
        );
        let mut value = current[..36].to_vec();
        value.extend_from_slice(&age.to_be_bytes());
        value.extend_from_slice(&blake3::derive_key(
            "hub.content-resource-policy-store.v1",
            &value,
        ));
        assert_eq!(value.len(), 44 + 32);
        table.insert("local", value.as_slice()).unwrap();
        drop(table);
        write.commit().unwrap();
        drop(database);

        let reopened = Store::open(Some(temp.path())).unwrap();
        assert!(matches!(
            reopened.content_resource_policy().get(),
            Err(ContentResourcePolicyStoreError::InvalidRecord)
        ));
    }
}

#[test]
fn the_disk_limit_may_be_unlimited() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut unlimited = enabled_policy();
    unlimited.max_disk_bytes = MAX_CONTENT_RESOURCE_DISK_BYTES;
    let saved = store
        .content_resource_policy()
        .replace(0, unlimited)
        .unwrap();
    assert_eq!(saved.policy.max_disk_bytes, (1 << 53) - 1);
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
fn singleton_under_wrong_key_is_reset_to_defaults_after_open() {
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

    let database = hub_store::open_database_file(path, false).unwrap();
    let write = database.begin_write().unwrap();
    let mut table = write.open_table(CONTENT_RESOURCE_POLICY).unwrap();
    let value = table.get("local").unwrap().unwrap().value().to_vec();
    table.remove("local").unwrap();
    table.insert("not-local", value.as_slice()).unwrap();
    drop(table);
    write.commit().unwrap();
    drop(database);

    // A setting, not user data: the store opens and the checks after open
    // put the defaults back.
    let reopened = Store::open(Some(temp.path())).unwrap();
    reopened.run_deferred_audits();
    let health = reopened.health().unwrap();
    assert!(health.tables.iter().any(|entry| {
        entry.table == "content_resource_policy" && entry.state == StoreTableState::Repaired
    }));
    assert_eq!(
        reopened.content_resource_policy().get().unwrap(),
        hub_store::ContentResourcePolicyRecord::default()
    );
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
    disk.max_disk_bytes = MAX_CONTENT_RESOURCE_DISK_BYTES + 1;
    invalid.push(disk);

    let mut count = enabled_policy();
    count.max_content_count = MAX_CONTENT_RESOURCE_COPY_COUNT + 1;
    invalid.push(count);

    let mut concurrency = enabled_policy();
    concurrency.max_serve_concurrency = MAX_CONTENT_LEASES_PER_CONTENT as u16 + 1;
    invalid.push(concurrency);

    let mut upload = enabled_policy();
    upload.max_upload_bytes_per_second = MAX_CONTENT_RESOURCE_UPLOAD_BYTES_PER_SECOND + 1;
    invalid.push(upload);

    for policy in invalid {
        assert!(matches!(
            store.content_resource_policy().replace(0, policy),
            Err(ContentResourcePolicyStoreError::InvalidPolicy { .. })
        ));
    }
    assert_eq!(store.content_resource_policy().get().unwrap().revision, 0);
}

/// The settings are read from the disk once; a save is in memory the moment it returns, and a
/// refused save changes nothing there.
#[test]
fn the_settings_are_served_from_memory_and_follow_each_save() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(store.content_resource_policy().cached(), None);
    let default = store.content_resource_policy().get().unwrap();
    assert_eq!(store.content_resource_policy().cached(), Some(default));

    let mut policy = enabled_policy();
    let first = store.content_resource_policy().replace(0, policy).unwrap();
    assert_eq!(store.content_resource_policy().cached(), Some(first));
    policy.paused = true;
    assert!(store.content_resource_policy().replace(0, policy).is_err());
    assert_eq!(store.content_resource_policy().cached(), Some(first));
    let paused = store
        .content_resource_policy()
        .replace(first.revision, policy)
        .unwrap();
    assert_eq!(store.content_resource_policy().cached(), Some(paused));
    assert_eq!(store.content_resource_policy().get().unwrap(), paused);
}
