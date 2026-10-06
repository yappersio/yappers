use std::collections::BTreeSet;

use redb::{ReadableDatabase, ReadableTableMetadata, TableHandle};

use crate::{StoreError, StoreResult, repository_usage, schema, source_log};

/// Schema 84 (P-SPACE-AUTHZ): each writer lane chain's anchors, empty until an anchored operation
/// is stored.
/// Schema 83 (P-ACCOUNT-LOG AL2 cleanup): activity retention left with the signed activity,
/// and with it the activity-retention Ready table.
/// Schema 82 (P2.3, ADR 0057 D1): Space traffic left the hosted mailbox, and with it the seven
/// room-scoped Space mailbox intake, fan-out and cancel tables.
/// Schema 81 (P-ACCOUNT-LOG AL1, AL2): each account's account-view evidence revision replaces
/// the validated evidence token, and the local packet-activity index replaces the activity
/// publication queue, filled from the stored outbox deliveries and inbox receipts.
/// Schema 80 (R-FRIEND-5, R-STORE-5): every queued activity publication carries its insertion
/// order, and each device selector a usage row and an order index, so the queue is counted
/// without a scan and drops its oldest record when full.
/// Schema 79 (R-SYNC-6): peer governance records when each pair was last used, so a full room
/// budget evicts the least recently used closure.
/// Schema 78 (R-DELIV-1): the outbox indexes its terminal deliveries by terminal time.
/// Schema 77 (R-STORE-1, R-FRIEND-3): the message archive keeps all history and gains its stored
/// DM file audience, own-message floors and quarantine. Schema 76 (P-MULTI-DEVICE-DM, MD2a)
/// added its timeline, DM history log, sibling cursors, edit overlays, tombstones and pending
/// edits and deletes. All migrate in place (`MIGRATIONS`). A store at any version without a
/// migration step to the current one is refused, never reset.
pub const CURRENT_SCHEMA_VERSION: u64 = 84;

/// One forward step from schema `from` to `from + 1`, applied in place at open in one committed
/// write, so a failed step leaves the store at `from` and the next open tries again.
struct Migration {
    from: u64,
    /// Tables the step creates; the store at `from` holds none of them.
    added_tables: &'static [&'static str],
    /// Tables the step deletes after `apply`; the store at `from + 1` holds none of them.
    removed_tables: &'static [&'static str],
    apply: fn(&redb::WriteTransaction) -> StoreResult<()>,
}

/// Two of the activity publication queue's tables, which schema 80 added and schema 81 removed.
const ACTIVITY_PUBLICATION_USAGE: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("activity_publication_usage");
const ACTIVITY_PUBLICATION_ORDER: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("activity_publication_order");

