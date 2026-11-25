use redb::{ReadableDatabase, WriteTransaction};

use crate::{StoreError, StoreResult, repository_usage, schema};

/// The first schema this build lineage ships. Pre-release stores are not read: the 2026-11
/// compatibility reset squashed their history into this baseline. Every later released version
/// is reachable from it through [`MIGRATIONS`].
pub const FIRST_SCHEMA_VERSION: u64 = 1;

/// The current schema. A fresh (empty) store creates every table `open_current_tables` names and
/// stamps this version. A store stamped at exactly this version opens without a durable write
/// when it holds every current table; one stamped by an earlier build of this version gains any
/// table added since it was stamped. A store at an older shipped version is migrated step by step
/// by [`MIGRATIONS`], in one immediate-durability transaction, and stamped with this version. A
/// store at a newer version opens only when its [`MIN_READER_SCHEMA_VERSION`] stamp this build
/// meets; then this build creates any table it lacks and leaves the newer stamp in place. Any
/// other store is refused (`MissingSchema`, `UnsupportedSchema`, `NeedsNewerApp`) without
/// touching the file. A table this build does not know is left alone: a dropped table never
/// refuses a store, and an older build never wipes a newer build's table. The baseline includes
/// every pre-release table and row format, including the governance-checkpoint rows added before
/// the set-root format.
#[cfg(not(feature = "updater-gate-fixture"))]
pub const CURRENT_SCHEMA_VERSION: u64 = 1;
/// The release-gate N+1 fixture's synthetic next schema (see [`MIGRATIONS`]). It exists only in
/// the fixture feature, so no shipped build ever stamps it.
#[cfg(feature = "updater-gate-fixture")]
pub const CURRENT_SCHEMA_VERSION: u64 = 2;

/// The forward marker: the oldest schema version whose builds read a store this build writes.
/// A build stamps it on a fresh store, and every build refuses a store stamped above its own
/// [`CURRENT_SCHEMA_VERSION`] as `NeedsNewerApp` ("update the app"), never as a schema to start
/// fresh from. A build whose change touches a stored row's bytes (even an added optional field)
/// or adds an index maintained from an existing table raises this to its own version, because
/// every store decoder here requires an exact row layout: an older build would fail those rows
/// and quarantine them. Only a new independent table keeps this value.
///
/// Baseline: 1, so the first public release opens every store this build writes. From then on
/// this number only rises when an older build would write or read a row it cannot understand.
#[cfg(not(feature = "updater-gate-fixture"))]
pub const MIN_READER_SCHEMA_VERSION: u64 = 1;
/// The synthetic next schema's rows are not readable by the N fixture, so the gate's N build must
/// refuse the store with `NeedsNewerApp` after a manual downgrade.
#[cfg(feature = "updater-gate-fixture")]
pub const MIN_READER_SCHEMA_VERSION: u64 = 2;

/// Every schema version this build shipped, oldest first. Salvage reads these, and each one needs
/// a fixture store plus a migration test. [`FIRST_SCHEMA_VERSION`]..=[`CURRENT_SCHEMA_VERSION`]
/// must equal this list; a test enforces it.
#[cfg(not(feature = "updater-gate-fixture"))]
pub const SHIPPED_SCHEMA_VERSIONS: &[u64] = &[1];
#[cfg(feature = "updater-gate-fixture")]
pub const SHIPPED_SCHEMA_VERSIONS: &[u64] = &[1, 2];

/// One-release cleanup for the pre-release store generation this baseline squashes. A store
/// stamped at or above this number was never released: it is refused as a schema to Start fresh
/// from, not misread as a store a newer app wrote. Remove this constant and its check long before
/// [`CURRENT_SCHEMA_VERSION`] reaches it.
const PRERELEASE_SCHEMA_FLOOR: u64 = 100;
/// The top of that one-time generation. A larger stamp is a genuinely newer release.
const PRERELEASE_SCHEMA_CEILING: u64 = 1_000;

/// One migration step: rewrite a store from `from_version` to `from_version + 1`.
pub type MigrationStep = fn(&WriteTransaction) -> StoreResult<()>;

/// The ordered migration ladder. Each pair is `(from_version, step)`; the step rewrites a store
/// stamped `from_version` into `from_version + 1`, and every version from
/// [`FIRST_SCHEMA_VERSION`] to [`CURRENT_SCHEMA_VERSION`] must have one step. Steps run in order
/// inside the single immediate-durability transaction that also stamps [`CURRENT_SCHEMA_VERSION`],
/// so a failed or interrupted migration leaves the old store untouched.
///
/// `crates/hub-store/MIGRATIONS.md` is the one-page how-to.
#[cfg(not(feature = "updater-gate-fixture"))]
pub const MIGRATIONS: &[(u64, MigrationStep)] = &[];
#[cfg(feature = "updater-gate-fixture")]
pub const MIGRATIONS: &[(u64, MigrationStep)] = &[(1, updater_gate_migration)];

