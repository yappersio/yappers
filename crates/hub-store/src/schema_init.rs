use std::collections::BTreeSet;

use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, TableHandle};

use crate::{StoreError, StoreResult, repository_usage, schema, source_log};

pub const CURRENT_SCHEMA_VERSION: u64 = 59;

pub(crate) fn initialize(database: &redb::Database) -> StoreResult<()> {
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
    initialize_or_audit_repository_usage(&write, fresh)?;
    crate::pairing_bootstrap::state::initialize_in_write(&write, fresh)?;
    crate::message_archive::initialize_or_audit_usage(&write, fresh)?;
    crate::room_approval_join_attempt::initialize_in_write(&write, fresh).map_err(|error| {
        match error {
            crate::RoomApprovalJoinAttemptStoreError::Store(error) => error,
            _ => StoreError::Corrupt("room approval join attempt initialization failed"),
        }
    })?;
    crate::room_open_join_attempt::initialize_in_write(&write, fresh).map_err(
        |error| match error {
            crate::RoomOpenJoinAttemptStoreError::Store(error) => error,
            _ => StoreError::Corrupt("room open-join attempt initialization failed"),
        },
    )?;
    crate::room_join_intake::initialize_in_write(&write, fresh).map_err(|error| match error {
        crate::RoomJoinIntakeStoreError::Store(error) => error,
        _ => StoreError::Corrupt("room join intake initialization failed"),
    })?;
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
    write.open_table(schema::ACTIVITY_PUBLICATIONS)?;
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
    write.open_table(schema::ROOM_SCOPED_ADMISSION_GRANT_SEQUENCE)?;
    write.open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)?;
    write.open_table(schema::ROOM_CORE)?;
    write.open_table(schema::ROOM_CORE_GENERATIONS)?;
    write.open_table(schema::ROOM_SIBLING_BOOTSTRAP_COMPLETIONS)?;
    write.open_table(schema::ROOM_JOINED_BOOTSTRAP_PROVIDER_COMPLETIONS)?;
    write.open_table(schema::ROOM_BRANDING)?;
    write.open_table(schema::ROOM_MEMBER_PROFILE_CARDS)?;
    write.open_table(schema::ROOM_FREEZE_OPENINGS)?;
    write.open_table(schema::ROOM_GENESIS_FREEZE_OPENINGS)?;
    write.open_table(schema::ROOM_CHANNEL_INDEX)?;
    write.open_table(schema::ROOM_RETENTION)?;
    write.open_table(schema::ROOM_RETENTION_PENDING)?;
    write.open_table(schema::ROOM_RETENTION_QUARANTINE)?;
    write.open_table(schema::ROOM_SEGMENT)?;
    write.open_table(schema::ROOM_PEER_SYNC_STATES)?;
    write.open_table(schema::ROOM_PROVIDER_BOOKS)?;
    write.open_table(schema::ROOM_BRANDING_PROVIDER_BOOKS)?;
    write.open_table(schema::ROOM_NETWORK_HEALTH)?;
    write.open_table(schema::ROOM_DURABILITY_BOOKS)?;
    write.open_table(schema::ROOM_OUTBOX)?;
    write.open_table(schema::ROOM_JOIN_REQUESTS)?;
    write.open_table(schema::ROOM_JOIN_GRANTS)?;
    write.open_table(schema::ROOM_JOIN_GRANT_COMMITMENTS)?;
    write.open_table(schema::ROOM_JOIN_GRANT_INTENTS)?;
    write.open_table(schema::ROOM_OPEN_JOIN_RESULTS)?;
    write.open_table(schema::ROOM_OPEN_JOIN_ATTEMPT_ROWS)?;
    write.open_table(schema::ROOM_OPEN_JOIN_ATTEMPT_TUPLES)?;
    write.open_table(schema::ROOM_OPEN_JOIN_ATTEMPT_USAGE)?;
    write.open_table(schema::ROOM_APPROVAL_JOIN_ATTEMPT_ROWS)?;
    write.open_table(schema::ROOM_APPROVAL_JOIN_ATTEMPT_TUPLES)?;
    write.open_table(schema::ROOM_APPROVAL_JOIN_ATTEMPT_USAGE)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_ROWS)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_TUPLES)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_ROOM_PAGE)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_PENDING_ROOM_PAGE)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_PENDING_ROOM_COUNT)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_PENDING_ROOM_EPOCH)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_PENDING_LINK_COUNT)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_EXPIRY)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_AUTHORITIES)?;
    write.open_table(schema::ROOM_JOIN_INTAKE_USAGE)?;
    write.open_table(schema::ROOM_APPROVAL_BOOTSTRAP_INTENTS)?;
    write.open_table(schema::ROOM_TERMINAL_GOVERNANCE_NOTICES)?;
    write.open_table(schema::ROOM_TERMINAL_GOVERNANCE_OBLIGATIONS)?;
    write.open_table(schema::ROOM_TERMINAL_GOVERNANCE_FROZEN_CORE)?;
    write.open_table(schema::ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE_OUTBOX)?;
    write.open_table(schema::ROOM_INVITE_DELIVERIES)?;
    write.open_table(schema::CONTENT_TRANSFERS)?;
    write.open_table(schema::CONTENT_PINS)?;
    write.open_table(schema::CONTENT_LEASES)?;
    write.open_table(schema::CONTENT_QUARANTINES)?;
    write.open_table(schema::CONTENT_PROVIDER_BOOKS)?;
    write.open_table(schema::ROOM_ATTACHMENT_PROVIDER_BOOK_INDEX)?;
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
    write.open_table(schema::SPACE_READ_MARKERS)?;
    write.open_table(schema::ROOM_SCOPED_READ_MARKERS)?;
    write.open_table(schema::ROOM_SCOPED_JOIN_REQUESTS)?;
    write.open_table(schema::SPACE_ATTACHMENT_RECORDS)?;
    write.open_table(schema::SPACE_ATTACHMENT_HASH_INDEX)?;
    write.open_table(schema::SPACE_ATTACHMENT_MESSAGE_INDEX)?;
    write.open_table(schema::SPACE_ATTACHMENT_PREPARATIONS)?;
    write.open_table(schema::SPACE_ATTACHMENT_ACCEPTED_GRANTS)?;
    write.open_table(schema::SPACE_ATTACHMENT_KEY_GRANTS)?;
    write.open_table(schema::SPACE_ATTACHMENT_PUBLICATION_GROUPS)?;
    write.open_table(schema::SPACE_ATTACHMENT_PUBLICATION_MESSAGES)?;
    write.open_table(schema::SPACE_ATTACHMENT_PUBLICATION_PREPARATIONS)?;
    write.open_table(schema::SPACE_ATTACHMENT_RECOVERY_CURSORS)?;
    crate::space_attachment::publication_group::audit_in_write(write)
        .map_err(|_| StoreError::Corrupt("Space attachment publication-group audit failed"))?;
    crate::space_attachment::recovery::audit_in_write(write)
        .map_err(|_| StoreError::Corrupt("Space attachment recovery-cursor audit failed"))?;
    crate::space_attachment::publication::audit_in_write(write)
        .map_err(|_| StoreError::Corrupt("Space attachment publication audit failed"))?;
    crate::space_attachment::grant_registry::audit_in_write(write)
        .map_err(|_| StoreError::Corrupt("Space attachment key-grant audit failed"))?;
    crate::room_open_join::audit_in_write(write)
        .map_err(|_| StoreError::Corrupt("room open-join result audit failed"))?;
    Ok(())
}

fn initialize_or_audit_repository_usage(
    write: &redb::WriteTransaction,
    fresh: bool,
) -> StoreResult<()> {
    if fresh {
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
    }

    let relationship = write.open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)?;
    if relationship.len()? != 1 {
        return Err(StoreError::Corrupt(
            "relationship directory usage row is missing",
        ));
    }
    let relationship = relationship
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())?
        .ok_or(StoreError::Corrupt(
            "relationship directory usage row is missing",
        ))?;
    repository_usage::validate_relationship_directory_usage(relationship.value())?;

    let peer = write.open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)?;
    if peer.len()? != 1 {
        return Err(StoreError::Corrupt(
            "peer governance directory usage row is missing",
        ));
    }
    let peer = peer
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())?
        .ok_or(StoreError::Corrupt(
            "peer governance directory usage row is missing",
        ))?;
    repository_usage::validate_peer_governance_directory_usage(peer.value())?;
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