static MIGRATIONS: [Migration; 9] = [
    Migration {
        from: 75,
        added_tables: &[
            "message_archive_timeline",
            "message_archive_log",
            "message_archive_log_meta",
            "message_archive_cursors",
            "message_archive_edits",
            "message_archive_tombstones",
            "message_archive_pending",
        ],
        removed_tables: &[],
        apply: crate::message_archive::migrate_to_76_in_write,
    },
    Migration {
        from: 76,
        added_tables: &[
            "message_archive_attachments",
            "message_archive_own_floors",
            "message_archive_quarantine",
        ],
        removed_tables: &[],
        apply: crate::message_archive::migrate_to_77_in_write,
    },
    Migration {
        from: 77,
        added_tables: &["outbox_terminal_index"],
        removed_tables: &[],
        apply: crate::outbox::migrate_to_78_in_write,
    },
    // Every existing pair starts with no tick, which counts as the oldest.
    Migration {
        from: 78,
        added_tables: &["peer_governance_room_recency"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::PEER_GOVERNANCE_ROOM_RECENCY)?;
            Ok(())
        },
    },
    // The queue these tables indexed is dropped by the next step, so they start empty.
    Migration {
        from: 79,
        added_tables: &["activity_publication_usage", "activity_publication_order"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(ACTIVITY_PUBLICATION_USAGE)?;
            write.open_table(ACTIVITY_PUBLICATION_ORDER)?;
            Ok(())
        },
    },
    // Stored checkpoints are derived and were current by a token schema 81 no longer keeps, so
    // they go and the first read of each view rebuilds it once; every revision starts at zero.
    // The queued activity publications lose nothing: their facts are the outbox and inbox rows
    // the index is filled from, and the signed activity operations stay where they are.
    Migration {
        from: 80,
        added_tables: &["account_evidence_revision", "local_packet_activity"],
        removed_tables: &[
            "account_view_validated_evidence",
            "activity_publications",
            "activity_publication_usage",
            "activity_publication_order",
        ],
        apply: |write| {
            write
                .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
                .retain(|_, _| false)?;
            write.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
            crate::local_packet_activity::backfill_in_write(write)
        },
    },
    // What the Space mailbox tables held reaches members over their sessions and from peers;
    // nothing else changes.
    Migration {
        from: 81,
        added_tables: &[],
        removed_tables: &[
            "room_scoped_mailbox_intake",
            "room_scoped_mailbox_fanout_queue",
            "room_scoped_mailbox_fanout_lanes",
            "room_scoped_mailbox_fanout_handle_key",
            "room_scoped_mailbox_cancel_lanes",
            "room_scoped_mailbox_cancel_recipients",
            "room_scoped_mailbox_cancel_pending",
        ],
        apply: |_| Ok(()),
    },
    // No activity document was ever retired, so nothing moves. Stored checkpoints are derived
    // and their encoding lost the activity fields, so they go and the first read of each view
    // rebuilds it once.
    Migration {
        from: 82,
        added_tables: &[],
        removed_tables: &["activity_retention_ready"],
        apply: |write| {
            write
                .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?
                .retain(|_, _| false)?;
            Ok(())
        },
    },
    // No lane holds an anchored operation yet, so the new table starts empty and nothing is
    // judged again.
    Migration {
        from: 83,
        added_tables: &["room_scoped_lane_anchors"],
        removed_tables: &[],
        apply: |write| {
            write.open_table(schema::ROOM_SCOPED_LANE_ANCHORS)?;
            Ok(())
        },
    },
];

#[cfg(test)]
thread_local! {
    static FAIL_NEXT_MIGRATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes the next migration step on this thread fail before its commit.
#[cfg(test)]
pub(crate) fn fail_next_migration() {
    FAIL_NEXT_MIGRATION.with(|fail| fail.set(true));
}

/// Rewrites a store written by today's code into the shape of schema `version` for a migration
/// test: undoes the steps from `version` on, newest first, recreating (empty) every table one
/// removed and deleting every table one added, and stores `version`.
#[cfg(test)]
pub(crate) fn rewind_in_write(write: &redb::WriteTransaction, version: u64) {
    for migration in MIGRATIONS
        .iter()
        .rev()
        .filter(|migration| migration.from >= version)
    {
        for name in migration.removed_tables {
            write
                .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap();
        }
        for name in migration.added_tables {
            assert!(
                write
                    .delete_table(redb::TableDefinition::<&[u8], &[u8]>::new(name))
                    .unwrap()
            );
        }
    }
    write
        .open_table(schema::META)
        .unwrap()
        .insert(schema::SCHEMA_VERSION_KEY, version)
        .unwrap();
}

pub(crate) fn initialize(database: &redb::Database) -> StoreResult<()> {
    migrate(database)?;
    let fresh = require_current_table_set(database)?;
    if !fresh {
        let found = read_version(database)?;
        if found != CURRENT_SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema {
                found,
                supported: CURRENT_SCHEMA_VERSION,
            });
        }
    }

    let mut write = database.begin_write()?;
    write.set_durability(redb::Durability::Immediate)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    open_current_tables(&write)?;

    crate::inbox::usage::initialize_or_repair_usage_in_write(&write, fresh)?;
    crate::inbox::replay_usage::initialize_or_repair_usage_in_write(&write)?;
    crate::inbox::processing_index::initialize_or_repair_processing_index_in_write(&write, fresh)?;
    crate::inbox::compaction_index::initialize_or_repair_compaction_index_in_write(&write)?;
    crate::mailbox_receipt_obligation::initialize_in_write(&write, fresh)?;
    source_log::audit_or_rebuild_local_usage(&write, fresh).map_err(map_source_usage_error)?;
    initialize_repository_usage(&write, fresh)?;
    crate::pairing_bootstrap::state::initialize_in_write(&write, fresh)?;
    if fresh {
        crate::message_archive::initialize_in_write(&write)?;
    }
    if fresh {
        write.open_table(schema::OUTBOX_USAGE)?.insert(
            "pending",
            &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..],
        )?;
        write
            .open_table(schema::PACKET_EVIDENCE_USAGE)?
            .insert("count", &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0][..])?;
        write
            .open_table(schema::META)?
            .insert(schema::SCHEMA_VERSION_KEY, CURRENT_SCHEMA_VERSION)?;
    }
    write.commit()?;
    Ok(())
}