/// The N+1 release-gate fixture's marker bytes. A release script scans the built
/// binary for this string and refuses to ship it.
#[cfg(feature = "updater-gate-fixture")]
pub const UPDATER_GATE_FIXTURE_MARKER: &str = "YAPPERS_UPDATER_GATE_FIXTURE_V1";

/// The synthetic migration the N+1 release-gate fixture runs: one meta row the N build cannot
/// read because [`MIN_READER_SCHEMA_VERSION`] rises with it. User rows are left untouched.
#[cfg(feature = "updater-gate-fixture")]
fn updater_gate_migration(write: &WriteTransaction) -> StoreResult<()> {
    // Keep the marker in the linked artifact even when no other code names it.
    std::hint::black_box(UPDATER_GATE_FIXTURE_MARKER);
    write
        .open_table(schema::META)?
        .insert(UPDATER_GATE_MIGRATION_KEY, 1)?;
    Ok(())
}

/// The synthetic migration's marker row. The data fingerprint skips the whole `meta` table, so
/// the user rows before and after the ladder compare exactly. The release-gate fixture writes it;
/// the desktop fixture's diagnostic reads the same constant.
pub const UPDATER_GATE_MIGRATION_KEY: &str = "updater_gate_synthetic_migration";

/// The schema stamp a store's meta table holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SchemaStamp {
    version: u64,
    /// `None` only in a store from before the marker, or a damaged one.
    min_reader: Option<u64>,
}

pub(crate) fn initialize(database: &redb::Database) -> StoreResult<()> {
    initialize_with(
        database,
        CURRENT_SCHEMA_VERSION,
        MIN_READER_SCHEMA_VERSION,
        MIGRATIONS,
    )
}

/// The ladder engine, with the target and steps named so a test can prove a synthetic future
/// version without changing the shipped constants.
fn initialize_with(
    database: &redb::Database,
    current: u64,
    min_reader: u64,
    migrations: &[(u64, MigrationStep)],
) -> StoreResult<()> {
    let fresh = is_empty(database)?;
    let mut migrating_from = None;
    if !fresh {
        let stamp = read_stamp(database)?;
        check_stamp(stamp, current, migrations)?;
        // A store stamped at this version can still lack a table added to this version after
        // it was stamped (an earlier build of the same pre-release version). Opening each
        // current table in one write transaction creates every missing one; when they all
        // exist the commit writes nothing, so an unchanged store still opens without a
        // durable write (S-8).
        if stamp.version == current {
            let write = database.begin_write()?;
            open_current_tables(&write)?;
            write.commit()?;
            return Ok(());
        }
        if stamp.version < current {
            migrating_from = Some(stamp.version);
        }
    }

    let write = crate::durable_write(database)?;
    if let Some(from) = migrating_from {
        run_migrations(&write, from, current, migrations)?;
    }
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
    }
    if fresh || migrating_from.is_some() {
        let mut meta = write.open_table(schema::META)?;
        meta.insert(schema::SCHEMA_VERSION_KEY, current)?;
        meta.insert(schema::MIN_READER_KEY, min_reader)?;
    }
    write.commit()?;
    Ok(())
}

/// Runs every step from `from` up to `to`, in order, in the caller's transaction. A gap is a
/// build defect, never something to paper over: the store is refused, not reset.
fn run_migrations(
    write: &WriteTransaction,
    from: u64,
    to: u64,
    migrations: &[(u64, MigrationStep)],
) -> StoreResult<()> {
    let mut version = from;
    while version < to {
        let step = migrations
            .iter()
            .find_map(|(step_from, step)| (*step_from == version).then_some(*step))
            .ok_or(StoreError::UnsupportedSchema {
                found: from,
                supported: to,
            })?;
        step(write)?;
        version += 1;
    }
    Ok(())
}

