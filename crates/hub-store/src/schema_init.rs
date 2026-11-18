use redb::ReadableDatabase;

use crate::{StoreError, StoreResult, repository_usage, schema};

/// The v1 baseline. A fresh (empty) store creates every table `open_current_tables` names and
/// stamps this version. An existing store opens only at exactly this version, or at a newer one
/// whose [`MIN_READER_SCHEMA_VERSION`] stamp this build meets; any other store is refused
/// (`MissingSchema`, `UnsupportedSchema`, `NeedsNewerApp`) without touching the file. The version
/// changes only when a row format breaks. A store stamped at exactly this version opens with a
/// read alone: its tables were all created by the write that stamped it. A store at another
/// accepted version gets a write that creates any table of this build it lacks. A table this
/// build does not know is left alone: a dropped table never refuses a store, and an older build
/// never wipes a newer build's table.
/// Schema 133 makes DM clears device-local and persists bounded reclamation jobs.
/// Schema 136 orders the outbox pending index by queue sequence (FIFO per route).
/// Schema 137 stamps the reader level and frames the unversioned store rows.
/// Schema 139 records the channel-key rotations a device still owes (SEC-1).
/// Schema 140 drops governance checkpoints written before the set-root format;
/// their page-format rows would not match a recomputation.
pub const CURRENT_SCHEMA_VERSION: u64 = 140;

/// The forward marker: the oldest schema version whose builds read a store this build writes.
/// A build stamps it on a fresh store, and every build refuses a store stamped above its own
/// [`CURRENT_SCHEMA_VERSION`] as `NeedsNewerApp` ("update the app"), never as a schema to start
/// fresh from. A later build whose changes are additive only (new tables, new optional fields an
/// older reader skips) keeps this value, so an older build still opens its store; a build that
/// breaks a row format raises it to its own version.
pub const MIN_READER_SCHEMA_VERSION: u64 = CURRENT_SCHEMA_VERSION;

/// The schema stamp a store's meta table holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SchemaStamp {
    version: u64,
    /// `None` only in a store from before the marker, or a damaged one.
    min_reader: Option<u64>,
}

pub(crate) fn initialize(database: &redb::Database) -> StoreResult<()> {
    let fresh = is_empty(database)?;
    if !fresh {
        let stamp = read_stamp(database)?;
        check_stamp(stamp)?;
        // S-8: the write that stamps a store also creates every table of its version.
        // Opening the same version again has nothing to create and must not fsync.
        if stamp.version == CURRENT_SCHEMA_VERSION {
            return Ok(());
        }
    }

    let write = crate::durable_write(database)?;
    open_current_tables(&write)?;

    // R-STORE-3 phase 2: an existing store's derived inbox and source rows are checked, and
    // rebuilt when wrong, by the deferred audits after the open; the open never reads history.
    // A fresh store's source log is empty, so it has no source usage rows to write.
    if fresh {
        rebuild_inbox_derived_rows_in_write(&write, true)?;
    }
    crate::inbox::retention::initialize_in_write(&write, fresh)?;
    initialize_repository_usage(&write, fresh)?;
    if fresh {
        crate::message_archive::initialize_in_write(&write)?;
        crate::pins::dm_cleanup::initialize(&write)?;
        crate::pins::reconciliation::initialize(&write)?;
        crate::mirror_bookkeeping::initialize_in_write(&write)?;
        crate::physical_blobs::owner_locator_index::initialize_in_write(&write)?;
    }
    if fresh {
        write.open_table(schema::OUTBOX_USAGE)?.insert(
            "pending",
            &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..],
        )?;
        let mut meta = write.open_table(schema::META)?;
        meta.insert(schema::SCHEMA_VERSION_KEY, CURRENT_SCHEMA_VERSION)?;
        meta.insert(schema::MIN_READER_KEY, MIN_READER_SCHEMA_VERSION)?;
    }
    write.commit()?;
    Ok(())
}