fn open_current_tables(write: &redb::WriteTransaction) -> StoreResult<()> {
    write.open_table(schema::ROOM_SUPPORT_MARKERS)?;
    write.open_table(schema::ROOM_SUPPORT_PAGES)?;
    write.open_table(schema::ROOM_SUPPORT_OPERATIONS)?;
    write.open_table(schema::ROOM_SUPPORT_DOCUMENTS)?;
    write.open_table(schema::ROOM_SUPPORT_SELECTORS)?;
    write.open_table(schema::ROOM_SUPPORT_TREE_BRANCHES)?;
    write.open_table(schema::ROOM_SUPPORT_TREE_LEAVES)?;
    write.open_table(schema::META)?;
    write.open_table(schema::LOCAL_SOURCE_LOG)?;
    write.open_table(schema::LOCAL_SOURCE_HEADS)?;
    write.open_table(schema::LOCAL_SOURCE_USAGE)?;
    write.open_table(schema::GOVERNANCE)?;
    write.open_table(schema::GOVERNANCE_FRONTIER)?;
    write.open_table(schema::GOVERNANCE_REFERENCED)?;
    write.open_table(schema::MANIFESTS)?;
    write.open_table(schema::MANIFEST_CANDIDATES)?;
    write.open_table(schema::PAIRING_BOOTSTRAPS)?;
    write.open_table(schema::PAIRING_BOOTSTRAP_STATE)?;
    write.open_table(schema::PAIRING_CATCH_UP)?;
    write.open_table(schema::OUTBOX)?;
    write.open_table(schema::OUTBOX_REVISIONS)?;
    write.open_table(schema::OUTBOX_USAGE)?;
    write.open_table(schema::OUTBOX_ATTEMPTS)?;
    write.open_table(schema::OUTBOX_TERMINAL_INDEX)?;
    write.open_table(schema::PACKET_ALLOCATORS)?;
    write.open_table(schema::PACKET_NONCES)?;
    write.open_table(schema::PACKET_SEQUENCES)?;
    write.open_table(schema::PACKET_EVIDENCE_USAGE)?;
    write.open_table(schema::INBOX)?;
    write.open_table(schema::INBOX_USAGE)?;
    write.open_table(schema::INBOX_PROCESSING)?;
    write.open_table(schema::INBOX_COMPACTION)?;
    write.open_table(schema::REPLAY)?;
    write.open_table(schema::REPLAY_BINDINGS)?;
    write.open_table(schema::REPLAY_USAGE)?;
    write.open_table(schema::RECEIPT_ALLOCATORS)?;
    write.open_table(schema::INBOX_RECEIPTS)?;
    write.open_table(schema::OUTBOX_RECEIPTS)?;
    write.open_table(schema::DOCUMENTS)?;
    write.open_table(schema::DOCUMENT_RECOVERY)?;
    write.open_table(schema::CHECKPOINTS)?;
    write.open_table(schema::PEER_SYNC_STATES)?;
    write.open_table(schema::LOCAL_DIAGNOSTICS)?;
    write.open_table(schema::LOCAL_DIAGNOSTIC_ALLOCATORS)?;
    write.open_table(schema::PROFILE_CACHE)?;
    write.open_table(schema::PROFILE_SEARCH_INDEX)?;
    write.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
    write.open_table(schema::ACCOUNT_EVIDENCE_REVISION)?;
    write.open_table(schema::DEVICE_ROUTES)?;
    write.open_table(schema::HUB_CARDS)?;
    write.open_table(schema::LOCAL_MAILBOX_ROUTES)?;
    write.open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)?;
    write.open_table(schema::MAILBOX_TERMINAL)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATIONS)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATION_USAGE)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATION_EXPIRY)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATION_SENDERS)?;
    write.open_table(schema::MAILBOX_RECEIPT_OBLIGATION_DUE)?;
    for definition in schema::REPOSITORY_TABLES {
        write.open_table(definition)?;
    }
    write.open_table(schema::PEER_GOVERNANCE_ROOM_RECENCY)?;
    write.open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)?;
    write.open_table(schema::CONTENT_TRANSFERS)?;
    write.open_table(schema::CONTENT_PINS)?;
    write.open_table(schema::CONTENT_LEASES)?;
    write.open_table(schema::CONTENT_QUARANTINES)?;
    write.open_table(schema::CONTENT_PROVIDER_BOOKS)?;
    write.open_table(schema::CONTENT_RESOURCE_POLICY)?;
    write.open_table(schema::PHYSICAL_BLOB_RECORDS)?;
    write.open_table(schema::PHYSICAL_BLOB_OWNERS)?;
    write.open_table(schema::PHYSICAL_BLOB_LEASES)?;
    write.open_table(schema::PHYSICAL_BLOB_GC_CLAIMS)?;
    write.open_table(schema::STREAM_SESSIONS)?;
    write.open_table(schema::STREAM_RESUME_STATE)?;
    write.open_table(schema::STREAM_RESUME_TICKETS)?;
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
    write.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)?;
    write.open_table(schema::ROOM_SCOPED_READ_MARKERS)?;
    write.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
    write.open_table(schema::ROOM_SCOPED_AUTHOR_CHAIN_TIPS)?;
    write.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_CACHE)?;
    write.open_table(schema::ROOM_SCOPED_LAST_SEEN)?;
    write.open_table(schema::ROOM_SCOPED_ROOM_ORIGIN)?;
    write.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
    write.open_table(schema::PROFILE_CARD_PUBLICATIONS)?;
    write.open_table(schema::ROOM_SCOPED_CHAIN_POSITIONS)?;
    write.open_table(schema::ROOM_SCOPED_CONTENT)?;
    write.open_table(schema::ROOM_SCOPED_CHAINS)?;
    write.open_table(schema::ROOM_SCOPED_HELD_CHAINS)?;
    write.open_table(schema::ROOM_SCOPED_LANES)?;
    write.open_table(schema::ROOM_SCOPED_TIMELINE)?;
    write.open_table(schema::ROOM_SCOPED_MESSAGES)?;
    write.open_table(schema::ROOM_SCOPED_TOUCHES)?;
    write.open_table(schema::ROOM_SCOPED_CHAIN_TOUCHES)?;
    write.open_table(schema::ROOM_SCOPED_MESSAGE_IDS)?;
    write.open_table(schema::ROOM_SCOPED_EPOCH_CONTENT)?;
    write.open_table(schema::ROOM_SCOPED_KEY_GRANTS)?;
    write.open_table(schema::ROOM_SCOPED_SEAL_RECIPIENTS)?;
    write.open_table(schema::ROOM_SCOPED_FINGERPRINTS)?;
    write.open_table(schema::ROOM_SCOPED_SCOPE_REVISION)?;
    write.open_table(schema::ROOM_SCOPED_FALLOUT)?;
    write.open_table(schema::ROOM_SCOPED_INDEX_META)?;
    write.open_table(schema::ROOM_SCOPED_LOSS_SNAPSHOTS)?;
    write.open_table(schema::ROOM_SCOPED_REFUSALS)?;
    write.open_table(schema::ROOM_SCOPED_LATE_UNREAD)?;
    write.open_table(schema::ROOM_SCOPED_DECRYPT_QUEUE)?;
    write.open_table(schema::ROOM_SCOPED_REACTION_WINNERS)?;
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
    Ok(())
}