fn open_current_tables(write: &redb::WriteTransaction) -> StoreResult<()> {
    write.open_table(crate::room_cut::TREES)?;
    write.open_table(crate::room_cut::PROOFS)?;
    write.open_table(crate::room_cut::PENDING)?;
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
    write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
    write.open_table(schema::PARKED_BACKUP_RELATIONSHIPS)?;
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
    // A store that predates the account-document index gets it built from its rows here,
    // before the table is created empty.
    crate::documents::ensure_account_document_index_in_write(write).map_err(
        |error| match error {
            crate::DocumentStoreError::Store(error) => error,
            _ => crate::StoreError::Corrupt("account-document index is unreadable"),
        },
    )?;
    write.open_table(schema::DOCUMENT_ACCOUNT_INDEX)?;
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
    write.open_table(schema::ACCOUNT_VIEW_HEADER)?;
    write.open_table(schema::ACCOUNT_VIEW_STATE)?;
    write.open_table(schema::ACCOUNT_VIEW_PEERS)?;
    write.open_table(schema::ACCOUNT_VIEW_DIRTY_PEERS)?;
    write.open_table(schema::DM_FILE_REFERENCES)?;
    write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
    write.open_table(schema::FRIEND_SAFETY_VERIFICATIONS)?;
    write.open_table(schema::CHAT_LOCKS)?;
    write.open_table(schema::CHAT_LOCK_SETTINGS)?;
    write.open_table(schema::CHAT_LOCK_ATTEMPTS)?;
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
    write.open_table(schema::MESSAGE_ARCHIVE_POLLS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_POLL_TALLIES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_POLL_OWED)?;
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
    write.open_table(schema::SPACE_WAKE_CLEARED_REGISTRATIONS)?;
    write.open_table(schema::SPACE_WAKE_CLEARED_REGISTRATION_COUNTS)?;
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
    write.open_table(schema::WEBXDC_INSTANCES)?;
    write.open_table(schema::WEBXDC_INSTANCE_MESSAGES)?;
    write.open_table(schema::WEBXDC_UPDATES)?;
    write.open_table(schema::WEBXDC_UPDATE_USAGE)?;
    write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
    write.open_table(schema::WEBXDC_UPDATE_CURSORS)?;
    write.open_table(schema::WEBXDC_RECENT_AUTHORS)?;
    write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
    write.open_table(schema::WEBXDC_REMOVED_INSTANCES)?;
    write.open_table(schema::WEBXDC_OPENED_APP_ROOMS)?;
    write.open_table(schema::ROOM_SCOPED_SEAL_HOLDERS)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_STATES)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_REACTORS)?;
    write.open_table(schema::ROOM_SCOPED_POLL_DEFINITIONS)?;
    write.open_table(schema::ROOM_SCOPED_POLL_VOTES)?;
    write.open_table(schema::ROOM_SCOPED_POLL_VOTERS)?;
    write.open_table(schema::ROOM_SCOPED_POLL_TALLIES)?;
    write.open_table(schema::ROOM_SCOPED_POLL_ENDS)?;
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
/// reader stamp is within this build's version (the change only added independent tables);
/// otherwise only an update reads it. An older store opens when the ladder reaches this build from every version between
/// them. Any other version is another build's schema and is refused without touching the file.
fn check_stamp(
    stamp: SchemaStamp,
    current: u64,
    migrations: &[(u64, MigrationStep)],
) -> StoreResult<()> {
    let unsupported = StoreError::UnsupportedSchema {
        found: stamp.version,
        supported: current,
    };
    // The squashed pre-release generation: good data of a format this lineage never released.
    // Start fresh is the one-time way forward, as the owner decided for this reset.
    if (PRERELEASE_SCHEMA_FLOOR..PRERELEASE_SCHEMA_CEILING).contains(&stamp.version)
        && stamp.version > current
    {
        return Err(unsupported);
    }
    if stamp.min_reader.is_some_and(|found| found > current) {
        return Err(StoreError::NeedsNewerApp("the local database"));
    }
    if stamp.version < current {
        // Every step from the stamp to this build must exist; `run_migrations` refuses a gap in
        // the transaction, and this read-only pre-check keeps a refused store untouched.
        let mut version = stamp.version;
        while version < current {
            if !migrations.iter().any(|(from, _)| *from == version) {
                return Err(unsupported);
            }
            version += 1;
        }
        if stamp.min_reader.is_none_or(|found| found > current) {
            return Err(StoreError::MissingSchema);
        }
        return Ok(());
    }
    match stamp.min_reader {
        None => Err(StoreError::MissingSchema),
        Some(found) if found > stamp.version => Err(unsupported),
        Some(_) => Ok(()),
    }
}

pub(crate) fn read_version(database: &redb::Database) -> StoreResult<u64> {
    Ok(read_stamp(database)?.version)
}

/// Whether `version` is a schema this build shipped and therefore can read (through a fixture
/// and a reader, or through the migration ladder). Salvage uses this instead of an exact stamp.
#[must_use]
pub fn is_shipped_schema_version(version: u64) -> bool {
    SHIPPED_SCHEMA_VERSIONS.contains(&version)
}

/// Test-only: the ladder engine with a named target and steps, so a fixture store can prove a
/// synthetic next version without changing the shipped constants. Integration tests reach it
/// through the `test-support` feature.
#[cfg(any(test, feature = "test-support"))]
pub fn initialize_with_migrations_for_test(
    database: &redb::Database,
    target: u64,
    min_reader: u64,
    migrations: &[(u64, MigrationStep)],
) -> StoreResult<()> {
    initialize_with(database, target, min_reader, migrations)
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

    /// Every version from the first shipped one to the current one has exactly one step, in
    /// order, so no store can fall into a gap and be reset.
    #[test]
    fn the_migration_ladder_is_contiguous_and_ordered() {
        let expected: Vec<u64> = (FIRST_SCHEMA_VERSION..CURRENT_SCHEMA_VERSION).collect();
        let steps: Vec<u64> = MIGRATIONS.iter().map(|(from, _)| *from).collect();
        assert_eq!(steps, expected);
        assert_eq!(
            SHIPPED_SCHEMA_VERSIONS,
            &(FIRST_SCHEMA_VERSION..=CURRENT_SCHEMA_VERSION).collect::<Vec<_>>()
        );
        for version in SHIPPED_SCHEMA_VERSIONS {
            assert!(is_shipped_schema_version(*version));
        }
        assert!(!is_shipped_schema_version(CURRENT_SCHEMA_VERSION + 1));
    }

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