fn open_current_tables(write: &redb::WriteTransaction) -> StoreResult<()> {
    crate::reporting::initialize(write)?;
    crate::mailbox::schema::open_tables(write)?;
    write.open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)?;
    write.open_table(schema::ROOM_SCOPED_HISTORY_WINDOW)?;
    write.open_table(schema::ROOM_SCOPED_BACKFILL_CURSORS)?;
    write.open_table(schema::REPLAY_ORDER)?;
    write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
    write.open_table(schema::ACCOUNT_BACKUP_FRIENDS)?;
    write.open_table(schema::CONTACT_LAST_KNOWN_NAMES)?;
    write.open_table(schema::RESTORED_IGNORES)?;
    write.open_table(schema::BACKUP_TRUST_RECORDS)?;
    write.open_table(schema::BACKUP_HELD_COPIES)?;
    write.open_table(schema::BACKUP_HELD_META)?;
    write.open_table(schema::BACKUP_HOLDER_CHECKS)?;
    write.open_table(schema::OWN_ROOM_LINK_KEYS)?;
    write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
    write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
    write.open_table(schema::ACCOUNT_BLOCK_INTERVALS)?;
    write.open_table(schema::CONTENT_PIN_DUE)?;
    write.open_table(schema::CONTENT_PIN_HASHES)?;
    write.open_table(schema::PHYSICAL_BLOB_ELIGIBLE)?;
    write.open_table(schema::PENDING_SENDS)?;
    write.open_table(schema::PENDING_SEND_REQUESTS)?;
    write.open_table(schema::PENDING_SEND_RECEIPTS)?;
    write.open_table(schema::DM_SIBLING_CARRIER)?;
    write.open_table(schema::DM_SIBLING_CARRIER_ORDER)?;
    write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    write.open_table(schema::MIRROR_ROOM_INTERESTS)?;
    write.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
    write.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?;
    write.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
    write.open_table(schema::META)?;
    write.open_table(schema::LOCAL_SOURCE_LOG)?;
    write.open_table(schema::LOCAL_SOURCE_HEADS)?;
    write.open_table(schema::LOCAL_SOURCE_USAGE)?;
    write.open_table(schema::LOCAL_SOURCE_PRUNE_CURSORS)?;
    write.open_table(schema::GOVERNANCE)?;
    write.open_table(schema::GOVERNANCE_FRONTIER)?;
    write.open_table(schema::GOVERNANCE_REFERENCED)?;
    write.open_table(schema::MANIFESTS)?;
    write.open_table(schema::MANIFEST_CANDIDATES)?;
    write.open_table(schema::PAIRING_BOOTSTRAPS)?;
    write.open_table(schema::PAIRING_CATCH_UP)?;
    write.open_table(schema::OUTBOX)?;
    write.open_table(schema::OUTBOX_REVISIONS)?;
    write.open_table(schema::OUTBOX_USAGE)?;
    write.open_table(schema::OUTBOX_ATTEMPTS)?;
    write.open_table(schema::OUTBOX_TERMINAL_INDEX)?;
    write.open_table(schema::OUTBOX_PENDING_ROUTES)?;
    write.open_table(schema::OUTBOX_PENDING_DUE)?;
    write.open_table(schema::STORE_AUDIT_STATE)?;
    write.open_table(schema::PACKET_ALLOCATORS)?;
    write.open_table(schema::INBOX)?;
    write.open_table(schema::INBOX_USAGE)?;
    write.open_table(schema::INBOX_RETENTION)?;
    write.open_table(schema::INBOX_COMPACTION)?;
    write.open_table(schema::REPLAY)?;
    write.open_table(schema::REPLAY_BINDINGS)?;
    write.open_table(schema::REPLAY_USAGE)?;
    write.open_table(schema::RECEIPT_ALLOCATORS)?;
    write.open_table(schema::INBOX_RECEIPTS)?;
    write.open_table(schema::OUTBOX_RECEIPTS)?;
    write.open_table(schema::DOCUMENTS)?;
    write.open_table(schema::DOCUMENT_ORIGIN_DESCRIPTORS)?;
    write.open_table(schema::DOCUMENT_RECOVERY)?;
    write.open_table(schema::CHECKPOINTS)?;
    write.open_table(schema::PEER_SYNC_STATES)?;
    write.open_table(schema::LOCAL_DIAGNOSTICS)?;
    write.open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)?;
    write.open_table(schema::PROFILE_CACHE)?;
    write.open_table(schema::PROFILE_SEARCH_INDEX)?;
    write.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
    write.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
    write.open_table(schema::ACCOUNT_VIEW_ACCEPTED_CONTACTS)?;
    write.open_table(schema::ACCOUNT_VIEW_ACCEPTED_PEERS)?;
    write.open_table(schema::DM_FILE_REFERENCES)?;
    write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
    write.open_table(schema::CHAT_LOCKS)?;
    write.open_table(schema::CHAT_LOCK_SETTINGS)?;
    write.open_table(schema::ACCOUNT_VIEW_TOUCHED_PAIRS)?;
    write.open_table(schema::DEVICE_ROUTES)?;
    write.open_table(schema::HUB_CARDS)?;
    write.open_table(schema::LOCAL_HUB_CARDS)?;
    for definition in schema::REPOSITORY_TABLES {
        write.open_table(definition)?;
    }
    write.open_table(schema::PEER_GOVERNANCE_ROOM_RECENCY)?;
    write.open_table(schema::CONTENT_PINS)?;
    write.open_table(schema::CONTENT_LEASES)?;
    write.open_table(schema::CONTENT_PIN_USAGE)?;
    write.open_table(schema::CONTENT_LEASE_CONTENTS)?;
    write.open_table(schema::CONTENT_LEASE_EXPIRIES)?;
    write.open_table(schema::CONTENT_QUARANTINES)?;
    write.open_table(schema::CONTENT_RESOURCE_POLICY)?;
    write.open_table(schema::PHYSICAL_BLOB_RECORDS)?;
    write.open_table(schema::PHYSICAL_BLOB_OWNERS)?;
    write.open_table(schema::PHYSICAL_BLOB_LEASES)?;
    write.open_table(schema::PHYSICAL_BLOB_GC_CLAIMS)?;
    write.open_table(schema::AUDIO_SESSIONS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_USAGE)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)?;
    write.open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
    write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
    write.open_table(schema::MESSAGE_ARCHIVE_LOG_META)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CURSORS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)?;
    write.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)?;
    write.open_table(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEAR_JOBS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARED_DELIVERIES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)?;
    write.open_table(schema::MESSAGE_ARCHIVE_COPIED_COUNTS)?;
    write.open_table(schema::ROOM_SCOPED_READ_MARKERS)?;
    write.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
    write.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
    write.open_table(schema::ROOM_SCOPED_JOIN_DENIALS)?;
    write.open_table(schema::ROOM_SCOPED_JOIN_REFUSALS)?;
    write.open_table(schema::ROOM_SCOPED_LAST_SEEN)?;
    write.open_table(schema::ROOM_SCOPED_ROOM_ORIGIN)?;
    write.open_table(schema::SPACE_WAKE_MEMBERS)?;
    write.open_table(schema::SPACE_WAKE_ROUTES)?;
    write.open_table(schema::SPACE_WAKE_REGISTRATIONS)?;
    write.open_table(schema::SPACE_WAKE_REGISTRATION_COUNTS)?;
    write.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
    write.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
    write.open_table(schema::PROFILE_CARD_PUBLICATIONS)?;
    write.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?;
    write.open_table(schema::ROOM_SCOPED_HELD_CHAINS)?;
    write.open_table(schema::ROOM_SCOPED_LANES)?;
    write.open_table(schema::ROOM_SCOPED_TOUCHES)?;
    write.open_table(schema::ROOM_SCOPED_CHAIN_TOUCHES)?;
    write.open_table(schema::ROOM_SCOPED_KEY_GRANTS)?;
    write.open_table(schema::ROOM_SCOPED_SEAL_RECIPIENTS)?;
    write.open_table(schema::ROOM_SCOPED_KEY_HISTORY_GRANTS)?;
    write.open_table(schema::ROOM_SCOPED_KEY_PARTS)?;
    write.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
    write.open_table(schema::ROOM_SCOPED_FINGERPRINTS)?;
    write.open_table(schema::ROOM_SCOPED_FALLOUT)?;
    write.open_table(schema::ROOM_SCOPED_INDEX_META)?;
    write.open_table(schema::ROOM_SCOPED_LOSS_SNAPSHOTS)?;
    write.open_table(schema::ROOM_SCOPED_REFUSALS)?;
    write.open_table(schema::ROOM_SCOPED_LATE_UNREAD)?;
    write.open_table(schema::ROOM_SCOPED_DECRYPT_QUEUE)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_CHIPS)?;
    write.open_table(schema::ROOM_SCOPED_ATTACHMENT_REFS)?;
    write.open_table(schema::ROOM_SCOPED_MESSAGE_PAYLOAD_REFS)?;
    write.open_table(schema::ROOM_SCOPED_OBJECTLESS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_RECORDS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_POSITIONS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_SUBJECTS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_DEPENDENTS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_FRONTIERS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_CHAINS)?;
    write.open_table(schema::ROOM_SCOPED_LANE_ANCHORS)?;
    write.open_table(schema::ROOM_SCOPED_ANCHOR_TIMES)?;
    write.open_table(schema::ROOM_SCOPED_MENTIONS)?;
    write.open_table(schema::ROOM_SCOPED_OP_ROWS)?;
    write.open_table(schema::ROOM_SCOPED_POSTINGS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_CHECKPOINTS)?;
    write.open_table(schema::ROOM_SCOPED_GOV_ATTESTATIONS)?;
    write.open_table(schema::PARKED_UNKNOWN)?;
    write.open_table(schema::ROOM_SCOPED_GOV_STUBS)?;
    write.open_table(schema::ACCOUNT_BLOCKS)?;
    write.open_table(schema::DM_HISTORY_SHARE_INCOMING)?;
    write.open_table(schema::DM_HISTORY_SHARE_OUTGOING)?;
    write.open_table(schema::PEER_DEVICE_FIRST_SEEN)?;
    write.open_table(schema::ROOM_SCOPED_LANE_FLOORS)?;
    write.open_table(schema::ROOM_SCOPED_OUTGOING_JOINS)?;
    write.open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?;
    write.open_table(schema::ROOM_SCOPED_OWED_ROTATIONS)?;
    write.open_table(schema::ROOM_SCOPED_PENDING_LEAVES)?;
    write.open_table(schema::ROOM_SCOPED_DELETION_ROOMS)?;
    write.open_table(schema::WEBXDC_STORAGE)?;
    write.open_table(schema::ROOM_SCOPED_SEAL_HOLDERS)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_STATES)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_REACTORS)?;
    Ok(())
}