/// Upgrades a store at a migratable version that holds exactly that version's table set, one
/// committed step at a time. Any other store is left untouched for the table-set and version
/// checks to judge.
fn migrate(database: &redb::Database) -> StoreResult<()> {
    while let Some(migration) = pending_migration(database)? {
        let mut write = database.begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        (migration.apply)(&write)?;
        for name in migration.removed_tables {
            write.delete_table(redb::TableDefinition::<&[u8], &[u8]>::new(name))?;
        }
        write
            .open_table(schema::META)?
            .insert(schema::SCHEMA_VERSION_KEY, migration.from + 1)?;
        #[cfg(test)]
        if FAIL_NEXT_MIGRATION.with(|fail| fail.replace(false)) {
            return Err(StoreError::Corrupt("injected migration fault"));
        }
        write.commit()?;
    }
    Ok(())
}

fn pending_migration(database: &redb::Database) -> StoreResult<Option<&'static Migration>> {
    let read = database.begin_read()?;
    let found = read
        .list_tables()?
        .map(|table| table.name().to_owned())
        .collect::<BTreeSet<_>>();
    if !found.contains(schema::META.name()) {
        return Ok(None);
    }
    let meta = read.open_table(schema::META)?;
    if meta.len()? != 1 {
        return Ok(None);
    }
    let Some(version) = meta
        .get(schema::SCHEMA_VERSION_KEY)?
        .map(|value| value.value())
    else {
        return Ok(None);
    };
    let Some(index) = MIGRATIONS
        .iter()
        .position(|migration| migration.from == version)
    else {
        return Ok(None);
    };
    Ok((found == tables_before(index)).then_some(&MIGRATIONS[index]))
}

/// The table set of the schema the step at `index` upgrades: today's, with the steps from
/// `index` on undone, newest first.
fn tables_before(index: usize) -> BTreeSet<String> {
    let mut tables = schema::TABLE_NAMES
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for migration in MIGRATIONS[index..].iter().rev() {
        tables.extend(
            migration
                .removed_tables
                .iter()
                .map(|name| (*name).to_owned()),
        );
        for name in migration.added_tables {
            tables.remove(*name);
        }
    }
    tables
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

fn require_current_table_set(database: &redb::Database) -> StoreResult<bool> {
    let read = database.begin_read()?;
    let found = read
        .list_tables()?
        .map(|table| table.name().to_owned())
        .collect::<BTreeSet<_>>();
    if found.is_empty() {
        return Ok(true);
    }
    let expected = schema::TABLE_NAMES
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    if found != expected {
        return Err(StoreError::TableSetMismatch);
    }
    Ok(false)
}

fn map_source_usage_error(error: crate::SourceStoreError) -> StoreError {
    match error {
        crate::SourceStoreError::Store(error) => error,
        _ => StoreError::Corrupt("source usage audit failed"),
    }
}

pub(crate) fn read_version(database: &redb::Database) -> StoreResult<u64> {
    let read = database.begin_read()?;
    let meta = read.open_table(schema::META)?;
    if meta.len()? != 1 {
        return Err(StoreError::MissingSchema);
    }
    meta.get(schema::SCHEMA_VERSION_KEY)?
        .map(|version| version.value())
        .ok_or(StoreError::MissingSchema)
}