/// Writes the directory usage rows of a fresh store. An existing store's rows are checked by
/// the relationship and peer-governance refresh audits after the open, which report a damaged
/// row instead of failing the open (R-STORE-3).
fn initialize_repository_usage(write: &redb::WriteTransaction, fresh: bool) -> StoreResult<()> {
    if !fresh {
        return Ok(());
    }
    let relationship = repository_usage::relationship_directory_zero()?;
    write
        .open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)?
        .insert(
            repository_usage::DIRECTORY_USAGE_KEY.as_slice(),
            relationship.as_slice(),
        )?;
    let peer_governance = repository_usage::peer_governance_directory_zero()?;
    write
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)?
        .insert(
            repository_usage::DIRECTORY_USAGE_KEY.as_slice(),
            peer_governance.as_slice(),
        )?;
    Ok(())
}

fn is_empty(database: &redb::Database) -> StoreResult<bool> {
    Ok(database.begin_read()?.list_tables()?.next().is_none())
}

/// Rebuilds every row the inbox derives from its records: usage, replay usage, and the
/// processing and compaction indexes. For a fresh store, and for the deferred inbox repair.
pub(crate) fn rebuild_inbox_derived_rows_in_write(
    write: &redb::WriteTransaction,
    fresh: bool,
) -> StoreResult<()> {
    crate::inbox::usage::initialize_or_repair_usage_in_write(write, fresh)?;
    crate::inbox::replay_usage::initialize_or_repair_usage_in_write(write)?;
    crate::inbox::replay_order::initialize_or_repair_in_write(write)?;
    crate::inbox::compaction_index::initialize_or_repair_compaction_index_in_write(write)
}

/// Whether this build opens a store with `stamp`. A store a newer build wrote opens when its
/// reader stamp is within this build's version (an additive change); otherwise only an update
/// reads it. Any other version is another build's schema.
fn check_stamp(stamp: SchemaStamp) -> StoreResult<()> {
    if stamp
        .min_reader
        .is_some_and(|min_reader| min_reader > CURRENT_SCHEMA_VERSION)
    {
        return Err(StoreError::NeedsNewerApp("the local database"));
    }
    let unsupported = StoreError::UnsupportedSchema {
        found: stamp.version,
        supported: CURRENT_SCHEMA_VERSION,
    };
    if stamp.version < CURRENT_SCHEMA_VERSION {
        return Err(unsupported);
    }
    match stamp.min_reader {
        None => Err(StoreError::MissingSchema),
        Some(min_reader) if min_reader > stamp.version => Err(unsupported),
        Some(_) => Ok(()),
    }
}

pub(crate) fn read_version(database: &redb::Database) -> StoreResult<u64> {
    Ok(read_stamp(database)?.version)
}

/// Reads the two stamp rows. Other meta keys (this build's compaction times, or keys a newer
/// build added) are not this reader's concern and never refuse a store.
fn read_stamp(database: &redb::Database) -> StoreResult<SchemaStamp> {
    let read = database.begin_read()?;
    let meta = read.open_table(schema::META)?;
    let version = meta
        .get(schema::SCHEMA_VERSION_KEY)?
        .map(|value| value.value())
        .ok_or(StoreError::MissingSchema)?;
    let min_reader = meta.get(schema::MIN_READER_KEY)?.map(|value| value.value());
    Ok(SchemaStamp {
        version,
        min_reader,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S-8: the second open of an unchanged store has no table to create and begins no
    /// durable write.
    #[test]
    fn a_second_open_of_an_unchanged_store_begins_no_durable_write() {
        let directory = tempfile::tempdir().unwrap();
        drop(crate::Store::open(Some(directory.path())).unwrap());
        crate::db::take_durable_writes_for_test();
        let store = crate::Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            crate::db::take_durable_writes_for_test(),
            0,
            "an unchanged store must open without a write transaction"
        );
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    }

    /// The read-only open still refuses a store of another build without writing to it.
    #[test]
    fn an_unchanged_store_opens_read_only_and_a_missing_stamp_is_still_refused() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::Store::open(Some(directory.path())).unwrap();
        let path = store.database_path();
        drop(store);
        let database = redb::Database::open(&path).unwrap();
        let write = database.begin_write().unwrap();
        write
            .open_table(schema::META)
            .unwrap()
            .remove(schema::SCHEMA_VERSION_KEY)
            .unwrap();
        write.commit().unwrap();
        drop(database);
        assert!(matches!(
            crate::Store::open(Some(directory.path())),
            Err(StoreError::MissingSchema)
        ));
    }
}
